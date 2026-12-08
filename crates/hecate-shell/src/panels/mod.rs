//! The native panels. Each task that ports a panel adds it to [`all`]; the core switches it
//! on while its name is in `nativeShell.panels`.

pub mod bar;
pub mod claude;
pub mod notify;
pub mod osd;

use crate::core::panel::Erased;

pub mod alt_tab;
pub mod common;
pub mod launcher;
pub mod polkit;
pub mod region;
pub mod session;
pub mod share;
pub mod widgets;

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
        Box::new(launcher::Launcher::default()),
        Box::new(session::Session::default()),
        Box::new(polkit::Polkit::default()),
        Box::new(share::Share::default()),
        Box::new(region::Region::default()),
        Box::new(alt_tab::AltTab::default()),
        Box::new(widgets::Widgets::default()),
        Box::new(claude::ClaudeSessions::default()),
        Box::new(claude::ClaudeAsk::default()),
        Box::new(claude::ClaudeFailToast::default()),
    ]
}
