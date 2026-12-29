//! The names of the shell's panels: what `hecate-shell panels` lists and what
//! `$HECATE_SHELL_PANELS` (demo runs and tests) takes. Every panel but `probe` and `greeter` is
//! on in a normal run.

/// One panel (or surface-less service target).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelName {
    pub name: &'static str,
    /// What it is, for `hecate-shell panels`.
    pub what: &'static str,
}

const fn p(name: &'static str, what: &'static str) -> PanelName {
    PanelName { name, what }
}

/// Every panel a normal run draws or answers for.
pub const PANELS: &[PanelName] = &[
    p("background", "desktop clock and widgets, wallpaper"),
    p("bar", "the bar"),
    p("lock", "the lock screen"),
    p("notify", "notification popups and the notification server"),
    p("osd", "volume and brightness on-screen display"),
    p("idle", "idle lock and sleep"),
    p("polkit", "the polkit agent's dialog"),
    p(
        "portal",
        "the portal's dialogs (access, open with, shortcuts, ...)",
    ),
    p("pairing", "the Bluetooth pairing agent's dialog"),
    p("session", "the session menu"),
    p(
        "restart",
        "asks to restart after an update was installed for the next start",
    ),
    p("altTab", "the Alt+Tab switcher"),
    p("share", "the screen-share picker"),
    p("quick", "the quick panel (sidebar)"),
    p("launcher", "the launcher"),
    p(
        "reliquary",
        "the clipboard history (Mod+V); it also runs the clipboard service",
    ),
    p(
        "devices",
        "removable drives: the mounted toast, the list and the LUKS passphrase dialog; it also runs the udisks service",
    ),
    p("claudeSessions", "Claude sessions and the permission bridge"),
    p("claudeAsk", "the Claude ask panel"),
    p("claudeFailToast", "the failed-command toast"),
    p("appleCards", "the Claude cards for the calendar and music"),
    p("media", "media controls"),
    p("eq", "the equalizer"),
    p(
        "lens",
        "Lens: record, who is capturing now, and the library of recordings and screenshots",
    ),
    p("region", "the region tools (screenshot, record, OCR, ...)"),
    p("settings", "the settings app"),
    p("updater", "the CakeOS updater"),
    p("screenTranslator", "the screen translator"),
    p(
        "padMenu",
        "the shell button, its chords and the shell menu over a game",
    ),
    p(
        "wallpapers",
        "the wallpaper picker, and the iCloud Photos album as wallpaper",
    ),
    p(
        "wisp",
        "Wisp's Game Mode overlay at rest: a corner of the screen, off until `wisp toggle`",
    ),
    p("padHome", "gamepad mode's controller home and games page"),
    p("padSquare", "gamepad mode's square menu (hold View + Menu)"),
    p(
        "osk",
        "the pad's on-screen keyboard for other programs (View+Menu+X)",
    ),
    p("keys", "the keybind cheat sheet (Mod+F1)"),
    p("privacy", "who uses the microphone and the camera, a service"),
    p(
        "schedule",
        "calendar reminders and alarms: the scheduler and the ringing window",
    ),
    p("health", "disk, drive, crash and sign-in notices, a service"),
    p("sunset", "night light by sunset, a service"),
];

/// Parts with no place in a normal run, or no surface.
pub const OTHER: &[PanelName] = &[
    p(
        "probe",
        "a label per output, to check the core (HECATE_SHELL_PANELS=probe)",
    ),
    p("mpris", "the `mpris` IPC target, a service"),
    p("audio", "the `audio` IPC target (the volume keys), a service"),
    p(
        "brightness",
        "the `brightness` IPC target and shortcuts, a service",
    ),
    p(
        "recorder",
        "the `recorder` IPC target and shortcuts: Memento, recordings and the replay buffer, a service",
    ),
    p(
        "apple",
        "the `airpods`, `icloudDrive` and `cider` IPC targets, a service",
    ),
    p(
        "reopen",
        "opens the apps of the last session again, at start, a service",
    ),
    p(
        "greeterSync",
        "runs `hecate-greetd sync` at start and when what it reads changes, a service",
    ),
    p(
        "gamepad",
        "the gamepad service (pads, who holds them, gamepad mode) and its `gamepad` IPC target",
    ),
    p(
        "greeter",
        "hecate-greetd's login screen (`hecate-shell greeter` runs it alone)",
    ),
];

/// Panels a normal run leaves off: the greeter has a command of its own, and the probe is a
/// debugging aid.
pub fn off_by_default(name: &str) -> bool {
    matches!(name, "probe" | "greeter") || off_by_env(name)
}

/// `$HECATE_SHELL_PANELS_OFF`, comma-separated: panels a normal run leaves out. The Home Manager
/// module sets it while `shell.portalServices.enable` is off, so an update that brings new
/// panels changes nothing until they are asked for.
pub const OFF_ENV: &str = "HECATE_SHELL_PANELS_OFF";

fn off_by_env(name: &str) -> bool {
    std::env::var(OFF_ENV).is_ok_and(|v| v.split(',').any(|n| n.trim() == name))
}

/// The panels a `$HECATE_SHELL_PANELS` list names. Never the greeter: it is a login screen, and
/// in somebody's session nobody can log in on it (`hecate-shell greeter` runs it).
pub fn listed(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| {
            if *s == "greeter" {
                tracing::warn!("the greeter only runs as `hecate-shell greeter`, left out");
            }
            *s != "greeter"
        })
        .map(str::to_owned)
        .collect()
}

pub fn known(name: &str) -> bool {
    PANELS.iter().chain(OTHER).any(|p| p.name == name)
}
