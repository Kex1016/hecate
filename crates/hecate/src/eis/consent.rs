//! Consent surfaces: what a RemoteDesktop app's emulated input must not answer (X3 #3, David
//! 2026-12-13). A portal ask, the share picker, Satchel's file chooser, Bluetooth pairing, the
//! drives panel's LUKS passphrase and the question to restart after an update are the person at
//! the desk saying yes; a remote app with a remembered grant could otherwise say it for them.
//! Emulated key presses are dropped while one of these has the keyboard, and emulated clicks and
//! touches that land on one. Pointer motion and scrolling still go through, so the remote person
//! sees where things are, and polkit prompts still take remote keys (a remote admin typing a
//! password is a real use; the password guards it).
//! Releases are only passed on for presses that were, so nothing is left held anywhere.

use smithay::desktop::{WindowSurfaceType, layer_map_for_output};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point};

use crate::state::State;
use crate::wm::window::WindowExt as _;

/// hecate-shell's layers that ask the person something (`hecate-shell:<panel>`).
pub const LAYERS: [&str; 5] = [
    "hecate-shell:portal",
    "hecate-shell:share",
    "hecate-shell:pairing",
    "hecate-shell:devices",
    "hecate-shell:restart",
];

/// Windows that do: Satchel run as the FileChooser portal's dialog.
pub const APP_IDS: [&str; 1] = ["hecate-satchel-chooser"];

impl State {
    /// Whether `surface` (or the layer or window it belongs to) is a consent surface.
    pub(crate) fn is_consent_surface(&self, surface: &WlSurface) -> bool {
        let root = crate::utils::root_surface(surface);
        let layer = self.hecate.wm.outputs().find_map(|o| {
            layer_map_for_output(o)
                .layer_for_surface(&root, WindowSurfaceType::ALL)
                .map(|l| l.namespace().to_owned())
        });
        if let Some(ns) = layer {
            return LAYERS.contains(&ns.as_str());
        }
        self.hecate
            .window_for_surface(&root)
            .is_some_and(|w| APP_IDS.contains(&w.app_id().as_str()))
    }

    /// A consent surface has the keyboard.
    pub(crate) fn consent_has_keyboard(&self) -> bool {
        self.hecate
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| self.is_consent_surface(&f))
    }

    /// A consent surface is what a click or touch at `p` would land on.
    pub(crate) fn consent_under(&self, p: Point<f64, Logical>) -> bool {
        self.contents_under(p)
            .surface
            .is_some_and(|(s, _)| self.is_consent_surface(&s))
    }
}
