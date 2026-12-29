//! The panels. Each is added to [`all`]; the core switches every one on (but the probe and the
//! greeter) when it starts.

pub mod bar;
pub mod claude;
pub mod notify;
pub mod osd;
pub mod osk;
pub mod pad;
pub mod quick;

use crate::core::panel::Erased;

pub mod alt_tab;
pub mod common;
pub mod devices;
pub mod distro_logo;
pub mod eq;
pub mod gamepad;
pub mod keys;
pub mod launcher;
pub mod lens;
pub mod lock;
pub mod media;
pub mod pairing;
pub mod polkit;
pub mod portal;
pub mod region;
pub mod reliquary;
pub mod restart;
pub mod session;
pub mod settings;
pub mod share;
pub mod translator;
pub mod updater;
pub mod wallpapers;
pub mod widgets;
pub mod windows;
pub mod wisp;

/// Every native panel, switched on or off by the core.
pub fn all() -> Vec<Box<dyn Erased>> {
    use crate::services::targets::{AudioTarget, BrightnessTarget, GreeterSyncTarget, MprisTarget};
    vec![
        Box::new(crate::core::probe::Probe::default()),
        Box::new(MprisTarget::default()),
        Box::new(BrightnessTarget::default()),
        Box::new(AudioTarget::default()),
        Box::new(GreeterSyncTarget::default()),
        Box::new(crate::services::recorder::target::RecorderTarget::default()),
        Box::new(crate::services::gamepad::target::GamepadTarget::default()),
        Box::new(crate::services::apple::targets::AppleTargets::default()),
        Box::new(bar::Bar::default()),
        Box::new(osd::OsdPanel::default()),
        Box::new(notify::Notify::default()),
        Box::new(launcher::Launcher::default()),
        Box::new(reliquary::Reliquary::default()),
        Box::new(lens::Lens::default()),
        Box::new(devices::Devices::default()),
        Box::new(session::Session::default()),
        Box::new(polkit::Polkit::default()),
        Box::new(portal::Portal::default()),
        Box::new(pairing::Pairing::default()),
        Box::new(restart::Restart::default()),
        Box::new(share::Share::default()),
        Box::new(region::Region::default()),
        Box::new(settings::Settings::default()),
        Box::new(alt_tab::AltTab::default()),
        Box::new(quick::Quick::default()),
        Box::new(media::Media::default()),
        Box::new(eq::Eq::default()),
        Box::new(updater::Updater::default()),
        Box::new(widgets::Widgets::default()),
        Box::new(wallpapers::Wallpapers::default()),
        Box::new(translator::Translator::default()),
        Box::new(claude::ClaudeSessions::default()),
        Box::new(claude::ClaudeAsk::default()),
        Box::new(claude::ClaudeFailToast::default()),
        Box::new(claude::AppleCards::default()),
        Box::new(lock::Lock::default()),
        Box::new(lock::idle::IdlePanel::default()),
        Box::new(lock::greeter::Greeter::default()),
        Box::new(gamepad::home::PadHome::default()),
        Box::new(gamepad::square::PadSquare::default()),
        Box::new(gamepad::menu::ShellMenu::default()),
        Box::new(osk::Osk::default()),
        Box::new(wisp::Wisp::default()),
        Box::new(keys::Keys::default()),
        Box::new(crate::services::privacy::Target::default()),
        Box::new(crate::services::schedule::Target::default()),
        Box::new(crate::services::health::Target::default()),
        Box::new(crate::services::sunset::Target::default()),
        Box::new(crate::services::reopen::Target::default()),
    ]
}
