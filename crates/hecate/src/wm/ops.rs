//! Window management operations that need the whole compositor state.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size};

use super::geometry::{self, centered, clamp_into};
use super::snap::layout::Zone;
use super::window::{Maximized, ResizeEdge, ResolvedRules, clamp_size};
use super::{WindowExt, Wm};
use crate::anim::Animation;
use crate::config::action::Edge;
use crate::config::{BorderOverride, PlacementPolicy, WindowMatch, WindowRule};
use crate::state::State;

/// What a window rule can match on.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowFacts<'a> {
    pub app_id: &'a str,
    pub title: &'a str,
    pub sandbox_engine: Option<&'a str>,
    /// Set by the app through xdg-toplevel-tag.
    pub tag: Option<&'a str>,
    pub is_x11: bool,
}

/// Does a window rule's match block apply?
pub fn rule_matches(rule: &WindowRule, window: WindowFacts) -> bool {
    // No `..`: a match field nothing reads would make its rules apply to every window.
    let WindowMatch {
        app_id,
        title,
        sandbox_engine,
        tag,
        is_x11,
    } = &rule.matches;
    let glob = |pat: &Option<String>, value: Option<&str>| {
        pat.as_ref()
            .is_none_or(|p| value.is_some_and(|value| glob::Pattern::new(p).is_ok_and(|g| g.matches(value))))
    };
    glob(app_id, Some(window.app_id))
        && glob(title, Some(window.title))
        && glob(sandbox_engine, window.sandbox_engine)
        && glob(tag, window.tag)
        && is_x11.is_none_or(|x11| x11 == window.is_x11)
}

/// Is this surface's client being torn down, with the surface still to come? Naming the surface
/// in an event then panics in wayland-backend (`State::set_keyboard_focus`).
fn client_is_dying(surface: &WlSurface) -> bool {
    surface.is_alive() && surface.client().is_none()
}

impl State {
    /// Compute rule results; on first map also apply initial-state properties.
    pub fn apply_window_rules(&mut self, window: &Window, initial: bool) {
        let app_id = window.app_id();
        let title = window.title();
        let sandbox = self.sandbox_engine_of(window);
        let tag = window.tag();
        let facts = WindowFacts {
            app_id: &app_id,
            title: &title,
            sandbox_engine: sandbox.as_deref(),
            tag: tag.as_deref(),
            is_x11: self.is_x11(window),
        };
        let mut resolved = ResolvedRules::default();
        let mut initial_props: Vec<WindowRule> = Vec::new();
        for (i, rule) in self.hecate.config.window_rules.iter().enumerate() {
            if !rule_matches(rule, facts) {
                continue;
            }
            resolved.matched.push(i);
            if let Some(border) = rule.border.clone() {
                // No `..`: a property left out here would be a rule that does nothing.
                let BorderOverride {
                    width,
                    style,
                    radius,
                    color,
                    clip_content,
                    label,
                } = border;
                let merged = resolved.border.get_or_insert_with(Default::default);
                merged.width = width.or(merged.width);
                merged.style = style.or(merged.style);
                merged.radius = radius.or(merged.radius);
                merged.color = color.or(merged.color);
                merged.clip_content = clip_content.or(merged.clip_content);
                merged.label = label.or(merged.label);
            }
            if let Some(v) = rule.decorations {
                resolved.decorations = Some(v);
            }
            macro_rules! flag {
                ($f:ident) => {
                    if let Some(v) = rule.$f {
                        resolved.$f = v;
                    }
                };
            }
            flag!(tearing);
            flag!(skip_taskbar);
            flag!(ignore_focus_requests);
            flag!(fixed_position);
            flag!(no_animations);
            if rule.opacity.is_some() {
                resolved.opacity = rule.opacity;
            }
            if let Some(v) = rule.pointer_lock {
                resolved.pointer_lock = v;
            }
            initial_props.push(rule.clone());
        }
        let changed_deco = window.data().rules.decorations != resolved.decorations;
        let deny_pointer_lock = resolved.pointer_lock == crate::config::PointerLock::Deny;
        window.data().rules = resolved;
        if deny_pointer_lock {
            self.drop_pointer_constraint(window);
        }

        if initial {
            let mut d = window.data();
            for rule in &initial_props {
                if let Some(v) = rule.always_on_top {
                    d.always_on_top = v;
                }
                if let Some(v) = rule.always_on_bottom {
                    d.always_on_bottom = v;
                }
                if let Some(v) = rule.omnipresent {
                    d.omnipresent = v;
                }
            }
        }
        if changed_deco {
            let toplevel = window.toplevel_surface().clone();
            let mode = self.decoration_mode_for(&toplevel);
            toplevel.with_pending_state(|s| s.decoration_mode = Some(mode));
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
        }
    }

    /// An X11 window: its Wayland client is the xwayland-satellite hecate started.
    pub fn is_x11(&self, window: &Window) -> bool {
        window
            .toplevel()
            .and_then(|t| t.wl_surface().client())
            .and_then(|c| c.get_credentials(&self.hecate.display_handle).ok())
            .is_some_and(|c| self.hecate.satellite_pids.contains(c.pid))
    }

    fn sandbox_engine_of(&self, window: &Window) -> Option<String> {
        let client = window.toplevel()?.wl_surface().client()?;
        let data = client.get_data::<crate::state::ClientState>()?;
        data.security_context
            .as_ref()
            .and_then(|c| c.sandbox_engine.clone())
    }

    fn rules_for(&self, window: &Window) -> Vec<WindowRule> {
        let idx = window.data().rules.matched.clone();
        idx.iter()
            .filter_map(|i| self.hecate.config.window_rules.get(*i).cloned())
            .collect()
    }

    /// Set states (maximized/fullscreen) and bounds before the initial configure.
    pub fn prepare_initial_configure(&mut self, window: &Window) {
        self.recall_window(window);
        let output = self.target_output_for_new(window);
        let toplevel = window.toplevel_surface().clone();
        let rules = self.rules_for(window);
        let maximized = rules.iter().rev().find_map(|r| r.maximized).unwrap_or(false)
            || toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Maximized));
        let fullscreen = rules.iter().rev().find_map(|r| r.fullscreen).unwrap_or(false)
            || toplevel.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Fullscreen));
        let place = output.as_ref().and_then(|o| self.remembered_place(window, o));
        // An X11 app sizes its windows itself.
        let size = rules
            .iter()
            .rev()
            .find_map(|r| r.size.map(|[w, h]| Size::from((w, h))))
            .or_else(|| place.map(|p| p.size).filter(|_| !self.is_x11(window)));
        // A rule that says how it opens leaves nothing of how it was.
        let ruled = rules.iter().any(|r| {
            r.size.is_some() || r.position.is_some() || r.maximized.is_some() || r.fullscreen.is_some()
        });
        let (how, snapped) = match self.remembered_fit(window) {
            _ if fullscreen || ruled => (Maximized::No, None),
            _ if maximized => (Maximized::No, None),
            fit => fit,
        };
        let how = if maximized { Maximized::Both } else { how };
        let mode = self.decoration_mode_for(&toplevel);

        if let Some(output) = &output {
            let area = Wm::usable_area(output, &self.hecate.config);
            let full = Wm::output_geometry(output);
            toplevel.with_pending_state(|s| {
                s.bounds = Some(area.size);
                s.decoration_mode = Some(mode);
                if fullscreen {
                    s.states.set(xdg_toplevel::State::Fullscreen);
                    s.size = Some(full.size);
                } else if how != Maximized::No {
                    if how == Maximized::Both {
                        s.states.set(xdg_toplevel::State::Maximized);
                    }
                    s.size = Some(self.maximized_rect(output, how, place).size);
                } else if let Some(zone) = snapped {
                    s.size = Some(self.snapped_rect(output, zone).size);
                } else if size.is_some() {
                    s.size = size;
                }
            });
            let scale = output.current_scale();
            let transform = output.current_transform();
            smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
                crate::utils::send_scale_transform(toplevel.wl_surface(), states, scale, transform);
            });
        }
        if snapped.is_some() || matches!(how, Maximized::Horizontal | Maximized::Vertical) {
            Self::set_tiled_states(window, true);
        }
        let mut d = window.data();
        if fullscreen {
            d.fullscreen = true;
        } else {
            d.maximized = how;
            d.snapped = snapped;
        }
    }

    fn target_output_for_new(&self, window: &Window) -> Option<Output> {
        let rules = self.rules_for(window);
        if let Some(name) = rules.iter().rev().find_map(|r| r.output.clone())
            && let Some(o) = self.hecate.wm.output_by_name(&name)
        {
            return Some(o.clone());
        }
        // A parent window's output, else the focused output.
        if let Some(parent) = window.toplevel().and_then(|t| t.parent())
            && let Some(pw) = self.hecate.window_for_surface(&parent)
            && let Some(o) = self.hecate.wm.output_for_window(&pw)
        {
            return Some(o.clone());
        }
        if let Some(o) = self.remembered_output(window) {
            return Some(o);
        }
        self.hecate
            .wm
            .focused_output
            .clone()
            .or_else(|| self.hecate.wm.outputs().next().cloned())
    }

    /// First buffer committed: place the window and show it.
    pub fn map_new_window(&mut self, window: Window) {
        let Some(output) = self.target_output_for_new(&window) else {
            self.hecate.wm.pending.push(window);
            return;
        };
        let rules = self.rules_for(&window);
        let ws_id = rules
            .iter()
            .rev()
            .find_map(|r| r.workspace.clone())
            .and_then(|r| self.hecate.wm.resolve_workspace(&output, &r))
            .or_else(|| self.remembered_workspace(&window, &output))
            .unwrap_or_else(|| self.hecate.wm.active_workspace_id(&output));

        let size = window.geometry().size;
        let area = Wm::usable_area(&output, &self.hecate.config);
        let remembered = self.remembered_place(&window, &output);
        let (fullscreen, maximized, snapped, restore) = {
            let mut d = window.data();
            // An app that asked for it before it had a size left an empty one.
            if super::takeover::is_fitted(&d) && d.restore.is_none_or(|r| r.is_empty()) {
                d.restore = remembered.or(d.restore);
            }
            (d.fullscreen, d.maximized, d.snapped, d.restore)
        };
        let mut placed = false;
        let loc = if fullscreen {
            Wm::output_geometry(&output).loc
        } else if maximized != Maximized::No {
            self.maximized_rect(&output, maximized, restore).loc
        } else if let Some(zone) = snapped {
            self.snapped_rect(&output, zone).loc
        } else if let Some([x, y]) = rules.iter().rev().find_map(|r| r.position) {
            let og = Wm::output_geometry(&output);
            (og.loc.x + x, og.loc.y + y).into()
        } else if let Some(parent) = window.toplevel().and_then(|t| t.parent())
            && let Some(pw) = self.hecate.window_for_surface(&parent)
        {
            // Dialogs: centre over the parent.
            placed = true;
            let pr = self.hecate.wm.window_rect(&pw);
            clamp_into(area, Rectangle::new(centered(pr, size), size))
        } else if let Some(place) = remembered.filter(|p| p.size == size || !self.is_x11(&window)) {
            placed = true;
            let loc = clamp_into(area, Rectangle::new(place.loc, size));
            self.beside_its_own(&window, ws_id, Rectangle::new(loc, size))
        } else {
            placed = true;
            self.place(&output, size, ws_id)
        };
        window.data().loc = loc;
        window.data().placed = placed.then(|| (std::time::Instant::now(), loc));
        if !window.data().rules.no_animations {
            let wm = &self.hecate.wm;
            window.data().anims.open = Animation::start(&wm.clock, &wm.anim, &wm.anim.window_open);
        }

        self.hecate.wm.insert_window(window.clone(), ws_id);
        if fullscreen {
            self.hecate.wm.restack();
        }
        let activate = std::mem::take(&mut window.data().activate_on_map) && !self.comes_back(&window);
        if self.comes_back_minimized(&window) {
            self.set_minimized(&window, true);
        } else if activate {
            self.activate_window(&window);
        } else if self.hecate.wm.is_workspace_active(ws_id) {
            self.focus_window(&window);
        }
        self.on_window_opened(&window);
        self.refresh_idle_inhibit();
        self.hecate.queue_redraw_all();
    }

    /// A dialog whose parent arrives after its first frame (an xdg-foreign import takes a
    /// roundtrip, and some toolkits only set it once they have drawn): centre it over the
    /// parent after all, as long as hecate placed it a moment ago and nothing moved it since.
    pub fn recentre_on_parent(&mut self, window: &Window) {
        const LATE: std::time::Duration = std::time::Duration::from_secs(2);
        let (size, placed_at) = {
            let d = window.data();
            let Some((at, loc)) = d.placed else { return };
            if at.elapsed() > LATE
                || d.loc != loc
                || d.fullscreen
                || d.maximized != Maximized::No
                || d.snapped.is_some()
                || d.moving
            {
                return;
            }
            (window.geometry().size, at)
        };
        let Some(parent) = window.toplevel().and_then(|t| t.parent()) else {
            return;
        };
        let Some(pw) = self.hecate.window_for_surface(&parent) else {
            return;
        };
        let Some(output) = self.hecate.wm.output_for_window(&pw).cloned() else {
            return;
        };
        if self.hecate.wm.output_for_window(window) != Some(&output) {
            return;
        }
        let area = Wm::usable_area(&output, &self.hecate.config);
        let pr = self.hecate.wm.window_rect(&pw);
        let loc = clamp_into(area, Rectangle::new(centered(pr, size), size));
        {
            let mut d = window.data();
            d.loc = loc;
            d.placed = Some((placed_at, loc));
        }
        self.on_window_changed(window);
        self.hecate.queue_redraw_all();
    }

    fn place(
        &self,
        output: &Output,
        size: Size<i32, Logical>,
        ws_id: u64,
    ) -> smithay::utils::Point<i32, Logical> {
        let area = Wm::usable_area(output, &self.hecate.config);
        // Windows are placed by their frames (border, label band), so a frame stays on the
        // usable area along with its window; the window sits inside by the frame's extents.
        let ext = self.frame_extents();
        let inset = Point::from((ext.left, ext.top));
        let size = ext.around(Rectangle::from_size(size)).size;
        let frame = match self.hecate.config.placement.policy {
            PlacementPolicy::Center => centered(area, size),
            PlacementPolicy::Cursor => {
                let p = self.hecate.pointer_location.to_i32_round::<i32>();
                clamp_into(
                    area,
                    Rectangle::new((p.x - size.w / 2, p.y - size.h / 2).into(), size),
                )
            }
            PlacementPolicy::Cascade => {
                let [dx, dy] = self.hecate.config.placement.cascade_offset;
                let top = self
                    .hecate
                    .wm
                    .workspace(ws_id)
                    .and_then(|ws| ws.windows.last().cloned());
                match top {
                    Some(t) => {
                        let r = ext.around(self.hecate.wm.window_rect(&t));
                        let mut p = r.loc + Point::from((dx, dy));
                        if p.x + size.w > area.loc.x + area.size.w || p.y + size.h > area.loc.y + area.size.h
                        {
                            p = area.loc;
                        }
                        p
                    }
                    None => centered(area, size),
                }
            }
            PlacementPolicy::Automatic => {
                let existing: Vec<_> = self
                    .hecate
                    .wm
                    .workspace(ws_id)
                    .map(|ws| {
                        ws.windows
                            .iter()
                            .map(|w| ext.around(self.hecate.wm.window_rect(w)))
                            .collect()
                    })
                    .unwrap_or_default();
                geometry::place_automatic(area, size, &existing)
            }
        };
        frame + inset
    }

    /// Commit on a mapped window: keep resize anchors in place.
    pub fn on_window_commit(&mut self, window: &Window) {
        window.resize_step_committed();
        let new_size = window.geometry().size;
        let mut d = window.data();
        // Keep the edges opposite the dragged one where they were. Recomputed on every commit
        // rather than only when the size changed: the size from before the commit isn't
        // reliable (window geometry is clamped to a bounding box that only updates in
        // on_commit), and this is idempotent anyway.
        if let (Some(edge), Some(initial)) = (d.resize_edge, d.resize_initial) {
            if edge.left() {
                d.loc.x = initial.loc.x + initial.size.w - new_size.w;
            }
            if edge.top() {
                d.loc.y = initial.loc.y + initial.size.h - new_size.h;
            }
        }
        // The grab ended and the client caught up: drop the anchors.
        let pending = window.toplevel_surface().with_pending_state(|s| s.size);
        if !d.resizing && (pending.is_none() || pending == Some(new_size)) {
            let resized = d.resize_edge.take().is_some();
            d.resize_initial = None;
            drop(d);
            if resized {
                self.remember_place(window);
            }
        }
    }

    pub fn on_window_opened(&mut self, window: &Window) {
        self.note_opened_place(window);
        self.hecate.wm.workspaces_dirty = true;
    }

    pub fn on_window_closed(&mut self, window: &Window) {
        self.window_state_ends(window);
        self.hecate.wm.workspaces_dirty = true;
        self.refresh_idle_inhibit();
    }

    pub fn on_window_changed(&mut self, _window: &Window) {}

    // ---------------------------------------------------------------- focus

    pub fn focused_window(&self) -> Option<Window> {
        let keyboard = self.hecate.seat.get_keyboard()?;
        let focus = keyboard.current_focus()?;
        self.hecate
            .window_for_surface(&crate::utils::root_surface(&focus))
    }

    /// Give `target` the keyboard. Every focus change goes through here, never through
    /// `KeyboardHandle::set_focus` (clippy.toml forbids it).
    ///
    /// When a client goes away, libwayland destroys its objects one by one, and the first ones
    /// already move the focus (a window or layer surface closed). The client is gone by then,
    /// but its other surfaces still look alive, and a `leave` or `enter` naming one of them
    /// panics inside a C callback, which aborts the session. So nothing happens while a dying
    /// surface has the keyboard: once the client is torn down, the same loop iteration finds
    /// the focus dead and picks the next one (`update_keyboard_focus_if_needed`). A dying
    /// target never gets it.
    ///
    /// While the session is locked only a lock surface gets the keyboard, whoever asks: what is
    /// typed there is a password. A keyboard grab gets the keys without having the focus, so
    /// `handle_key` takes those off (`end_keyboard_grabs_under_lock`).
    pub(crate) fn set_keyboard_focus(&mut self, target: Option<WlSurface>, serial: Serial) {
        if self.hecate.wm.is_locked()
            && let Some(target) = &target
            && !self.hecate.wm.lock_surfaces().any(|s| s.wl_surface() == target)
        {
            return;
        }
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let current = keyboard.current_focus();
        if [&current, &target].into_iter().flatten().any(client_is_dying) {
            return;
        }
        #[allow(clippy::disallowed_methods)]
        keyboard.set_focus(self, target, serial);
        // The keyboard went to another client than the one pressed last. A press that moves it
        // is noted after this, so something else did (a bind, a window that opened or closed),
        // and the old press must not win it back with a popup grab.
        let client = |s: &Option<WlSurface>| s.as_ref().and_then(|s| s.client()).map(|c| c.id());
        let now = client(&keyboard.current_focus());
        if now != client(&current) && self.hecate.last_press.as_ref().map(|p| &p.client) != now.as_ref() {
            self.hecate.last_press = None;
        }
    }

    /// Focus a window (raising per config). Doesn't switch workspaces.
    pub fn focus_window(&mut self, window: &Window) {
        self.focus_window_raising(window, self.hecate.config.focus.raise_on_focus);
    }

    /// [`focus_window`](Self::focus_window), raising it or not whatever the config says.
    pub fn focus_window_raising(&mut self, window: &Window, raise: bool) {
        if self.hecate.wm.is_locked() {
            return;
        }
        // An exclusive layer surface on top keeps the keyboard.
        if let Some(layer) = self.exclusive_layer_focus() {
            self.set_keyboard_focus(Some(layer), SERIAL_COUNTER.next_serial());
            return;
        }
        let surface = window.toplevel_surface().wl_surface().clone();
        let previous = self.focused_window();
        if let Some(prev) = &previous
            && prev != window
        {
            prev.set_activated_state(false);
        }
        window.set_activated_state(true);
        {
            let serial = self.hecate.wm.next_focus_serial();
            let mut d = window.data();
            d.focus_serial = serial;
            d.urgent = false;
        }
        if raise {
            self.hecate.wm.raise(window);
        }
        if let Some(o) = self.hecate.wm.output_for_window(window).cloned() {
            self.hecate.wm.focused_output = Some(o);
        }
        self.set_keyboard_focus(Some(surface), SERIAL_COUNTER.next_serial());
        self.hecate.queue_redraw_all();
    }

    /// Focus a window from an activation request: switch to its workspace, unminimize.
    pub fn activate_window(&mut self, window: &Window) {
        // Launchers hand new apps an activation token, and apps use it before their first
        // buffer, while they have no workspace yet: switching to "its" workspace then showed an
        // empty screen. Do it once the window is placed instead.
        if self.hecate.wm.workspace_of(window).is_none() {
            window.data().activate_on_map = true;
            return;
        }
        if window.data().minimized {
            self.set_minimized(window, false);
        }
        let ws = window.data().workspace;
        if !self.hecate.wm.is_workspace_active(ws) {
            let output = self
                .hecate
                .wm
                .workspace(ws)
                .and_then(|w| w.output.clone())
                .and_then(|n| self.hecate.wm.output_by_name(&n).cloned())
                .or_else(|| self.hecate.wm.focused_output.clone());
            if let Some(o) = output {
                self.hecate.wm.activate_workspace(&o, ws);
            }
        }
        self.focus_window(window);
    }

    /// While locked, keep the keyboard on a lock surface: the focused output's, else any.
    /// A monitor that drops off while asleep takes its lock surface along; without this the
    /// keyboard went nowhere until that monitor came back.
    pub fn keep_lock_focus(&mut self) {
        if !self.hecate.wm.is_locked() {
            return;
        }
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let current = keyboard.current_focus();
        let wm = &self.hecate.wm;
        if current
            .as_ref()
            .is_some_and(|f| wm.lock_surfaces().any(|s| s.wl_surface() == f))
        {
            return;
        }
        let target = wm
            .focused_output
            .as_ref()
            .and_then(|o| wm.lock_surface(o))
            .or_else(|| wm.lock_surfaces().next())
            .map(|s| s.wl_surface().clone());
        if let Some(surface) = target {
            self.set_keyboard_focus(Some(surface), SERIAL_COUNTER.next_serial());
        }
    }

    /// While locked, the pointer goes to the lock surface under it, or to nothing. Run every
    /// loop iteration, so it is picked again when the lock comes on and when lock surfaces
    /// map or go, without waiting for the pointer to move: buttons, scrolls and gestures go to
    /// the pointer's focus, and a tap, a two-finger scroll or a click without motion went to
    /// the hidden window that was under it when the lock came on (R4 #15).
    pub fn keep_lock_pointer(&mut self) {
        if !self.hecate.wm.is_locked() {
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        // A grab while locked is a lock surface's own click: it keeps its focus until released.
        if pointer.is_grabbed() {
            return;
        }
        let pos = pointer.current_location();
        let under = self.contents_under(pos).surface;
        if pointer.current_focus().as_ref() == under.as_ref().map(|(s, _)| s) {
            return;
        }
        pointer.motion(
            self,
            under,
            &smithay::input::pointer::MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: smithay::backend::input::InputTime::now(),
            },
        );
        pointer.frame(self);
    }

    /// The lock came on: take every pointing device off what it was over (R4 #15). Fingers
    /// already down are cancelled, a pen in proximity leaves its surface, and the pointer is
    /// picked again (nothing, until a lock surface maps under it). Run after the grabs ended.
    pub fn lock_pointing_devices(&mut self) {
        use smithay::input::tablet::TabletSeatTrait;
        use smithay::input::tablet::tool::MotionEvent;
        let time = smithay::backend::input::InputTime::now();
        let points = std::mem::take(&mut self.hecate.touch_points);
        if let Some(touch) = self.hecate.seat.get_touch()
            && !points.is_empty()
        {
            // Each point gets an event without its frame, so the cancel ends the sequence: a
            // cancel after a frame is a no-op.
            for (slot, location) in points {
                let event = smithay::input::touch::MotionEvent { slot, location, time };
                touch.motion(self, None, &event);
            }
            touch.cancel(self);
        }
        for tool in self.hecate.seat.tablet_seat().get_tools().into_values() {
            let Some(location) = tool.current_location() else {
                continue;
            };
            tool.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
            let serial = SERIAL_COUNTER.next_serial();
            tool.motion(
                self,
                None,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            tool.frame(self, time);
        }
        self.keep_lock_pointer();
    }

    /// Locked: a click gives the keyboard to that monitor's lock surface.
    pub fn focus_lock_surface_at(&mut self, point: smithay::utils::Point<f64, smithay::utils::Logical>) {
        let Some(output) = self.hecate.wm.output_at(point).cloned() else {
            return;
        };
        let Some(surface) = self
            .hecate
            .wm
            .lock_surface(&output)
            .map(|s| s.wl_surface().clone())
        else {
            return;
        };
        self.hecate.wm.focused_output = Some(output);
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        if keyboard.current_focus().as_ref() != Some(&surface) {
            self.set_keyboard_focus(Some(surface), SERIAL_COUNTER.next_serial());
        }
    }

    /// Give focus to the topmost window on the focused output, or clear it.
    pub fn focus_topmost(&mut self) {
        if self.hecate.wm.is_locked() {
            return;
        }
        // Keep focus on an exclusive layer surface if there is one.
        if let Some(layer) = self.exclusive_layer_focus() {
            self.set_keyboard_focus(Some(layer), SERIAL_COUNTER.next_serial());
            return;
        }
        let output = self
            .hecate
            .wm
            .focused_output
            .clone()
            .or_else(|| self.hecate.wm.outputs().next().cloned());
        let top = output.and_then(|o| {
            let mru = self.hecate.wm.mru();
            let on_output = self.hecate.wm.windows_on_output(&o);
            mru.into_iter()
                .find(|w| on_output.contains(w) && !client_is_dying(w.toplevel_surface().wl_surface()))
        });
        match top {
            Some(w) => self.focus_window(&w),
            None => {
                if let Some(prev) = self.focused_window() {
                    prev.set_activated_state(false);
                }
                self.set_keyboard_focus(None, SERIAL_COUNTER.next_serial());
            }
        }
    }

    fn exclusive_layer_focus(
        &self,
    ) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
        use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer};
        let current = self.hecate.seat.get_keyboard().and_then(|k| k.current_focus());
        let mut first = None;
        for output in self.hecate.wm.outputs() {
            let map = smithay::desktop::layer_map_for_output(output);
            // A fullscreen window covers the Top layer, so it keeps the keyboard there.
            let layers: &[Layer] = if self.fullscreen_window_on(output).is_some() {
                &[Layer::Overlay]
            } else {
                &[Layer::Overlay, Layer::Top]
            };
            for &layer in layers {
                if let Some(l) = map.layers_on(layer).rev().find(|l| {
                    l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                        && crate::utils::is_mapped(l.wl_surface())
                        && !client_is_dying(l.wl_surface())
                }) {
                    // With one per output (the greeter's lock screen), the keyboard stays on
                    // the one it's on rather than jumping to the first output's.
                    if current.as_ref() == Some(l.wl_surface()) {
                        return Some(l.wl_surface().clone());
                    }
                    first.get_or_insert_with(|| l.wl_surface().clone());
                }
            }
        }
        first
    }

    // ------------------------------------------------------------ geometry

    /// The rect a maximized window occupies.
    pub fn maximized_rect(
        &self,
        output: &Output,
        how: Maximized,
        current: Option<Rectangle<i32, Logical>>,
    ) -> Rectangle<i32, Logical> {
        let area = Wm::usable_area(output, &self.hecate.config);
        let gap = self.hecate.config.general.gaps;
        let full = geometry::shrink(area, gap);
        // A frame kept on a maximized window takes its room from the window.
        let full = if self.hecate.config.border.keep_on_maximize {
            self.frame_extents().inside(full)
        } else {
            full
        };
        let cur = current.unwrap_or(full);
        match how {
            Maximized::Both | Maximized::No => full,
            Maximized::Horizontal => {
                Rectangle::new((full.loc.x, cur.loc.y).into(), (full.size.w, cur.size.h).into())
            }
            Maximized::Vertical => {
                Rectangle::new((cur.loc.x, full.loc.y).into(), (cur.size.w, full.size.h).into())
            }
        }
    }

    /// What a window's frame takes outside its geometry on each side: the border, and at
    /// the top the label's band when `border.label` is on.
    // shortcut: the configured frame, not each window's; one a rule gave another border
    // (or none) is laid out as if it had this one.
    pub fn frame_extents(&self) -> crate::render::border::Extents {
        crate::render::border::default_extents(&self.hecate.config)
    }

    /// Move and resize a window to a rect (geometry, border excluded).
    pub fn set_window_rect(&mut self, window: &Window, rect: Rectangle<i32, Logical>) {
        window.data().place(rect.loc);
        window.request_size(Some(rect.size));
        self.hecate.queue_redraw_all();
    }

    fn save_restore(&self, window: &Window) {
        let rect = self.hecate.wm.window_rect(window);
        let mut d = window.data();
        if d.restore.is_none() {
            d.restore = Some(rect);
        }
    }

    fn take_restore(&mut self, window: &Window) {
        let restore = window.data().restore.take();
        match restore.map(|r| self.in_view(r, window)) {
            Some(r) => self.set_window_rect(window, r),
            None => window.request_size(None),
        }
    }

    /// Where a window goes back to: `rect`, unless its output is gone since. Then it is kept on the
    /// output the window is on.
    fn in_view(&self, rect: Rectangle<i32, Logical>, window: &Window) -> Rectangle<i32, Logical> {
        let wm = &self.hecate.wm;
        if wm.outputs().any(|o| Wm::output_geometry(o).overlaps(rect)) {
            return rect;
        }
        let Some(output) = wm.output_for_window(window) else {
            return rect;
        };
        let room = super::takeover::room(output, &self.hecate.config);
        super::takeover::move_rect(rect, None, room)
    }

    fn set_tiled_states(window: &Window, tiled: bool) {
        window.toplevel_surface().with_pending_state(|s| {
            for st in [
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledRight,
                xdg_toplevel::State::TiledTop,
                xdg_toplevel::State::TiledBottom,
            ] {
                if tiled {
                    s.states.set(st);
                } else {
                    s.states.unset(st);
                }
            }
        });
    }

    pub fn set_maximized(&mut self, window: &Window, how: Maximized) {
        if let Some(output) = self.hecate.wm.output_for_window(window).cloned() {
            self.maximize_on(window, &output, how);
        }
    }

    /// [`set_maximized`](Self::set_maximized) on an output the window may not be on yet.
    pub(super) fn maximize_on(&mut self, window: &Window, output: &Output, how: Maximized) {
        let current = window.data().maximized;
        if current == how {
            return;
        }
        if how == Maximized::No {
            window.data().maximized = Maximized::No;
            window
                .toplevel_surface()
                .with_pending_state(|s| s.states.unset(xdg_toplevel::State::Maximized));
            Self::set_tiled_states(window, false);
            // Full screen stays, and so does the size for when that ends.
            if !window.data().fullscreen {
                self.take_restore(window);
            }
        } else {
            if window.data().fullscreen {
                return;
            }
            self.save_restore(window);
            let cur = window.data().restore;
            let rect = self.maximized_rect(output, how, cur);
            {
                let mut d = window.data();
                d.maximized = how;
                d.snapped = None;
            }
            window.toplevel_surface().with_pending_state(|s| {
                if how == Maximized::Both {
                    s.states.set(xdg_toplevel::State::Maximized);
                }
            });
            Self::set_tiled_states(window, how != Maximized::Both);
            self.set_window_rect(window, rect);
        }
    }

    pub fn set_fullscreen(&mut self, window: &Window, on: bool, output: Option<Output>) {
        let output = output.or_else(|| self.hecate.wm.output_for_window(window).cloned());
        let Some(output) = output else {
            return;
        };
        if window.data().fullscreen == on {
            return;
        }
        if on {
            self.save_restore(window);
            window.data().fullscreen = true;
            let geo = Wm::output_geometry(&output);
            window.toplevel_surface().with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Fullscreen);
                s.fullscreen_output = window
                    .toplevel_surface()
                    .wl_surface()
                    .client()
                    .and_then(|c| output.client_outputs(&c).next());
            });
            self.set_window_rect(window, geo);
            self.hecate.wm.raise(window);
        } else {
            window.data().fullscreen = false;
            window.toplevel_surface().with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Fullscreen);
                s.fullscreen_output = None;
            });
            let (maximized, snapped, cur) = {
                let d = window.data();
                (d.maximized, d.snapped, d.restore)
            };
            if maximized != Maximized::No {
                let rect = self.maximized_rect(&output, maximized, cur);
                self.set_window_rect(window, rect);
            } else if let Some(zone) = snapped {
                let rect = self.snapped_rect(&output, zone);
                self.set_window_rect(window, rect);
            } else {
                self.take_restore(window);
            }
        }
        self.hecate.wm.restack();
        self.refresh_idle_inhibit();
    }

    pub fn set_minimized(&mut self, window: &Window, on: bool) {
        let ws_id = window.data().workspace;
        if window.data().minimized == on {
            return;
        }
        window.data().minimized = on;
        if let Some(ws) = self.hecate.wm.workspace_mut(ws_id) {
            if on {
                ws.windows.retain(|w| w != window);
                ws.minimized.push(window.clone());
            } else {
                ws.minimized.retain(|w| w != window);
                ws.windows.push(window.clone());
            }
        }
        self.hecate.wm.restack();
        if on {
            window.set_activated_state(false);
            self.focus_topmost();
        } else {
            self.focus_window(window);
        }
        self.hecate.wm.workspaces_dirty = true;
        self.hecate.queue_redraw_all();
    }

    pub fn snap_to_edge(&mut self, window: &Window, edge: Edge) {
        let Some(output) = self.hecate.wm.output_for_window(window).cloned() else {
            return;
        };
        let zone = if edge == Edge::Top && self.hecate.config.snapping.top_maximize {
            Zone::WHOLE
        } else {
            edge.into()
        };
        self.snap_to_zone(window, &output, zone);
    }

    /// The rect a window snapped to `zone` takes. Its frame is part of what's snapped: it stays
    /// clear of the bar and of the other zones.
    pub(super) fn snapped_rect(&self, output: &Output, zone: Zone) -> Rectangle<i32, Logical> {
        let area = Wm::usable_area(output, &self.hecate.config);
        self.frame_extents()
            .inside(zone.rect(area, self.hecate.config.general.gaps))
    }

    pub(super) fn snap_on(&mut self, window: &Window, output: &Output, zone: Zone) {
        self.save_restore(window);
        {
            let mut d = window.data();
            d.snapped = Some(zone);
            d.maximized = Maximized::No;
        }
        window
            .toplevel_surface()
            .with_pending_state(|s| s.states.unset(xdg_toplevel::State::Maximized));
        Self::set_tiled_states(window, true);
        let rect = self.snapped_rect(output, zone);
        self.set_window_rect(window, rect);
    }

    pub fn unsnap(&mut self, window: &Window) {
        let (snapped, maximized) = {
            let d = window.data();
            (d.snapped.is_some(), d.maximized)
        };
        if maximized != Maximized::No {
            self.set_maximized(window, Maximized::No);
        } else if snapped {
            window.data().snapped = None;
            Self::set_tiled_states(window, false);
            if !window.data().fullscreen {
                self.take_restore(window);
            }
        }
    }

    /// Re-apply maximize/fullscreen/snap geometry after the usable area changed.
    pub fn on_usable_area_changed(&mut self, output: &Output) {
        let windows: Vec<Window> = self
            .hecate
            .wm
            .all_windows()
            .filter(|w| self.hecate.wm.output_for_window(w) == Some(output))
            .cloned()
            .collect();
        for w in windows {
            self.refit_window(&w, output);
        }
        self.hecate.queue_redraw(output);
    }

    /// Send a window to a workspace. When that is on another output, the window fits it.
    pub fn send_to_workspace(&mut self, window: &Window, id: u64) {
        let wm = &mut self.hecate.wm;
        let owner = |wm: &Wm, id| wm.workspace(id).and_then(|ws| ws.output.clone());
        let from = owner(wm, window.data().workspace);
        wm.move_window_to_workspace(window, id);
        let to = owner(wm, id).filter(|to| from.as_ref() != Some(to));
        if let Some(to) = to.and_then(|n| wm.output_by_name(&n)).cloned() {
            self.refit_window(window, &to);
        }
    }

    /// Fit a maximized, fullscreen or snapped window to `output` again, and give any window
    /// that output's bounds.
    pub fn refit_window(&mut self, w: &Window, output: &Output) {
        let area = Wm::usable_area(output, &self.hecate.config);
        let (fullscreen, maximized, snapped, restore) = {
            let d = w.data();
            (d.fullscreen, d.maximized, d.snapped, d.restore)
        };
        if fullscreen {
            let geo = Wm::output_geometry(output);
            self.set_window_rect(w, geo);
        } else if maximized != Maximized::No {
            let rect = self.maximized_rect(output, maximized, restore);
            self.set_window_rect(w, rect);
        } else if let Some(zone) = snapped {
            let rect = self.snapped_rect(output, zone);
            self.set_window_rect(w, rect);
        }
        w.toplevel_surface()
            .with_pending_state(|s| s.bounds = Some(area.size));
    }

    pub fn center_window(&mut self, window: &Window) {
        let Some(output) = self.hecate.wm.output_for_window(window).cloned() else {
            return;
        };
        let area = Wm::usable_area(&output, &self.hecate.config);
        let size = window.geometry().size;
        window.data().place(centered(area, size));
        self.hecate.queue_redraw_all();
    }

    pub fn cycle_preset(&mut self, window: &Window, horizontal: bool) {
        let Some(output) = self.hecate.wm.output_for_window(window).cloned() else {
            return;
        };
        let presets = if horizontal {
            self.hecate.config.sizing.width_presets.clone()
        } else {
            self.hecate.config.sizing.height_presets.clone()
        };
        if presets.is_empty() {
            return;
        }
        if window.data().maximized != Maximized::No {
            self.set_maximized(window, Maximized::No);
        }
        let area = Wm::usable_area(&output, &self.hecate.config);
        let gap = self.hecate.config.general.gaps;
        let next = {
            let mut d = window.data();
            let slot = if horizontal {
                &mut d.width_preset
            } else {
                &mut d.height_preset
            };
            let n = slot.map(|i| (i + 1) % presets.len()).unwrap_or(0);
            *slot = Some(n);
            n
        };
        let cur = self.hecate.wm.window_rect(window);
        let mut size = cur.size;
        if horizontal {
            size.w = ((area.size.w - 2 * gap) as f64 * presets[next]).round() as i32;
        } else {
            size.h = ((area.size.h - 2 * gap) as f64 * presets[next]).round() as i32;
        }
        let size = clamp_size(window, size);
        let mut loc = cur.loc;
        if horizontal {
            loc.x = area.loc.x + (area.size.w - size.w) / 2;
        } else {
            loc.y = area.loc.y + (area.size.h - size.h) / 2;
        }
        self.set_window_rect(window, Rectangle::new(loc, size));
    }

    pub fn start_interactive_move(&mut self, window: &Window, serial: Option<smithay::utils::Serial>) {
        crate::input::grabs::start_move(self, window, serial);
    }

    pub fn start_interactive_resize(
        &mut self,
        window: &Window,
        edge: ResizeEdge,
        serial: Option<smithay::utils::Serial>,
    ) {
        crate::input::grabs::start_resize(self, window, edge, serial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(app_id: Option<&str>, title: Option<&str>) -> WindowRule {
        WindowRule {
            matches: WindowMatch {
                app_id: app_id.map(String::from),
                title: title.map(String::from),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn facts<'a>(app_id: &'a str, title: &'a str) -> WindowFacts<'a> {
        WindowFacts {
            app_id,
            title,
            ..Default::default()
        }
    }

    #[test]
    fn matching() {
        let steam = rule(Some("steam_app_*"), None);
        assert!(rule_matches(&steam, facts("steam_app_1234", "x")));
        assert!(!rule_matches(&steam, facts("steam", "x")));
        let pip = rule(Some("zen-beta"), Some("Picture-in-Picture"));
        assert!(rule_matches(&pip, facts("zen-beta", "Picture-in-Picture")));
        assert!(!rule_matches(&pip, facts("zen-beta", "Mail")));
        assert!(rule_matches(&rule(None, None), facts("anything", "")));
    }

    #[test]
    fn matching_on_what_only_some_windows_have() {
        let with = |matches: WindowMatch| WindowRule {
            matches,
            ..Default::default()
        };
        let plain = facts("app", "");

        let tag = with(WindowMatch {
            tag: Some("over*".into()),
            ..Default::default()
        });
        assert!(!rule_matches(&tag, plain));
        assert!(!rule_matches(
            &tag,
            WindowFacts {
                tag: Some("main"),
                ..plain
            }
        ));
        assert!(rule_matches(
            &tag,
            WindowFacts {
                tag: Some("overlay"),
                ..plain
            }
        ));

        let any_flatpak = with(WindowMatch {
            sandbox_engine: Some("org.flatpak".into()),
            ..Default::default()
        });
        assert!(!rule_matches(&any_flatpak, plain));
        assert!(rule_matches(
            &any_flatpak,
            WindowFacts {
                sandbox_engine: Some("org.flatpak"),
                ..plain
            }
        ));

        for x11 in [true, false] {
            let r = with(WindowMatch {
                is_x11: Some(x11),
                ..Default::default()
            });
            assert_eq!(rule_matches(&r, plain), !x11);
            assert_eq!(
                rule_matches(
                    &r,
                    WindowFacts {
                        is_x11: true,
                        ..plain
                    }
                ),
                x11
            );
        }
    }
}
