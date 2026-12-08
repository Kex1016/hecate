//! The names of the per-panel switch (`nativeShell.panels` in the config).
//!
//! Each name is one `PanelLoader` in the QML shell's `IllogicalImpulseFamily.qml`, which skips
//! it while the name is listed, and one native panel, which draws it while the name is listed.
//! A name with no native panel yet does nothing on the native side, so listing it too early
//! only hides that part of the QML shell.

/// One switchable part of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelName {
    pub name: &'static str,
    /// The QML component(s) its `PanelLoader` loads.
    pub qml: &'static str,
    /// The task in the native-shell plan that ports it.
    pub task: &'static str,
}

const fn p(name: &'static str, qml: &'static str, task: &'static str) -> PanelName {
    PanelName { name, qml, task }
}

/// Every name, in the QML family's load order.
pub const PANELS: &[PanelName] = &[
    p("background", "Background (desktop clock and widgets)", "N10"),
    p("bar", "Bar", "N6"),
    p("lock", "Lock", "N13"),
    p("notify", "NotificationPopup", "N6"),
    p("osd", "OnScreenDisplay", "N6"),
    p("idle", "HecateIdle", "N13"),
    p("polkit", "Polkit", "N7"),
    p("session", "SessionScreen", "N7"),
    p("altTab", "AltTab (moves into hecate)", "N8"),
    p("share", "SharePicker", "N7"),
    p("quick", "SidebarRight", "N9"),
    p("launcher", "Overview", "N7"),
    p("claudeSessions", "Sessions", "N11"),
    p("claudeAsk", "AskPanel", "N11"),
    p("appleCards", "AppleCardsPanel", "N11"),
    p("claudeFailToast", "FailToast", "N11"),
    p("media", "MediaControls", "N9"),
    p("eq", "EqualizerPopup", "N9"),
    p("region", "RegionSelector", "N7"),
    p("screenTranslator", "ScreenTranslator", "N7"),
    p("wallpaperSelector", "WallpaperSelector", "N10"),
    p("settings", "Settings", "N12"),
    p("updater", "CakeosUpdater", "N9"),
];

/// Native-only parts with no QML twin.
pub const NATIVE_ONLY: &[PanelName] = &[
    p("probe", "(none: a label per output, to check the core)", "N3"),
    p("mpris", "(MprisController's `mpris` target, a service)", "N4"),
    p(
        "brightness",
        "(Brightness' target and shortcuts, a service)",
        "N4",
    ),
    p(
        "greeter",
        "(hecate-greetd's login screen; `hecate-shell greeter` runs it alone)",
        "N14",
    ),
];

pub fn known(name: &str) -> bool {
    PANELS.iter().chain(NATIVE_ONLY).any(|p| p.name == name)
}
