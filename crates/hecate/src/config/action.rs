//! Actions shared by keybinds, mouse binds and IPC.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Something hecate can do. In the config, actions without arguments are bare
/// strings (`"close"`) and actions with arguments are single-key tables
/// (`{ workspace = 3 }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    // Session
    Exit,
    Reload,
    Spawn(Vec<String>),
    SpawnSh(String),
    /// Post a named `Signal` event on the IPC event stream, for a shell listening there
    /// (cheaper than spawning a process per key press, e.g. for Alt+Tab).
    Signal(String),
    /// The shell is up: fade out the login splash (`splash.enable`).
    SplashDone,
    /// Spawn the terminal from `general.terminal`, `$TERMINAL`, or the first of hecate-seance, foot, kitty, alacritty.
    Terminal,
    ToggleKeybinds,
    PowerOffOutputs,
    PowerOnOutputs,
    /// Count as user activity, as a key press would: idle timers start over and outputs
    /// turned off by `power_off_outputs` come back on. For input hecate doesn't see (the
    /// shell's pad service sends it at most once a second while a pad is used). It never
    /// unlocks anything.
    NotifyActivity,

    // Windows
    Close,
    /// Open or close the window overview.
    ToggleOverview,
    /// The Alt+Tab switcher: open it on the window used before the focused one, or move
    /// the selection on. Releasing the modifiers held when it opened switches.
    AltTabNext,
    /// Open it on the least recently used window, or move the selection back.
    AltTabPrev,
    /// Switch to the selected window.
    AltTabCommit,
    /// Close it and leave focus where it is.
    AltTabCancel,
    Kill,
    Focus,
    Raise,
    Lower,
    Minimize,
    ToggleMaximize,
    Maximize,
    Unmaximize,
    ToggleMaximizeHorizontal,
    ToggleMaximizeVertical,
    ToggleFullscreen,
    ToggleAlwaysOnTop,
    ToggleAlwaysOnBottom,
    ToggleOmnipresent,
    ToggleBorder,
    /// Tint the border until cleared or for `ms`: `{ border_tint = "gold" }`,
    /// `{ border_tint = { color = "love", ms = 3000 } }`, `{ border_tint = "none" }`.
    BorderTint(hecate_ipc::BorderTint),
    Center,
    CycleWidthPreset,
    CycleHeightPreset,
    ResetSize,
    ResizeRelative(ResizeRelative),
    MoveRelative(Delta),
    MoveTo(Position),
    ResizeTo(Size),
    SnapToEdge(Edge),
    Unsnap,
    /// The snap layouts picker for the window: open it, or put it away (`snapping.layouts`).
    SnapPicker,
    /// The window's menu, hanging from its label: open it, or put it away. A right click on the
    /// frame opens it at the pointer.
    WindowMenu,
    FocusDirection(Direction),
    FocusNext,
    FocusPrev,
    /// Interactive move (mouse binds).
    Move,
    /// Interactive resize (mouse binds).
    Resize,

    // Workspaces
    Workspace(WorkspaceRef),
    MoveToWorkspace(WorkspaceRef),
    MoveWorkspaceToOutput(OutputRef),
    ToggleShowDesktop,

    // Outputs
    FocusOutput(OutputRef),
    MoveToOutput(OutputRef),
    MoveCursor(Point),
    /// Release the pointer lock or confinement of the window under the pointer until the next
    /// click in it (also `gaming.release_pointer_lock`).
    ReleasePointerLock,

    // Input
    SwitchKeyboardLayout(LayoutRef),
    SetCursorTheme(CursorTheme),

    // Accessibility
    /// Turn the screen zoom on, at the level last used, or off.
    ToggleZoom,
    /// Zoom half a step closer, turning the zoom on.
    ZoomIn,
    /// Zoom half a step out; past the lowest level the zoom is off.
    ZoomOut,
    /// Zoom to this level (`{ zoom_to = 3.0 }`); 1 or less turns the zoom off.
    ZoomTo(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A workspace by 1-based index, name, or relative position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum WorkspaceRef {
    Index(u32),
    Named(String),
}

impl WorkspaceRef {
    pub fn is_next(&self) -> bool {
        matches!(self, WorkspaceRef::Named(n) if n == "next")
    }
    pub fn is_prev(&self) -> bool {
        matches!(self, WorkspaceRef::Named(n) if n == "prev")
    }
}

/// An output by direction (`left`, `right`, `up`, `down`), `next`/`prev`, or connector name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct OutputRef(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LayoutRef {
    Index(u32),
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResizeRelative {
    #[serde(default)]
    pub width: Option<Amount>,
    #[serde(default)]
    pub height: Option<Amount>,
}

/// A pixel amount (`40`) or a percentage of the output (`"10%"`, `"-10%"`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Amount {
    Pixels(i32),
    Percent(#[schemars(with = "String")] Percent),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Percent(pub f64);

impl Serialize for Percent {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{}%", self.0))
    }
}

impl<'de> Deserialize<'de> for Percent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let num = s.trim().strip_suffix('%').ok_or_else(|| {
            serde::de::Error::custom(format!("expected a percentage like \"10%\", got {s:?}"))
        })?;
        num.trim()
            .parse::<f64>()
            .map(Percent)
            .map_err(|_| serde::de::Error::custom(format!("invalid percentage {s:?}")))
    }
}

impl Amount {
    /// Resolve against a reference length (the usable output width or height).
    pub fn resolve(self, reference: i32) -> i32 {
        match self {
            Amount::Pixels(px) => px,
            Amount::Percent(Percent(p)) => (reference as f64 * p / 100.0).round() as i32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CursorTheme {
    pub name: String,
    #[serde(default = "default_cursor_size")]
    pub size: u32,
}

fn default_cursor_size() -> u32 {
    24
}

/// An action, or `"none"` for nothing: what a gesture or a screen corner does.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaybeAction(pub Option<Action>);

const NONE: &str = "none";

impl<'de> Deserialize<'de> for MaybeAction {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        if v == NONE {
            return Ok(MaybeAction(None));
        }
        serde_json::from_value(v)
            .map(|a| MaybeAction(Some(a)))
            .map_err(serde::de::Error::custom)
    }
}

impl Serialize for MaybeAction {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Some(a) => a.serialize(s),
            None => NONE.serialize(s),
        }
    }
}

impl JsonSchema for MaybeAction {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MaybeAction".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let action = generator.subschema_for::<Action>();
        schemars::json_schema!({
            "description": "An action, or \"none\" for nothing.",
            "anyOf": [{ "const": NONE }, action]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Wrap {
        a: Action,
    }

    fn parse(s: &str) -> Action {
        toml::from_str::<Wrap>(s).unwrap().a
    }

    #[test]
    fn bare_and_table_actions() {
        assert_eq!(parse(r#"a = "close""#), Action::Close);
        assert_eq!(parse(r#"a = "toggle_overview""#), Action::ToggleOverview);
        assert_eq!(
            parse(r#"a = { workspace = 3 }"#),
            Action::Workspace(WorkspaceRef::Index(3))
        );
        assert_eq!(
            parse(r#"a = { spawn = ["foot", "-e", "htop"] }"#),
            Action::Spawn(vec!["foot".into(), "-e".into(), "htop".into()])
        );
        assert_eq!(
            parse(r#"a = { focus_direction = "left" }"#),
            Action::FocusDirection(Direction::Left)
        );
        assert_eq!(
            parse(r#"a = { resize_relative = { width = "-10%" } }"#),
            Action::ResizeRelative(ResizeRelative {
                width: Some(Amount::Percent(Percent(-10.0))),
                height: None
            })
        );
    }

    #[test]
    fn amount_resolves() {
        assert_eq!(Amount::Percent(Percent(10.0)).resolve(1920), 192);
        assert_eq!(Amount::Pixels(-40).resolve(1920), -40);
    }
}
