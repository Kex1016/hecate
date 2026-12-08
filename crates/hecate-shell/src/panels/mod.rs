//! The native panels. Each task that ports a panel adds it to [`all`]; the core switches it
//! on while its name is in `nativeShell.panels`.

use crate::core::panel::Erased;

pub mod common;
pub mod launcher;
pub mod polkit;
pub mod region;
pub mod session;
pub mod share;

/// Every native panel, switched on or off by the core.
pub fn all() -> Vec<Box<dyn Erased>> {
    use crate::services::targets::{BrightnessTarget, MprisTarget};
    vec![
        Box::new(crate::core::probe::Probe::default()),
        Box::new(MprisTarget::default()),
        Box::new(BrightnessTarget::default()),
        Box::new(launcher::Launcher::default()),
        Box::new(session::Session::default()),
        Box::new(polkit::Polkit::default()),
        Box::new(share::Share::default()),
        Box::new(region::Region::default()),
    ]
}
