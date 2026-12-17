//! ext-image-copy-capture for outputs and toplevels (grim, portals, Lens).
//!
//! Adapted from niri (src/handlers/image_copy_capture.rs), GPL-3.0-or-later. Since P1a:
//! - a session draws into a texture of its own (shm) and remembers which frame each client
//!   buffer holds, so a capture draws and copies what changed instead of the whole frame;
//! - a captured window that nobody can see (another workspace, minimized) gets frame callbacks
//!   at its output's rate, so a shared window doesn't drop to the 1 s fallback;
//! - cursor sessions (the pointer's position, hotspot and image, for cursor-as-metadata);
//! - while the session is locked, window captures get no new frames (output captures show
//!   the lock screen, as the output does);
//! - every session has an id for `capture_sessions` / `stop_capture` on hecate's IPC.

use std::collections::VecDeque;
use std::time::Duration;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier};
use smithay::backend::drm::DrmNode;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::surface::render_elements_from_surface_tree;
use smithay::backend::renderer::element::{AsRenderElements, Element, Kind};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::sync::SyncPoint;
use smithay::desktop::Window;
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::output::{Output, OutputModeSource, WeakOutput};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};
use smithay::reexports::wayland_protocols::ext::image_capture_source::v1::server::ext_foreign_toplevel_image_capture_source_manager_v1::{
    self, ExtForeignToplevelImageCaptureSourceManagerV1,
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_pointer::WlPointer;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::{Client, DataInit, DisplayHandle, New, Resource};
use smithay::utils::{Buffer as BufferCoords, Physical, Point, Rectangle, Scale, Size, Transform};
use smithay::wayland::compositor::with_states;
use smithay::wayland::dmabuf::get_dmabuf;
use smithay::wayland::image_capture_source::{
    ImageCaptureSource, ImageCaptureSourceData, ImageCaptureSourceHandler, OutputCaptureSourceHandler,
    OutputCaptureSourceState,
};
use smithay::wayland::image_copy_capture::{
    BufferConstraints, CaptureFailureReason, CursorSession, CursorSessionRef, DmabufConstraints, Frame,
    FrameRef, ImageCopyCaptureHandler, ImageCopyCaptureState, Session, SessionRef,
};
use smithay::wayland::{Dispatch2, GlobalDispatch2, shm};

use crate::protocols::EmptyData;
use crate::render::HecateElement;
use crate::render::capture::{ShmTarget, render_to_dmabuf_aged, render_to_shm, render_to_shm_target};
use crate::state::{Hecate, State};
use crate::wm::Wm;

/// How many frames of damage a session remembers, for client buffers that come back late.
const HISTORY: usize = 8;

/// What a capture source points at; stored in the source's user data.
#[derive(Debug, Clone)]
pub enum CaptureTarget {
    Output(WeakOutput),
    Window(u64),
}

/// Capture bookkeeping beside the sessions themselves.
#[derive(Default)]
pub struct Capture {
    pub cursors: Vec<CursorCapture>,
    next_id: u64,
    /// Drives frame callbacks of captured windows that aren't on screen.
    clock: Option<smithay::reexports::calloop::RegistrationToken>,
}

impl Capture {
    /// A new id for `capture_sessions`, shared by every capture protocol.
    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    #[cfg(test)]
    pub fn clock_running(&self) -> bool {
        self.clock.is_some()
    }
}

pub struct ImageCopySession {
    pub session: Session,
    pub id: u64,
    /// Finds what changed since the last frame (the frame's `damage` event).
    damage_tracker: OutputDamageTracker,
    /// Draws into `shm` or the client's dmabufs; its history matches `frames`.
    render_tracker: Option<OutputDamageTracker>,
    /// The render tracker's history belongs to dmabuf frames.
    dmabuf_path: bool,
    shm: ShmTarget,
    /// Damage of the last frames, newest first, in buffer coordinates.
    history: VecDeque<Vec<Rectangle<i32, BufferCoords>>>,
    /// Frames completed.
    frames: u64,
    /// The frame each client buffer last received.
    buffers: Vec<(WlBuffer, u64)>,
    /// Frame waiting for damage.
    pub pending_frame: Option<Frame>,
}

impl ImageCopySession {
    fn new(session: Session, id: u64) -> Self {
        Self {
            session,
            id,
            damage_tracker: OutputDamageTracker::new((0, 0), 1.0, Transform::Normal),
            render_tracker: None,
            dmabuf_path: false,
            shm: ShmTarget::default(),
            history: VecDeque::new(),
            frames: 0,
            buffers: Vec::new(),
            pending_frame: None,
        }
    }

    /// Forget everything drawn: the next frame is drawn and copied whole.
    fn reset_render(&mut self) {
        self.render_tracker = None;
        self.shm.reset();
        self.buffers.clear();
    }

    /// What `buffer` lacks besides `new`: the frames it missed since it was last filled, or
    /// `None` when that isn't known (a new buffer, or too long ago). Also how many it missed.
    fn missed_damage(&self, buffer: &WlBuffer) -> Option<(usize, Vec<Rectangle<i32, BufferCoords>>)> {
        let (_, filled) = self.buffers.iter().find(|(b, _)| b == buffer)?;
        let missed = usize::try_from(self.frames - filled).ok()?;
        if missed > self.history.len() {
            return None;
        }
        Some((
            missed,
            self.history.iter().take(missed).flatten().copied().collect(),
        ))
    }

    fn frame_done(&mut self, buffer: WlBuffer, damage: Vec<Rectangle<i32, BufferCoords>>) {
        self.frames += 1;
        self.history.push_front(damage);
        self.history.truncate(HISTORY);
        self.buffers.retain(|(b, _)| b.is_alive() && *b != buffer);
        self.buffers.push((buffer, self.frames));
    }
}

/// A cursor session: position and hotspot events, and the cursor image as frames.
pub struct CursorCapture {
    pub session: CursorSession,
    pub id: u64,
    damage_tracker: OutputDamageTracker,
    pending_frame: Option<Frame>,
}

fn target(source: &ImageCaptureSource) -> Option<CaptureTarget> {
    source.user_data().get::<CaptureTarget>().cloned()
}

/// A resolved capture target: what to render and how big.
enum Live {
    Output(Output),
    Window(Window, Scale<f64>),
}

impl Live {
    /// Buffer size, scale and transform the damage tracker works in.
    fn mode(&self) -> Option<(Size<i32, Physical>, Scale<f64>, Transform)> {
        match self {
            Live::Output(o) => Some((
                o.current_mode()?.size,
                o.current_scale().fractional_scale().into(),
                o.current_transform(),
            )),
            Live::Window(w, scale) => {
                let size = w.geometry().size.to_physical_precise_round(*scale);
                (!size.is_empty()).then_some((size, *scale, Transform::Normal))
            }
        }
    }

    /// The scale and the integer scale cursor themes are loaded at.
    fn scales(&self, wm: &Wm) -> (Scale<f64>, i32) {
        match self {
            Live::Output(o) => (
                o.current_scale().fractional_scale().into(),
                o.current_scale().integer_scale(),
            ),
            Live::Window(w, scale) => {
                let int = wm
                    .output_for_window(w)
                    .map(|o| o.current_scale().integer_scale())
                    .unwrap_or(1);
                (*scale, int)
            }
        }
    }
}

fn resolve(state: &State, source: &ImageCaptureSource) -> Option<Live> {
    match target(source)? {
        CaptureTarget::Output(weak) => {
            let o = weak.upgrade()?;
            state
                .hecate
                .output_state
                .contains_key(&o)
                .then_some(Live::Output(o))
        }
        CaptureTarget::Window(id) => {
            // Mapped windows only (unmapped toplevels wait in `pending`).
            let w = state.hecate.wm.window_by_id(id)?;
            state.hecate.wm.workspace_of(&w)?;
            let scale = state
                .hecate
                .wm
                .output_for_window(&w)
                .map(|o| o.current_scale().fractional_scale())
                .unwrap_or(1.0);
            Some(Live::Window(w, scale.into()))
        }
    }
}

fn constraints(
    renderer: &GlesRenderer,
    node: Option<DrmNode>,
    size: Size<i32, Physical>,
) -> BufferConstraints {
    let dma = node.and_then(|node| {
        let mut formats: Vec<(Fourcc, Vec<Modifier>)> = Vec::new();
        for format in renderer.egl_context().dmabuf_render_formats().iter() {
            match formats.iter_mut().find(|(code, _)| *code == format.code) {
                Some((_, modifiers)) => modifiers.push(format.modifier),
                None => formats.push((format.code, vec![format.modifier])),
            }
        }
        // Some clients take the first format (wl-mirror, grim).
        formats.sort_by_key(|(code, _)| match code {
            Fourcc::Xrgb8888 => 0,
            Fourcc::Argb8888 => 1,
            _ => 2,
        });
        (!formats.is_empty()).then_some(DmabufConstraints { node, formats })
    });
    BufferConstraints {
        size: (size.w, size.h).into(),
        shm: vec![wl_shm::Format::Xrgb8888],
        dma,
    }
}

/// Cursor images need alpha; they are small, so shm only.
fn cursor_constraints(size: Size<i32, Physical>) -> BufferConstraints {
    BufferConstraints {
        size: (size.w.max(1), size.h.max(1)).into(),
        shm: vec![wl_shm::Format::Argb8888],
        dma: None,
    }
}

enum CaptureBuffer {
    Dma(Dmabuf),
    Shm,
}

/// Smithay allows larger buffers than asked for; the render helpers need an exact match.
fn capture_buffer(
    buffer: &WlBuffer,
    size: Size<i32, BufferCoords>,
    format: wl_shm::Format,
) -> Option<CaptureBuffer> {
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        let ok = dmabuf.width() == size.w as u32 && dmabuf.height() == size.h as u32;
        return ok.then(|| CaptureBuffer::Dma(dmabuf.clone()));
    }
    shm::with_buffer_contents(buffer, |_, _, data| {
        data.format == format && data.width == size.w && data.height == size.h
    })
    .unwrap_or(false)
    .then_some(CaptureBuffer::Shm)
}

/// Physical damage of a tracker in buffer coordinates.
fn to_buffer_rects(
    damage: &[Rectangle<i32, Physical>],
    size: Size<i32, Physical>,
    transform: Transform,
) -> Vec<Rectangle<i32, BufferCoords>> {
    let physical_size = transform.transform_size(size);
    damage
        .iter()
        .map(|d| {
            d.to_logical(1)
                .to_buffer(1, transform.invert(), &physical_size.to_logical(1))
        })
        .collect()
}

fn bounding(
    rects: impl IntoIterator<Item = Rectangle<i32, BufferCoords>>,
) -> Option<Rectangle<i32, BufferCoords>> {
    rects.into_iter().reduce(|a, b| a.merge(b))
}

fn success_after_sync(
    frame: Frame,
    transform: Transform,
    damage: Vec<Rectangle<i32, BufferCoords>>,
    presented: Duration,
    sync: Option<SyncPoint>,
    event_loop: &LoopHandle<'static, State>,
) {
    let Some(fd) = sync.and_then(|s| s.export()) else {
        frame.success(transform, damage, presented);
        return;
    };
    let mut pending = Some((frame, damage));
    let res = event_loop.insert_source(Generic::new(fd, Interest::READ, Mode::OneShot), move |_, _, _| {
        if let Some((frame, damage)) = pending.take() {
            frame.success(transform, damage, presented);
        }
        Ok(PostAction::Remove)
    });
    if let Err(err) = res {
        tracing::warn!("error waiting for image copy sync: {err}");
    }
}

/// The cursor image alone: its elements with the image's top-left at `at`, its size and its
/// hotspot, in physical pixels. `None` while no cursor shows (hidden, or gamepad mode).
pub struct CursorImage {
    pub elements: Vec<HecateElement>,
    pub size: Size<i32, Physical>,
    pub hotspot: Point<i32, Physical>,
}

pub fn cursor_image(
    hecate: &Hecate,
    renderer: &mut GlesRenderer,
    scale: Scale<f64>,
    int_scale: i32,
    at: Point<i32, Physical>,
) -> Option<CursorImage> {
    if hecate.ipc.as_ref().is_some_and(|s| s.activity.pointer_hidden()) {
        return None;
    }
    let (elements, hotspot): (Vec<HecateElement>, Point<i32, Physical>) = match &hecate.cursor_status {
        CursorImageStatus::Hidden => return None,
        CursorImageStatus::Surface(surface) => {
            let hotspot = with_states(surface, |states| {
                states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .map(|d| d.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let elements = render_elements_from_surface_tree(renderer, surface, at, scale, 1.0, Kind::Cursor)
                .into_iter()
                .map(HecateElement::Surface)
                .collect();
            (elements, hotspot.to_f64().to_physical(scale).to_i32_round())
        }
        CursorImageStatus::Named(icon) => {
            let cursor = hecate.cursor_manager.get(*icon, int_scale);
            let (idx, frame) = cursor.frame(hecate.start_time.elapsed().as_millis() as u32);
            let hotspot = crate::cursor::XCursor::hotspot(frame).to_logical(int_scale);
            let texture = hecate.cursor_manager.texture(*icon, int_scale, &cursor, idx);
            let element = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                at.to_f64(),
                &texture,
                None,
                None,
                None,
                Kind::Cursor,
            )
            .map_err(|err| tracing::warn!("error importing cursor texture: {err:?}"))
            .ok()?;
            (
                vec![HecateElement::Memory(element)],
                hotspot.to_f64().to_physical(scale).to_i32_round(),
            )
        }
    };
    let bounds = elements
        .iter()
        .map(|e| e.geometry(scale))
        .reduce(|a, b| a.merge(b))?;
    let size = Size::from((
        bounds.loc.x + bounds.size.w - at.x,
        bounds.loc.y + bounds.size.h - at.y,
    ));
    (!size.is_empty()).then_some(CursorImage {
        elements,
        size,
        hotspot,
    })
}

impl State {
    /// Run once per loop iteration: drop sessions whose source is gone, renegotiate on size
    /// changes, complete frames that have damage, update cursor sessions and the clock of
    /// captured hidden windows.
    pub fn refresh_image_copy_capture(&mut self) {
        self.refresh_cursor_captures();
        if !self.hecate.image_copy_sessions.is_empty() {
            self.refresh_frame_captures();
        }
        self.update_capture_clock();
    }

    fn refresh_frame_captures(&mut self) {
        let mut sessions = std::mem::take(&mut self.hecate.image_copy_sessions);
        let node = self.backend.render_node();

        // Dropping a session sends `stopped`.
        sessions.retain_mut(|s| {
            let Some(live) = resolve(self, &s.session.source()) else {
                return false;
            };
            let Some((size, _, _)) = live.mode() else {
                return false;
            };
            if s.session.current_constraints().map(|c| c.size) == Some((size.w, size.h).into()) {
                return true;
            }
            let Some(c) = self.backend.with_renderer(|r| constraints(r, node, size)) else {
                return false;
            };
            // Frames can't be captured against outdated constraints.
            if let Some(frame) = s.pending_frame.take() {
                frame.fail(CaptureFailureReason::BufferConstraints);
            }
            s.session.update_constraints(c);
            true
        });

        let locked = self.hecate.wm.is_locked();
        for s in sessions.iter_mut().filter(|s| s.pending_frame.is_some()) {
            let Some(live) = resolve(self, &s.session.source()) else {
                continue;
            };
            // Nothing behind the lock is captured: a window capture just waits for the unlock.
            // Output captures go on and show the lock screen, as the output does.
            if locked && matches!(live, Live::Window(..)) {
                continue;
            }
            let draw_cursor = s.session.draw_cursor();
            let State { backend, hecate } = &mut *self;
            backend.with_renderer(|renderer| capture_frame(hecate, renderer, s, &live, draw_cursor));
        }

        sessions.append(&mut self.hecate.image_copy_sessions);
        self.hecate.image_copy_sessions = sessions;
    }

    fn refresh_cursor_captures(&mut self) {
        if self.hecate.capture.cursors.is_empty() {
            return;
        }
        let mut cursors = std::mem::take(&mut self.hecate.capture.cursors);
        let locked = self.hecate.wm.is_locked();
        cursors.retain_mut(|c| {
            // Dropping the session sends `stopped`.
            let Some(live) = resolve(self, &c.session.source()) else {
                return false;
            };
            let Some((buffer_size, _, _)) = live.mode() else {
                return false;
            };
            let (scale, int_scale) = live.scales(&self.hecate.wm);
            let State { backend, hecate } = &mut *self;
            backend.with_renderer(|renderer| {
                let image = cursor_image(hecate, renderer, scale, int_scale, Point::from((0, 0)));
                let size = image.as_ref().map(|i| i.size).unwrap_or_else(|| {
                    let s = (hecate.config.cursor.size as f64 * scale.x).round() as i32;
                    (s, s).into()
                });
                if c.session.current_constraints().map(|c| c.size)
                    != Some((size.w.max(1), size.h.max(1)).into())
                {
                    if let Some(frame) = c.pending_frame.take() {
                        frame.fail(CaptureFailureReason::BufferConstraints);
                    }
                    c.session.update_constraints(cursor_constraints(size));
                }

                let position = image.as_ref().and_then(|image| {
                    let p = cursor_position(hecate, &live, scale, locked)?;
                    let shown = Rectangle::new(p - image.hotspot, image.size)
                        .overlaps(Rectangle::from_size(buffer_size));
                    shown.then_some(p)
                });
                if let Some(image) = &image {
                    c.session.set_cursor_hotspot((image.hotspot.x, image.hotspot.y));
                }
                let (_, _, transform) = live.mode().unwrap_or((buffer_size, scale, Transform::Normal));
                c.session
                    .set_cursor_pos(position.map(|p| to_buffer_point(p, buffer_size, transform)));

                let Some(image) = image else {
                    return;
                };
                if c.pending_frame.is_none() {
                    return;
                }
                if c.damage_tracker.mode().clone().try_into().ok()
                    != Some((image.size, scale, Transform::Normal))
                {
                    c.damage_tracker = OutputDamageTracker::new(image.size, scale, Transform::Normal);
                }
                let (damage, states) = c.damage_tracker.damage_output(1, &image.elements).unwrap();
                if damage.is_none() {
                    return;
                }
                let frame = c.pending_frame.take().unwrap();
                let buffer = frame.buffer();
                let res = match capture_buffer(
                    &buffer,
                    (image.size.w, image.size.h).into(),
                    wl_shm::Format::Argb8888,
                ) {
                    Some(CaptureBuffer::Shm) => render_to_shm(
                        renderer,
                        &mut c.damage_tracker,
                        &buffer,
                        wl_shm::Format::Argb8888,
                        &image.elements,
                        states,
                    ),
                    _ => {
                        frame.fail(CaptureFailureReason::BufferConstraints);
                        c.damage_tracker = OutputDamageTracker::new((0, 0), 1.0, Transform::Normal);
                        return;
                    }
                };
                match res {
                    Ok(()) => frame.success(Transform::Normal, None, crate::utils::monotonic_time()),
                    Err(err) => {
                        tracing::warn!("error rendering a cursor capture: {err:?}");
                        frame.fail(CaptureFailureReason::Unknown);
                        c.damage_tracker = OutputDamageTracker::new((0, 0), 1.0, Transform::Normal);
                    }
                }
            });
            true
        });
        cursors.append(&mut self.hecate.capture.cursors);
        self.hecate.capture.cursors = cursors;
    }

    /// Captured windows nobody can see: on a hidden workspace, minimized, or behind "show
    /// desktop". Each with the output whose rate it gets frame callbacks at. None while locked.
    pub fn captured_hidden_windows(&self) -> Vec<(Window, Output)> {
        if self.hecate.wm.is_locked() {
            return Vec::new();
        }
        let mut out: Vec<(Window, Output)> = Vec::new();
        let mut visible: Option<Vec<Window>> = None;
        for s in &self.hecate.image_copy_sessions {
            let Some(CaptureTarget::Window(id)) = target(&s.session.source()) else {
                continue;
            };
            let Some(w) = self.hecate.wm.window_by_id(id) else {
                continue;
            };
            if out.iter().any(|(o, _)| *o == w) {
                continue;
            }
            if visible
                .get_or_insert_with(|| self.hecate.wm.visible_windows())
                .contains(&w)
            {
                continue;
            }
            let output = self
                .hecate
                .wm
                .output_for_window(&w)
                .or_else(|| self.hecate.wm.outputs().next())
                .cloned();
            if let Some(output) = output {
                out.push((w, output));
            }
        }
        out
    }

    /// Start or stop the clock that gives captured hidden windows frame callbacks.
    fn update_capture_clock(&mut self) {
        let want = !self.captured_hidden_windows().is_empty();
        match (want, self.hecate.capture.clock.is_some()) {
            (true, false) => {
                let token = self
                    .hecate
                    .event_loop
                    .insert_source(Timer::immediate(), |_, _, state| {
                        let windows = state.captured_hidden_windows();
                        if windows.is_empty() {
                            state.hecate.capture.clock = None;
                            return TimeoutAction::Drop;
                        }
                        let time = state.hecate.start_time.elapsed();
                        let mut interval = Duration::from_millis(1000 / 30);
                        for (w, output) in &windows {
                            w.send_frame(output, time, None, |_, _| Some(output.clone()));
                            if let Some(mode) = output.current_mode() {
                                let refresh = Duration::from_secs_f64(1000.0 / mode.refresh.max(1) as f64);
                                interval = interval.min(refresh);
                            }
                        }
                        TimeoutAction::ToDuration(interval.max(Duration::from_millis(2)))
                    });
                match token {
                    Ok(token) => self.hecate.capture.clock = Some(token),
                    Err(err) => tracing::warn!("error starting the capture clock: {err}"),
                }
            }
            (false, true) => {
                if let Some(token) = self.hecate.capture.clock.take() {
                    self.hecate.event_loop.remove(token);
                }
            }
            _ => (),
        }
    }
}

/// Where the pointer's hotspot is on a capture source, in its physical pixels (untransformed).
fn cursor_position(
    hecate: &Hecate,
    live: &Live,
    scale: Scale<f64>,
    locked: bool,
) -> Option<Point<i32, Physical>> {
    let pointer = hecate.pointer_location;
    let local = match live {
        Live::Output(o) => pointer - Wm::output_geometry(o).loc.to_f64(),
        Live::Window(w, _) => {
            // A window behind the lock, or one nobody sees, has no cursor over it.
            if locked || !hecate.wm.visible_windows().contains(w) {
                return None;
            }
            pointer - hecate.wm.window_rect(w).loc.to_f64()
        }
    };
    Some(local.to_physical(scale).to_i32_round())
}

fn to_buffer_point(
    p: Point<i32, Physical>,
    size: Size<i32, Physical>,
    transform: Transform,
) -> Point<i32, BufferCoords> {
    if transform == Transform::Normal {
        return (p.x, p.y).into();
    }
    let physical_size = transform.transform_size(size);
    Rectangle::<i32, Physical>::new(p, (1, 1).into())
        .to_logical(1)
        .to_buffer(1, transform.invert(), &physical_size.to_logical(1))
        .loc
}

/// Complete `s`'s pending frame if anything changed since its last one.
fn capture_frame(
    hecate: &mut Hecate,
    renderer: &mut GlesRenderer,
    s: &mut ImageCopySession,
    live: &Live,
    draw_cursor: bool,
) {
    let Some((size, scale, transform)) = live.mode() else {
        return;
    };
    let OutputModeSource::Static {
        size: last_size,
        scale: last_scale,
        transform: last_transform,
    } = s.damage_tracker.mode().clone()
    else {
        unreachable!("capture damage trackers have a static mode");
    };
    if size != last_size || scale != last_scale || transform != last_transform {
        s.damage_tracker = OutputDamageTracker::new(size, scale, transform);
        s.reset_render();
    }

    let elements: Vec<HecateElement> = match live {
        Live::Output(o) => hecate.render_elements_for(renderer, o, draw_cursor, false),
        Live::Window(w, scale) => {
            let loc: Point<i32, Physical> = w.geometry().loc.upscale(-1).to_physical_precise_round(*scale);
            let mut elements: Vec<HecateElement> = Vec::new();
            // The embedded cursor, over the window when the pointer is.
            if draw_cursor {
                let (_, int_scale) = live.scales(&hecate.wm);
                if let Some(p) = cursor_position(hecate, live, *scale, false)
                    && let Some(image) =
                        cursor_image(hecate, renderer, *scale, int_scale, Point::from((0, 0)))
                    && let Some(image) = cursor_image(hecate, renderer, *scale, int_scale, p - image.hotspot)
                {
                    elements.extend(image.elements);
                }
            }
            elements.extend(
                AsRenderElements::<GlesRenderer>::render_elements::<HecateElement>(
                    w, renderer, loc, *scale, 1.0,
                ),
            );
            elements
        }
    };
    let (damage, _) = s.damage_tracker.damage_output(1, &elements).unwrap();
    let Some(damage) = damage else {
        return;
    };
    let damage = to_buffer_rects(damage, size, transform);

    let frame = s.pending_frame.take().unwrap();
    let buffer = frame.buffer();
    let Some(target) = capture_buffer(&buffer, (size.w, size.h).into(), wl_shm::Format::Xrgb8888) else {
        frame.fail(CaptureFailureReason::BufferConstraints);
        s.damage_tracker = OutputDamageTracker::new(size, scale, transform);
        s.reset_render();
        return;
    };
    // What this buffer must get: this frame's damage, what it missed since it was last
    // filled, and what the client says it lacks (damage_buffer). Unknown means all of it.
    let missed = s.missed_damage(&buffer);
    let client_damage = frame.damage();

    let res = match target {
        CaptureBuffer::Dma(dmabuf) => {
            if !s.dmabuf_path {
                s.reset_render();
                s.dmabuf_path = true;
            }
            // The tracker can't add the client's damage, so a buffer the client marked beyond
            // what we know it missed is drawn whole.
            let age = missed
                .and_then(|(n, rects)| {
                    let known = bounding(rects.into_iter().chain(damage.iter().copied()))?;
                    client_damage
                        .iter()
                        .all(|c| known.contains_rect(*c))
                        .then_some(n + 1)
                })
                .unwrap_or(0);
            let tracker = s
                .render_tracker
                .get_or_insert_with(|| OutputDamageTracker::new(size, scale, transform));
            render_to_dmabuf_aged(renderer, tracker, dmabuf, age, &elements).map(Some)
        }
        CaptureBuffer::Shm => {
            if s.dmabuf_path {
                s.reset_render();
                s.dmabuf_path = false;
            }
            let copy = missed.and_then(|(_, rects)| {
                bounding(
                    rects
                        .into_iter()
                        .chain(damage.iter().copied())
                        .chain(client_damage.iter().copied()),
                )
            });
            let tracker = s
                .render_tracker
                .get_or_insert_with(|| OutputDamageTracker::new(size, scale, transform));
            render_to_shm_target(
                renderer,
                tracker,
                &mut s.shm,
                &buffer,
                wl_shm::Format::Xrgb8888,
                &elements,
                copy,
            )
            .map(|()| None)
        }
    };
    match res {
        Ok(sync) => {
            s.frame_done(buffer, damage.clone());
            success_after_sync(
                frame,
                transform,
                damage,
                crate::utils::monotonic_time(),
                sync,
                &hecate.event_loop,
            );
        }
        Err(err) => {
            tracing::warn!("error rendering for image copy: {err:?}");
            frame.fail(CaptureFailureReason::Unknown);
            s.damage_tracker = OutputDamageTracker::new(size, scale, transform);
            s.reset_render();
        }
    }
}

impl ImageCaptureSourceHandler for State {}

impl OutputCaptureSourceHandler for State {
    fn output_capture_source_state(&mut self) -> &mut OutputCaptureSourceState {
        &mut self.hecate.output_capture_source_state
    }

    fn output_source_created(&mut self, source: ImageCaptureSource, output: &Output) {
        source
            .user_data()
            .insert_if_missing(|| CaptureTarget::Output(output.downgrade()));
    }
}

impl ImageCopyCaptureHandler for State {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.hecate.image_copy_capture_state
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        let live = resolve(self, source)?;
        let (size, _, _) = live.mode()?;
        let node = self.backend.render_node();
        self.backend.with_renderer(|r| constraints(r, node, size))
    }

    fn cursor_capture_constraints(
        &mut self,
        source: &ImageCaptureSource,
        _pointer: &WlPointer,
    ) -> Option<BufferConstraints> {
        let live = resolve(self, source)?;
        live.mode()?;
        let (scale, int_scale) = live.scales(&self.hecate.wm);
        let State { backend, hecate } = &mut *self;
        let image = backend
            .with_renderer(|r| cursor_image(hecate, r, scale, int_scale, Point::from((0, 0))))
            .flatten();
        let size = image.map(|i| i.size).unwrap_or_else(|| {
            let s = (hecate.config.cursor.size as f64 * scale.x).round() as i32;
            (s, s).into()
        });
        Some(cursor_constraints(size))
    }

    fn new_session(&mut self, session: Session) {
        let id = self.hecate.capture.next_id();
        self.hecate
            .image_copy_sessions
            .push(ImageCopySession::new(session, id));
    }

    fn new_cursor_session(&mut self, session: CursorSession) {
        let id = self.hecate.capture.next_id();
        self.hecate.capture.cursors.push(CursorCapture {
            session,
            id,
            damage_tracker: OutputDamageTracker::new((0, 0), 1.0, Transform::Normal),
            pending_frame: None,
        });
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let Some(s) = self
            .hecate
            .image_copy_sessions
            .iter_mut()
            .find(|s| s.session == *session)
        else {
            frame.fail(CaptureFailureReason::Unknown);
            return;
        };
        // One frame in flight per session (a client bug otherwise).
        if s.pending_frame.is_some() {
            frame.fail(CaptureFailureReason::Unknown);
            return;
        }
        s.pending_frame = Some(frame);
        // Capture bookkeeping for virtual outputs (`captured_ms_ago`).
        let source = s.session.source();
        if let Some(CaptureTarget::Output(weak)) = target(&source)
            && let Some(output) = weak.upgrade()
            && let Some(v) = self.hecate.virtual_outputs.get_mut(&output)
        {
            v.last_capture_request = Some(crate::utils::monotonic_time());
        }
    }

    fn cursor_frame(&mut self, session: &CursorSessionRef, frame: Frame) {
        let Some(c) = self
            .hecate
            .capture
            .cursors
            .iter_mut()
            .find(|c| c.session == *session)
        else {
            frame.fail(CaptureFailureReason::Unknown);
            return;
        };
        if c.pending_frame.is_some() {
            frame.fail(CaptureFailureReason::Unknown);
            return;
        }
        c.pending_frame = Some(frame);
    }

    fn frame_aborted(&mut self, frame: FrameRef) {
        for s in &mut self.hecate.image_copy_sessions {
            if s.pending_frame.as_deref() == Some(&frame) {
                s.pending_frame = None;
            }
        }
        for c in &mut self.hecate.capture.cursors {
            if c.pending_frame.as_deref() == Some(&frame) {
                c.pending_frame = None;
            }
        }
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        let sessions = &mut self.hecate.image_copy_sessions;
        if let Some(idx) = sessions.iter().position(|s| s.session == session) {
            let s = sessions.remove(idx);
            if let Some(frame) = s.pending_frame {
                frame.fail(CaptureFailureReason::Stopped);
            }
        }
        self.hecate.image_copy_capture_state.cleanup();
    }

    fn cursor_session_destroyed(&mut self, session: CursorSessionRef) {
        let cursors = &mut self.hecate.capture.cursors;
        if let Some(idx) = cursors.iter().position(|c| c.session == session) {
            let c = cursors.remove(idx);
            if let Some(frame) = c.pending_frame {
                frame.fail(CaptureFailureReason::Stopped);
            }
        }
        self.hecate.image_copy_capture_state.cleanup();
    }
}

// ext-foreign-toplevel-image-capture-source: our foreign-toplevel list is our own, so Smithay's
// manager (which expects its own handles) doesn't fit.

pub struct ToplevelCaptureSourceGlobalData {
    pub filter: Box<dyn for<'c> Fn(&'c Client) -> bool + Send + Sync>,
}

impl GlobalDispatch2<ExtForeignToplevelImageCaptureSourceManagerV1, State>
    for ToplevelCaptureSourceGlobalData
{
    fn bind(
        &self,
        _state: &mut State,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, EmptyData);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.filter)(client)
    }
}

impl Dispatch2<ExtForeignToplevelImageCaptureSourceManagerV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        _resource: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source,
                toplevel_handle,
            } => {
                let capture_source = ImageCaptureSource::new();
                let resource = data_init.init(
                    source,
                    ImageCaptureSourceData {
                        source: capture_source.clone(),
                    },
                );
                capture_source.add_instance(&resource);
                // An unknown or closed handle gives a source that can't be captured.
                if let Some(id) = state
                    .hecate
                    .foreign_toplevel_state
                    .window_id_for_ext_handle(&toplevel_handle)
                {
                    capture_source
                        .user_data()
                        .insert_if_missing(|| CaptureTarget::Window(id));
                }
            }
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::Destroy => (),
            _ => unreachable!(),
        }
    }
}

/// The IPC side: `capture_sessions` and `stop_capture`.
impl State {
    pub fn capture_sessions(&self) -> Vec<hecate_ipc::CaptureSession> {
        let dh = &self.hecate.display_handle;
        let describe = |source: &ImageCaptureSource| match target(source) {
            Some(CaptureTarget::Output(weak)) => weak
                .upgrade()
                .map(|o| hecate_ipc::CaptureTarget::Output { name: o.name() })
                .unwrap_or(hecate_ipc::CaptureTarget::Gone),
            Some(CaptureTarget::Window(id)) if self.hecate.wm.window_by_id(id).is_some() => {
                hecate_ipc::CaptureTarget::Window { id }
            }
            _ => hecate_ipc::CaptureTarget::Gone,
        };
        let mut out = Vec::new();
        for s in &self.hecate.image_copy_sessions {
            let Some(client) = s.session.client() else {
                continue;
            };
            out.push(hecate_ipc::CaptureSession {
                id: s.id,
                protocol: hecate_ipc::CaptureProtocol::ExtImageCopyCapture,
                target: describe(&s.session.source()),
                cursor: false,
                client: crate::ipc::payload::client_info(dh, &client),
            });
        }
        for c in &self.hecate.capture.cursors {
            let Some(client) = c.session.client() else {
                continue;
            };
            out.push(hecate_ipc::CaptureSession {
                id: c.id,
                protocol: hecate_ipc::CaptureProtocol::ExtImageCopyCapture,
                target: describe(&c.session.source()),
                cursor: true,
                client: crate::ipc::payload::client_info(dh, &client),
            });
        }
        out.extend(self.hecate.screencopy_state.sessions(dh));
        out.sort_by_key(|s| s.id);
        out
    }

    /// End the capture with this id. False if there is none.
    pub fn stop_capture(&mut self, id: u64) -> bool {
        let sessions = &mut self.hecate.image_copy_sessions;
        if let Some(idx) = sessions.iter().position(|s| s.id == id) {
            // Dropping the session sends `stopped` (and fails its pending frame).
            let s = sessions.remove(idx);
            drop(s);
            self.hecate.image_copy_capture_state.cleanup();
            return true;
        }
        let cursors = &mut self.hecate.capture.cursors;
        if let Some(idx) = cursors.iter().position(|c| c.id == id) {
            let c = cursors.remove(idx);
            drop(c);
            self.hecate.image_copy_capture_state.cleanup();
            return true;
        }
        self.hecate.screencopy_state.stop(id)
    }
}
