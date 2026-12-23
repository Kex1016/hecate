//! Screen zoom and colour filters: the last step before a screen is shown.
//!
//! While either is on, a screen's scene is drawn into a texture (`mirror::SourceFrame`, which
//! only redraws what changed) and the screen shows that texture: the part of it in view, enlarged
//! without smoothing, with the filter's matrix on every colour. The scene itself knows nothing of
//! it: windows, input and captures go on in the desktop's own coordinates, and the pointer is
//! drawn into the scene, so it lands on what it points at.
//!
//! The view moves in `State::refresh_zoom`, once per turn of the event loop, with whatever moved
//! last: the pointer nearing the view's edge, the text cursor of what is typed into, or a window
//! that got the focus outside the view.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{
    GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
    UniformValue,
};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, DamageSnapshot, OpaqueRegions};
use smithay::desktop::{WindowSurfaceType, layer_map_for_output};
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::user_data::UserDataMap;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform};
use smithay::wayland::input_method::InputMethodSeat as _;
use smithay::wayland::text_input::TextInputSeat as _;

use super::HecateElement;
use super::border::Shaders;
use super::filter::Filter;
use super::plate::{self, Plate, PlateCache};
use crate::backend::mirror::SourceFrame;
use crate::config::accessibility::{Accessibility, ZOOM_LEVELS, ZoomFollow, clamp_level};
use crate::config::action::Action;
use crate::state::{Hecate, State};
use crate::wm::Wm;

/// One press of `zoom_in` or `zoom_out`.
const STEP: f64 = 0.5;
/// How near the view's edge the pointer or the text cursor may come before the view moves, as a
/// part of the view.
const MARGIN: f64 = 1. / 8.;
/// The map goes this long after the view stopped moving.
const MAP_STAYS: Duration = Duration::from_secs(1);
/// The map's screen, and how far the map is from the corner.
const MAP_WIDTH: i32 = 192;
const MAP_INSET: i32 = 32;
const SHADOW: i32 = 8;

/// Nearest texel, whatever the renderer's filtering, then the filter's matrix. The scene is
/// opaque, so its colours are not premultiplied by anything.
const ZOOM_FRAG: &str = r#"
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec2 zoom_size;
uniform mat3 zoom_matrix;
uniform float zoom_offset;

void main() {
    vec2 at = (floor(v_coords * zoom_size) + 0.5) / zoom_size;
    vec3 color = zoom_matrix * texture2D(tex, at).rgb + vec3(zoom_offset);
    gl_FragColor = vec4(clamp(color, 0.0, 1.0), 1.0) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        gl_FragColor = vec4(0.0, 0.2, 0.0, 0.2) + gl_FragColor * 0.8;
#endif
}
"#;

pub(super) fn compile(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    renderer
        .compile_custom_texture_shader(
            ZOOM_FRAG,
            &[
                UniformName::new("zoom_size", UniformType::_2f),
                UniformName::new("zoom_matrix", UniformType::Matrix3x3),
                UniformName::new("zoom_offset", UniformType::_1f),
            ],
        )
        .map_err(|e| tracing::warn!("error compiling zoom shader: {e:?}"))
        .ok()
}

/// The part of a screen in view.
#[derive(Debug, Clone, Copy, PartialEq)]
struct View {
    /// The top left corner, from the screen's own, in logical pixels.
    loc: Point<f64, Logical>,
    level: f64,
    /// When it last moved, until the map has gone.
    moved: Option<Instant>,
}

impl View {
    fn size(&self, screen: Size<f64, Logical>) -> Size<f64, Logical> {
        (screen.w / self.level, screen.h / self.level).into()
    }

    /// Go to `loc`, or as near as the screen's edges allow, on a whole pixel of what is shown.
    fn go(&mut self, loc: Point<f64, Logical>, screen: Size<f64, Logical>) {
        let size = self.size(screen);
        let whole = |v: f64| (v * self.level).round() / self.level;
        self.loc = (
            whole(loc.x.min(screen.w - size.w).max(0.)),
            whole(loc.y.min(screen.h - size.h).max(0.)),
        )
            .into();
    }

    /// Zoom to `level` with `anchor` staying where it is on the screen.
    fn rescale(&mut self, level: f64, anchor: Point<f64, Logical>, screen: Size<f64, Logical>) {
        let k = self.level / level;
        let loc = Point::from((
            anchor.x - (anchor.x - self.loc.x) * k,
            anchor.y - (anchor.y - self.loc.y) * k,
        ));
        self.level = level;
        self.go(loc, screen);
    }

    /// Move just enough that `target` is in view and clear of its edges. The start of one too
    /// large for that is what counts.
    fn follow(&mut self, target: Rectangle<f64, Logical>, screen: Size<f64, Logical>) {
        let size = self.size(screen);
        let axis = |loc: f64, view: f64, from: f64, len: f64| {
            let margin = view * MARGIN;
            let (low, high) = (loc + margin, loc + view - margin);
            if from < low || len > high - low {
                from - margin
            } else if from + len > high {
                from + len + margin - view
            } else {
                loc
            }
        };
        let loc = Point::from((
            axis(self.loc.x, size.w, target.loc.x, target.size.w),
            axis(self.loc.y, size.h, target.loc.y, target.size.h),
        ));
        self.go(loc, screen);
    }

    fn rect(&self, screen: Size<f64, Logical>) -> Rectangle<f64, Logical> {
        Rectangle::new(self.loc, self.size(screen))
    }
}

/// The last picture of a screen, and what of it was shown.
#[derive(Default)]
struct Shown {
    frame: Option<SourceFrame>,
    look: Option<Look>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    src: Rectangle<f64, Buffer>,
    geometry: Rectangle<i32, Physical>,
    filter: Option<Filter>,
}

#[derive(Debug, Clone, PartialEq)]
struct MapKey {
    level: f64,
    screen: Size<i32, Logical>,
    /// The view on the map, in the map's pixels.
    view: (i32, i32, i32, i32),
    keys: String,
    zoom: i32,
    filter: Option<Filter>,
}

/// The bar of a slow key: how far along it is, out of `SLOW_BAR` pixels, and in milliseconds.
#[derive(Debug, Clone, PartialEq)]
struct SlowKey {
    /// What the key's cap says; None where the key pressed is nobody's business.
    cap: Option<String>,
    filled: i32,
    ms: (u32, u32),
    zoom: i32,
    filter: Option<Filter>,
}

/// How far in, where, and which filter.
pub struct Zoom {
    pub on: bool,
    /// The level now, or the one to go back to while off.
    pub level: f64,
    follow: ZoomFollow,
    filter: Option<Filter>,
    /// Per screen in the layout, while on.
    views: HashMap<Output, View>,
    /// An absolute device (a pen, a VM's mouse) moved the pointer last: the view goes along with
    /// it, so the pointer shows where the device is.
    pub(crate) absolute: bool,
    pointer: Point<f64, Logical>,
    focus: Option<WlSurface>,
    /// The text cursor, in its surface's coordinates, when it moved since the last look.
    pub(crate) caret: Option<(WlSurface, Rectangle<i32, Logical>)>,
    map_timer: bool,
    shown: RefCell<HashMap<Output, Shown>>,
    map: PlateCache<MapKey>,
    slow_key: PlateCache<SlowKey>,
}

impl Zoom {
    pub fn new(config: &Accessibility) -> Zoom {
        Zoom {
            on: config.zoom.enable,
            level: config.zoom.level(),
            follow: config.zoom.follow,
            filter: Filter::new(&config.color_filter),
            views: HashMap::new(),
            absolute: false,
            pointer: Default::default(),
            focus: None,
            caret: None,
            map_timer: false,
            shown: Default::default(),
            map: Default::default(),
            slow_key: Default::default(),
        }
    }

    /// Take over what changed from `old` to `new`; the keys' own zoom stays otherwise.
    pub(crate) fn configure(&mut self, old: &Accessibility, new: &Accessibility) {
        if old.zoom.enable != new.zoom.enable {
            self.on = new.zoom.enable;
        }
        if old.zoom.level != new.zoom.level {
            self.level = new.zoom.level();
        }
        self.follow = new.zoom.follow;
        self.filter = Filter::new(&new.color_filter);
    }

    /// The screen is gone, and its last picture with it.
    pub(crate) fn output_removed(&mut self, output: &Output) {
        self.views.remove(output);
        self.shown.get_mut().remove(output);
    }

    #[cfg(test)]
    pub(crate) fn pictures(&self) -> usize {
        self.shown.borrow().len()
    }

    /// Whether the view goes along with what is typed and with the focus.
    pub(crate) fn follows_typing(&self) -> bool {
        self.on && self.follow == ZoomFollow::PointerAndTyping
    }

    #[cfg(test)]
    pub(crate) fn hide_map(&mut self) {
        for view in self.views.values_mut() {
            view.moved = None;
        }
    }

    /// The part of `output` in view, from its own corner. None when all of it is.
    pub fn view(&self, output: &Output) -> Option<Rectangle<f64, Logical>> {
        let view = self.views.get(output)?;
        Some(view.rect(Wm::output_geometry(output).size.to_f64()))
    }
}

/// The filter's matrix and offset as uniforms (GLES wants it column by column).
fn uniforms(filter: Option<Filter>, texture: Size<i32, Physical>) -> [Uniform<'static>; 3] {
    let filter = filter.unwrap_or(Filter {
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        offset: 0.,
    });
    let mut matrix = [0.; 9];
    for (i, v) in matrix.iter_mut().enumerate() {
        *v = filter.matrix[i % 3][i / 3] as f32;
    }
    [
        Uniform::new("zoom_size", (texture.w as f32, texture.h as f32)),
        Uniform::new(
            "zoom_matrix",
            UniformValue::Matrix3x3 {
                matrices: vec![matrix],
                transpose: false,
            },
        ),
        Uniform::new("zoom_offset", filter.offset as f32),
    ]
}

impl Hecate {
    /// What `output` shows, given everything on it (topmost first, the cursor included). Runs
    /// for every frame of every screen, locked ones and the login screen too, so it hands
    /// `elements` straight back while there is nothing to do.
    ///
    /// Screenshots, shared monitors and the colour picker see the screen without it; a virtual
    /// output's stream shows it. A mirror's only element is a plain copy of its source, so the
    /// source's view is taken out of that.
    pub(super) fn zoom_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        elements: Vec<HecateElement>,
    ) -> Vec<HecateElement> {
        let mut out = Vec::new();
        self.push_plates(renderer, output, &mut out);
        match self.zoomed(renderer, output, &elements) {
            Some(zoomed) => out.push(HecateElement::Zoom(zoomed)),
            None if out.is_empty() => return elements,
            None => out.extend(elements),
        }
        out
    }

    fn zoomed(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        elements: &[HecateElement],
    ) -> Option<ZoomElement> {
        let mirror = self.mirrors.targets.get(output);
        let source = mirror.map_or(output, |t| &t.source);
        let view = self.zoom.view(source);
        let filter = self.zoom.filter;
        if view.is_none() && filter.is_none() {
            return None;
        }
        let mode = output.current_mode()?;
        let size: Size<i32, Physical> = output.current_transform().transform_size(mode.size);
        if size.w <= 0 || size.h <= 0 {
            return None;
        }
        let scale = output.current_scale().fractional_scale();
        // A mirror's picture can leave bars around it, which stay where they are.
        let geometry = match mirror {
            Some(_) => elements.first()?.geometry(scale.into()),
            None => Rectangle::from_size(size),
        };
        let screen = Wm::output_geometry(source).size.to_f64();
        let part = view.unwrap_or(Rectangle::from_size(screen));
        let (kx, ky) = (
            geometry.size.w as f64 / screen.w.max(1.),
            geometry.size.h as f64 / screen.h.max(1.),
        );
        let src = Rectangle::new(
            (
                geometry.loc.x as f64 + part.loc.x * kx,
                geometry.loc.y as f64 + part.loc.y * ky,
            )
                .into(),
            (part.size.w * kx, part.size.h * ky).into(),
        );
        let look = Look {
            src,
            geometry,
            filter,
        };

        let mut shown = self.zoom.shown.borrow_mut();
        let shown = shown.entry(output.clone()).or_default();
        let frame = SourceFrame::draw(&mut shown.frame, renderer, size, scale, elements, &output.name())?;
        if shown.look.replace(look) != Some(look) {
            frame.damage.add([Rectangle::from_size(size)]);
        }
        let damage = frame.damage.snapshot();
        Some(ZoomElement {
            id: frame.id.clone(),
            commit: damage.current_commit(),
            texture: frame.texture.clone(),
            texture_size: size,
            look,
            damage,
            program: Shaders::zoom(renderer),
        })
    }

    /// The map of a zoomed screen and the bar of a slow key: over the zoomed picture at their own
    /// size, and in no capture of a monitor.
    fn push_plates(&self, renderer: &mut GlesRenderer, output: &Output, out: &mut Vec<HecateElement>) {
        if self.is_mirror(output) {
            return;
        }
        let screen = Wm::output_geometry(output).size;
        let zoom = output.current_scale().integer_scale();
        let mut push = |at: Point<i32, Logical>, buffer: &MemoryRenderBuffer| {
            let scale = Scale::from(output.current_scale().fractional_scale());
            let at = at.to_f64().to_physical_precise_round::<_, f64>(scale);
            let element = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                at,
                buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            );
            match element {
                Ok(e) => out.push(HecateElement::Memory(e)),
                Err(err) => tracing::warn!("error importing a panel's texture: {err:?}"),
            }
        };
        if self.wm.focused_output.as_ref() == Some(output)
            && let Some(slow) = self.a11y_keys.slow_key()
        {
            let key = SlowKey {
                filled: slow.done.as_millis() as i32 * SLOW_BAR / slow.of.as_millis().max(1) as i32,
                // In steps, so the panel isn't drawn anew for every millisecond.
                ms: (slow.done.as_millis() as u32 / 10 * 10, slow.of.as_millis() as u32),
                cap: slow.cap,
                zoom,
                filter: self.zoom.filter,
            };
            let size = SLOW_SIZE;
            let at = ((screen.w - size.0) / 2, screen.h - size.1 - SLOW_ABOVE_EDGE);
            push(at.into(), &self.zoom.slow_key.get(key, slow_key_plate));
        }
        if let Some(view) = self.zoom.views.get(output).filter(|v| v.moved.is_some())
            && screen.w > 0
        {
            let height = MAP_WIDTH * screen.h / screen.w;
            let k = MAP_WIDTH as f64 / screen.w as f64;
            let part = view.rect(screen.to_f64());
            let px = |v: f64| (v * k).round() as i32;
            let key = MapKey {
                level: view.level,
                screen: (MAP_WIDTH, height).into(),
                view: (px(part.loc.x), px(part.loc.y), px(part.size.w), px(part.size.h)),
                keys: self.zoom_keys(),
                zoom,
                filter: self.zoom.filter,
            };
            let (w, h) = map_size(key.screen);
            let at = (screen.w - w - MAP_INSET, screen.h - h - MAP_INSET);
            push(at.into(), &self.zoom.map.get(key, map_plate));
        }
    }

    /// The keys that turn the zoom off again, for its map.
    fn zoom_keys(&self) -> String {
        self.binds
            .iter()
            .find(|b| b.value.action == Some(Action::ToggleZoom))
            .map(|b| b.combo.to_string())
            .unwrap_or_default()
    }

    /// The part of the desktop a text cursor is at, given its place on `surface`.
    fn caret_on_desktop(
        &self,
        surface: &WlSurface,
        caret: Rectangle<i32, Logical>,
    ) -> Option<Rectangle<i32, Logical>> {
        let lock = self.wm.outputs().find(|o| {
            let lock = self.wm.lock_surface(o);
            lock.is_some_and(|l| l.wl_surface() == surface)
        });
        let origin = match lock {
            Some(output) => Wm::output_geometry(output).loc,
            None => self.surface_origin(surface)?.to_i32_round(),
        };
        Some(Rectangle::new(caret.loc + origin, caret.size))
    }

    /// What of the desktop the surface with the keyboard takes up: its window or its layer.
    fn focus_rect(&self, surface: &WlSurface) -> Option<Rectangle<i32, Logical>> {
        if let Some(window) = self.window_for_surface(surface) {
            return Some(self.wm.window_rect(&window));
        }
        self.wm.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            let layer = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)?;
            let mut rect = map.layer_geometry(layer)?;
            rect.loc += Wm::output_geometry(o).loc;
            Some(rect)
        })
    }
}

impl State {
    /// `toggle_zoom`, `zoom_in`, `zoom_out` and `zoom_to`, until the config's own zoom changes.
    pub(crate) fn zoom_action(&mut self, action: &Action) {
        let zoom = &mut self.hecate.zoom;
        let lowest = *ZOOM_LEVELS.start();
        match action {
            Action::ToggleZoom => zoom.on = !zoom.on,
            Action::ZoomIn => {
                zoom.level = if zoom.on {
                    clamp_level(zoom.level + STEP)
                } else {
                    lowest
                };
                zoom.on = true;
            }
            Action::ZoomOut if zoom.on && zoom.level > lowest => {
                zoom.level = clamp_level(zoom.level - STEP);
            }
            Action::ZoomOut => zoom.on = false,
            Action::ZoomTo(level) => {
                zoom.on = *level > 1.;
                if zoom.on {
                    zoom.level = clamp_level(*level);
                }
            }
            _ => {}
        }
        self.hecate.queue_redraw_all();
    }

    /// Move the view along with whatever moved. Runs every turn of the event loop, before the
    /// screens are drawn, and does nothing while the zoom is off.
    pub(crate) fn refresh_zoom(&mut self) {
        self.watch_text_cursors(self.hecate.zoom.follows_typing());
        let caret = self.hecate.zoom.caret.take();
        let focus = self.keyboard_focus();
        if !self.hecate.zoom.on {
            // What has the focus before the zoom comes on is no reason to leave the pointer.
            self.hecate.zoom.focus = focus;
            let zoom = &mut self.hecate.zoom;
            let shown = zoom.shown.get_mut();
            if !zoom.views.is_empty() || (zoom.filter.is_none() && !shown.is_empty()) {
                zoom.views.clear();
                shown.clear();
                self.hecate.queue_redraw_all();
            }
            return;
        }

        let pointer = self.hecate.pointer_location;
        let moved = pointer != self.hecate.zoom.pointer;
        self.hecate.zoom.pointer = pointer;
        let typing = self.hecate.zoom.follows_typing();
        let focused = (typing && focus != self.hecate.zoom.focus)
            .then(|| focus.as_ref().and_then(|s| self.hecate.focus_rect(s)))
            .flatten();
        let caret = caret
            .filter(|(surface, _)| typing && focus.as_ref() == Some(surface))
            .and_then(|(surface, rect)| self.hecate.caret_on_desktop(&surface, rect));
        self.hecate.zoom.focus = focus;

        let level = self.hecate.zoom.level;
        let absolute = self.hecate.zoom.absolute;
        let outputs: Vec<Output> = self.hecate.wm.outputs().cloned().collect();
        self.hecate.zoom.views.retain(|o, _| outputs.contains(o));
        let mut any = false;
        for output in outputs {
            let geo = Wm::output_geometry(&output).to_f64();
            if geo.size.w <= 0. || geo.size.h <= 0. {
                continue;
            }
            let here = geo.contains(pointer).then(|| pointer - geo.loc);
            let old = self.hecate.zoom.views.get(&output).copied();
            let mut view = old.unwrap_or(View {
                loc: Default::default(),
                level: 1.,
                moved: None,
            });
            if view.level != level {
                let centre = view.loc + view.size(geo.size).downscale(2.).to_point();
                view.rescale(level, here.unwrap_or(centre), geo.size);
            } else {
                // The screen may be another size by now.
                view.go(view.loc, geo.size);
            }
            if let Some(at) = here.filter(|_| moved) {
                if absolute {
                    let part = 1. - 1. / level;
                    view.go((at.x * part, at.y * part).into(), geo.size);
                } else {
                    view.follow(Rectangle::new(at, Default::default()), geo.size);
                }
            }
            let on_it = |r: Rectangle<i32, Logical>| {
                let mut r = r.to_f64();
                geo.contains(r.loc + r.size.downscale(2.).to_point()).then(|| {
                    r.loc -= geo.loc;
                    r
                })
            };
            if let Some(rect) = focused.and_then(on_it)
                && !rect.overlaps(view.rect(geo.size))
            {
                // The middle of it, or its corner when it doesn't fit.
                let size = view.size(geo.size);
                let start = |loc: f64, len: f64, view: f64| loc + ((len - view) / 2.).min(0.);
                let loc = (
                    start(rect.loc.x, rect.size.w, size.w),
                    start(rect.loc.y, rect.size.h, size.h),
                );
                view.go(loc.into(), geo.size);
            }
            if let Some(rect) = caret.and_then(on_it) {
                view.follow(rect, geo.size);
            }
            if old.is_none_or(|v| (v.loc, v.level) != (view.loc, view.level)) {
                view.moved = Some(Instant::now());
                any = true;
                self.hecate.queue_redraw(&output);
            }
            self.hecate.zoom.views.insert(output, view);
        }
        if any {
            self.hide_map_later(MAP_STAYS);
        }
    }

    /// One timer for all maps. It only runs while there is one.
    fn hide_map_later(&mut self, after: Duration) {
        if std::mem::replace(&mut self.hecate.zoom.map_timer, true) {
            return;
        }
        let timer = Timer::from_duration(after);
        let res = self.hecate.event_loop.insert_source(timer, |_, _, state| {
            state.hecate.zoom.map_timer = false;
            let mut left = None;
            let mut gone = Vec::new();
            for (output, view) in &mut state.hecate.zoom.views {
                match view.moved.map(|at| at.elapsed()) {
                    Some(age) if age >= MAP_STAYS => {
                        view.moved = None;
                        gone.push(output.clone());
                    }
                    Some(age) => left = left.max(Some(MAP_STAYS - age)),
                    None => {}
                }
            }
            for output in gone {
                state.hecate.queue_redraw(&output);
            }
            if let Some(left) = left {
                state.hide_map_later(left);
            }
            TimeoutAction::Drop
        });
        if let Err(err) = res {
            self.hecate.zoom.map_timer = false;
            tracing::warn!("error arming the zoom map's timer: {err}");
        }
    }

    /// Apps only say where their text cursor is while there is an input method. Without one,
    /// hecate stands in for it for as long as the view follows the typing; it types nothing.
    fn watch_text_cursors(&mut self, watch: bool) {
        let seat = self.hecate.seat.clone();
        let text_input = seat.text_input();
        if text_input.compositor_input_method() == watch {
            return;
        }
        let real = seat.input_method().has_instance();
        if watch && real {
            return;
        }
        text_input.set_compositor_input_method(watch);
        if !watch && real {
            // That told the app there is none any more, and one came meanwhile.
            text_input.enter();
        }
    }

    /// Where a touch or anything else aimed at the screen as it is seen lands on the desktop.
    pub(crate) fn seen_to_desktop(&self, output: &Output, at: Point<f64, Logical>) -> Point<f64, Logical> {
        match self.hecate.zoom.views.get(output) {
            Some(view) => view.loc + at.downscale(view.level),
            None => at,
        }
    }
}

const SLOW_SIZE: (i32, i32) = (360, 64);
const SLOW_BAR: i32 = 164;
const SLOW_ABOVE_EDGE: i32 = 96;

/// A haiiro window: the double pine frame with "slow keys" in its top edge, the key's cap, the
/// bar and the time.
fn slow_key_plate(key: &SlowKey) -> Plate {
    let (w, h) = SLOW_SIZE;
    let mut p = Plate::new((w, h).into(), key.zoom, key.filter);
    // The label's line stands half above the frame.
    let top = 6;
    p.fill(0, top, w, h - top, plate::SURFACE);
    p.outline((0, top, w, h - top), 2, plate::PINE);
    p.outline((3, top + 3, w - 6, h - top - 6), 2, plate::PINE);
    let label = "slow keys";
    p.fill(20, 0, Plate::text_width(label) + 16, 16, plate::SURFACE);
    p.text(28, 0, label, plate::TEXT, plate::SURFACE);
    let y = 24;
    let mut x = 20;
    if let Some(cap) = &key.cap {
        let width = (Plate::text_width(cap) + 16).max(26);
        p.outline((x, y, width, 26), 1, plate::MUTED);
        let text = x + (width - Plate::text_width(cap)) / 2;
        p.text(text, y + 5, cap, plate::TEXT, plate::SURFACE);
        x += width + 12;
    }
    let time = format!("{} of {} ms", key.ms.0, key.ms.1);
    let time_at = w - 20 - Plate::text_width(&time);
    p.text(time_at, y + 5, &time, plate::MUTED, plate::SURFACE);
    // The bar takes what is left between the cap and the time.
    let bar = (time_at - 12 - x).max(8);
    p.outline((x, y + 8, bar, 10), 1, plate::TEXT);
    let filled = (bar - 2) * key.filled.clamp(0, SLOW_BAR) / SLOW_BAR;
    p.fill(x + 1, y + 9, filled, 8, plate::TEXT);
    p
}

const MAP_PAD: i32 = 9;
const MAP_TOP: i32 = MAP_PAD + plate::LINE + 6;

/// The map with its shadow, around a screen of this size.
fn map_size(screen: Size<i32, Logical>) -> (i32, i32) {
    (
        screen.w + 2 + 2 * MAP_PAD + SHADOW,
        screen.h + 2 + MAP_TOP + MAP_PAD + SHADOW,
    )
}

fn map_plate(key: &MapKey) -> Plate {
    let (w, h) = map_size(key.screen);
    let mut p = Plate::new((w, h).into(), key.zoom, key.filter);
    let shadow = crate::config::Color {
        a: 0.7,
        ..plate::BASE
    };
    p.fill(SHADOW, SHADOW, w - SHADOW, h - SHADOW, shadow);
    let (w, h) = (w - SHADOW, h - SHADOW);
    p.fill(0, 0, w, h, plate::SURFACE);
    p.outline((0, 0, w, h), 1, plate::HIGHLIGHT);
    let level = format!("{}x", key.level);
    p.text(MAP_PAD, MAP_PAD, &level, plate::GOLD, plate::SURFACE);
    let keys_at = w - MAP_PAD - Plate::text_width(&key.keys);
    if keys_at > MAP_PAD + Plate::text_width(&level) + 8 {
        p.text(keys_at, MAP_PAD, &key.keys, plate::MUTED, plate::SURFACE);
    }
    let (sx, sy) = (MAP_PAD, MAP_TOP);
    p.fill(sx, sy, key.screen.w + 2, key.screen.h + 2, plate::BASE);
    p.outline((sx, sy, key.screen.w + 2, key.screen.h + 2), 1, plate::HIGHLIGHT);
    let (x, y, vw, vh) = key.view;
    let mix = |a: f32, b: f32| a + (b - a) * 0.12;
    let inside = crate::config::Color {
        r: mix(plate::BASE.r, plate::ROSE.r),
        g: mix(plate::BASE.g, plate::ROSE.g),
        b: mix(plate::BASE.b, plate::ROSE.b),
        a: 1.,
    };
    p.fill(sx + 1 + x, sy + 1 + y, vw, vh, inside);
    p.outline((sx + 1 + x, sy + 1 + y, vw, vh), 2, plate::ROSE);
    p
}

/// The zoomed or filtered picture of a screen.
pub struct ZoomElement {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    texture_size: Size<i32, Physical>,
    look: Look,
    /// In the texture's pixels.
    damage: DamageSnapshot<i32, Physical>,
    program: Option<GlesTexProgram>,
}

impl Element for ZoomElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.look.src
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.look.geometry
    }

    fn damage_since(&self, _scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        let size = self.look.geometry.size;
        let Some(damage) = self.damage.damage_since(commit) else {
            return DamageSet::from_slice(&[Rectangle::from_size(size)]);
        };
        // From the texture's pixels to the screen's, rounded out, less what is out of view.
        let src = self.look.src;
        let (kx, ky) = (size.w as f64 / src.size.w, size.h as f64 / src.size.h);
        damage
            .iter()
            .filter_map(|r| {
                let r = r.to_f64();
                let x0 = (((r.loc.x - src.loc.x) * kx).floor() as i32 - 1).max(0);
                let y0 = (((r.loc.y - src.loc.y) * ky).floor() as i32 - 1).max(0);
                let x1 = (((r.loc.x + r.size.w - src.loc.x) * kx).ceil() as i32 + 1).min(size.w);
                let y1 = (((r.loc.y + r.size.h - src.loc.y) * ky).ceil() as i32 + 1).min(size.h);
                (x1 > x0 && y1 > y0).then(|| Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into()))
            })
            .collect()
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.look.geometry.size)])
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for ZoomElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        frame.render_texture_from_to(
            &self.texture,
            src,
            dst,
            damage,
            opaque_regions,
            Transform::Normal,
            1.,
            self.program.as_ref(),
            &uniforms(self.look.filter, self.texture_size),
        )
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Size<f64, Logical> {
        (1920., 1080.).into()
    }

    fn view(level: f64) -> View {
        let mut v = View {
            loc: Default::default(),
            level: 1.,
            moved: None,
        };
        v.rescale(level, (960., 540.).into(), screen());
        v
    }

    fn point(x: f64, y: f64) -> Rectangle<f64, Logical> {
        Rectangle::new((x, y).into(), Default::default())
    }

    #[test]
    fn zooming_leaves_the_pointer_where_it_is() {
        let at = Point::from((300., 900.));
        let mut v = View {
            loc: Default::default(),
            level: 1.,
            moved: None,
        };
        for level in [2., 3.5, 8., 1.5] {
            v.rescale(level, at, screen());
            let seen = (at - v.loc).upscale(level);
            assert!(
                (seen.x - at.x).abs() <= 1. && (seen.y - at.y).abs() <= 1.,
                "{v:?}"
            );
        }
    }

    #[test]
    fn the_view_waits_for_the_pointer_to_near_its_edge() {
        let mut v = view(2.);
        let start = v.loc;
        v.follow(point(960. + 300., 540.), screen());
        assert_eq!(v.loc, start);
        v.follow(point(960. + 400., 540.), screen());
        assert_eq!(v.loc.x, start.x + 40., "120 from the edge again");
        assert_eq!(v.loc.y, start.y);
    }

    #[test]
    fn the_view_stays_on_the_screen() {
        for (x, y) in [(0., 0.), (1919., 0.), (0., 1079.), (1919., 1079.)] {
            let mut v = view(3.);
            v.follow(point(x, y), screen());
            let r = v.rect(screen());
            assert!(r.loc.x >= 0. && r.loc.y >= 0., "{r:?}");
            assert!(
                r.loc.x + r.size.w <= 1920.5 && r.loc.y + r.size.h <= 1080.5,
                "{r:?}"
            );
            assert!(r.to_i32_up::<i32>().to_f64().contains((x, y)), "{r:?}");
        }
    }

    #[test]
    fn something_wider_than_the_view_shows_from_its_start() {
        let mut v = view(4.);
        v.follow(Rectangle::new((100., 100.).into(), (900., 20.).into()), screen());
        assert!(v.loc.x <= 100. && v.loc.x + 480. > 100., "{v:?}");
    }
}
