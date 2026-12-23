//! The actions `gamepad.binds`, `gamepad.menu` and `gamepad.square` name, and running them.
//!
//! Every one is a shell IPC call, a hecate action or a script the keybinds already use (plan
//! part 8). Besides the names below, three prefixes reach anything else: `shell:<target>
//! <function> [args]` (a shell IPC call), `hecate:<action>` (a `hecate msg action`) and
//! `sh:<command>`.

use std::path::PathBuf;

use crate::config::Config;
use crate::ipc::Call;
use crate::panels::launcher::apps;

/// One action, parsed.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The shell menu (over a game).
    Menu,
    /// The controller home (G5).
    Home,
    Launcher,
    Quick,
    Notifications,
    Media,
    /// The window picker.
    Windows,
    /// The focused output, saved and copied.
    Screenshot,
    /// The record key: stop a recording, else save the replay buffer's clip, else record the
    /// focused output.
    Record,
    /// The volume row of the shell menu; as a bind, the volume OSD.
    Volume,
    /// Change the output volume by this many percent.
    VolumeBy(i32),
    MicMute,
    GameMode,
    /// Wisp's overlay, the one you use with the pad (a page of the shell menu).
    Wisp,
    /// Wisp's overlay at rest in a corner: on or off.
    WispToggle,
    /// Close the focused game (held A in the menu).
    QuitGame,
    /// The session choices (lock, sleep, log out, reboot, shut down).
    Session,
    Lock,
    Settings,
    /// The on-screen keyboard, typing into the focused program (W2).
    Keyboard,
    /// Steam (gamescope).
    Steam,
    /// `shell:<target> <function> [args]`.
    Shell(Call),
    /// `hecate:<action>`.
    Hecate(String),
    /// `sh:<command>`.
    Sh(String),
}

/// The names [`parse`] knows, for Settings' pickers, in the order they are offered.
pub const NAMES: &[&str] = &[
    "menu",
    "home",
    "launcher",
    "quick",
    "notifications",
    "media",
    "windows",
    "screenshot",
    "record",
    "volume",
    "volume +5",
    "volume -5",
    "mic-mute",
    "gamemode",
    "wisp",
    "wisp-toggle",
    "quit-game",
    "session",
    "lock",
    "settings",
    "keyboard",
    "steam",
];

pub fn parse(s: &str) -> Option<Action> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("shell:") {
        let mut words = rest.split_whitespace();
        let target = words.next()?;
        let function = words.next()?;
        let args: Vec<&str> = words.collect();
        return Some(Action::Shell(Call::new(target, function, &args)));
    }
    if let Some(rest) = s.strip_prefix("hecate:") {
        return (!rest.trim().is_empty()).then(|| Action::Hecate(rest.trim().to_owned()));
    }
    if let Some(rest) = s.strip_prefix("sh:") {
        return (!rest.trim().is_empty()).then(|| Action::Sh(rest.trim().to_owned()));
    }
    if let Some(rest) = s.strip_prefix("volume") {
        let rest = rest.trim().trim_end_matches('%');
        if rest.is_empty() {
            return Some(Action::Volume);
        }
        return rest.parse::<i32>().ok().filter(|n| *n != 0).map(Action::VolumeBy);
    }
    Some(match s {
        "menu" => Action::Menu,
        "home" => Action::Home,
        "launcher" | "apps" => Action::Launcher,
        "quick" | "toggles" => Action::Quick,
        "notifications" => Action::Notifications,
        "media" => Action::Media,
        "windows" => Action::Windows,
        "screenshot" => Action::Screenshot,
        "record" => Action::Record,
        "mic-mute" | "mic" => Action::MicMute,
        "gamemode" | "game-mode" => Action::GameMode,
        "wisp" | "game-overlay" => Action::Wisp,
        "wisp-toggle" => Action::WispToggle,
        "quit-game" => Action::QuitGame,
        "session" => Action::Session,
        "lock" => Action::Lock,
        "settings" => Action::Settings,
        "keyboard" | "osk" => Action::Keyboard,
        "steam" => Action::Steam,
        _ => return None,
    })
}

/// What the shell menu row and the chord toast call it.
pub fn label(a: &Action) -> String {
    match a {
        Action::Menu => "shell menu".into(),
        Action::Home => "home".into(),
        Action::Launcher => "apps".into(),
        Action::Quick => "toggles".into(),
        Action::Notifications => "notifications".into(),
        Action::Media => "media".into(),
        Action::Windows => "windows".into(),
        Action::Screenshot => "screenshot".into(),
        Action::Record => "record".into(),
        Action::Volume => "volume".into(),
        Action::VolumeBy(n) if *n > 0 => format!("volume +{n}"),
        Action::VolumeBy(n) => format!("volume {n}"),
        Action::MicMute => "mute mic".into(),
        Action::GameMode => "game mode".into(),
        Action::Wisp => "wisp".into(),
        Action::WispToggle => "wisp overlay".into(),
        Action::QuitGame => "quit game".into(),
        Action::Session => "session".into(),
        Action::Lock => "lock".into(),
        Action::Settings => "settings".into(),
        Action::Keyboard => "keyboard".into(),
        Action::Steam => "steam (gamescope)".into(),
        Action::Shell(c) => format!("{} {}", c.target, c.function),
        Action::Hecate(a) => a.clone(),
        Action::Sh(c) => c.clone(),
    }
}

/// Call the running shell (this one) off the UI thread, as a bind would.
pub fn shell_call(call: Call) {
    crate::services::hub::runtime().spawn_blocking(move || {
        match crate::ipc::client::request(&crate::ipc::Request::Call(call.clone())) {
            Some(Ok(crate::ipc::Response::Ok(_))) => {}
            other => tracing::warn!("gamepad: {}.{}: {other:?}", call.target, call.function),
        }
    });
}

pub(super) fn shortcut(name: &str) {
    shell_call(Call::new("shortcut", "trigger", &[name]));
}

fn hecate_action(action: serde_json::Value) {
    crate::services::hub::runtime().spawn(async move {
        if let Err(e) = crate::ipc::compositor::action(action.clone()).await {
            tracing::warn!("gamepad: hecate action {action}: {e}");
        }
    });
}

/// Where a screenshot goes: `screenSnip.savePath`, else `$XDG_PICTURES_DIR/Screenshots`.
pub fn screenshot_dir(config: &Config) -> PathBuf {
    let set = config.screen_snip.save_path.trim();
    if !set.is_empty() {
        return PathBuf::from(expand_home(set));
    }
    let pictures = std::process::Command::new("xdg-user-dir")
        .arg("PICTURES")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/Pictures", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(pictures).join("Screenshots")
}

fn expand_home(p: &str) -> String {
    match p.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", std::env::var("HOME").unwrap_or_default())
        }
        _ => p.to_owned(),
    }
}

/// The screenshot command: the whole focused output into `dir`, onto the clipboard, and a
/// notification. `$1` is the directory, `$2` the output (empty: every output).
pub const SCREENSHOT: &str = r#"mkdir -p "$1" && f="$1/screenshot-$(date '+%Y-%m-%d_%H.%M.%S').png" && if [ -n "$2" ]; then grim -o "$2" "$f.part"; else grim "$f.part"; fi && mv "$f.part" "$f" && { wl-copy < "$f"; notify-send -a "Screen Snip" -i image-x-generic "Screenshot saved" "$f"; } || { rm -f "$f.part"; notify-send -a "Screen Snip" -i image-x-generic "Screenshot failed" "grim could not capture the screen"; }"#;

/// The record key on a pad (the chord View+Menu+LB, the shell menu's "record a clip"): stop
/// what records, else save the replay buffer's last moments, else record the focused output.
pub fn record(output: Option<&str>) {
    let Some(output) = output else {
        tracing::warn!("gamepad: no screen to record");
        return;
    };
    crate::services::Handle::<crate::services::recorder::Recorder>::get().send(
        crate::services::recorder::Command::Key(crate::services::recorder::Request::output(output)),
    );
}

/// The `wpctl` call for a volume step.
pub fn volume_command(by: i32) -> Vec<String> {
    let step = if by >= 0 {
        format!("{by}%+")
    } else {
        format!("{}%-", -by)
    };
    vec![
        "wpctl".into(),
        "set-volume".into(),
        "-l".into(),
        "1.0".into(),
        "@DEFAULT_AUDIO_SINK@".into(),
        step,
    ]
}

/// Run an action that needs no panel of the gamepad's own (`Menu`, `Home`, `QuitGame` and the
/// menu's sub-pages are the caller's). `output` is the focused output, for the screenshot.
pub fn run(action: &Action, config: &Config, output: Option<&str>) {
    match action {
        Action::Menu | Action::QuitGame => {}
        // G5's controller home answers these shortcuts.
        Action::Home => shortcut("padHome"),
        Action::Launcher => shell_call(Call::new("search", "open", &[])),
        Action::Quick => shell_call(Call::new("sidebarRight", "open", &[])),
        Action::Notifications => shell_call(Call::new("sidebarRight", "open", &[])),
        Action::Media => shell_call(Call::new("mediaControls", "open", &[])),
        Action::Windows => hecate_action(serde_json::json!("toggle_overview")),
        Action::Screenshot => {
            let dir = screenshot_dir(config).display().to_string();
            apps::sh_args(SCREENSHOT, &[&dir, output.unwrap_or("")]);
        }
        Action::Record => record(output),
        Action::Volume => shell_call(Call::new("osdVolume", "trigger", &[])),
        Action::VolumeBy(n) => {
            apps::spawn(&volume_command(*n));
            shell_call(Call::new("osdVolume", "trigger", &[]));
        }
        Action::MicMute => apps::sh("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle"),
        Action::GameMode => shell_call(Call::new("gameMode", "toggle", &[])),
        // the page is the menu's own; from a bind or the square menu it is asked for
        Action::Wisp => shortcut("padWisp"),
        Action::WispToggle => shell_call(Call::new("wisp", "toggle", &[])),
        Action::Session => shell_call(Call::new("session", "open", &[])),
        Action::Lock => shell_call(Call::new("lock", "activate", &[])),
        Action::Settings => shell_call(Call::new("settings", "open", &[])),
        Action::Keyboard => shell_call(Call::new("osk", "toggle", &[])),
        Action::Steam => apps::spawn(&["hecate-steam".into()]),
        Action::Shell(call) => shell_call(call.clone()),
        Action::Hecate(a) => {
            let value = serde_json::from_str(a).unwrap_or_else(|_| serde_json::json!(a));
            hecate_action(value);
        }
        Action::Sh(cmd) => apps::sh(cmd),
    }
}
