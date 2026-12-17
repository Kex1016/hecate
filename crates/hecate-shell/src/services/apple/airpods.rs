//! AirPods, through librepods (`AirPods.qml`; CakeOS: `cakeos.hardware = [ "airpods" ]`).
//!
//! librepods has no API for the batteries or the noise mode, so the shell runs it
//! (`librepods --hide --debug`, in the tray as usual) and reads what it logs: battery, which
//! bud is where, the noise mode, the name. The noise mode goes back through `librepods-ctl`.
//! Only one librepods can run: when one was started some other way, `external` is true, the
//! noise chips still work and the battery stays unknown until [`Command::TakeOver`].
//!
//! Pausing when a bud comes out: librepods does it itself in some setups; the shell also
//! pauses the player the moment either bud leaves an ear while both were in (`pause_on_remove`).

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as Process;

use crate::config::Config;
use crate::services::hub::{Backoff, Io, Service};

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub installed: bool,
    pub external: bool,
    pub running: bool,
    pub connected: bool,
    pub name: String,
    pub model_number: String,
    /// Percent, -1 for unknown.
    pub left: i32,
    pub right: i32,
    pub case_level: i32,
    pub headset: i32,
    /// `inEar`, `out`, `inCase` or `unknown`.
    pub left_state: String,
    pub right_state: String,
    /// `off`, `anc`, `transparency`, `adaptive` or empty.
    pub noise_mode: String,
    /// The bud librepods calls primary: `left` or `right`.
    pub primary: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            installed: false,
            external: false,
            running: false,
            connected: false,
            name: String::new(),
            model_number: String::new(),
            left: -1,
            right: -1,
            case_level: -1,
            headset: -1,
            left_state: "unknown".into(),
            right_state: "unknown".into(),
            noise_mode: String::new(),
            primary: "left".into(),
        }
    }
}

impl State {
    pub fn is_headset(&self) -> bool {
        self.headset >= 0 && self.left < 0 && self.right < 0
    }

    pub fn left_in(&self) -> bool {
        self.left_state == "inEar"
    }

    pub fn right_in(&self) -> bool {
        self.right_state == "inEar"
    }

    /// Everything that was learned over the connection is forgotten.
    pub fn reset(&mut self) {
        let (installed, external, running) = (self.installed, self.external, self.running);
        *self = State {
            installed,
            external,
            running,
            ..State::default()
        };
    }

    /// The lower of the two buds' levels (the headset's when it is one), -1 for unknown.
    pub fn lower_bud(&self) -> i32 {
        if self.is_headset() {
            return self.headset;
        }
        [self.left, self.right]
            .into_iter()
            .filter(|v| *v >= 0)
            .min()
            .unwrap_or(-1)
    }
}

/// The modes the chips offer: `(id, label, librepods-ctl argument)`.
pub const MODES: [(&str, &str, &str); 4] = [
    ("off", "off", "noise:off"),
    ("anc", "noise cancel", "noise:anc"),
    ("transparency", "transparency", "noise:transparency"),
    ("adaptive", "adaptive", "noise:adaptive"),
];

#[derive(Debug)]
pub enum Command {
    SetNoise(String),
    /// Raise librepods's own window.
    OpenApp,
    /// Stop the librepods that runs on its own and start one here.
    TakeOver,
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n == 'm' || n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn level(text: &str) -> i32 {
    text.trim()
        .parse::<i32>()
        .ok()
        .filter(|v| (0..=100).contains(v))
        .unwrap_or(-1)
}

/// The number before the next `%` after `label` in `line`.
fn percent_after(line: &str, label: &str) -> Option<i32> {
    let rest = &line[line.find(label)? + label.len()..];
    let end = rest.find('%')?;
    Some(level(rest[..end].trim()))
}

fn ear_state(word: &str) -> &'static str {
    match word {
        "InEar" => "inEar",
        "NotInEar" => "out",
        "InCase" => "inCase",
        _ => "unknown",
    }
}

/// The state word after `Primary -` or `Secondary -`: `NotInEar` before `InEar`.
fn state_after(line: &str, label: &str) -> Option<&'static str> {
    let rest = line[line.find(label)? + label.len()..].trim_start();
    ["NotInEar", "InEar", "InCase", "Disconnected"]
        .into_iter()
        .find(|w| {
            rest.contains(w)
                && rest
                    .find(w)
                    .is_some_and(|i| rest[..i].chars().all(|c| !c.is_alphanumeric() || c == ':'))
        })
        .map(ear_state)
        .or(Some("unknown"))
}

fn noise_name(word: &str) -> Option<&'static str> {
    Some(match word {
        "Off" | "0" => "off",
        "NoiseCancellation" | "1" => "anc",
        "Transparency" | "2" => "transparency",
        "Adaptive" | "3" => "adaptive",
        _ => return None,
    })
}

/// One line of librepods's log folded into the state. Returns true when a bud left an ear
/// while both were in.
pub fn parse_line(s: &mut State, raw: &str) -> bool {
    let line = strip_ansi(raw).replace('"', "");
    let line = line.trim();
    if let Some(at) = line.find("Battery status:") {
        let rest = &line[at..];
        if rest.contains("Headset:") {
            s.connected = true;
            s.headset = percent_after(rest, "Headset:").unwrap_or(-1);
            s.left = -1;
            s.right = -1;
            s.case_level = -1;
        } else if rest.contains("Left:") && rest.contains("Right:") && rest.contains("Case:") {
            s.connected = true;
            s.left = percent_after(rest, "Left:").unwrap_or(-1);
            s.right = percent_after(rest, "Right:").unwrap_or(-1);
            s.case_level = percent_after(rest, "Case:").unwrap_or(-1);
            s.headset = -1;
        }
    } else if let Some(at) = line.find("Primary Pod:") {
        let rest = &line[at + "Primary Pod:".len()..];
        s.primary = if rest.contains("Right") {
            "right".into()
        } else {
            "left".into()
        };
    } else if line.contains("Primary -") && line.contains("Secondary -") {
        let primary = state_after(line, "Primary -").unwrap_or("unknown");
        let secondary = state_after(line, "Secondary -").unwrap_or("unknown");
        let (l, r) = if s.primary == "left" {
            (primary, secondary)
        } else {
            (secondary, primary)
        };
        let both_in = s.left_in() && s.right_in();
        s.left_state = l.into();
        s.right_state = r.into();
        s.connected = true;
        return both_in && !(s.left_in() && s.right_in());
    } else if line.contains("Noise control mode received:")
        || line.contains("Noise control mode is already set to:")
    {
        let tail = line.rsplit(':').next().unwrap_or("");
        let word = tail
            .trim()
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or("");
        if let Some(m) = noise_name(word) {
            s.noise_mode = m.into();
        }
    } else if let Some(at) = line.find("Device Name:") {
        s.name = line[at + "Device Name:".len()..].trim().to_owned();
    } else if let Some(at) = line.find("Model Number:") {
        s.model_number = line[at + "Model Number:".len()..].trim().to_owned();
    } else if line.contains("Connected to device, sending initial packets") {
        s.connected = true;
    } else if line.contains("Device disconnected:") {
        s.reset();
    }
    false
}

/// `missing`, `external` or `free`.
async fn probe() -> &'static str {
    let script = r#"command -v librepods >/dev/null && command -v librepods-ctl >/dev/null || { echo missing; exit 0; }
if pgrep -u "$(id -u)" -f "(^|/)\.?librepods(-wrapped)?( |$)" >/dev/null; then echo external; else echo free; fi"#;
    let out = Process::new("sh").args(["-c", script]).output().await;
    match out
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    {
        Ok(s) if s == "external" => "external",
        Ok(s) if s == "free" => "free",
        _ => "missing",
    }
}

fn wanted(c: &Config) -> bool {
    c.apple.airpods.enable
}

pub struct AirPods;

impl Service for AirPods {
    const NAME: &'static str = "apple-airpods";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            let config: Arc<Config> = io.config.borrow().clone();
            if !wanted(&config) {
                io.state.set(State::default());
                if io.config.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let answer = probe().await;
            io.state.modify(|s| {
                s.installed = answer != "missing";
                s.external = answer == "external";
            });
            if answer != "free" {
                // nothing to run: only the chips (when external) and a look every little while
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    c = io.commands.recv() => {
                        let Some(c) = c else { return };
                        if let Command::TakeOver = c { take_over().await; } else { control(&mut io, c); }
                    }
                    ch = io.config.changed() => { if ch.is_err() { return } }
                }
                continue;
            }
            let child = Process::new("sh")
                .args(["-c", "exec librepods --hide --debug 2>&1"])
                .env("QT_FORCE_STDERR_LOGGING", "1")
                .env("QT_LOGGING_RULES", "librepods.*=true")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn();
            let Ok(mut child) = child else {
                backoff.wait().await;
                continue;
            };
            backoff.started();
            io.state.modify(|s| s.running = true);
            let Some(stdout) = child.stdout.take() else {
                continue;
            };
            let mut lines = BufReader::new(stdout).lines();
            loop {
                tokio::select! {
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { break };
                        let mut removed = false;
                        io.state.modify(|s| removed = parse_line(s, &line));
                        if removed && io.config.borrow().apple.airpods.pause_on_remove {
                            crate::services::Handle::<crate::services::mpris::Mpris>::get()
                                .send(crate::services::mpris::Command::Pause(None));
                        }
                    }
                    c = io.commands.recv() => {
                        let Some(c) = c else { return };
                        control(&mut io, c);
                    }
                    ch = io.config.changed() => {
                        if ch.is_err() { return }
                        if !wanted(&io.config.borrow()) { break }
                    }
                }
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            io.state.modify(|s| {
                s.reset();
                s.running = false;
            });
            backoff.wait().await;
        }
    }
}

fn control(io: &mut Io<AirPods>, c: Command) {
    match c {
        Command::SetNoise(id) => {
            let st = io.state.get();
            let Some((_, _, ctl)) = MODES.iter().find(|m| m.0 == id) else {
                return;
            };
            if !(st.running || st.external) {
                return;
            }
            io.state.modify(|s| s.noise_mode = id.clone());
            let _ = Process::new("librepods-ctl").arg(ctl).spawn();
        }
        Command::OpenApp => {
            let _ = Process::new("librepods-ctl").arg("reopen").spawn();
        }
        Command::TakeOver => {}
    }
}

async fn take_over() {
    let _ = Process::new("sh")
        .args([
            "-c",
            r#"pkill -u "$(id -u)" -f "(^|/)\.?librepods(-wrapped)?( |$)"; sleep 1"#,
        ])
        .status()
        .await;
}

#[cfg(test)]
mod tests;
