//! Pointer locks and confinements (`zwp_pointer_constraints_v1`) against the `pointer_lock`
//! window rule, and the release that frees the pointer from a game's mouse-look until the
//! next click in its window.

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint};

use crate::config::PointerLock;
use crate::config::keys::KeyCombo;
use crate::state::State;
use smithay::desktop::Window;

use crate::wm::WindowExt;

/// What is going on with one surface's pointer constraint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConstraintStatus {
    pub locked: bool,
    pub confined: bool,
    /// Released with `release_pointer_lock`, waiting for a click in the window.
    pub released: bool,
}

impl State {
    /// The rule that applies to a surface: its window's, `allow` for layers and the unknown.
    pub fn pointer_lock_rule(&self, surface: &WlSurface) -> PointerLock {
        let root = crate::utils::root_surface(surface);
        self.hecate
            .window_for_surface(&root)
            .map(|w| w.data().rules.pointer_lock)
            .unwrap_or_default()
    }

    /// May a constraint on this surface be activated now: not denied by a window rule and not
    /// released until the next click.
    pub fn constraint_allowed(&self, surface: &WlSurface) -> bool {
        let root = crate::utils::root_surface(surface);
        self.pointer_lock_rule(&root) == PointerLock::Allow
            && self.hecate.pointer_lock_released.as_ref() != Some(&root)
    }

    /// Is a lock or confinement active on the surface that has the pointer.
    pub fn pointer_constraint_active(&self) -> bool {
        let Some(pointer) = self.hecate.seat.get_pointer() else {
            return false;
        };
        let Some(focus) = pointer.current_focus() else {
            return false;
        };
        with_pointer_constraint(&focus, &pointer, |c| c.is_some_and(|c| c.is_active()))
    }

    /// `gaming.release_pointer_lock`, parsed; `None` when empty or invalid.
    pub fn release_pointer_lock_combo(&self) -> Option<KeyCombo> {
        let keys = &self.hecate.config.gaming.release_pointer_lock;
        if keys.is_empty() {
            return None;
        }
        keys.parse().ok()
    }

    /// Release the active constraint of the surface that has the pointer until the next click
    /// in its window. Without one, a window that holds the pointer by warping it is stopped the
    /// same way. Returns whether there was anything to release.
    pub fn release_pointer_lock(&mut self) -> bool {
        let Some(pointer) = self.hecate.seat.get_pointer() else {
            return false;
        };
        let Some(focus) = pointer.current_focus() else {
            return false;
        };
        let released = with_pointer_constraint(&focus, &pointer, |c| match c {
            Some(c) if c.is_active() => {
                c.deactivate();
                true
            }
            _ => false,
        });
        let window = if released {
            Some(crate::utils::root_surface(&focus))
        } else {
            self.pointer_held_by_warps()
        };
        let Some(window) = window else {
            return false;
        };
        tracing::info!("pointer lock released until the next click");
        self.hecate.pointer_lock_released = Some(window);
        true
    }

    /// A button press over `surface`: a released lock there comes back. Returns whether one
    /// did: that click was for the lock, and a game would take it for a shot.
    pub(super) fn rearm_pointer_lock(&mut self, surface: Option<&WlSurface>) -> bool {
        let Some(released) = &self.hecate.pointer_lock_released else {
            return false;
        };
        if surface.map(crate::utils::root_surface).as_ref() != Some(released) {
            return false;
        }
        self.hecate.pointer_lock_released = None;
        self.maybe_activate_constraint();
        self.pointer_constraint_active()
    }

    /// A `deny` rule now applies to the window: turn off a constraint it already has.
    pub fn drop_pointer_constraint(&mut self, window: &Window) {
        let Some(pointer) = self.hecate.seat.get_pointer() else {
            return;
        };
        let Some(focus) = pointer.current_focus() else {
            return;
        };
        let root = crate::utils::root_surface(&focus);
        if &root != window.toplevel_surface().wl_surface() {
            return;
        }
        with_pointer_constraint(&focus, &pointer, |c| {
            if let Some(c) = c
                && c.is_active()
            {
                c.deactivate();
            }
        });
    }

    /// Lock state of a window's surface, for `msg gaming` and `msg rules`.
    pub fn constraint_status(&self, window: &Window) -> ConstraintStatus {
        let surface = window.toplevel_surface().wl_surface();
        let (locked, confined) = self
            .hecate
            .seat
            .get_pointer()
            .map(|p| {
                with_pointer_constraint(surface, &p, |c| match c.as_deref() {
                    Some(c @ PointerConstraint::Locked(_)) if c.is_active() => (true, false),
                    Some(c @ PointerConstraint::Confined(_)) if c.is_active() => (false, true),
                    _ => (false, false),
                })
            })
            .unwrap_or((false, false));
        ConstraintStatus {
            locked,
            confined,
            released: self.hecate.pointer_lock_released.as_ref() == Some(surface),
        }
    }
}
