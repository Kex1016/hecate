//! The native panels. Each task that ports a panel adds it to [`all`]; the core switches it
//! on while its name is in `nativeShell.panels`.

pub mod bar;
pub mod notify;
pub mod osd;

use crate::core::panel::Erased;

/// Every native panel, switched on or off by the core.
pub fn all() -> Vec<Box<dyn Erased>> {
    use crate::services::targets::{BrightnessTarget, MprisTarget};
    vec![
        Box::new(crate::core::probe::Probe::default()),
        Box::new(MprisTarget::default()),
        Box::new(BrightnessTarget::default()),
        Box::new(bar::Bar::default()),
        Box::new(osd::OsdPanel::default()),
        Box::new(notify::Notify::default()),
    ]
}
