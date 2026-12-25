//! IPC types shared between the hecate compositor and its clients.
//!
//! Transport: a Unix stream socket at `$HECATE_SOCKET`, newline-delimited JSON. Each request
//! line gets one reply line, `{"ok": ...}` or `{"error": "..."}`. After an `event_stream`
//! request the connection carries one event per line.
//!
//! Window, workspace and output payloads use the same field names as niri's IPC where the
//! concept exists, so shells with a niri backend need few changes.

mod slow_keys;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use slow_keys::slow_keys_delay;

/// IPC protocol version. Additive changes keep the number.
pub const VERSION: u32 = 1;

/// Environment variable holding the socket path.
pub const SOCKET_ENV: &str = "HECATE_SOCKET";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Version,
    /// Run an action (same syntax as binds), optionally on a selected window.
    Action {
        action: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Selector>,
    },
    Outputs,
    FocusedOutput,
    Workspaces,
    Windows,
    FocusedWindow,
    Window(Selector),
    Rules(Selector),
    Tree,
    Layers,
    KeyboardLayouts,
    CursorPosition,
    Binds,
    /// Every bind of every layer, the ones another layer wins over included
    /// (`Payload::BindLayers`): what a keybind editor needs to say what a key did before.
    /// With `without`, the binds as the config files on disk would have them if the include
    /// of that file name (`shell.toml`) weren't there.
    BindLayers {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        without: Option<String>,
    },
    /// Read the next key combination the person presses, for a keybind editor
    /// (`Payload::Chord`). Until the reply, no bind fires and no window gets the keys. The
    /// combination counts once every key is up again; keys held since before the request
    /// don't count, `Esc` alone cancels, and nothing is read for longer than 20 s. One
    /// connection at a time. Refused while the session is locked or another program's
    /// dialog has the keyboard to itself, and over as soon as either happens.
    Chord,
    Config,
    /// What is wrong with the config files, when hecate isn't using all of them
    /// (`Payload::ConfigError`): an include left out at the start, or a reload that failed.
    ConfigError,
    Reload,
    Validate {
        path: String,
    },
    Set {
        path: String,
        value: serde_json::Value,
    },
    Get {
        path: String,
    },
    Unset(Unset),
    Pick(PickKind),
    Identify {
        #[serde(default = "default_identify_ms")]
        ms: u32,
    },
    Clients,
    Protocols,
    Gaming,
    Frames {
        #[serde(default)]
        output: Option<String>,
    },
    Blobs(Blobs),
    OutputVirtual(OutputVirtual),
    LogLevel(String),
    EventStream,
    KeyStream,
    /// Switches the connection to a stream of `InputActivity` events: which kind of input
    /// device was used, never what was typed. At most one per source per 100 ms.
    InputActivityStream,
    /// Hide the pointer until it next moves (8 px), clicks, scrolls or a touch lands.
    /// The shell sends it on entering gamepad mode.
    HidePointer,
    /// Who is capturing the screen or a window now (`Payload::CaptureSessions`).
    CaptureSessions,
    /// End a capture: an ext-image-copy-capture session gets `stopped`, a wlr-screencopy
    /// client gets no more frames on that manager. An error for an unknown id.
    StopCapture {
        id: u64,
    },
    /// Shortcuts a client registers (the GlobalShortcuts portal): see [`Shortcuts`].
    Shortcuts(Shortcuts),
    /// The output state file (`$XDG_STATE_HOME/hecate/outputs.toml`) and its per-monitor-set
    /// profiles: see [`OutputProfiles`].
    OutputProfiles(OutputProfiles),
    /// Make `output` mirror `source` (show its picture instead of a desktop of its own), or
    /// with no `source` stop mirroring. A runtime override of `outputs.<output>.mirror` and
    /// `mirror_scaling`: `output_profiles save` keeps it, `unset` drops it. An error for an
    /// unknown output, an output mirroring itself or a loop of mirrors.
    Mirror {
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scaling: Option<MirrorScaling>,
    },
    /// Remote control for the RemoteDesktop and InputCapture portals (Crossroads): see
    /// [`Remote`].
    Remote(Remote),
    /// The windows that were open when the last session ended, for the shell to open their apps
    /// again (`Payload::LastSession`). hecate then puts those windows back where they were, for
    /// two minutes from its start. It answers once, and only within that time: later, or when
    /// the last session didn't live through it, the list is empty.
    LastSession,
}

/// A request about remote control: someone else's keyboard and pointer driving this desktop
/// (RemoteDesktop), or this desktop's keyboard and pointer handed to a program at a screen
/// edge (InputCapture).
///
/// A connection opens at most one **session** with `open`, after the person allowed it; the
/// session lives as long as that connection (Crossroads keeps one per portal session). Its
/// news comes on that connection only, as [`Event::Remote`] lines between the replies. The
/// input itself goes through hecate's EIS server (libei): `eis` on a **new** connection turns
/// that connection into an EI connection for the session once `{"ok": {}}` has been read, and
/// Crossroads hands it to the app (`ConnectToEIS`). Read that reply byte by byte: anything
/// read past its newline belongs to the EI protocol.
///
/// Nothing remote happens while the session is locked: emulated input is dropped and the EIS
/// devices are paused, an active capture ends and barriers don't fire. EIS input counts as
/// virtual input: it is activity for idle, but never wakes the outputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remote {
    /// Open this connection's session. `app` is who asked (shown in logs and `list`).
    /// Replies `{"session": <id>}`.
    Open { app: String, kind: RemoteKind },
    /// RemoteDesktop's `Notify*` methods, for apps that don't use EIS. No reply.
    Input(RemoteInput),
    /// Hand this connection to the EIS server for `session`: `{"ok": {}}`, then EI.
    Eis { session: u64 },
    /// InputCapture: replace the session's barriers. Each is checked against the outputs now:
    /// it must lie on the outer edge of the union of the outputs, inside one output.
    /// Setting barriers disables the session (the app calls `enable` again). Replies
    /// `{"failed": [barrier ids]}`.
    Barriers { barriers: Vec<Barrier> },
    /// InputCapture: let the barriers fire.
    Enable,
    /// InputCapture: barriers stop firing; an active capture ends (no `deactivated`).
    Disable,
    /// InputCapture: end the capture `activation_id` (any, when absent), the pointer put at
    /// `cursor` (global logical coordinates) when that is on an output.
    Release {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activation_id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<(f64, f64)>,
    },
    /// Every session: a list of [`RemoteSession`].
    List,
}

/// What a remote session may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteKind {
    /// RemoteDesktop: the app sends input (an EI sender), with these devices.
    Desktop {
        keyboard: bool,
        pointer: bool,
        touch: bool,
    },
    /// InputCapture: the app gets this desktop's input past a barrier (an EI receiver).
    Capture { keyboard: bool, pointer: bool },
}

/// An InputCapture pointer barrier, in global logical coordinates, as the portal gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Barrier {
    pub id: u32,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// RemoteDesktop's `Notify*` input. Keys are evdev codes; positions are in the named output's
/// logical coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteInput {
    PointerMotion {
        dx: f64,
        dy: f64,
    },
    PointerAbsolute {
        output: String,
        x: f64,
        y: f64,
    },
    Button {
        button: u32,
        pressed: bool,
    },
    /// Smooth scrolling; `finish` ends the scroll (a zero `axis_stop`).
    Axis {
        dx: f64,
        dy: f64,
        finish: bool,
    },
    /// Wheel clicks: axis 0 vertical, 1 horizontal.
    AxisDiscrete {
        axis: u32,
        steps: i32,
    },
    Key {
        key: u32,
        pressed: bool,
    },
    /// A keysym: pressed through the key that types it in the current layout (Shift added
    /// when it is on the second level). Unknown keysyms are dropped.
    Keysym {
        keysym: u32,
        pressed: bool,
    },
    TouchDown {
        output: String,
        slot: u32,
        x: f64,
        y: f64,
    },
    TouchMotion {
        output: String,
        slot: u32,
        x: f64,
        y: f64,
    },
    TouchUp {
        slot: u32,
    },
}

/// A session, as `remote list` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteSession {
    pub id: u64,
    pub app: String,
    pub kind: RemoteKind,
    /// Live EI connections.
    pub eis: usize,
    /// InputCapture: barriers set, enabled, the active capture.
    pub barriers: Vec<Barrier>,
    pub enabled: bool,
    pub active: Option<u32>,
}

/// What a remote session hears (on its own connection, as [`Event::Remote`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteEvent {
    /// InputCapture: the pointer crossed `barrier_id` at `(x, y)`; input goes to the app.
    Activated {
        activation_id: u32,
        barrier_id: u32,
        x: f64,
        y: f64,
    },
    /// InputCapture: the capture ended here (the release chord, the lock), pointer at `(x, y)`.
    Deactivated { activation_id: u32, x: f64, y: f64 },
    /// InputCapture: the barriers stopped firing. Not sent today: the lock only pauses them
    /// with the devices, and Crossroads sends the portal's `Disabled` with `ZonesChanged`.
    Disabled,
    /// The outputs changed: the zones the barriers were set against are gone.
    ZonesChanged,
    /// hecate ended the session: the person took the keyboard and pointer back.
    Closed { reason: String },
}

/// A request about client shortcuts.
///
/// A connection registers shortcuts under an `owner` (the portal uses its session handle),
/// each with an `id` and a key combo. While they are registered, that connection, and only
/// that one, gets a [`Event::Shortcut`] line when one is pressed and when it is released,
/// between its replies (a reply is always `{"ok": ...}` or `{"error": ...}`, any other line is
/// an event). Nothing else about the keyboard reaches it: not other keys, not what is typed,
/// and nothing at all while the session is locked or a dialog has the keyboard to itself.
/// The shortcuts go when the connection closes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shortcuts {
    /// Replace this connection's shortcuts for `owner` with these. Replies with a
    /// `ShortcutResult` per entry, in order: each is either bound or says why not; the
    /// others still bind.
    Register {
        owner: String,
        shortcuts: Vec<ShortcutRequest>,
    },
    /// Drop this connection's shortcuts for `owner`, or all of them.
    Unregister {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
    /// Every registered shortcut, of every connection: a list of `ClientShortcut`.
    List,
}

/// A shortcut a client asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutRequest {
    /// The client's name for it, sent back in `Shortcut` events.
    pub id: String,
    /// A key combo in the config's syntax: `Ctrl+Alt+P`, `Mod+F5`, `XF86AudioPlay`.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// What became of one `ShortcutRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutResult {
    pub id: String,
    /// The combo as hecate writes it, when it is bound.
    pub key: Option<String>,
    /// Why it isn't bound.
    pub error: Option<String>,
}

/// A registered shortcut, as `shortcuts list` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientShortcut {
    pub owner: String,
    pub id: String,
    pub key: String,
    pub description: Option<String>,
    /// The process that registered it, when known.
    pub pid: Option<i32>,
    /// A bind in the config took the combo after it was registered: the bind wins.
    #[serde(default)]
    pub shadowed: bool,
}

/// A request about the output state file.
///
/// The file keeps one **profile** per set of connected monitors (enabled or not), each monitor
/// named by `make model serial`, never by connector. When a set appears its profile is laid
/// over the config's `[outputs]` (which are only the defaults), and runtime overrides (`set`,
/// wlr-output-management) go over both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputProfiles {
    /// The file, the monitors connected now and every profile: an `OutputProfilesStatus`.
    Status,
    /// Keep the outputs as they are now (mode, position, scale, transform, VRR, enabled,
    /// focus at startup) as the profile of the monitors connected now, and drop the runtime
    /// `outputs.<name>` overrides of those monitors, which the profile now holds.
    Save,
    /// Forget a profile (the one of the monitors connected now by default) and drop the
    /// runtime overrides of those monitors: they go back to the config's values.
    Reset {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        monitors: Option<Vec<String>>,
    },
    /// Read the file again.
    Reload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputProfilesStatus {
    /// Where the profiles are kept; None when the file is turned off (`output_state.enable`).
    pub path: Option<String>,
    /// The monitors connected now, sorted: the key of their profile.
    pub monitors: Vec<String>,
    /// Connector name per monitor connected now.
    pub connectors: BTreeMap<String, String>,
    /// Whether the monitors connected now have a profile, and it is applied.
    pub active: bool,
    pub profiles: Vec<OutputProfile>,
    /// Why the file couldn't be read or written, if it couldn't.
    pub error: Option<String>,
}

/// One profile: the settings of each monitor of a set, by monitor (not connector).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputProfile {
    pub monitors: Vec<String>,
    /// Per monitor, the same table as `[outputs."<name>"]` in the config.
    pub outputs: BTreeMap<String, serde_json::Value>,
}

fn default_identify_ms() -> u32 {
    1500
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unset {
    All,
    Path(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickKind {
    Window,
    Layer,
    Output,
    Point,
    Color,
}

/// Which window a request is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selector {
    Focused,
    Pick,
    Id(u64),
    AppId(String),
    Title(String),
    Pid(i32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Reply {
    Ok(Payload),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Payload {
    Version(Version),
    Outputs(BTreeMap<String, Output>),
    Output(Option<Output>),
    Workspaces(Vec<Workspace>),
    Windows(Vec<Window>),
    Window(Option<Window>),
    WindowDetails(Box<WindowDetails>),
    Layers(Vec<Layer>),
    KeyboardLayouts(KeyboardLayouts),
    CursorPosition(CursorPosition),
    Binds(Vec<Bind>),
    Picked(Picked),
    Tree(Vec<TreeOutput>),
    Clients(Vec<ClientInfo>),
    Strings(Vec<String>),
    Gaming(Gaming),
    Frames(Vec<FrameStats>),
    CaptureSessions(Vec<CaptureSession>),
    BindLayers(BindLayers),
    Chord {
        chord: Chord,
    },
    ConfigError {
        /// None when the files in force are the ones on disk as last read.
        /// Has to be there: a missing one would make every other object this variant.
        #[serde(deserialize_with = "Option::deserialize")]
        config_error: Option<String>,
    },
    LastSession {
        last_session: Vec<LastWindow>,
        /// The commands of `autostart` in hecate's config, which start these apps anyway.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        autostart: Vec<Vec<String>>,
    },
    ShortcutResults(Vec<ShortcutResult>),
    Shortcuts(Vec<ClientShortcut>),
    OutputProfiles(OutputProfilesStatus),
    Value(serde_json::Value),
    Unit(Ack),
}

/// Empty success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Ack {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub compositor: String,
    pub ipc: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    /// Millihertz.
    pub refresh_rate: u32,
    pub is_preferred: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogicalOutput {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub transform: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    pub physical_size: Option<(u32, u32)>,
    pub modes: Vec<Mode>,
    pub current_mode: Option<usize>,
    pub vrr_supported: bool,
    pub vrr_enabled: bool,
    pub logical: Option<LogicalOutput>,
    // hecate additions
    pub is_focused: bool,
    pub usable_area: Option<Rect>,
    /// Set on virtual outputs only (`hecate msg output-virtual`).
    #[serde(rename = "virtual", default, skip_serializing_if = "Option::is_none")]
    pub virtual_info: Option<VirtualInfo>,
    /// Set when the output mirrors another: it shows that output's picture, has no
    /// `logical` area of its own and isn't a wl_output to clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<OutputMirror>,
}

/// What `Output` says about a virtual output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualInfo {
    /// Frame clock rate in millihertz.
    pub refresh_mhz: u32,
    /// Whether adding it moved the windows of the powered-off monitors onto it.
    pub took_over: bool,
    /// Milliseconds since a client last asked to capture it, if one ever did.
    #[serde(default)]
    pub captured_ms_ago: Option<u64>,
    /// Milliseconds since it was added.
    pub age_ms: u64,
}

/// A request about virtual outputs: outputs with no monitor behind them, drawn on a clock at
/// the client's rate, for streaming.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputVirtual {
    /// Add one, or change the mode of an existing one: the new `Output`.
    Add {
        name: String,
        width: u32,
        height: u32,
        /// Millihertz.
        refresh_mhz: u32,
    },
    /// Remove one, giving the windows back to their monitors. Without `if_exists` a missing
    /// name is an error.
    Remove {
        name: String,
        #[serde(default)]
        if_exists: bool,
    },
    /// The virtual outputs only: `Payload::Outputs`.
    List,
}

/// What a mirror output shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputMirror {
    /// The output whose picture it shows.
    pub source: String,
    pub scaling: MirrorScaling,
}

/// How a mirror fits its source's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorScaling {
    /// The whole picture, as large as it goes, with black bars where the shapes differ.
    #[default]
    Fit,
    /// The picture stretched to every edge.
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: u64,
    /// 1-based index within its group (all outputs in global scope, one output otherwise).
    pub idx: u8,
    pub name: Option<String>,
    pub output: Option<String>,
    pub is_urgent: bool,
    pub is_active: bool,
    pub is_focused: bool,
    pub active_window_id: Option<u64>,
    // hecate additions
    pub window_ids: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowLayout {
    pub window_size: (i32, i32),
    pub tile_size: (f64, f64),
    pub pos_in_scrolling_layout: Option<(usize, usize)>,
    pub tile_pos_in_workspace_view: Option<(f64, f64)>,
    pub window_offset_in_tile: (f64, f64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub id: u64,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub pid: Option<i32>,
    pub workspace_id: Option<u64>,
    pub is_focused: bool,
    pub is_floating: bool,
    pub is_urgent: bool,
    pub layout: WindowLayout,
    // hecate additions
    pub output: Option<String>,
    pub geometry: Rect,
    /// Position in the workspace stack, 0 = bottom.
    pub stacking: usize,
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub is_minimized: bool,
    pub always_on_top: bool,
    pub always_on_bottom: bool,
    pub omnipresent: bool,
    pub is_x11: bool,
    /// Grows each time the window gets focus: sort descending for most recently used first.
    #[serde(default)]
    pub focus_serial: u64,
    /// The `border_tint` set on it: `gold`, `love` or `foam` while it is the colour that name
    /// has in `border.tint`, else `#rrggbb`. None when its border has its usual colours.
    #[serde(default)]
    pub border_tint: Option<String>,
    /// Its window rule `skip_taskbar`: lists of windows leave it out.
    #[serde(default)]
    pub skip_taskbar: bool,
}

/// The `border_tint` action's argument: `{"border_tint": "gold"}`, or
/// `{"border_tint": {"color": "gold", "ms": 3000}}` to have it clear itself. The colour is
/// `gold`, `love`, `foam` (`border.tint`), any `#rrggbb`, or `none` to clear it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum BorderTint {
    Color(String),
    Timed(TimedTint),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TimedTint {
    pub color: String,
    /// Clear the tint again after this many milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

impl BorderTint {
    pub fn new(color: impl Into<String>, ms: Option<u64>) -> BorderTint {
        let color = color.into();
        match ms {
            None => BorderTint::Color(color),
            Some(ms) => BorderTint::Timed(TimedTint { color, ms: Some(ms) }),
        }
    }

    /// The colour, and how long it lasts.
    pub fn parts(&self) -> (&str, Option<u64>) {
        match self {
            BorderTint::Color(color) => (color, None),
            BorderTint::Timed(t) => (&t.color, t.ms),
        }
    }
}

impl<'de> Deserialize<'de> for BorderTint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Color(String),
            Timed(TimedTint),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Color(c)) => Ok(BorderTint::Color(c)),
            Ok(Raw::Timed(t)) => Ok(BorderTint::Timed(t)),
            Err(_) => Err(serde::de::Error::custom(
                "border_tint takes a colour name or { color, ms }",
            )),
        }
    }
}

/// Everything about one window (`hecate msg pick` / `window`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowDetails {
    pub window: Window,
    /// The tag the app gave the window (xdg-toplevel-tag), for window rules.
    #[serde(default)]
    pub tag: Option<String>,
    pub sandbox_engine: Option<String>,
    pub sandbox_app_id: Option<String>,
    pub decoration: String,
    pub inhibits_idle: bool,
    pub inhibits_shortcuts: bool,
    pub tearing_requested: bool,
    /// The `pointer_lock` window rule in force: `"allow"` or `"deny"`.
    #[serde(default)]
    pub pointer_lock: String,
    /// Its pointer lock was released (`release_pointer_lock`) until the next click in it.
    #[serde(default)]
    pub pointer_lock_released: bool,
    /// Buffers it committed over the last second: its frame rate (a game's, or gamescope's
    /// own). None before a second has passed since it was mapped.
    #[serde(default)]
    pub frame_rate: Option<f64>,
    /// Matched window rules: (index, the rule as JSON).
    pub matched_rules: Vec<(usize, serde_json::Value)>,
    /// A rule that would match this window, as TOML.
    pub suggested_rule_toml: String,
    /// The same rule as a Nix attrset.
    pub suggested_rule_nix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub namespace: String,
    pub layer: String,
    pub output: String,
    pub geometry: Rect,
    pub exclusive_zone: i32,
    pub keyboard_interactivity: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyboardLayouts {
    pub names: Vec<String>,
    pub current_idx: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CursorPosition {
    pub x: f64,
    pub y: f64,
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    pub key: String,
    /// "base", "shell", "config", or "client" for a shortcut a client registered (its action
    /// is `{"shortcut": {"owner": ..., "id": ...}}`).
    pub source: String,
    pub action: serde_json::Value,
    #[serde(default)]
    pub description: Option<String>,
}

/// The answer to `bind_layers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindLayers {
    /// What `Mod` stands for in this session: `Super`, or `Alt` when nested.
    pub mod_key: String,
    /// Keyboard binds: base, then shell, config and client (shortcuts apps registered).
    pub layers: Vec<LayerBind>,
    /// Mouse binds: base, then config.
    pub mouse: Vec<LayerBind>,
}

/// A bind in the layer that sets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerBind {
    pub key: String,
    /// As [`Bind::source`].
    pub source: String,
    /// As in the config; `"none"` takes the keys from the layers below.
    pub action: serde_json::Value,
    #[serde(default)]
    pub description: Option<String>,
    /// Its keys do this: no other bind has them.
    pub active: bool,
}

/// How a `chord` request ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chord {
    /// The keys, spelled as a bind's (`Mod+Shift+q`).
    Keys(String),
    /// `Esc`.
    Cancelled,
    /// Nothing was pressed for too long.
    TimedOut,
    /// The session locked, or something else took the keyboard.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Picked {
    Window(Box<WindowDetails>),
    Layer(Layer),
    Output(String),
    Point { x: f64, y: f64, output: Option<String> },
    Color { hex: String },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeOutput {
    pub name: String,
    pub layers: Vec<Layer>,
    pub workspaces: Vec<TreeWorkspace>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeWorkspace {
    pub workspace: Workspace,
    /// Bottom to top.
    pub windows: Vec<Window>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub pid: Option<i32>,
    pub executable: Option<String>,
    pub sandboxed: bool,
    pub sandbox_engine: Option<String>,
}

/// A window that was open when the last session ended (`last_session`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastWindow {
    pub app_id: String,
    /// The Flatpak app it belonged to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_app_id: Option<String>,
}

/// A live screen or window capture (`capture_sessions`), for the bar's capture dot and Lens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureSession {
    /// Stable for the session's life; `stop_capture` takes it.
    pub id: u64,
    pub protocol: CaptureProtocol,
    pub target: CaptureTarget,
    /// A cursor session: the pointer's position and image only, beside a frame session.
    #[serde(default)]
    pub cursor: bool,
    /// The client capturing (pid and executable; the shell filters itself out by pid).
    pub client: ClientInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureProtocol {
    /// A session: lives until the client or `stop_capture` ends it.
    ExtImageCopyCapture,
    /// Frame by frame: listed while its client copied a frame in the last two seconds.
    WlrScreencopy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTarget {
    Output {
        name: String,
    },
    /// Part of an output (wlr-screencopy's capture_output_region).
    Region {
        output: String,
    },
    Window {
        id: u64,
    },
    /// The window or output is gone; the session is about to stop.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gaming {
    pub outputs: Vec<GamingOutput>,
    pub windows: Vec<GamingWindow>,
    /// `gaming.release_pointer_lock`: the keys that release an active pointer lock, if any.
    #[serde(default)]
    pub release_pointer_lock: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamingOutput {
    pub name: String,
    pub refresh_hz: f64,
    pub vrr_supported: bool,
    pub vrr_enabled: bool,
    pub tearing_allowed: bool,
    pub direct_scanout: bool,
    pub direct_scanout_blocker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamingWindow {
    pub id: u64,
    pub app_id: Option<String>,
    pub content_type: Option<String>,
    pub tearing_requested: bool,
    pub pointer_locked: bool,
    pub pointer_confined: bool,
    /// The `pointer_lock` window rule in force: `"allow"` or `"deny"`.
    #[serde(default)]
    pub pointer_lock: String,
    /// Released (`release_pointer_lock`) until the next click in the window.
    #[serde(default)]
    pub pointer_lock_released: bool,
    pub fullscreen: bool,
    /// Buffers committed over the last second (see `WindowDetails::frame_rate`).
    #[serde(default)]
    pub frame_rate: Option<f64>,
}

/// Frame timing of an output over the last few seconds of rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameStats {
    pub output: String,
    pub refresh_hz: f64,
    /// Frames presented since the output appeared.
    pub frames: u64,
    /// Vblanks missed while rendering continuously.
    pub missed: u64,
    pub avg_render_ms: f64,
    pub max_render_ms: f64,
    /// Submit to presentation.
    pub avg_latency_ms: f64,
    pub avg_interval_ms: f64,
    pub fps: f64,
    /// Where the render time goes (DRM backend only): building the scene, drawing it
    /// (plane assignment and the GL render), and queueing the frame to KMS.
    #[serde(default)]
    pub avg_scene_ms: f64,
    #[serde(default)]
    pub avg_draw_ms: f64,
    #[serde(default)]
    pub avg_queue_ms: f64,
}

/// A request about the blob background (`background.blobs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blobs {
    /// Whether it is drawn, and whether it moves on each output: a `BlobsStatus`.
    Status,
    /// Draw it or not, whatever the config file says: the runtime override
    /// `background.blobs.enable`. A shell that draws a wallpaper turns it off.
    Enable(bool),
    /// Every output's simulation as it is now: a `BlobsState`.
    Export,
    /// Continue from exported simulations: outputs that have one take it over at once, the
    /// others when they appear.
    Import(BlobsState),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlobsStatus {
    pub enabled: bool,
    /// One frame that doesn't move (`background.blobs.still`).
    pub still: bool,
    /// The outputs it has been drawn on.
    pub outputs: Vec<BlobsOutputStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlobsOutputStatus {
    pub output: String,
    /// The grid, in cells.
    pub width: u32,
    pub height: u32,
    /// A cell's side in physical pixels.
    pub cell: u32,
    pub blobs: usize,
    pub moving: bool,
    /// Why it doesn't move: `off`, `still`, `animations_off`, `fullscreen` or `output_off`.
    pub paused: Option<String>,
}

/// The blob simulations of a compositor, to carry over to another one (the login screen's
/// to the session's), which then draws the next frame of the same picture.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BlobsState {
    pub outputs: Vec<BlobsOutput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlobsOutput {
    pub output: String,
    /// The grid the positions are on, in cells. On another grid they scale with it.
    pub width: u32,
    pub height: u32,
    /// Seconds simulated so far.
    pub time: f64,
    /// The random number generator's state: what enters next is the same too.
    pub seed: u64,
    pub blobs: Vec<Blob>,
}

/// A blob: centre, radius and velocity, in cells and cells per second.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Blob {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub vx: f32,
    pub vy: f32,
}

/// Events on an `event_stream` connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    WorkspacesChanged {
        workspaces: Vec<Workspace>,
    },
    WindowsChanged {
        windows: Vec<Window>,
    },
    OutputsChanged {
        outputs: BTreeMap<String, Output>,
    },
    KeyboardLayoutsChanged {
        keyboard_layouts: KeyboardLayouts,
    },
    WindowFocusChanged {
        id: Option<u64>,
    },
    WorkspaceActivated {
        id: u64,
        focused: bool,
    },
    OutputFocusChanged {
        output: Option<String>,
    },
    KeyboardLayoutSwitched {
        idx: u8,
    },
    /// The config was read again, or a runtime override (`set`, `unset`) changed what is in force.
    ConfigReloaded {
        failed: bool,
    },
    /// From the `signal` action.
    Signal {
        name: String,
    },
    /// The window overview (`toggle_overview`) opened or closed.
    OverviewChanged {
        open: bool,
    },
    /// The session lock (ext-session-lock) came on or went, whoever holds it. It comes on once
    /// the desktop is off every screen. Part of the full state a stream starts with. It stays on while a lock whose client died leaves the
    /// session locked.
    LockChanged {
        locked: bool,
    },
    /// Caps Lock went on or off. Part of the full state a stream starts with. Only the state:
    /// no key is reported.
    CapsLockChanged {
        on: bool,
    },
    /// The screen zoom or the modifiers sticky keys hold down changed. Part of the full state a
    /// stream starts with. While what is typed is private (the lock, a password prompt) no
    /// modifier is named.
    AccessibilityChanged(Accessibility),
    /// Input reached hecate, on an `input_activity_stream` connection only. Carries the kind
    /// of device and nothing else: no key codes, symbols, positions or targets.
    InputActivity {
        source: InputSource,
    },
    /// The capture sessions changed (one started, stopped, or changed target). Part of the
    /// full state a stream starts with.
    CaptureSessionsChanged {
        sessions: Vec<CaptureSession>,
    },
    /// A `chord` request started or stopped reading the keyboard. Part of the full state a
    /// stream starts with. `pid` is who asked, so a shell can say that keys go to a program.
    ChordChanged {
        waiting: bool,
        #[serde(default)]
        pid: Option<i32>,
    },
    /// A registered shortcut went down (`pressed`) or up, on the connection that registered
    /// it only. `time` is the key event's time in milliseconds (CLOCK_MONOTONIC).
    Shortcut {
        owner: String,
        id: String,
        pressed: bool,
        time: u64,
    },
    /// News of a remote session, on the connection that opened it only.
    Remote {
        session: u64,
        event: RemoteEvent,
    },
}

/// What the accessibility helpers are doing now, which the config alone doesn't say.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Accessibility {
    /// The screen is zoomed.
    pub zoomed: bool,
    /// How far in, or how far `toggle_zoom` would go.
    pub zoom_level: f64,
    pub modifiers: StickyModifiers,
    /// How long a key is held before it counts (slow keys). 0 when every press counts at once.
    #[serde(default)]
    pub slow_key_ms: u32,
}

/// Modifiers down with nobody holding them: `ctrl`, `shift`, `alt`, `super` or `altgr`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StickyModifiers {
    /// Down for the next key.
    pub latched: Vec<String>,
    /// Down until pressed again.
    pub locked: Vec<String>,
}

/// What kind of device an `InputActivity` event came from. Tablets and touchpad gestures
/// count as `Pointer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    Keyboard,
    Pointer,
    Touch,
}

/// One line on a `key_stream` connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub pressed: bool,
    pub keycode: u32,
    pub keysym: String,
    pub modifiers: Vec<String>,
    /// What to write in the config to bind this.
    pub bind: String,
    /// The bind that fired, if any.
    pub fired: Option<String>,
}

impl Reply {
    pub fn ok(payload: Payload) -> Reply {
        Reply::Ok(payload)
    }

    pub fn unit() -> Reply {
        Reply::Ok(Payload::Unit(Ack {}))
    }

    pub fn error(msg: impl Into<String>) -> Reply {
        Reply::Error(msg.into())
    }
}

/// Default socket path for a display.
pub fn socket_path(runtime_dir: &str, wayland_display: &str, pid: u32) -> String {
    format!("{runtime_dir}/hecate.{wayland_display}.{pid}.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_error_replies() {
        for config_error in [None, Some("left out shell.toml".to_owned())] {
            let reply = Reply::ok(Payload::ConfigError { config_error });
            let line = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), reply);
        }
        // and no other reply is taken for one
        let empty = serde_json::from_str::<Payload>("{}");
        assert!(!matches!(empty, Ok(Payload::ConfigError { .. })), "{empty:?}");
    }

    #[test]
    fn input_activity_shapes() {
        assert_eq!(
            serde_json::to_string(&Request::InputActivityStream).unwrap(),
            r#""input_activity_stream""#
        );
        assert_eq!(
            serde_json::to_string(&Request::HidePointer).unwrap(),
            r#""hide_pointer""#
        );
        let e = Event::InputActivity {
            source: InputSource::Keyboard,
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"InputActivity":{"source":"keyboard"}}"#
        );
    }

    #[test]
    fn mirror_shapes() {
        let r: Request =
            serde_json::from_str(r#"{"mirror":{"output":"HDMI-A-1","source":"DP-1","scaling":"stretch"}}"#)
                .unwrap();
        assert_eq!(
            r,
            Request::Mirror {
                output: "HDMI-A-1".into(),
                source: Some("DP-1".into()),
                scaling: Some(MirrorScaling::Stretch),
            }
        );
        let r: Request = serde_json::from_str(r#"{"mirror":{"output":"HDMI-A-1"}}"#).unwrap();
        assert_eq!(
            r,
            Request::Mirror {
                output: "HDMI-A-1".into(),
                source: None,
                scaling: None,
            }
        );
        let m = OutputMirror {
            source: "DP-1".into(),
            scaling: MirrorScaling::Fit,
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"source":"DP-1","scaling":"fit"}"#
        );
    }

    #[test]
    fn portal_glue_shapes() {
        let r: Request = serde_json::from_str(
            r#"{"shortcuts":{"register":{"owner":"s","shortcuts":[{"id":"ptt","key":"F13"}]}}}"#,
        )
        .unwrap();
        assert_eq!(
            r,
            Request::Shortcuts(Shortcuts::Register {
                owner: "s".into(),
                shortcuts: vec![ShortcutRequest {
                    id: "ptt".into(),
                    key: "F13".into(),
                    description: None,
                }],
            })
        );
        let r: Request = serde_json::from_str(r#"{"shortcuts":{"unregister":{}}}"#).unwrap();
        assert_eq!(r, Request::Shortcuts(Shortcuts::Unregister { owner: None }));
        let r: Request = serde_json::from_str(r#"{"shortcuts":"list"}"#).unwrap();
        assert_eq!(r, Request::Shortcuts(Shortcuts::List));
        let r: Request = serde_json::from_str(r#"{"output_profiles":"save"}"#).unwrap();
        assert_eq!(r, Request::OutputProfiles(OutputProfiles::Save));
        let r: Request = serde_json::from_str(r#"{"output_profiles":{"reset":{}}}"#).unwrap();
        assert_eq!(
            r,
            Request::OutputProfiles(OutputProfiles::Reset { monitors: None })
        );
        let e = Event::Shortcut {
            owner: "s".into(),
            id: "ptt".into(),
            pressed: true,
            time: 12,
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"Shortcut":{"owner":"s","id":"ptt","pressed":true,"time":12}}"#
        );
    }

    #[test]
    fn request_shapes() {
        assert_eq!(serde_json::to_string(&Request::Windows).unwrap(), r#""windows""#);
        let r: Request = serde_json::from_str(r#"{"action":{"action":"close"}}"#).unwrap();
        assert!(matches!(r, Request::Action { target: None, .. }));
        let r: Request = serde_json::from_str(r#"{"window":{"id":4}}"#).unwrap();
        assert_eq!(r, Request::Window(Selector::Id(4)));
        let r: Request = serde_json::from_str(r#"{"pick":"window"}"#).unwrap();
        assert_eq!(r, Request::Pick(PickKind::Window));
        let r: Request = serde_json::from_str(r#"{"identify":{}}"#).unwrap();
        assert_eq!(r, Request::Identify { ms: 1500 });
        let r: Request = serde_json::from_str(r#"{"blobs":{"enable":false}}"#).unwrap();
        assert_eq!(r, Request::Blobs(Blobs::Enable(false)));
        let r: Request = serde_json::from_str(r#"{"blobs":"export"}"#).unwrap();
        assert_eq!(r, Request::Blobs(Blobs::Export));
    }

    #[test]
    fn output_virtual_shapes() {
        let add = OutputVirtual::Add {
            name: "stream".into(),
            width: 2560,
            height: 1440,
            refresh_mhz: 119_880,
        };
        let json = serde_json::to_string(&Request::OutputVirtual(add.clone())).unwrap();
        assert_eq!(
            json,
            r#"{"output_virtual":{"add":{"name":"stream","width":2560,"height":1440,"refresh_mhz":119880}}}"#
        );
        assert_eq!(
            serde_json::from_str::<Request>(&json).unwrap(),
            Request::OutputVirtual(add)
        );

        let r: Request = serde_json::from_str(r#"{"output_virtual":{"remove":{"name":"stream"}}}"#).unwrap();
        assert_eq!(
            r,
            Request::OutputVirtual(OutputVirtual::Remove {
                name: "stream".into(),
                if_exists: false
            })
        );
        let rm = Request::OutputVirtual(OutputVirtual::Remove {
            name: "stream".into(),
            if_exists: true,
        });
        let back: Request = serde_json::from_str(&serde_json::to_string(&rm).unwrap()).unwrap();
        assert_eq!(back, rm);
        let r: Request = serde_json::from_str(r#"{"output_virtual":"list"}"#).unwrap();
        assert_eq!(r, Request::OutputVirtual(OutputVirtual::List));
    }

    #[test]
    fn output_virtual_info_is_additive() {
        let mut o = Output {
            name: "stream".into(),
            make: "hecate".into(),
            model: "virtual".into(),
            serial: None,
            physical_size: None,
            modes: vec![],
            current_mode: None,
            vrr_supported: false,
            vrr_enabled: false,
            logical: None,
            is_focused: false,
            usable_area: None,
            virtual_info: None,
            mirror: None,
        };
        // A physical output has no `virtual` key, and an old reply without it still parses.
        let json = serde_json::to_value(&o).unwrap();
        assert!(json.get("virtual").is_none());
        assert_eq!(serde_json::from_value::<Output>(json).unwrap(), o);
        o.virtual_info = Some(VirtualInfo {
            refresh_mhz: 119_880,
            took_over: true,
            captured_ms_ago: Some(8),
            age_ms: 1500,
        });
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json["virtual"]["refresh_mhz"], 119_880);
        assert_eq!(serde_json::from_value::<Output>(json).unwrap(), o);
        // `captured_ms_ago` may be left out.
        let v: VirtualInfo =
            serde_json::from_str(r#"{"refresh_mhz":60000,"took_over":false,"age_ms":3}"#).unwrap();
        assert_eq!(v.captured_ms_ago, None);
    }

    #[test]
    fn border_tint_shapes() {
        let t: BorderTint = serde_json::from_str(r#""gold""#).unwrap();
        assert_eq!(t, BorderTint::new("gold", None));
        let t: BorderTint = serde_json::from_str(r#"{"color":"love","ms":3000}"#).unwrap();
        assert_eq!(t.parts(), ("love", Some(3000)));
        let t: BorderTint = serde_json::from_str(r#"{"color":"foam"}"#).unwrap();
        assert_eq!(t.parts(), ("foam", None));
        let err = serde_json::from_str::<BorderTint>(r#"{"colour":"gold"}"#).unwrap_err();
        assert!(err.to_string().contains("colour name or { color, ms }"), "{err}");
        assert_eq!(
            serde_json::to_string(&BorderTint::new("love", Some(5))).unwrap(),
            r#"{"color":"love","ms":5}"#
        );
    }

    #[test]
    fn window_without_border_tint_still_parses() {
        // A compositor from before `border_tint` leaves the field out.
        let mut v = serde_json::to_value(Window {
            id: 1,
            title: None,
            app_id: None,
            pid: None,
            workspace_id: None,
            is_focused: false,
            is_floating: true,
            is_urgent: false,
            layout: WindowLayout {
                window_size: (1, 1),
                tile_size: (1., 1.),
                pos_in_scrolling_layout: None,
                tile_pos_in_workspace_view: None,
                window_offset_in_tile: (0., 0.),
            },
            output: None,
            geometry: Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            stacking: 0,
            is_maximized: false,
            is_fullscreen: false,
            is_minimized: false,
            always_on_top: false,
            always_on_bottom: false,
            omnipresent: false,
            is_x11: false,
            focus_serial: 0,
            border_tint: Some("gold".into()),
            skip_taskbar: false,
        })
        .unwrap();
        assert_eq!(v["border_tint"], "gold");
        v.as_object_mut().unwrap().remove("border_tint");
        let w: Window = serde_json::from_value(v).unwrap();
        assert_eq!(w.border_tint, None);
    }

    #[test]
    fn reply_shapes() {
        let s = serde_json::to_string(&Reply::unit()).unwrap();
        assert_eq!(s, r#"{"ok":{}}"#);
        let s = serde_json::to_string(&Reply::error("nope")).unwrap();
        assert_eq!(s, r#"{"error":"nope"}"#);
    }

    #[test]
    fn event_shape_is_niri_like() {
        let e = Event::WindowFocusChanged { id: Some(3) };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"WindowFocusChanged":{"id":3}}"#
        );
    }
}
