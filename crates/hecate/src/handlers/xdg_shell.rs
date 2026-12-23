use smithay::desktop::{
    PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Window,
    WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
};
use smithay::input::pointer::Focus;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Rectangle, Serial};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::shell::xdg::dialog::XdgDialogHandler;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
};
use smithay::wayland::xdg_system_bell::XdgSystemBellHandler;
use smithay::wayland::xdg_toplevel_tag::XdgToplevelTagHandler;

use crate::state::State;
use crate::wm::window::ResizeEdge;
use crate::wm::{WindowExt, Wm};

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.hecate.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface);
        // Touch the data so the id is assigned in creation order.
        let _ = window.wid();
        self.hecate.wm.pending.push(window);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        let popup = PopupKind::Xdg(surface);
        self.unconstrain_popup(&popup);
        if let Err(err) = self.hecate.popups.track_popup(popup) {
            tracing::warn!("error tracking popup: {err}");
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&PopupKind::Xdg(surface.clone()));
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, serial: Serial) {
        let parent = surface.get_parent_surface();
        let popup = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&popup) else {
            return;
        };
        let refusal = self.popup_grab_refusal(popup.wl_surface());
        let seat = self.hecate.seat.clone();
        // A grab whose parent is not the topmost grabbing popup (a sibling, or a fresh popup on
        // the root while the old one waits to be destroyed) is `not_the_topmost_popup` to
        // smithay, which kills the client. hecate-shell's bar swaps hover windows that way.
        // End the old grab instead: the spec lets the compositor dismiss grabbing popups.
        if let Some(old) = self.hecate.popup_grab.as_mut()
            && !old.has_ended()
        {
            let top = old
                .current_grab()
                .and_then(|f| f.wl_surface().map(|s| s.into_owned()));
            if parent.is_some() && parent != top {
                tracing::debug!("a sibling popup grab ends the previous grab");
                old.ungrab(PopupUngrabStrategy::All);
                // End its pointer and keyboard grabs now: left in place, the keyboard one
                // swallows the new popup's set_focus, and replacing the pointer one later
                // unsets the new keyboard grab when both used the same serial.
                let pointer = seat.get_pointer().unwrap();
                if pointer.is_grabbed() {
                    pointer.unset_grab(
                        self,
                        smithay::utils::SERIAL_COUNTER.next_serial(),
                        smithay::backend::input::InputTime::now(),
                    );
                }
                let keyboard = seat.get_keyboard().unwrap();
                if keyboard.is_grabbed() {
                    keyboard.unset_grab(self);
                }
            }
        }
        let mut grab = match self.hecate.popups.grab_popup(root.clone(), popup, &seat, serial) {
            Ok(grab) => grab,
            Err(err) => {
                tracing::trace!("ignoring popup grab: {err:?}");
                return;
            }
        };
        if let Some(why) = refusal {
            tracing::debug!("refusing a popup grab: {why}");
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        let keyboard = seat.get_keyboard().unwrap();
        let pointer = seat.get_pointer().unwrap();
        let can_focus = self
            .hecate
            .wm
            .outputs()
            .find_map(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)
                    .map(|l| l.can_receive_keyboard_focus())
            })
            .unwrap_or(true);
        let kb_mismatch = keyboard.is_grabbed()
            && !(keyboard.has_grab(serial) || grab.previous_serial().is_none_or(|s| keyboard.has_grab(s)));
        let ptr_mismatch = pointer.is_grabbed()
            && !(pointer.has_grab(serial) || grab.previous_serial().is_none_or(|s| pointer.has_grab(s)));
        if (can_focus && kb_mismatch) || ptr_mismatch {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        if can_focus {
            self.set_keyboard_focus(grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        self.hecate.popup_grab = Some(grab);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.start_interactive_move(&window, Some(serial));
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.start_interactive_resize(&window, ResizeEdge::from(edges), Some(serial));
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.set_maximized(&window, crate::wm::Maximized::Both);
        } else {
            surface.with_pending_state(|s| s.states.set(xdg_toplevel::State::Maximized));
        }
        if surface.is_initial_configure_sent() {
            surface.send_pending_configure();
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.set_maximized(&window, crate::wm::Maximized::No);
        } else {
            surface.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Maximized));
        }
        if surface.is_initial_configure_sent() {
            surface.send_pending_configure();
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        let output = output.and_then(|o| smithay::output::Output::from_resource(&o));
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.set_fullscreen(&window, true, output);
        } else {
            surface.with_pending_state(|s| s.states.set(xdg_toplevel::State::Fullscreen));
        }
        if surface.is_initial_configure_sent() {
            surface.send_pending_configure();
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.set_fullscreen(&window, false, None);
        } else {
            surface.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Fullscreen);
                s.fullscreen_output = None;
            });
        }
        if surface.is_initial_configure_sent() {
            surface.send_pending_configure();
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.set_minimized(&window, true);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            let output = self.hecate.wm.output_for_window(&window).cloned();
            self.snapshot_closing_window(&window);
            self.hecate.wm.remove_window(&window);
            self.on_window_closed(&window);
            if let Some(o) = output {
                self.hecate.queue_redraw(&o);
            }
            self.focus_topmost();
        }
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.apply_window_rules(&window, false);
            self.on_window_changed(&window);
        }
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.recentre_on_parent(&window);
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.hecate.window_for_surface(surface.wl_surface()) {
            self.apply_window_rules(&window, false);
            self.on_window_changed(&window);
        }
    }
}

impl XdgToplevelTagHandler for State {
    fn set_tag(&mut self, toplevel: xdg_toplevel::XdgToplevel, _tag: String) {
        // Normally set before the window's first commit, which applies the rules anyway.
        let window = self
            .hecate
            .xdg_shell_state
            .get_toplevel(&toplevel)
            .and_then(|t| self.hecate.window_for_surface(t.wl_surface()));
        if let Some(window) = window {
            self.apply_window_rules(&window, false);
            self.on_window_changed(&window);
            self.hecate.queue_redraw_all();
        }
    }
}

/// Smithay keeps the hint (`XdgToplevelSurfaceRoleAttributes::dialog_hint`); nothing in hecate
/// acts on it yet.
impl XdgDialogHandler for State {}

impl XdgSystemBellHandler for State {
    /// The window that rang wants attention. The focused one has it already, and would stay
    /// urgent, since only getting the focus clears that. A bell without a surface names no
    /// window.
    fn ring(&mut self, surface: Option<WlSurface>) {
        let Some(window) =
            surface.and_then(|s| self.hecate.window_for_surface(&crate::utils::root_surface(&s)))
        else {
            return;
        };
        if self.focused_window().as_ref() == Some(&window)
            || window.data().rules.ignore_focus_requests
            || std::mem::replace(&mut window.data().urgent, true)
        {
            return;
        }
        self.hecate.queue_redraw_all();
    }
}

impl State {
    pub fn unconstrain_popup(&self, popup: &PopupKind) {
        let Ok(root) = find_popup_root_surface(popup) else {
            return;
        };
        if let Some(window) = self.hecate.window_for_surface(&root) {
            let output = self
                .hecate
                .wm
                .output_for_window(&window)
                .cloned()
                .or_else(|| self.hecate.wm.outputs().next().cloned());
            let Some(output) = output else {
                return;
            };
            // Target rect relative to the popup parent's geometry.
            let mut target = Wm::output_geometry(&output);
            target.loc -= window.data().loc;
            target.loc -= get_popup_toplevel_coords(popup);
            if let PopupKind::Xdg(p) = popup {
                p.with_pending_state(|state| {
                    state.geometry = state.positioner.get_unconstrained_geometry(target);
                });
            }
            return;
        }
        for output in self.hecate.wm.outputs() {
            let map = layer_map_for_output(output);
            let Some(layer) = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL) else {
                continue;
            };
            let Some(layer_geo) = map.layer_geometry(layer) else {
                return;
            };
            let out_geo = Wm::output_geometry(output);
            let mut target = Rectangle::from_size(out_geo.size);
            target.loc -= layer_geo.loc;
            target.loc -= get_popup_toplevel_coords(popup);
            if let PopupKind::Xdg(p) = popup {
                p.with_pending_state(|state| {
                    state.geometry = state.positioner.get_unconstrained_geometry(target);
                });
            }
            return;
        }
    }

    /// Why an `xdg_popup.grab` on `popup` is refused, if it is. A grab takes the keyboard, and
    /// smithay's `PopupKeyboardGrab` ignores every later `set_focus`, so it must never be
    /// granted where the keyboard belongs to someone else:
    /// - while the session is locked (nothing but a lock surface may have the keyboard);
    /// - while an exclusive-keyboard layer surface of another client has it (the polkit dialog);
    /// - to a client that has neither the keyboard nor the pointer. smithay keeps no record of
    ///   the input serials each client was sent, so this stands in for checking the grab's
    ///   serial: a menu opens from a click or a key, and either one gives its client a focus.
    pub(crate) fn popup_grab_refusal(
        &self,
        popup: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) -> Option<&'static str> {
        use smithay::reexports::wayland_server::Resource;
        if self.hecate.wm.is_locked() {
            return Some("the session is locked");
        }
        let Some(client) = popup.client() else {
            return Some("the client is gone");
        };
        let keyboard_client = self
            .hecate
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .and_then(|f| f.client());
        if self.keyboard_on_exclusive_layer() && keyboard_client.as_ref() != Some(&client) {
            return Some("an exclusive-keyboard layer surface of another client has the keyboard");
        }
        let pointer_client = self
            .hecate
            .seat
            .get_pointer()
            .and_then(|p| p.current_focus())
            .and_then(|f| f.client());
        if keyboard_client.as_ref() != Some(&client) && pointer_client.as_ref() != Some(&client) {
            return Some("the client has neither the keyboard nor the pointer");
        }
        None
    }

    /// End every keyboard and pointer grab and dismiss the popups of the grabs' roots, so the
    /// keyboard can move: a popup grab ignores `set_focus`. `keep` spares a grab whose root
    /// belongs to that client (an exclusive layer surface's own menu).
    pub(crate) fn end_grabs(&mut self, keep: Option<&smithay::reexports::wayland_server::Client>) {
        use smithay::reexports::wayland_server::Resource;
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let pointer = self.hecate.seat.get_pointer().unwrap();
        let kept = |root: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface| {
            keep.is_some_and(|c| root.client().as_ref() == Some(c))
        };
        let mut roots = Vec::new();
        if let Some(start) = keyboard.grab_start_data() {
            if start.focus.as_ref().is_some_and(kept) {
                return;
            }
            roots.extend(start.focus);
            keyboard.unset_grab(self);
        }
        if let Some(start) = pointer.grab_start_data()
            && !start.focus.as_ref().is_some_and(|(root, _)| kept(root))
        {
            roots.extend(start.focus.map(|(root, _)| root));
            pointer.unset_grab(
                self,
                smithay::utils::SERIAL_COUNTER.next_serial(),
                smithay::backend::input::InputTime::now(),
            );
        }
        for root in roots {
            self.dismiss_popups(&root);
        }
    }

    /// Dismiss all popups of a surface (used when it loses focus or closes).
    pub fn dismiss_popups(
        &mut self,
        root: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) {
        for (popup, _) in PopupManager::popups_for_surface(root) {
            let _ = PopupManager::dismiss_popup(root, &popup);
        }
    }
}
