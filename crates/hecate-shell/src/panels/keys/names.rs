//! What every action is called and which group it is listed in, for the keybinds page and the
//! cheat sheet. One table: a test fails for an action of hecate's or a default bind
//! that has no line here.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

use super::binds::What;

/// The groups, in the order the page lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Windows,
    Spaces,
    Shell,
    Capture,
    Session,
    Sound,
    Yours,
    Apps,
}

impl Group {
    pub const ALL: [Group; 8] = [
        Group::Windows,
        Group::Spaces,
        Group::Shell,
        Group::Capture,
        Group::Session,
        Group::Sound,
        Group::Yours,
        Group::Apps,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Group::Windows => "windows",
            Group::Spaces => "spaces",
            Group::Shell => "shell",
            Group::Capture => "capture",
            Group::Session => "session",
            Group::Sound => "sound",
            Group::Yours => "yours",
            Group::Apps => "apps",
        }
    }
}

/// An action by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub what: What,
    /// The bind's value in the config.
    pub value: Value,
    pub name: &'static str,
    pub group: Group,
}

/// An action as the config writes it, in JSON.
type Line = (&'static str, &'static str);

const WINDOWS: &[Line] = &[
    (r#""close""#, "close"),
    (r#""kill""#, "kill its program"),
    (r#""toggle_overview""#, "overview"),
    (r#""toggle_maximize""#, "maximize"),
    (r#""toggle_maximize_horizontal""#, "maximize in width"),
    (r#""toggle_maximize_vertical""#, "maximize in height"),
    (r#""toggle_fullscreen""#, "fullscreen"),
    (r#""minimize""#, "minimize"),
    (r#""center""#, "centre"),
    (r#""cycle_width_preset""#, "next width"),
    (r#""cycle_height_preset""#, "next height"),
    (r#""reset_size""#, "back to its own size"),
    (r#"{"resize_relative":{"width":"-10%"}}"#, "narrower"),
    (r#"{"resize_relative":{"width":"10%"}}"#, "wider"),
    (r#"{"resize_relative":{"height":"-10%"}}"#, "lower"),
    (r#"{"resize_relative":{"height":"10%"}}"#, "taller"),
    (r#""toggle_omnipresent""#, "pin to every workspace"),
    (r#""toggle_always_on_top""#, "keep on top"),
    (r#""toggle_always_on_bottom""#, "keep at the bottom"),
    (r#""toggle_border""#, "show or hide its frame"),
    (r#""raise""#, "raise"),
    (r#""lower""#, "lower behind the others"),
    (r#"{"focus_direction":"left"}"#, "focus to the left"),
    (r#"{"focus_direction":"right"}"#, "focus to the right"),
    (r#"{"focus_direction":"up"}"#, "focus above"),
    (r#"{"focus_direction":"down"}"#, "focus below"),
    (r#""focus_next""#, "focus the next"),
    (r#""focus_prev""#, "focus the previous"),
    (r#"{"snap_to_edge":"left"}"#, "snap to the left half"),
    (r#"{"snap_to_edge":"right"}"#, "snap to the right half"),
    (r#"{"snap_to_edge":"top"}"#, "snap to the top half"),
    (r#"{"snap_to_edge":"bottom"}"#, "snap to the bottom half"),
    (r#"{"snap_to_edge":"top_left"}"#, "snap to the top left"),
    (r#"{"snap_to_edge":"top_right"}"#, "snap to the top right"),
    (r#"{"snap_to_edge":"bottom_left"}"#, "snap to the bottom left"),
    (r#"{"snap_to_edge":"bottom_right"}"#, "snap to the bottom right"),
    (r#""snap_picker""#, "snap layouts"),
    (r#""window_menu""#, "the window's menu"),
    (r#""unsnap""#, "unsnap"),
    (r#"{"focus_output":"left"}"#, "focus the screen to the left"),
    (r#"{"focus_output":"right"}"#, "focus the screen to the right"),
    (r#"{"focus_output":"up"}"#, "focus the screen above"),
    (r#"{"focus_output":"down"}"#, "focus the screen below"),
    (r#"{"move_to_output":"left"}"#, "move to the screen to the left"),
    (r#"{"move_to_output":"right"}"#, "move to the screen to the right"),
    (r#"{"move_to_output":"up"}"#, "move to the screen above"),
    (r#"{"move_to_output":"down"}"#, "move to the screen below"),
    (r#""alt_tab_next""#, "switch window"),
    (r#""alt_tab_prev""#, "switch window, backwards"),
    (r#"{"signal":"alt-tab-next"}"#, "switch window"),
    (r#"{"signal":"alt-tab-prev"}"#, "switch window, backwards"),
    (r#"{"signal":"alt-tab-cancel"}"#, "leave the window switcher"),
    (r#""toggle_show_desktop""#, "show the desktop"),
    (r#"{"border_tint":"gold"}"#, "tint its frame gold"),
    (r#"{"border_tint":"love"}"#, "tint its frame love"),
    (r#"{"border_tint":"foam"}"#, "tint its frame foam"),
    (r#"{"border_tint":"none"}"#, "take its tint away"),
];

const SPACES: &[Line] = &[
    (r#"{"workspace":1}"#, "go to workspace 1"),
    (r#"{"workspace":2}"#, "go to workspace 2"),
    (r#"{"workspace":3}"#, "go to workspace 3"),
    (r#"{"workspace":4}"#, "go to workspace 4"),
    (r#"{"workspace":5}"#, "go to workspace 5"),
    (r#"{"workspace":6}"#, "go to workspace 6"),
    (r#"{"workspace":7}"#, "go to workspace 7"),
    (r#"{"workspace":8}"#, "go to workspace 8"),
    (r#"{"workspace":9}"#, "go to workspace 9"),
    (r#"{"workspace":10}"#, "go to workspace 10"),
    (r#"{"workspace":"next"}"#, "next workspace"),
    (r#"{"workspace":"prev"}"#, "previous workspace"),
    (r#"{"move_to_workspace":1}"#, "move the window to workspace 1"),
    (r#"{"move_to_workspace":2}"#, "move the window to workspace 2"),
    (r#"{"move_to_workspace":3}"#, "move the window to workspace 3"),
    (r#"{"move_to_workspace":4}"#, "move the window to workspace 4"),
    (r#"{"move_to_workspace":5}"#, "move the window to workspace 5"),
    (r#"{"move_to_workspace":6}"#, "move the window to workspace 6"),
    (r#"{"move_to_workspace":7}"#, "move the window to workspace 7"),
    (r#"{"move_to_workspace":8}"#, "move the window to workspace 8"),
    (r#"{"move_to_workspace":9}"#, "move the window to workspace 9"),
    (r#"{"move_to_workspace":10}"#, "move the window to workspace 10"),
    (
        r#"{"move_to_workspace":"next"}"#,
        "take the window to the next one",
    ),
    (
        r#"{"move_to_workspace":"prev"}"#,
        "take the window to the previous one",
    ),
    (
        r#"{"move_workspace_to_output":"next"}"#,
        "move it to the next screen",
    ),
    (
        r#"{"move_workspace_to_output":"prev"}"#,
        "move it to the previous screen",
    ),
];

const SESSION: &[Line] = &[
    (r#""terminal""#, "terminal"),
    (r#"{"spawn":["hecate-shell","msg","lock","activate"]}"#, "lock"),
    (r#"{"spawn":["loginctl","lock-session"]}"#, "lock (loginctl)"),
    (r#"{"spawn":["systemctl","suspend"]}"#, "sleep"),
    (r#""exit""#, "leave hecate"),
    (r#"{"signal":"power-button"}"#, "the power button"),
    (r#""reload""#, "read the config again"),
    (r#""toggle_keybinds""#, "keybinds on or off"),
    (r#""release_pointer_lock""#, "let go of the pointer"),
    (r#""power_off_outputs""#, "screens off"),
    (r#""power_on_outputs""#, "screens on"),
    (r#""toggle_zoom""#, "screen zoom on or off"),
    (r#""zoom_in""#, "zoom in"),
    (r#""zoom_out""#, "zoom out"),
    (r#"{"switch_keyboard_layout":"next"}"#, "next keyboard layout"),
    (r#"{"switch_keyboard_layout":"prev"}"#, "previous keyboard layout"),
    (
        r#"{"spawn":["systemctl","--user","restart","hecate-shell"]}"#,
        "restart the shell",
    ),
    (r#"{"spawn":["brightnessctl","set","+10%"]}"#, "brighter"),
    (r#"{"spawn":["brightnessctl","set","10%-"]}"#, "darker"),
];

const SOUND: &[Line] = &[
    (r#"{"spawn":["playerctl","play-pause"]}"#, "play or pause"),
    (r#"{"spawn":["playerctl","next"]}"#, "next track"),
    (r#"{"spawn":["playerctl","previous"]}"#, "previous track"),
    (
        r#"{"spawn":["wpctl","set-volume","@DEFAULT_AUDIO_SINK@","5%+","-l","1.5"]}"#,
        "louder",
    ),
    (
        r#"{"spawn":["wpctl","set-volume","@DEFAULT_AUDIO_SINK@","5%-"]}"#,
        "quieter",
    ),
    (
        r#"{"spawn":["wpctl","set-mute","@DEFAULT_AUDIO_SINK@","toggle"]}"#,
        "mute",
    ),
    (
        r#"{"spawn_sh":"wpctl set-mute @DEFAULT_AUDIO_SOURCE@ ${HECATE_LOCKED:-toggle}"}"#,
        "mute the microphone",
    ),
];

/// The shell's shortcuts (`hecate-shell msg shortcut trigger <name>`). One named after its
/// panel needs no line: its own words say what it is ([`super::binds::words`]).
pub const SHORTCUTS: &[(&str, &str, Group)] = &[
    ("searchToggle", "launcher", Group::Shell),
    ("sidebarRightToggle", "quick panel", Group::Shell),
    ("notificationReply", "reply to a notification", Group::Shell),
    ("mediaControlsToggle", "media", Group::Shell),
    ("overviewClipboardToggle", "clipboard", Group::Shell),
    ("overviewEmojiToggle", "emoji", Group::Shell),
    ("tailscaleToggle", "tailscale", Group::Shell),
    ("barToggle", "hide or show the bar", Group::Shell),
    ("keysToggle", "keys (the cheat sheet)", Group::Shell),
    ("devicesToggle", "drives and devices", Group::Shell),
    ("wallpaperSelectorToggle", "wallpapers", Group::Shell),
    ("wallpaperSelectorRandom", "another wallpaper", Group::Shell),
    ("padHome", "gamepad home", Group::Shell),
    ("workspaceNumber", "show the workspace numbers", Group::Spaces),
    ("regionScreenshot", "region screenshot", Group::Capture),
    ("padCapture", "screenshot of the screen", Group::Capture),
    ("regionRecord", "record a region", Group::Capture),
    (
        "regionRecordWithSound",
        "record a region with sound",
        Group::Capture,
    ),
    ("recorderToggle", "start or stop recording", Group::Capture),
    ("recorderPause", "pause the recording", Group::Capture),
    ("recorderSave", "save the last moments", Group::Capture),
    ("regionOcr", "read text from a region", Group::Capture),
    ("regionTranslate", "translate a region", Group::Capture),
    ("screenTranslate", "translate the screen", Group::Capture),
    ("regionSearch", "search the web for a region", Group::Capture),
    ("regionAsk", "ask about a region", Group::Capture),
    ("regionPick", "pick a colour", Group::Capture),
    ("settingsToggle", "settings", Group::Session),
    ("sessionToggle", "session menu", Group::Session),
    ("lock", "lock", Group::Session),
];

/// Actions that are listed nowhere: the pieces of a switcher that its own keys drive, and
/// what only makes sense with arguments or for a program.
#[cfg(test)]
pub const UNLISTED: &[&str] = &[
    "spawn",
    "spawn_sh",
    "signal",
    "splash_done",
    "notify_activity",
    "alt_tab_commit",
    "alt_tab_cancel",
    "focus",
    "maximize",
    "unmaximize",
    "move",
    "resize",
    "move_relative",
    "move_to",
    "resize_to",
    "move_cursor",
    "set_cursor_theme",
    "zoom_to",
];

/// The value that runs one of the shell's shortcuts.
pub fn shortcut_value(name: &str) -> Value {
    serde_json::json!({ "spawn": ["hecate-shell", "msg", "shortcut", "trigger", name] })
}

/// Every action with a name, in the table's order.
pub fn all() -> &'static [Named] {
    static ALL: LazyLock<Vec<Named>> = LazyLock::new(|| {
        let lines = [
            (Group::Windows, WINDOWS),
            (Group::Spaces, SPACES),
            (Group::Session, SESSION),
            (Group::Sound, SOUND),
        ];
        let actions = lines.into_iter().flat_map(|(group, lines)| {
            lines.iter().map(move |(json, name)| {
                let value: Value = serde_json::from_str(json).expect("the table is JSON");
                (value, *name, group)
            })
        });
        let shortcuts = SHORTCUTS
            .iter()
            .map(|(id, name, group)| (shortcut_value(id), *name, *group));
        actions
            .chain(shortcuts)
            .map(|(value, name, group)| Named {
                what: What::of(&value),
                value,
                name,
                group,
            })
            .collect()
    });
    &ALL
}

/// The table's line for an action, and where it stands in the table.
pub fn find(what: &What) -> Option<(usize, &'static Named)> {
    static INDEX: LazyLock<HashMap<&'static What, usize>> =
        LazyLock::new(|| all().iter().enumerate().map(|(i, n)| (&n.what, i)).collect());
    INDEX.get(what).map(|i| (*i, &all()[*i]))
}
