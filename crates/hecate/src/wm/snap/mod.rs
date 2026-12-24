//! Snap layouts: the picker that comes out when a window is dragged to the top edge, or on
//! `snap_picker`, the dashed frame showing where a dragged window will land, and snapped
//! neighbours that resize together.
//!
//! hecate still stacks: placing a window in a zone moves that window and nothing else.

pub mod layout;
mod render;
mod seam;
mod touch;

use std::time::Duration;

use smithay::desktop::Window;
use smithay::input::keyboard::Keysym;
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Point, Rectangle};

use self::layout::{Geometry, Layout, Zone, edge_name, layouts_for};
use super::window::Maximized;
use super::{WindowExt, Wm, geometry};
use crate::anim::Animation;
use crate::config::Config;
use crate::config::action::{Action, Edge};
use crate::config::keys::{BTN_LEFT, Modifiers, Trigger};
use crate::render::label;
use crate::render::look::{self, Look};
use crate::state::State;

/// How much of a dragged window is seen while it waits under the picker.
pub const HELD_OPACITY: f32 = 0.7;

/// The picker, a drag's landing place, and the neighbours of a resize that is under way.
#[derive(Default)]
pub struct SnapLayouts {
    /// The picker is out: the keyboard is its own until it closes.
    pub picking: bool,
    /// The picker, kept while it closes.
    picker: Option<Picker>,
    /// The window being dragged.
    drag: Option<Drag>,
    /// The edges a resize moves along with its neighbours.
    together: Option<seam::Together>,
    /// Larger text and stronger contrast, as set when the picker came out or the drag began.
    look: Look,
    /// The pointer was the picker's at the last look.
    took_pointer: bool,
    /// The fingers and the pen the picker took.
    touches: touch::Touches,
    /// What drawing keeps between frames (stable buffers and ids, for damage).
    cache: render::Cache,
}

/// What brought the picker out.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    /// `snap_picker`: it stays until a key or a click decides.
    Key,
    /// A drag to the top edge, where the pointer was then.
    Drag(Point<f64, Logical>),
}

struct Picker {
    by: By,
    window: Window,
    output: Output,
    /// The output's area and its usable part the geometry was made for.
    screen: Rectangle<i32, Logical>,
    area: Rectangle<i32, Logical>,
    layouts: &'static [Layout],
    geometry: Geometry,
    /// The layout and the zone in it that are picked. A drag has none between the tiles.
    at: Option<(usize, usize)>,
    /// Where the pointer was when it last picked: a still one doesn't fight the keys.
    pointer: Point<f64, Logical>,
    /// The opening or closing transition, while it runs.
    anim: Option<Animation>,
    /// Going away: only drawn.
    closing: bool,
}

struct Drag {
    window: Window,
    /// Escape put the picker away; it comes back once the pointer has left the edge.
    dismissed: bool,
    landing: Option<Landing>,
}

/// Where a window goes when it is let go of.
#[derive(Debug, Clone, PartialEq)]
pub struct Landing {
    pub output: Output,
    pub zone: Zone,
    /// The zone on the screen. Drawing can't work it out: the layer map is locked then.
    pub rect: Rectangle<i32, Logical>,
    /// What the frame calls the place.
    name: &'static str,
}

impl Picker {
    fn zone(&self) -> Option<(Zone, &'static str)> {
        let (i, j) = self.at?;
        self.layouts.get(i)?.zones.get(j).copied()
    }

    fn landing(&self, gap: i32) -> Option<Landing> {
        let (zone, name) = self.zone()?;
        Some(Landing {
            output: self.output.clone(),
            zone,
            rect: zone.rect(self.area, gap),
            name,
        })
    }
}

impl SnapLayouts {
    fn open_picker(&self) -> Option<&Picker> {
        self.picker.as_ref().filter(|p| !p.closing)
    }

    /// The picker is out by its key: the pointer reaches nothing below it.
    pub fn takes_pointer(&self) -> bool {
        self.open_picker().is_some_and(|p| p.by == By::Key)
    }

    /// Something changes on screen without input: a transition is running.
    pub fn animating(&self, now: Duration) -> bool {
        self.picker
            .as_ref()
            .and_then(|p| p.anim.as_ref())
            .is_some_and(|a| !a.is_done(now))
    }

    /// The window that waits under the picker, to be seen through.
    pub fn holds(&self, window: &Window) -> bool {
        self.open_picker()
            .is_some_and(|p| matches!(p.by, By::Drag(_)) && p.window == *window)
    }

    /// Nothing is out and nothing is drawn.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        !self.picking
            && self.picker.is_none()
            && self.drag.is_none()
            && self.together.is_none()
            && self.touches.none()
    }

    /// The picked layout and zone, as the picker names them.
    #[cfg(test)]
    pub fn picked(&self) -> Option<(&'static str, usize)> {
        let p = self.open_picker()?;
        let (i, j) = p.at?;
        Some((p.layouts[i].name, j + 1))
    }

    /// The middle of a zone's box in the picker.
    #[cfg(test)]
    pub fn tile_zone(&self, layout: usize, zone: usize) -> Point<f64, Logical> {
        let p = self.open_picker().expect("the picker is out");
        let zone = p.layouts[layout].zones[zone].0;
        geometry::center(layout::zone_in_tile(zone, p.geometry.tiles[layout])).to_f64()
    }

    #[cfg(test)]
    pub fn picker_geometry(&self) -> Geometry {
        self.open_picker().expect("the picker is out").geometry.clone()
    }

    /// Where the dragged window would land.
    #[cfg(test)]
    pub fn landing(&self) -> Option<&Landing> {
        self.drag.as_ref()?.landing.as_ref()
    }
}

/// The edge or corner of `area` a drag's pointer is at.
fn edge_at(config: &Config, area: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> Option<Edge> {
    let area = area.to_f64();
    let range = config.snapping.range.inner.max(1) as f64;
    let corner = config.snapping.corner_range.max(1) as f64;
    let left = pos.x <= area.loc.x + range;
    let right = pos.x >= area.loc.x + area.size.w - range;
    let top = pos.y <= area.loc.y + range;
    let bottom = pos.y >= area.loc.y + area.size.h - range;
    let near_top = pos.y <= area.loc.y + corner;
    let near_bottom = pos.y >= area.loc.y + area.size.h - corner;
    let near_left = pos.x <= area.loc.x + corner;
    let near_right = pos.x >= area.loc.x + area.size.w - corner;
    Some(match () {
        _ if left && near_top || top && near_left => Edge::TopLeft,
        _ if right && near_top || top && near_right => Edge::TopRight,
        _ if left && near_bottom || bottom && near_left => Edge::BottomLeft,
        _ if right && near_bottom || bottom && near_right => Edge::BottomRight,
        _ if left => Edge::Left,
        _ if right => Edge::Right,
        _ if top => Edge::Top,
        _ if bottom => Edge::Bottom,
        _ => return None,
    })
}

/// What the label of a window's frame opens with, for the picker's own lines.
fn short_name(window: &Window) -> String {
    let name = label::app_name(&window.app_id());
    if name.is_empty() { "window".into() } else { name }
}

impl State {
    /// Put `window` in a zone of `output`. The whole screen maximizes it.
    pub fn snap_to_zone(&mut self, window: &Window, output: &Output, zone: Zone) {
        if window.data().fullscreen {
            return;
        }
        if zone == Zone::WHOLE {
            self.maximize_on(window, output, Maximized::Both);
        } else {
            self.snap_on(window, output, zone);
        }
    }

    /// Where a window that was at `rect` belongs on `output`: when that was on another screen, the
    /// same spot seen from the screen, and all of it in view.
    pub(crate) fn moved_onto(
        &self,
        rect: Rectangle<i32, Logical>,
        output: &Output,
    ) -> Rectangle<i32, Logical> {
        let from = self.hecate.wm.output_at(geometry::center(rect).to_f64());
        if from == Some(output) {
            return rect;
        }
        let area = Wm::usable_area(output, &self.hecate.config);
        let area = self.frame_extents().inside(area);
        let from = from.map(Wm::output_geometry);
        Rectangle::new(super::takeover::place(rect.loc, rect.size, from, area), rect.size)
    }

    // ---------------------------------------------------------------- drag

    /// `window` is dragged and the pointer is at `at`: bring the picker out at the top edge, and
    /// work out where the window would land.
    pub(crate) fn snap_drag_motion(&mut self, window: &Window, at: Point<f64, Logical>) {
        let Some(output) = self.hecate.wm.output_at(at).cloned() else {
            return;
        };
        let area = Wm::usable_area(&output, &self.hecate.config);
        let c = &self.hecate.config.snapping;
        let (layouts, edges, top_maximize) = (c.layouts, c.edges, c.top_maximize);
        let edge = edge_at(&self.hecate.config, area, at);
        let at_top = edge == Some(Edge::Top);
        let s = &mut self.hecate.snap_layouts;
        let look = &mut s.look;
        let drag = s.drag.get_or_insert_with(|| {
            *look = look::read();
            Drag {
                window: window.clone(),
                dismissed: false,
                landing: None,
            }
        });
        drag.dismissed &= at_top;
        let dismissed = drag.dismissed;
        let out = s
            .open_picker()
            .filter(|p| p.output == output)
            .and_then(|p| match p.by {
                By::Drag(from) => Some(p.geometry.in_reach(from, at)),
                By::Key => None,
            })
            .unwrap_or(false);
        let picking = layouts && !dismissed && (at_top || out && edge.is_none());
        if picking {
            if !out {
                self.open_picker(window, &output, By::Drag(at), None);
            }
            if let Some(p) = &mut self.hecate.snap_layouts.picker {
                p.at = p.geometry.hit(p.layouts, at);
            }
        } else {
            self.close_snap_picker();
        }
        let gap = self.hecate.config.general.gaps;
        let open = self.hecate.snap_layouts.open_picker();
        let picked = open.and_then(|p| p.landing(gap));
        let landing = picked.or_else(|| {
            // Put away with Escape: this edge does nothing until the pointer has left it.
            let edge = edge.filter(|_| edges && !dismissed)?;
            let (zone, name) = if edge == Edge::Top && top_maximize {
                (Zone::WHOLE, layout::WHOLE_NAME)
            } else {
                (edge.into(), edge_name(edge))
            };
            Some(Landing {
                output,
                zone,
                rect: zone.rect(area, gap),
                name,
            })
        });
        if let Some(drag) = &mut self.hecate.snap_layouts.drag {
            drag.landing = landing;
        }
    }

    /// The drag of `window` is over: dropped, or cut short by the lock. Where it lands, if
    /// anywhere; the caller puts it there.
    pub(crate) fn snap_drag_end(&mut self, window: &Window) -> Option<Landing> {
        self.keep_landing_on_a_screen();
        let drag = self.hecate.snap_layouts.drag.take();
        self.close_snap_picker();
        drag.filter(|d| d.window == *window && window.alive() && !self.hecate.wm.is_locked())
            .and_then(|d| d.landing)
    }

    /// Screens come and go during a drag. When the one the window would land on is gone, work the
    /// landing out again from where the pointer is now.
    fn keep_landing_on_a_screen(&mut self) {
        let here = |o: &Output| self.hecate.wm.outputs().any(|have| have == o);
        let drag = self.hecate.snap_layouts.drag.as_ref();
        let Some(window) = drag
            .filter(|d| d.landing.as_ref().is_some_and(|l| !here(&l.output)))
            .map(|d| d.window.clone())
        else {
            return;
        };
        if let Some(drag) = &mut self.hecate.snap_layouts.drag {
            drag.landing = None;
        }
        self.close_snap_picker();
        if window.alive() && !self.hecate.wm.is_locked() {
            let at = self.hecate.pointer_location;
            self.snap_drag_motion(&window, self.clamp_to_outputs(at, at));
        }
        self.hecate.queue_redraw_all();
    }

    // -------------------------------------------------------------- picker

    /// `snap_picker`: bring the picker out for `window`, or put it away.
    pub fn toggle_snap_picker(&mut self, window: Option<Window>) {
        if self.hecate.snap_layouts.open_picker().is_some() {
            self.close_snap_picker();
            return;
        }
        let Some(window) = window else { return };
        // The drag has its own way to the picker.
        if !self.hecate.config.snapping.layouts
            || self.hecate.snap_layouts.drag.is_some()
            || !self.can_pick_for(&window)
        {
            return;
        }
        let Some(output) = self.hecate.wm.output_for_window(&window).cloned() else {
            return;
        };
        // Starts on the zone the window is in.
        let zone = window.data().snapped;
        let layouts = layouts_for(Wm::output_geometry(&output).size);
        let at = layouts
            .iter()
            .enumerate()
            .find_map(|(i, l)| Some((i, l.zones.iter().position(|(z, _)| Some(*z) == zone)?)))
            .unwrap_or((0, 0));
        self.alt_tab_cancel();
        self.hecate.snap_layouts.look = look::read();
        self.open_picker(&window, &output, By::Key, Some(at));
    }

    /// Whether the key's picker may be out for `window` now.
    fn can_pick_for(&self, window: &Window) -> bool {
        let wm = &self.hecate.wm;
        let (fullscreen, minimized) = {
            let d = window.data();
            (d.fullscreen, d.minimized)
        };
        window.alive()
            && !fullscreen
            && !minimized
            && !wm.is_locked()
            && !wm.show_desktop
            && wm
                .workspace_of(window)
                .is_some_and(|ws| wm.is_workspace_active(ws.id))
            && !self.hecate.overview.open
            && !self.keyboard_on_exclusive_layer()
    }

    fn open_picker(&mut self, window: &Window, output: &Output, by: By, at: Option<(usize, usize)>) {
        let anim = self.picker_transition(false);
        let screen = Wm::output_geometry(output);
        let area = Wm::usable_area(output, &self.hecate.config);
        let layouts = layouts_for(screen.size);
        let look = self.hecate.snap_layouts.look;
        let picker = Picker {
            by,
            window: window.clone(),
            output: output.clone(),
            screen,
            area,
            layouts,
            geometry: Self::picker_geometry(screen, area, by, layouts, look),
            at,
            pointer: self.hecate.pointer_location,
            anim,
            closing: false,
        };
        let s = &mut self.hecate.snap_layouts;
        s.touches.forget_tap();
        s.picker = Some(picker);
        s.picking = true;
        self.hecate.queue_redraw_all();
    }

    fn picker_geometry(
        screen: Rectangle<i32, Logical>,
        area: Rectangle<i32, Logical>,
        by: By,
        layouts: &[Layout],
        look: Look,
    ) -> Geometry {
        let key = by == By::Key;
        let footer_w = look.px(render::footer_width(key));
        Geometry::new(screen, area, key, layouts.len(), footer_w, look)
    }

    /// Put the picker away and leave the window alone.
    pub(crate) fn close_snap_picker(&mut self) {
        if self.hecate.snap_layouts.open_picker().is_none() {
            return;
        }
        let anim = self.picker_transition(true);
        let s = &mut self.hecate.snap_layouts;
        s.picking = false;
        s.touches.forget_tap();
        match &mut s.picker {
            Some(p) if anim.is_some() => {
                p.anim = anim;
                p.closing = true;
            }
            _ => s.picker = None,
        }
        self.hecate.queue_redraw_all();
    }

    /// The layer surfaces' open or close transition (the picker comes and goes the way the
    /// shell's panels do), carrying on from how far it is shown.
    fn picker_transition(&self, closing: bool) -> Option<Animation> {
        let config = &self.hecate.config.animations;
        let anim = if closing {
            &config.layer_close
        } else {
            &config.layer_open
        };
        let clock = &self.hecate.wm.clock;
        let shown = self.hecate.snap_layouts.picker.as_ref().map_or(0., |p| {
            p.anim.as_ref().map_or(1., |a| a.presence(clock.now(), p.closing))
        });
        Animation::start_from(clock, config, anim, shown, closing)
    }

    /// Put the window in the picked zone and close the picker.
    fn place_picked(&mut self) {
        let gap = self.hecate.config.general.gaps;
        let open = self.hecate.snap_layouts.open_picker();
        let picked = open.and_then(|p| Some((p.window.clone(), p.landing(gap)?)));
        self.close_snap_picker();
        if let Some((window, landing)) = picked.filter(|(w, _)| w.alive()) {
            self.snap_to_zone(&window, &landing.output, landing.zone);
        }
    }

    /// Once per loop iteration: close the picker for whatever takes its window or its screen
    /// away, follow the pointer and the usable area, and drop a finished transition.
    pub(crate) fn refresh_snap_layouts(&mut self) {
        self.keep_landing_on_a_screen();
        self.keep_seams_on_a_screen();
        self.close_or_follow_picker();
        // The app under the pointer loses it to the picker, and has it back when that closes,
        // without waiting for the pointer to move.
        let took = self.hecate.snap_layouts.takes_pointer();
        if std::mem::replace(&mut self.hecate.snap_layouts.took_pointer, took) != took {
            let pointer = self.hecate.seat.get_pointer().unwrap();
            if !pointer.is_grabbed() && !self.hecate.wm.is_locked() {
                self.warp_pointer(pointer.current_location());
            }
        }
    }

    fn close_or_follow_picker(&mut self) {
        let now = self.hecate.wm.clock.now();
        let Some(p) = &self.hecate.snap_layouts.picker else {
            return;
        };
        if p.anim.as_ref().is_some_and(|a| a.is_done(now)) {
            let s = &mut self.hecate.snap_layouts;
            match &mut s.picker {
                Some(p) if !p.closing => p.anim = None,
                p => *p = None,
            }
            self.hecate.queue_redraw_all();
        }
        let Some(p) = self.hecate.snap_layouts.open_picker() else {
            return;
        };
        let here = self.hecate.wm.outputs().any(|o| *o == p.output);
        let stays = match p.by {
            By::Key => self.can_pick_for(&p.window) && !self.hecate.alt_tab.open,
            By::Drag(_) => p.window.alive() && p.window.data().moving,
        };
        if !here || !stays {
            self.close_snap_picker();
            return;
        }
        let screen = Wm::output_geometry(&p.output);
        let area = Wm::usable_area(&p.output, &self.hecate.config);
        let pointer = self.hecate.pointer_location;
        let look = self.hecate.snap_layouts.look;
        let Some(p) = &mut self.hecate.snap_layouts.picker else {
            return;
        };
        if (p.screen, p.area) != (screen, area) {
            let layouts = layouts_for(screen.size);
            if p.layouts != layouts {
                p.layouts = layouts;
                p.at = p.at.map(|_| (0, 0));
            }
            p.screen = screen;
            p.area = area;
            p.geometry = Self::picker_geometry(screen, area, p.by, layouts, look);
            self.hecate.queue_redraw_all();
        }
        let Some(p) = &mut self.hecate.snap_layouts.picker else {
            return;
        };
        // A drag picks from its own motion.
        if p.by == By::Key && p.pointer != pointer {
            p.pointer = pointer;
            let hit = p.geometry.hit(p.layouts, pointer);
            if hit.is_some() && hit != p.at {
                p.at = hit;
                self.hecate.queue_redraw_all();
            }
        }
    }

    /// The session was locked: the picker is gone in the same frame, and nothing is placed.
    pub(crate) fn snap_locked(&mut self) {
        let s = &mut self.hecate.snap_layouts;
        s.picking = false;
        s.picker = None;
        s.drag = None;
        s.touches.forget_tap();
    }

    /// A key pressed while `picking`; its release is swallowed. Never called while the session is
    /// locked or a dialog has the keyboard to itself.
    ///
    /// `key` is the symbol binds are matched with, whatever Caps Lock and the layout make of it.
    /// `digit`: the number on the key, also where the layout has that behind Shift.
    pub(crate) fn snap_key(&mut self, key: Keysym, digit: Option<usize>, modifiers: Modifiers) {
        // The bind that opened it closes it.
        let mod_key = self.hecate.mod_key;
        let toggles = self.hecate.binds.iter().any(|b| {
            b.value.action == Some(Action::SnapPicker)
                && b.combo.trigger == Trigger::Keysym(key)
                && b.combo.modifiers.resolve(mod_key) == modifiers
        });
        if toggles || key == Keysym::Escape {
            if let Some(drag) = &mut self.hecate.snap_layouts.drag {
                drag.dismissed = true;
                drag.landing = None;
            }
            self.close_snap_picker();
            return;
        }
        let Some(p) = self
            .hecate
            .snap_layouts
            .picker
            .as_mut()
            .filter(|p| !p.closing && p.by == By::Key)
        else {
            return;
        };
        let (i, j) = p.at.unwrap_or((0, 0));
        let zones = p.layouts[i].zones.len();
        let back = modifiers.contains(Modifiers::SHIFT) || key == Keysym::ISO_Left_Tab;
        let step = |at: usize, len: usize, back: bool| (at + if back { len - 1 } else { 1 }) % len;
        match key {
            Keysym::Left | Keysym::Right => {
                p.at = Some((step(i, p.layouts.len(), key == Keysym::Left), 0));
            }
            Keysym::Tab | Keysym::ISO_Left_Tab => p.at = Some((i, step(j, zones, back))),
            Keysym::Return | Keysym::KP_Enter => return self.place_picked(),
            _ => {
                if let Some(digit) = digit.filter(|d| (1..=zones).contains(d)) {
                    p.at = Some((i, digit - 1));
                    return self.place_picked();
                }
            }
        }
        self.hecate.queue_redraw_all();
    }

    /// A button press or release while the picker is out by its key. True when the picker took
    /// it.
    pub(crate) fn snap_button(&mut self, at: Point<f64, Logical>, button: u32, pressed: bool) -> bool {
        let took = pressed && self.snap_press(at, button);
        if took {
            // Its release goes to no client either.
            self.hecate.swallowed_buttons.push(button);
        }
        took
    }

    /// A press at `at` while the picker is out by its key: a zone places the window, a press
    /// beside the panel puts the picker away. False when no such picker is out.
    fn snap_press(&mut self, at: Point<f64, Logical>, button: u32) -> bool {
        let picker = self.hecate.snap_layouts.picker.as_mut();
        let Some(p) = picker.filter(|p| !p.closing && p.by == By::Key) else {
            return false;
        };
        let inside = p.geometry.panel.to_f64().contains(at);
        let hit = p.geometry.hit(p.layouts, at);
        if hit.is_some() {
            p.at = hit;
        }
        if !inside {
            self.close_snap_picker();
        } else if hit.is_some() && button == BTN_LEFT {
            self.place_picked();
        }
        true
    }
}
