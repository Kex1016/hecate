//! `hecate msg`: talk to a running compositor.
#![allow(clippy::print_literal)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use clap::{Args, Subcommand};
use hecate_ipc::{self as ipc, PickKind, Request, Selector};
use serde_json::Value;

/// std's `println!` panics once whoever reads the output has closed it (`| head -1`), and some
/// commands print until they are stopped.
macro_rules! println {
    ($($arg:tt)*) => { put(format_args!("{}\n", format_args!($($arg)*))) };
}

macro_rules! print {
    ($($arg:tt)*) => { put(format_args!($($arg)*)) };
}

/// Print, or end the program when nobody reads any more: quietly, that is how a pipe is done.
fn put(words: std::fmt::Arguments<'_>) {
    if let Err(e) = std::io::stdout().lock().write_fmt(words) {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("writing the output: {e}");
        std::process::exit(1);
    }
}

#[derive(Debug, Args)]
pub struct MsgArgs {
    /// Print raw JSON instead of human-readable output
    #[arg(short, long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: MsgCommand,
}

#[derive(Debug, Args, Clone, Default)]
pub struct SelectorArgs {
    /// Window id
    #[arg(long)]
    pub id: Option<u64>,
    /// Glob on app_id
    #[arg(long)]
    pub app_id: Option<String>,
    /// Glob on title
    #[arg(long)]
    pub title: Option<String>,
    /// Process id
    #[arg(long)]
    pub pid: Option<i32>,
    /// Click a window
    #[arg(long)]
    pub pick: bool,
}

impl SelectorArgs {
    fn selector(&self) -> Option<Selector> {
        if self.pick {
            Some(Selector::Pick)
        } else if let Some(id) = self.id {
            Some(Selector::Id(id))
        } else if let Some(a) = &self.app_id {
            Some(Selector::AppId(a.clone()))
        } else if let Some(t) = &self.title {
            Some(Selector::Title(t.clone()))
        } else {
            self.pid.map(Selector::Pid)
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum MsgCommand {
    /// Compositor and IPC version
    Version,
    /// Run an action: `action close`, `action workspace 3`, `action spawn foot -e htop`,
    /// or raw JSON: `action '{"snap_to_edge":"left"}'`
    Action {
        #[command(flatten)]
        target: SelectorArgs,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// List windows
    Windows,
    /// Details for one window (focused by default)
    Window {
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Details for the focused window
    FocusedWindow,
    /// Which window rules match a window and what they set
    Rules {
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// List workspaces
    Workspaces,
    /// List outputs
    Outputs,
    /// The focused output
    FocusedOutput,
    /// Layer-shell surfaces (namespaces for layer rules)
    Layers,
    /// Outputs → layers → workspaces → windows, z-ordered
    Tree,
    /// Resolved keybinds
    Binds {
        /// Only show binds that override a base bind
        #[arg(long)]
        conflicts: bool,
        /// Every layer's binds, those another layer wins over included
        #[arg(long, conflicts_with = "conflicts")]
        layers: bool,
    },
    /// Print the next key combination pressed, spelled as a bind's (Esc cancels)
    Chord,
    /// Keyboard layouts
    KeyboardLayouts,
    /// Pointer position
    CursorPosition,
    /// Click to inspect a window (or layer/output/point/colour)
    Pick {
        /// Print a window rule matching the clicked window (TOML)
        #[arg(long)]
        rule: bool,
        /// With --rule: print it as a Nix attrset
        #[arg(long)]
        nix: bool,
        #[arg(long, conflicts_with_all = ["output", "point", "color"])]
        layer: bool,
        #[arg(long, conflicts_with_all = ["point", "color"])]
        output: bool,
        #[arg(long, conflicts_with = "color")]
        point: bool,
        #[arg(long)]
        color: bool,
    },
    /// Flash every window's border so you can match windows to the list
    Identify {
        #[arg(long, default_value_t = 1500)]
        ms: u32,
    },
    /// Live, pretty-printed event stream
    Watch,
    /// Raw JSON event stream
    EventStream,
    /// Print key presses as hecate sees them, with the bind string to use
    Keys,
    /// Print which kind of device is being used (keyboard, pointer, touch), as the shell's
    /// gamepad mode sees it: no keys, at most one line per kind per 100 ms
    Activity,
    /// Hide the pointer until it next moves, clicks or scrolls
    HidePointer,
    /// Remote control sessions (the RemoteDesktop and InputCapture portals): who drives this
    /// desktop or may take its input at a screen edge
    Remote,
    /// Shortcuts apps registered through the portal, or register some and print their
    /// presses (`shortcuts listen Ctrl+Alt+P F13`)
    Shortcuts {
        #[command(subcommand)]
        command: Option<ShortcutsCommand>,
    },
    /// The output state file's per-monitor-set profiles: show them, keep the outputs as they
    /// are for the monitors connected now (`save`), or forget that (`reset`)
    OutputProfiles {
        #[command(subcommand)]
        command: Option<OutputProfilesCommand>,
    },
    /// Make an output show another one's picture (`mirror HDMI-A-1 DP-1`), or its own desktop
    /// again (`mirror HDMI-A-1 --off`). A runtime override: `output-profiles save` keeps it
    Mirror {
        /// The output that shows the picture
        output: String,
        /// The output whose picture it shows
        #[arg(required_unless_present = "off", conflicts_with = "off")]
        source: Option<String>,
        /// Stop mirroring
        #[arg(long)]
        off: bool,
        /// Stretch the picture to every edge instead of fitting it with black bars
        #[arg(long, conflicts_with = "fit")]
        stretch: bool,
        /// Fit the whole picture with black bars where the shapes differ (the default)
        #[arg(long)]
        fit: bool,
    },
    /// Reload the config file
    Reload,
    /// Validate a config file using the running compositor's parser
    Validate { path: String },
    /// Set a runtime config override, e.g. `set animations.enable false`
    Set { path: String, value: String },
    /// Get the effective config value at a path
    Get { path: String },
    /// Remove a runtime override (or all with --all)
    Unset {
        path: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// The effective config as JSON
    Config,
    /// What is wrong with the config files, when hecate isn't using all of them
    ConfigError,
    /// VRR, tearing and direct scanout status per output
    Gaming,
    /// Frame timing per output: render time, presentation latency, missed frames
    Frames {
        /// Only this output
        #[arg(long)]
        output: Option<String>,
    },
    /// The blob background: where it is drawn and whether it moves, or switch it
    Blobs {
        #[command(subcommand)]
        command: Option<BlobsCommand>,
    },
    /// Virtual outputs: outputs with no monitor, drawn on a clock, for streaming
    OutputVirtual {
        #[command(subcommand)]
        command: OutputVirtualCommand,
    },
    /// Connected clients
    Clients,
    /// Who is capturing the screen or a window now
    CaptureSessions,
    /// End a capture session (ids from `capture-sessions`)
    StopCapture { id: u64 },
    /// Globals hecate advertises
    Protocols,
    /// Focus a window
    Focus {
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Ask a window to close
    Close {
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Kill a window's client (`kill --pick` is xkill)
    Kill {
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Tint a window's border: `tint gold --app-id kitty`, `tint love --ms 3000`,
    /// `tint none` to give it back its usual colours
    Tint {
        /// gold, love, foam (see `border.tint`), a #rrggbb colour, or none
        color: String,
        /// Clear the tint again after this many milliseconds
        #[arg(long)]
        ms: Option<u64>,
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Switch workspace (index, name, next, prev)
    Workspace { workspace: String },
    /// Move a window to a workspace
    MoveToWorkspace {
        workspace: String,
        #[command(flatten)]
        target: SelectorArgs,
    },
    /// Switch keyboard layout (next, prev or index)
    KeyboardLayout { layout: String },
    /// Quit the session
    Exit,
}

#[derive(Subcommand, Debug)]
pub enum BlobsCommand {
    /// Draw it, whatever the config file says (the override `background.blobs.enable`)
    On,
    /// Don't draw it: for a shell that shows a wallpaper
    Off,
    /// Print the simulations as JSON, or write them to a file
    Export { path: Option<String> },
    /// Continue from exported simulations (`-` reads stdin)
    Import { path: String },
}

#[derive(Subcommand, Debug)]
pub enum OutputVirtualCommand {
    /// Add a virtual output, or change the mode of an existing one: `add stream 2560x1440@119.88`
    Add {
        name: String,
        /// `<W>x<H>` or `<W>x<H>@<Hz>`; the refresh rate may have decimals, and defaults to 60
        #[arg(value_parser = parse_virtual_mode)]
        mode: VirtualMode,
    },
    /// Remove a virtual output; windows go back to their monitors
    Remove {
        /// Succeed when there is no such output
        #[arg(long)]
        if_exists: bool,
        name: String,
    },
    /// List the virtual outputs
    List,
}

/// A parsed `<W>x<H>[@<Hz>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualMode {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

pub(crate) fn parse_virtual_mode(s: &str) -> Result<VirtualMode, String> {
    let bad = || format!("`{s}` is not <W>x<H> or <W>x<H>@<Hz> (for example 2560x1440@119.88)");
    let (w, h, hz) = crate::config::load::parse_mode(s).ok_or_else(bad)?;
    let hz = hz.unwrap_or(60.0);
    if w < 1 || h < 1 || !hz.is_finite() || hz <= 0.0 {
        return Err(bad());
    }
    let mhz = (hz * 1000.0).round();
    if mhz > u32::MAX as f64 {
        return Err(bad());
    }
    Ok(VirtualMode {
        width: w as u32,
        height: h as u32,
        refresh_mhz: mhz as u32,
    })
}

#[derive(Subcommand, Debug)]
pub enum ShortcutsCommand {
    /// Every registered shortcut
    List,
    /// Register shortcuts for as long as this runs and print each press and release
    Listen {
        /// The owner to register under
        #[arg(long, default_value = "hecate-msg")]
        owner: String,
        /// Key combos, e.g. `Ctrl+Alt+P`, `F13`
        #[arg(required = true)]
        keys: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum OutputProfilesCommand {
    /// The file, the monitors connected now and every profile
    Status,
    /// Keep the outputs as they are now as the profile of the monitors connected now
    Save,
    /// Forget the profile of the monitors connected now (or of `--monitor`s): back to the config
    Reset {
        /// A monitor of the profile to forget (`make model serial`, as `status` lists them)
        #[arg(long = "monitor")]
        monitors: Vec<String>,
    },
    /// Read the file again
    Reload,
}

fn connect() -> anyhow::Result<UnixStream> {
    let path = std::env::var(ipc::SOCKET_ENV)
        .map_err(|_| anyhow::anyhow!("{} is not set; is hecate running?", ipc::SOCKET_ENV))?;
    UnixStream::connect(&path).map_err(|e| anyhow::anyhow!("connecting to {path}: {e}"))
}

fn send(stream: &mut UnixStream, req: &Request) -> anyhow::Result<()> {
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    Ok(())
}

/// Send a request and return the `ok` value, or the error as `Err`.
fn request(req: Request) -> anyhow::Result<Value> {
    let mut stream = connect()?;
    send(&mut stream, &req)?;
    let mut reader = BufReader::new(stream);
    read_reply(&mut reader)
}

fn read_reply(reader: &mut impl BufRead) -> anyhow::Result<Value> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let v: Value =
        serde_json::from_str(&line).map_err(|e| anyhow::anyhow!("bad reply from compositor: {e}"))?;
    if let Some(err) = v.get("error") {
        anyhow::bail!("{}", err.as_str().unwrap_or("error"));
    }
    Ok(v.get("ok").cloned().unwrap_or(Value::Null))
}

/// `workspace 3` → `{"workspace": 3}`; `close` → `"close"`; several args → array.
pub fn action_from_args(args: &[String]) -> anyhow::Result<Value> {
    let first = args.first().ok_or_else(|| anyhow::anyhow!("no action given"))?;
    if first.starts_with('{') || first.starts_with('"') {
        return Ok(serde_json::from_str(&args.join(" "))?);
    }
    let name = first.replace('-', "_");
    let parse =
        |s: &str| -> Value { serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.to_string())) };
    Ok(match &args[1..] {
        [] => Value::String(name),
        [one] if name != "spawn" => serde_json::json!({ name: parse(one) }),
        rest => {
            if name == "spawn" {
                serde_json::json!({ name: rest })
            } else if name == "spawn_sh" {
                serde_json::json!({ name: rest.join(" ") })
            } else {
                serde_json::json!({ name: rest.iter().map(|s| parse(s)).collect::<Vec<_>>() })
            }
        }
    })
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => "-".into(),
        Some(other) => other.to_string(),
    }
}

fn print_windows(list: &Value) {
    let Some(arr) = list.as_array() else { return };
    println!(
        "{:<5} {:<24} {:<10} {:<5} {:<20} {:<6} {}",
        "ID", "APP_ID", "OUTPUT", "WS", "GEOMETRY", "STATE", "TITLE"
    );
    for w in arr {
        let g = &w["geometry"];
        let mut state = String::new();
        if w["is_focused"].as_bool() == Some(true) {
            state.push('*');
        }
        for (k, c) in [
            ("is_fullscreen", 'F'),
            ("is_maximized", 'M'),
            ("is_minimized", 'm'),
            ("always_on_top", 'T'),
            ("omnipresent", 'P'),
        ] {
            if w[k].as_bool() == Some(true) {
                state.push(c);
            }
        }
        println!(
            "{:<5} {:<24} {:<10} {:<5} {:<20} {:<6} {}",
            s(w, "id"),
            s(w, "app_id"),
            s(w, "output"),
            s(w, "workspace_id"),
            format!("{}x{}+{}+{}", g["width"], g["height"], g["x"], g["y"]),
            state,
            s(w, "title")
        );
    }
}

fn print_details(d: &Value) {
    let w = &d["window"];
    let g = &w["geometry"];
    println!("id:           {}", s(w, "id"));
    println!("app_id:       {}", s(w, "app_id"));
    println!("title:        {}", s(w, "title"));
    println!("pid:          {}", s(w, "pid"));
    println!("x11:          {}", s(w, "is_x11"));
    println!("output:       {}", s(w, "output"));
    println!("workspace:    {}", s(w, "workspace_id"));
    println!(
        "geometry:     {}x{} at {},{}",
        g["width"], g["height"], g["x"], g["y"]
    );
    println!("stacking:     {}", s(w, "stacking"));
    let flags: Vec<&str> = [
        ("is_focused", "focused"),
        ("is_maximized", "maximized"),
        ("is_fullscreen", "fullscreen"),
        ("is_minimized", "minimized"),
        ("always_on_top", "always-on-top"),
        ("always_on_bottom", "always-on-bottom"),
        ("omnipresent", "omnipresent"),
        ("is_urgent", "urgent"),
    ]
    .iter()
    .filter(|(k, _)| w[*k].as_bool() == Some(true))
    .map(|(_, n)| *n)
    .collect();
    println!(
        "states:       {}",
        if flags.is_empty() {
            "-".into()
        } else {
            flags.join(", ")
        }
    );
    println!("decoration:   {}", s(d, "decoration"));
    println!("tag:          {}", s(d, "tag"));
    println!("sandbox:      {}", s(d, "sandbox_engine"));
    println!(
        "inhibits:     idle={} shortcuts={}",
        s(d, "inhibits_idle"),
        s(d, "inhibits_shortcuts")
    );
    println!("tearing:      {}", s(d, "tearing_requested"));
    if let Some(fps) = d["frame_rate"].as_f64() {
        println!("frame rate:   {fps:.0} fps");
    }
    println!(
        "pointer lock: {}{}",
        d["pointer_lock"].as_str().unwrap_or("allow"),
        if d["pointer_lock_released"].as_bool() == Some(true) {
            " (released until the next click)"
        } else {
            ""
        }
    );
    match d["matched_rules"].as_array() {
        Some(rules) if !rules.is_empty() => {
            println!("rules:");
            for r in rules {
                println!("  [{}] {}", r[0], r[1]);
            }
        }
        _ => println!("rules:        none"),
    }
}

fn print_output_profiles(v: &Value) {
    println!("file:      {}", v["path"].as_str().unwrap_or("off"));
    if let Some(e) = v["error"].as_str() {
        println!("error:     {e}");
    }
    let monitors: Vec<&str> = v["monitors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str())
        .collect();
    println!(
        "connected: {}{}",
        if monitors.is_empty() {
            "-".into()
        } else {
            monitors
                .iter()
                .map(|m| format!("{m} ({})", v["connectors"][*m].as_str().unwrap_or("?")))
                .collect::<Vec<_>>()
                .join(", ")
        },
        if v["active"].as_bool() == Some(true) {
            " — profile in force"
        } else {
            " — no profile, config values"
        }
    );
    for p in v["profiles"].as_array().into_iter().flatten() {
        let set: Vec<&str> = p["monitors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str())
            .collect();
        println!("profile [{}]", set.join(", "));
        for (id, o) in p["outputs"].as_object().into_iter().flatten() {
            println!("  {id}: {o}");
        }
    }
}

/// `shortcuts listen`: register, then print `Shortcut` events until interrupted.
fn listen_shortcuts(owner: String, keys: Vec<String>, json: bool) -> anyhow::Result<()> {
    let mut stream = connect()?;
    let shortcuts = keys
        .iter()
        .map(|k| ipc::ShortcutRequest {
            id: k.clone(),
            key: k.clone(),
            description: None,
        })
        .collect();
    send(
        &mut stream,
        &Request::Shortcuts(ipc::Shortcuts::Register { owner, shortcuts }),
    )?;
    let mut reader = BufReader::new(stream);
    let results = read_reply(&mut reader)?;
    let mut bound = 0;
    for r in results.as_array().into_iter().flatten() {
        match r["error"].as_str() {
            Some(e) => eprintln!("{}: {e}", s(r, "id")),
            None => {
                bound += 1;
                eprintln!("{}: bound as {}", s(r, "id"), s(r, "key"));
            }
        }
    }
    if bound == 0 {
        anyhow::bail!("nothing bound");
    }
    eprintln!("press them (Ctrl+C to stop)…");
    for line in reader.lines() {
        let line = line?;
        if json {
            println!("{line}");
            continue;
        }
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let e = &v["Shortcut"];
        if e.is_object() {
            println!(
                "{} {} at {} ms",
                s(e, "id"),
                if e["pressed"].as_bool() == Some(true) {
                    "down"
                } else {
                    "up"
                },
                s(e, "time")
            );
        }
    }
    Ok(())
}

fn print_value_table(v: &Value) {
    match v {
        Value::Array(items) => {
            for i in items {
                println!("{}", serde_json::to_string(i).unwrap_or_default());
            }
        }
        _ => print_json(v),
    }
}

fn stream(req: Request, pretty: bool) -> anyhow::Result<()> {
    let mut stream = connect()?;
    send(&mut stream, &req)?;
    let mut reader = BufReader::new(stream);
    read_reply(&mut reader)?;
    for line in reader.lines() {
        let line = line?;
        if !pretty {
            println!("{line}");
            continue;
        }
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if let Some(obj) = v.as_object()
            && let Some((name, body)) = obj.iter().next()
        {
            let summary = match name.as_str() {
                "WindowsChanged" => format!("{} windows", body["windows"].as_array().map_or(0, |a| a.len())),
                "WorkspacesChanged" => format!(
                    "{} workspaces",
                    body["workspaces"].as_array().map_or(0, |a| a.len())
                ),
                "OutputsChanged" => format!("{} outputs", body["outputs"].as_object().map_or(0, |a| a.len())),
                "InputActivity" => s(body, "source"),
                "CaptureSessionsChanged" => format!(
                    "{} capture sessions",
                    body["sessions"].as_array().map_or(0, |a| a.len())
                ),
                _ => body.to_string(),
            };
            println!("{name}: {summary}");
        } else if v.get("bind").is_some() {
            println!(
                "{} {:<28} keysym={} code={}{}",
                if v["pressed"].as_bool() == Some(true) {
                    "press  "
                } else {
                    "release"
                },
                s(&v, "bind"),
                s(&v, "keysym"),
                s(&v, "keycode"),
                match v.get("fired") {
                    Some(Value::String(f)) => format!("  → fired {f}"),
                    _ => String::new(),
                }
            );
        }
    }
    Ok(())
}

pub fn run(args: MsgArgs) -> anyhow::Result<()> {
    let json = args.json;
    let out = |v: Value, human: &dyn Fn(&Value)| {
        if json { print_json(&v) } else { human(&v) }
    };
    let target_or_focused = |t: &SelectorArgs| t.selector().unwrap_or(Selector::Focused);
    match args.command {
        MsgCommand::Version => out(request(Request::Version)?, &|v| {
            println!("hecate {} (IPC {})", s(v, "compositor"), s(v, "ipc"))
        }),
        MsgCommand::Action { target, args } => {
            let action = action_from_args(&args)?;
            request(Request::Action {
                action,
                target: target.selector(),
            })?;
        }
        MsgCommand::Windows => out(request(Request::Windows)?, &print_windows),
        MsgCommand::Window { target } | MsgCommand::Rules { target } => {
            let v = request(Request::Window(target_or_focused(&target)))?;
            let v = v
                .get("window")
                .filter(|_| v.get("decoration").is_none())
                .cloned()
                .unwrap_or(v);
            out(v, &|v| {
                if v.get("window").is_some() {
                    print_details(v)
                } else {
                    print_details(&serde_json::json!({ "window": v }))
                }
            })
        }
        MsgCommand::FocusedWindow => out(request(Request::FocusedWindow)?, &|v| {
            if v.is_null() {
                println!("no focused window")
            } else {
                print_windows(&Value::Array(vec![v.clone()]))
            }
        }),
        MsgCommand::Workspaces => out(request(Request::Workspaces)?, &|v| {
            println!(
                "{:<5} {:<4} {:<12} {:<10} {:<7} {}",
                "ID", "IDX", "NAME", "OUTPUT", "ACTIVE", "WINDOWS"
            );
            for w in v.as_array().into_iter().flatten() {
                println!(
                    "{:<5} {:<4} {:<12} {:<10} {:<7} {}",
                    s(w, "id"),
                    s(w, "idx"),
                    s(w, "name"),
                    s(w, "output"),
                    if w["is_focused"].as_bool() == Some(true) {
                        "focused"
                    } else if w["is_active"].as_bool() == Some(true) {
                        "yes"
                    } else {
                        ""
                    },
                    w["window_ids"].as_array().map_or(0, |a| a.len())
                );
            }
        }),
        MsgCommand::Outputs => out(request(Request::Outputs)?, &|v| {
            for (name, o) in v.as_object().into_iter().flatten() {
                let l = &o["logical"];
                let mode = o["current_mode"]
                    .as_u64()
                    .and_then(|i| o["modes"].get(i as usize))
                    .map(|m| {
                        format!(
                            "{}x{}@{:.3}",
                            m["width"],
                            m["height"],
                            m["refresh_rate"].as_f64().unwrap_or(0.) / 1000.
                        )
                    })
                    .unwrap_or_else(|| "-".into());
                if let Some(m) = o.get("mirror").filter(|m| !m.is_null()) {
                    println!(
                        "{name}: {} {} | {mode} | mirrors {} ({})",
                        s(o, "make"),
                        s(o, "model"),
                        s(m, "source"),
                        s(m, "scaling")
                    );
                    continue;
                }
                println!(
                    "{name}{}{}: {} {} | {mode} | scale {} | {} | at {},{}",
                    if o["is_focused"].as_bool() == Some(true) {
                        " (focused)"
                    } else {
                        ""
                    },
                    if o["virtual"].is_object() {
                        " (virtual)"
                    } else {
                        ""
                    },
                    s(o, "make"),
                    s(o, "model"),
                    l["scale"],
                    s(l, "transform"),
                    l["x"],
                    l["y"]
                );
            }
        }),
        MsgCommand::FocusedOutput => out(request(Request::FocusedOutput)?, &|v| {
            println!("{}", s(v, "name"))
        }),
        MsgCommand::Layers => out(request(Request::Layers)?, &|v| {
            println!(
                "{:<32} {:<10} {:<10} {:<8} {}",
                "NAMESPACE", "LAYER", "OUTPUT", "ZONE", "KEYBOARD"
            );
            for l in v.as_array().into_iter().flatten() {
                println!(
                    "{:<32} {:<10} {:<10} {:<8} {}",
                    s(l, "namespace"),
                    s(l, "layer"),
                    s(l, "output"),
                    s(l, "exclusive_zone"),
                    s(l, "keyboard_interactivity")
                );
            }
        }),
        MsgCommand::Tree => out(request(Request::Tree)?, &|v| {
            for o in v.as_array().into_iter().flatten() {
                println!("{}", s(o, "name"));
                for l in o["layers"].as_array().into_iter().flatten() {
                    println!("  layer {} [{}]", s(l, "namespace"), s(l, "layer"));
                }
                for ws in o["workspaces"].as_array().into_iter().flatten() {
                    let w = &ws["workspace"];
                    println!(
                        "  workspace {} {}{}",
                        s(w, "idx"),
                        s(w, "name"),
                        if w["is_active"].as_bool() == Some(true) {
                            " (active)"
                        } else {
                            ""
                        }
                    );
                    for win in ws["windows"].as_array().into_iter().flatten().rev() {
                        println!(
                            "    [{}] {} — {}",
                            s(win, "id"),
                            s(win, "app_id"),
                            s(win, "title")
                        );
                    }
                }
            }
        }),
        MsgCommand::Binds { layers: true, .. } => {
            out(request(Request::BindLayers { without: None })?, &|v| {
                for b in v["layers"].as_array().into_iter().flatten() {
                    let mark = if b["active"] == true { ' ' } else { '-' };
                    println!("{mark} {:<28} {:<7} {}", s(b, "key"), s(b, "source"), b["action"]);
                }
            })
        }
        MsgCommand::ConfigError => out(request(Request::ConfigError)?, &|v| {
            println!("{}", v["config_error"].as_str().unwrap_or("none"))
        }),
        MsgCommand::Chord => {
            eprintln!("press the keys (Esc cancels)…");
            let v = request(Request::Chord)?;
            if json {
                print_json(&v);
            } else if let Some(keys) = v["chord"]["keys"].as_str() {
                println!("{keys}");
            } else {
                anyhow::bail!("{}", s(&v, "chord"));
            }
        }
        MsgCommand::Binds { conflicts, .. } => out(request(Request::Binds)?, &|v| {
            for b in v.as_array().into_iter().flatten() {
                if conflicts && s(b, "source") == "base" {
                    continue;
                }
                println!("{:<28} {:<7} {}", s(b, "key"), s(b, "source"), b["action"]);
            }
        }),
        MsgCommand::KeyboardLayouts => out(request(Request::KeyboardLayouts)?, &|v| {
            let cur = v["current_idx"].as_u64().unwrap_or(0) as usize;
            for (i, n) in v["names"].as_array().into_iter().flatten().enumerate() {
                println!(
                    "{} {i}: {}",
                    if i == cur { "*" } else { " " },
                    n.as_str().unwrap_or("")
                );
            }
        }),
        MsgCommand::CursorPosition => out(request(Request::CursorPosition)?, &|v| {
            println!("{}, {} on {}", v["x"], v["y"], s(v, "output"))
        }),
        MsgCommand::Pick {
            rule,
            nix,
            layer,
            output,
            point,
            color,
        } => {
            let kind = if layer {
                PickKind::Layer
            } else if output {
                PickKind::Output
            } else if point {
                PickKind::Point
            } else if color {
                PickKind::Color
            } else {
                PickKind::Window
            };
            eprintln!("click to pick (Esc or right click cancels)…");
            let v = request(Request::Pick(kind))?;
            if json {
                print_json(&v);
            } else if let Some(w) = v.get("window") {
                if rule {
                    print!(
                        "{}",
                        s(
                            w,
                            if nix {
                                "suggested_rule_nix"
                            } else {
                                "suggested_rule_toml"
                            }
                        )
                    );
                } else {
                    print_details(w);
                }
            } else if v.get("cancelled").is_some() || v == "cancelled" {
                eprintln!("cancelled");
            } else if let Some(c) = v.get("color") {
                println!("{}", s(c, "hex"));
            } else if let Some(o) = v.get("output") {
                println!("{}", o.as_str().unwrap_or(""));
            } else {
                print_value_table(&v);
            }
        }
        MsgCommand::Identify { ms } => {
            request(Request::Identify { ms })?;
        }
        MsgCommand::Watch => stream(Request::EventStream, true)?,
        MsgCommand::EventStream => stream(Request::EventStream, false)?,
        MsgCommand::Keys => {
            eprintln!("press keys (Ctrl+C to stop)…");
            stream(Request::KeyStream, !json)?
        }
        MsgCommand::Activity => stream(Request::InputActivityStream, !json)?,
        MsgCommand::HidePointer => {
            request(Request::HidePointer)?;
        }
        MsgCommand::Shortcuts { command } => match command.unwrap_or(ShortcutsCommand::List) {
            ShortcutsCommand::List => out(request(Request::Shortcuts(ipc::Shortcuts::List))?, &|v| {
                for sc in v.as_array().into_iter().flatten() {
                    println!(
                        "{:<24} {:<20} {:<20} {}{}",
                        s(sc, "key"),
                        s(sc, "owner"),
                        s(sc, "id"),
                        sc["description"].as_str().unwrap_or(""),
                        if sc["shadowed"].as_bool() == Some(true) {
                            " (a config bind takes it)"
                        } else {
                            ""
                        }
                    );
                }
            }),
            ShortcutsCommand::Listen { owner, keys } => listen_shortcuts(owner, keys, json)?,
        },
        MsgCommand::OutputProfiles { command } => {
            let req = match command.unwrap_or(OutputProfilesCommand::Status) {
                OutputProfilesCommand::Status => ipc::OutputProfiles::Status,
                OutputProfilesCommand::Save => ipc::OutputProfiles::Save,
                OutputProfilesCommand::Reset { monitors } => ipc::OutputProfiles::Reset {
                    monitors: (!monitors.is_empty()).then_some(monitors),
                },
                OutputProfilesCommand::Reload => ipc::OutputProfiles::Reload,
            };
            out(request(Request::OutputProfiles(req))?, &print_output_profiles)
        }
        MsgCommand::Mirror {
            output,
            source,
            off,
            stretch,
            fit,
        } => {
            let scaling = if stretch {
                Some(ipc::MirrorScaling::Stretch)
            } else if fit {
                Some(ipc::MirrorScaling::Fit)
            } else {
                None
            };
            let source = if off { None } else { source };
            request(Request::Mirror {
                output,
                source,
                scaling,
            })?;
        }
        MsgCommand::Reload => {
            request(Request::Reload)?;
        }
        MsgCommand::Validate { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone().into());
            request(Request::Validate {
                path: abs.to_string_lossy().into_owned(),
            })?;
            println!("{path}: ok");
        }
        MsgCommand::Set { path, value } => {
            let value = serde_json::from_str(&value).unwrap_or(Value::String(value));
            request(Request::Set { path, value })?;
        }
        MsgCommand::Get { path } => out(request(Request::Get { path })?, &|v| match v {
            Value::String(s) => println!("{s}"),
            other => println!("{other}"),
        }),
        MsgCommand::Unset { path, all } => {
            let which = match (all, path) {
                (true, _) => ipc::Unset::All,
                (false, Some(p)) => ipc::Unset::Path(p),
                (false, None) => anyhow::bail!("give a path or --all"),
            };
            request(Request::Unset(which))?;
        }
        MsgCommand::Config => print_json(&request(Request::Config)?),
        MsgCommand::Gaming => out(request(Request::Gaming)?, &|v| {
            for o in v["outputs"].as_array().into_iter().flatten() {
                println!(
                    "{}: {:.2} Hz | VRR {} | tearing {} | direct scanout {}",
                    s(o, "name"),
                    o["refresh_hz"].as_f64().unwrap_or(0.),
                    if o["vrr_enabled"].as_bool() == Some(true) {
                        "on"
                    } else {
                        "off"
                    },
                    if o["tearing_allowed"].as_bool() == Some(true) {
                        "allowed"
                    } else {
                        "off"
                    },
                    match o.get("direct_scanout_blocker") {
                        Some(Value::String(b)) => format!("no ({b})"),
                        _ => "yes".into(),
                    }
                );
            }
            // Windows with something to say about the pointer: a lock, a confinement, a
            // release waiting for a click, or a `deny` rule.
            for w in v["windows"].as_array().into_iter().flatten() {
                let flag = |k: &str| w[k].as_bool() == Some(true);
                let rule = w["pointer_lock"].as_str().unwrap_or("allow");
                let state = if flag("pointer_lock_released") {
                    "released until the next click"
                } else if flag("pointer_locked") {
                    "locked"
                } else if flag("pointer_confined") {
                    "confined"
                } else if rule == "deny" {
                    "free"
                } else {
                    continue;
                };
                println!(
                    "window {} ({}): pointer {state} | rule {rule}",
                    s(w, "id"),
                    w["app_id"].as_str().unwrap_or("-"),
                );
            }
            match v["release_pointer_lock"].as_str() {
                Some(keys) => println!("release pointer lock: {keys}"),
                None => println!("release pointer lock: off (release_pointer_lock action only)"),
            }
        }),
        MsgCommand::Frames { output } => out(request(Request::Frames { output })?, &|v| {
            for o in v.as_array().into_iter().flatten() {
                let f = |k: &str| o[k].as_f64().unwrap_or(0.);
                println!(
                    "{}: {:.1} fps of {:.2} Hz | render {:.2} ms (max {:.2}; scene {:.2}, draw {:.2}, queue {:.2}) | latency {:.2} ms | {} frames, {} missed",
                    s(o, "output"),
                    f("fps"),
                    f("refresh_hz"),
                    f("avg_render_ms"),
                    f("max_render_ms"),
                    f("avg_scene_ms"),
                    f("avg_draw_ms"),
                    f("avg_queue_ms"),
                    f("avg_latency_ms"),
                    s(o, "frames"),
                    s(o, "missed"),
                );
            }
        }),
        MsgCommand::Blobs { command: None } => out(request(Request::Blobs(ipc::Blobs::Status))?, &|v| {
            println!(
                "blobs {}{}",
                if v["enabled"].as_bool() == Some(true) {
                    "on"
                } else {
                    "off"
                },
                if v["still"].as_bool() == Some(true) {
                    ", still"
                } else {
                    ""
                },
            );
            for o in v["outputs"].as_array().into_iter().flatten() {
                println!(
                    "{}: {} blobs on {}x{} cells of {} px, {}",
                    s(o, "output"),
                    s(o, "blobs"),
                    s(o, "width"),
                    s(o, "height"),
                    s(o, "cell"),
                    match o["paused"].as_str() {
                        Some(why) => format!("paused ({why})"),
                        None => "moving".into(),
                    }
                );
            }
        }),
        MsgCommand::Blobs {
            command: Some(command),
        } => match command {
            BlobsCommand::On | BlobsCommand::Off => {
                let on = matches!(command, BlobsCommand::On);
                request(Request::Blobs(ipc::Blobs::Enable(on)))?;
            }
            BlobsCommand::Export { path } => {
                let state = request(Request::Blobs(ipc::Blobs::Export))?;
                match path {
                    Some(path) => std::fs::write(&path, serde_json::to_vec(&state)?)
                        .map_err(|e| anyhow::anyhow!("writing {path}: {e}"))?,
                    None => print_json(&state),
                }
            }
            BlobsCommand::Import { path } => {
                let text = if path == "-" {
                    std::io::read_to_string(std::io::stdin())?
                } else {
                    std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("reading {path}: {e}"))?
                };
                let state = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
                request(Request::Blobs(ipc::Blobs::Import(state)))?;
            }
        },
        MsgCommand::OutputVirtual { command } => match command {
            OutputVirtualCommand::Add { name, mode } => {
                request(Request::OutputVirtual(ipc::OutputVirtual::Add {
                    name,
                    width: mode.width,
                    height: mode.height,
                    refresh_mhz: mode.refresh_mhz,
                }))?;
            }
            OutputVirtualCommand::Remove { name, if_exists } => {
                request(Request::OutputVirtual(ipc::OutputVirtual::Remove {
                    name,
                    if_exists,
                }))?;
            }
            OutputVirtualCommand::List => {
                out(request(Request::OutputVirtual(ipc::OutputVirtual::List))?, &|v| {
                    for (name, o) in v.as_object().into_iter().flatten() {
                        let info = &o["virtual"];
                        println!(
                            "{name}: {:.3} Hz{} | up {} ms",
                            info["refresh_mhz"].as_f64().unwrap_or(0.) / 1000.,
                            if info["took_over"].as_bool() == Some(true) {
                                " | took over"
                            } else {
                                ""
                            },
                            s(info, "age_ms"),
                        );
                    }
                })
            }
        },
        MsgCommand::Clients => out(request(Request::Clients)?, &|v| {
            for c in v.as_array().into_iter().flatten() {
                println!(
                    "{:<8} {:<40} {}",
                    s(c, "pid"),
                    s(c, "executable"),
                    if c["sandboxed"].as_bool() == Some(true) {
                        format!("sandboxed ({})", s(c, "sandbox_engine"))
                    } else {
                        String::new()
                    }
                );
            }
        }),
        MsgCommand::Remote => out(request(Request::Remote(ipc::Remote::List))?, &|v| {
            for r in v.as_array().into_iter().flatten() {
                let kind = r["kind"].as_object().and_then(|k| k.iter().next());
                let what = match kind {
                    Some((k, caps)) => {
                        let on: Vec<&str> = caps
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(_, v)| v.as_bool() == Some(true))
                            .map(|(n, _)| n.as_str())
                            .collect();
                        format!("{k} ({})", on.join(", "))
                    }
                    None => String::new(),
                };
                println!(
                    "{:<6} {:<24} {:<34} ei: {}  barriers: {}{}{}",
                    s(r, "id"),
                    s(r, "app"),
                    what,
                    s(r, "eis"),
                    r["barriers"].as_array().map_or(0, Vec::len),
                    if r["enabled"].as_bool() == Some(true) {
                        "  enabled"
                    } else {
                        ""
                    },
                    match r["active"].as_u64() {
                        Some(a) => format!("  capturing ({a})"),
                        None => String::new(),
                    }
                );
            }
        }),
        MsgCommand::CaptureSessions => out(request(Request::CaptureSessions)?, &|v| {
            for c in v.as_array().into_iter().flatten() {
                let target = match c["target"].as_object().and_then(|t| t.iter().next()) {
                    Some((kind, body)) => format!(
                        "{kind} {}",
                        body.as_object()
                            .and_then(|b| b.values().next())
                            .map(|v| v.to_string().trim_matches('"').to_string())
                            .unwrap_or_default()
                    ),
                    None => s(c, "target"),
                };
                println!(
                    "{:<6} {:<24} {:<20} {:<8} {}{}",
                    s(c, "id"),
                    s(c, "protocol"),
                    target,
                    s(&c["client"], "pid"),
                    s(&c["client"], "executable"),
                    if c["cursor"].as_bool() == Some(true) {
                        "  (cursor)"
                    } else {
                        ""
                    }
                );
            }
        }),
        MsgCommand::StopCapture { id } => {
            request(Request::StopCapture { id })?;
        }
        MsgCommand::Protocols => out(request(Request::Protocols)?, &|v| {
            for p in v.as_array().into_iter().flatten() {
                println!("{}", p.as_str().unwrap_or(""));
            }
        }),
        MsgCommand::Focus { target } => action_on("focus".into(), &target)?,
        MsgCommand::Close { target } => action_on("close".into(), &target)?,
        MsgCommand::Kill { target } => action_on("kill".into(), &target)?,
        MsgCommand::Tint { color, ms, target } => action_on(tint_action(&color, ms), &target)?,
        MsgCommand::Workspace { workspace } => {
            request(Request::Action {
                action: action_from_args(&["workspace".into(), workspace])?,
                target: None,
            })?;
        }
        MsgCommand::MoveToWorkspace { workspace, target } => {
            request(Request::Action {
                action: action_from_args(&["move_to_workspace".into(), workspace])?,
                target: target.selector(),
            })?;
        }
        MsgCommand::KeyboardLayout { layout } => {
            request(Request::Action {
                action: action_from_args(&["switch_keyboard_layout".into(), layout])?,
                target: None,
            })?;
        }
        MsgCommand::Exit => {
            request(Request::Action {
                action: Value::String("exit".into()),
                target: None,
            })?;
        }
    }
    Ok(())
}

/// `tint gold` → `{"border_tint": "gold"}`; with `--ms`, `{"border_tint": {"color", "ms"}}`.
fn tint_action(color: &str, ms: Option<u64>) -> Value {
    match ms {
        None => serde_json::json!({ "border_tint": color }),
        Some(ms) => serde_json::json!({ "border_tint": { "color": color, "ms": ms } }),
    }
}

fn action_on(action: Value, target: &SelectorArgs) -> anyhow::Result<()> {
    let target = match target.selector() {
        Some(Selector::Pick) => {
            eprintln!("click a window…");
            let v = request(Request::Pick(PickKind::Window))?;
            let id = v["window"]["window"]["id"]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("cancelled"))?;
            Some(Selector::Id(id))
        }
        other => other,
    };
    request(Request::Action { action, target })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(args: &[&str]) -> Value {
        action_from_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn actions_from_cli_args() {
        assert_eq!(a(&["close"]), serde_json::json!("close"));
        assert_eq!(a(&["workspace", "3"]), serde_json::json!({"workspace": 3}));
        assert_eq!(
            a(&["workspace", "next"]),
            serde_json::json!({"workspace": "next"})
        );
        assert_eq!(
            a(&["spawn", "foot", "-e", "htop"]),
            serde_json::json!({"spawn": ["foot", "-e", "htop"]})
        );
        assert_eq!(a(&["spawn", "foot"]), serde_json::json!({"spawn": ["foot"]}));
        assert_eq!(
            a(&["snap-to-edge", "left"]),
            serde_json::json!({"snap_to_edge": "left"})
        );
        assert_eq!(
            a(&[r#"{"resize_relative":{"width":"10%"}}"#]),
            serde_json::json!({"resize_relative": {"width": "10%"}})
        );
        // Every produced value parses as a real Action.
        for v in [
            a(&["close"]),
            a(&["workspace", "3"]),
            a(&["spawn", "foot"]),
            a(&["snap-to-edge", "left"]),
        ] {
            serde_json::from_value::<crate::config::action::Action>(v).unwrap();
        }
    }

    #[test]
    fn virtual_mode_parses() {
        let m = parse_virtual_mode("2560x1440@119.88").unwrap();
        assert_eq!((m.width, m.height, m.refresh_mhz), (2560, 1440, 119_880));
        assert_eq!(parse_virtual_mode("1280x720").unwrap().refresh_mhz, 60_000);
        assert_eq!(parse_virtual_mode("1920x1080@60Hz").unwrap().refresh_mhz, 60_000);
        for bad in [
            "",
            "1280",
            "x720",
            "1280x",
            "0x720",
            "-1x5",
            "1280x720@0",
            "1280x720@abc",
        ] {
            assert!(parse_virtual_mode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn output_virtual_cli() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: MsgCommand,
        }
        let cli = Cli::try_parse_from(["t", "output-virtual", "add", "stream", "2560x1440@119.88"]).unwrap();
        match cli.cmd {
            MsgCommand::OutputVirtual {
                command: OutputVirtualCommand::Add { name, mode },
            } => {
                assert_eq!(name, "stream");
                assert_eq!(mode.refresh_mhz, 119_880);
            }
            other => panic!("{other:?}"),
        }
        let cli = Cli::try_parse_from(["t", "output-virtual", "remove", "--if-exists", "stream"]).unwrap();
        assert!(matches!(
            cli.cmd,
            MsgCommand::OutputVirtual {
                command: OutputVirtualCommand::Remove { if_exists: true, .. }
            }
        ));
        assert!(Cli::try_parse_from(["t", "output-virtual", "add", "stream", "nope"]).is_err());
        assert!(Cli::try_parse_from(["t", "output-virtual", "list"]).is_ok());
    }

    #[test]
    fn tint_actions() {
        assert_eq!(
            tint_action("gold", None),
            serde_json::json!({"border_tint": "gold"})
        );
        assert_eq!(
            tint_action("#eb6f92", Some(3000)),
            serde_json::json!({"border_tint": {"color": "#eb6f92", "ms": 3000}})
        );
        // The generic form says the same.
        assert_eq!(a(&["border-tint", "gold"]), tint_action("gold", None));
    }
}
