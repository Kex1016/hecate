//! iCloud Drive at `~/iCloud`, through rclone's iclouddrive backend (`Drive.qml`), and in the
//! file manager's sidebar (a GTK bookmark and, once Dolphin wrote its places file, a KDE place).
//!
//! The mount runs as a transient user unit (`hecate-icloud-drive`), so it outlives a shell
//! restart. Files are cached on disk (`--vfs-cache-mode full`); rclone's remote control socket
//! says what is still uploading. Signing in runs `scripts/apple/icloud-drive-signin.sh` in a
//! terminal. rclone can't reach iCloud Drive with Advanced Data Protection on.

use std::time::Duration;

use serde_json::Value;
use tokio::process::Command as Process;

use crate::config::Config;
use crate::services::hub::{Io, Service};

pub const UNIT: &str = "hecate-icloud-drive";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// Files in it still uploading.
    pub syncing: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub installed: bool,
    pub configured: bool,
    pub mounted: bool,
    /// `idle`, `missing`, `mounting`, `ok`, `signIn` or `error`.
    pub status: String,
    pub message: String,
    pub entries: Vec<Entry>,
    pub uploading: u64,
    /// (used, total) bytes.
    pub quota: Option<(u64, u64)>,
    pub mount_point: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            installed: false,
            configured: false,
            mounted: false,
            status: "idle".into(),
            message: String::new(),
            entries: vec![],
            uploading: 0,
            quota: None,
            mount_point: String::new(),
        }
    }
}

#[derive(Debug)]
pub enum Command {
    Mount,
    Unmount,
    SignIn,
    Open,
    Refresh,
}

pub fn mount_point(config: &Config) -> String {
    let p = &config.apple.drive.path;
    let p = if p.is_empty() { "~/iCloud" } else { p };
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None => p.to_owned(),
    }
}

fn remote(config: &Config) -> String {
    let r = &config.apple.drive.remote;
    if r.is_empty() { "icloud".into() } else { r.clone() }
}

/// rclone's remote control, which asks nobody for a password: only in the user's own runtime
/// directory, never where others can get at it. Without one there is no mount.
fn socket() -> Option<String> {
    socket_in(std::env::var("XDG_RUNTIME_DIR").ok())
}

fn socket_in(run: Option<String>) -> Option<String> {
    let run = run.filter(|r| r.starts_with('/'))?;
    Some(format!("{run}/hecate-icloud-drive.sock"))
}

/// `path` as a `file://` address has it; nothing in it means anything to grep or sed.
fn uri_path(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A script that takes longer than this is hanging on a network that went away.
const LIMIT: Duration = Duration::from_secs(60);

/// $1 remote, $2 folder, $3 unit, $4 socket, $5 the folder in a `file://` address.
pub const MOUNT_SCRIPT: &str = r#"mkdir -p "$2" || { echo "error cannot create $2"; exit 0; }
if ! systemctl --user is-active --quiet "$3"; then
    systemctl --user reset-failed "$3" 2>/dev/null
    rm -f "$4"
    systemd-run --user --quiet --collect --unit="$3" -p Restart=on-failure -p RestartSec=30 \
        -p StartLimitIntervalSec=600 -p StartLimitBurst=3 \
        rclone mount "$1:" "$2" --vfs-cache-mode full --dir-cache-time 5m --poll-interval 1m \
        --rc --rc-addr "unix://$4" --rc-no-auth || { echo "error systemd-run failed"; exit 0; }
fi
for i in 1 2 3 4 5 6 7 8 9 10; do mountpoint -q "$2" && break; sleep 1; done
if mountpoint -q "$2"; then echo ok; else echo "error $(journalctl --user -u "$3" -n 3 --no-pager -o cat 2>/dev/null | tail -n 1)"; fi
b="${XDG_CONFIG_HOME:-$HOME/.config}/gtk-3.0/bookmarks"; mkdir -p "$(dirname "$b")"; touch "$b"
grep -q "^file://$5 " "$b" 2>/dev/null || echo "file://$5 iCloud" >> "$b"
p="${XDG_DATA_HOME:-$HOME/.local/share}/user-places.xbel"
if [ -f "$p" ] && ! grep -qF "href=\"file://$5\"" "$p"; then
    sed -i "s|</xbel>| <bookmark href=\"file://$5\"><title>iCloud</title><info><metadata owner=\"http://freedesktop.org\"><bookmark:icon name=\"folder-cloud\"/></metadata></info></bookmark>\n</xbel>|" "$p"
fi"#;

pub const PROBE_SCRIPT: &str = r#"command -v rclone >/dev/null || { echo missing; exit 0; }
rclone listremotes --long 2>/dev/null | grep -q "^$1:[[:space:]]*iclouddrive" && echo configured
mountpoint -q "$2" && echo mounted"#;

pub const LIST_SCRIPT: &str = r#"cd "$1" 2>/dev/null || exit 0
for f in * .[!.]*; do [ -e "$f" ] || continue; if [ -d "$f" ]; then echo "d $f"; else echo "f $f"; fi; done
echo "::queue"
rclone rc --unix-socket "$2" vfs/queue 2>/dev/null"#;

/// `(installed, configured, mounted)` from the probe's words.
pub fn parse_probe(text: &str) -> (bool, bool, bool) {
    let words: Vec<&str> = text.lines().map(str::trim).collect();
    (
        !words.contains(&"missing"),
        words.contains(&"configured"),
        words.contains(&"mounted"),
    )
}

/// The folder's entries (directories first, then by name) and how many files are uploading.
pub fn parse_list(text: &str) -> (Vec<Entry>, u64) {
    let all: Vec<&str> = text.lines().collect();
    let marker = all.iter().position(|l| *l == "::queue");
    let names = &all[..marker.unwrap_or(all.len())];
    let queue_text = marker.map(|m| all[m + 1..].join("\n")).unwrap_or_default();
    let queue = serde_json::from_str::<Value>(if queue_text.trim().is_empty() {
        "{}"
    } else {
        &queue_text
    })
    .ok()
    .and_then(|v| v["queue"].as_array().cloned())
    .unwrap_or_default();
    let mut counts = std::collections::HashMap::<String, u64>::new();
    for item in &queue {
        let top = item["name"]
            .as_str()
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("")
            .to_owned();
        *counts.entry(top).or_default() += 1;
    }
    let mut entries: Vec<Entry> = names
        .iter()
        .filter(|l| l.len() > 2 && (l.starts_with("d ") || l.starts_with("f ")))
        .map(|l| Entry {
            name: l[2..].to_owned(),
            dir: l.starts_with('d'),
            syncing: counts.get(&l[2..]).copied().unwrap_or(0),
        })
        .collect();
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    (entries, queue.len() as u64)
}

/// `operations/about`: (used, total), none without a total.
pub fn parse_about(text: &str) -> Option<(u64, u64)> {
    let v: Value = serde_json::from_str(text).ok()?;
    let total = v["total"].as_u64().unwrap_or(0);
    let used = v["used"].as_u64().unwrap_or(0);
    (total > 0).then_some((used, total))
}

/// What the mount script said: `ok`, or an error that may be a sign-in problem.
pub fn mount_result(answer: &str) -> (&'static str, String) {
    let first = answer.lines().next().unwrap_or("").trim();
    if first == "ok" {
        return ("ok", String::new());
    }
    let why = first.strip_prefix("error").unwrap_or(first).trim().to_owned();
    let low = why.to_lowercase();
    if ["auth", "2fa", "two-factor", "401", "403", "token", "session"]
        .iter()
        .any(|w| low.contains(w))
    {
        ("signIn", "sign in to iCloud again".into())
    } else {
        ("error", why)
    }
}

/// What the script printed; `None` when it could not run or took longer than [`LIMIT`].
async fn sh(script: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Process::new("sh");
    cmd.arg("-c").arg(script).arg("drive").args(args);
    output(cmd, LIMIT).await
}

async fn output(mut cmd: Process, limit: Duration) -> Option<String> {
    let out = tokio::time::timeout(limit, cmd.kill_on_drop(true).output())
        .await
        .ok()?
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A command in the user's terminal: `xdg-terminal-exec` when there is one, else `apps.terminal`.
fn open_terminal(script: &str, terminal: &str) {
    crate::panels::claude::detach(
        &[
            "sh".into(),
            "-c".into(),
            r#"if command -v xdg-terminal-exec >/dev/null; then exec xdg-terminal-exec sh -c "$1"; else exec $2 sh -c "$1"; fi"#.into(),
            "terminal".into(),
            script.into(),
            if terminal.is_empty() { crate::config::TERMINAL.into() } else { terminal.into() },
        ],
        None,
    );
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub struct Drive;

impl Drive {
    async fn probe(io: &Io<Self>, config: &Config) {
        let Some(text) = sh(PROBE_SCRIPT, &[&remote(config), &mount_point(config)]).await else {
            return;
        };
        let (installed, configured, mounted) = parse_probe(&text);
        io.state.modify(|s| {
            s.installed = installed;
            s.configured = configured;
            s.mounted = mounted;
            s.mount_point = mount_point(config);
            if !installed {
                s.status = "missing".into();
            } else if mounted {
                s.status = "ok".into();
            }
        });
    }

    async fn mount(io: &Io<Self>, config: &Config) {
        io.state.modify(|s| s.status = "mounting".into());
        let folder = mount_point(config);
        let answer = match socket() {
            Some(socket) => {
                let uri = uri_path(&folder);
                sh(MOUNT_SCRIPT, &[&remote(config), &folder, UNIT, &socket, &uri])
                    .await
                    .unwrap_or_else(|| "error mounting took too long".into())
            }
            None => "error there is no private runtime directory (XDG_RUNTIME_DIR)".into(),
        };
        let (status, message) = mount_result(&answer);
        io.state.modify(|s| {
            s.mounted = status == "ok";
            s.status = status.into();
            s.message = message;
        });
    }

    async fn refresh(io: &Io<Self>, config: &Config) {
        if !io.state.get().mounted {
            return;
        }
        let socket = socket().unwrap_or_default();
        let Some(text) = sh(LIST_SCRIPT, &[&mount_point(config), &socket]).await else {
            return;
        };
        let (entries, uploading) = parse_list(&text);
        io.state.modify(|s| {
            s.entries = entries;
            s.uploading = uploading;
        });
    }

    async fn quota(io: &Io<Self>, config: &Config) {
        if !io.state.get().mounted {
            return;
        }
        let mut cmd = Process::new("rclone");
        cmd.args([
            "rc",
            "--unix-socket",
            &socket().unwrap_or_default(),
            "operations/about",
        ])
        .arg(format!("fs={}:", remote(config)));
        let q = output(cmd, LIMIT).await.and_then(|o| parse_about(&o));
        io.state.modify(|s| s.quota = q);
    }
}

impl Service for Drive {
    const NAME: &'static str = "apple-drive";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut every = tokio::time::interval(Duration::from_secs(15));
        let mut ticks = 0u64;
        let mut last_wanted = false;
        loop {
            let config = io.config.borrow().clone();
            let wanted = config.apple.drive.enable;
            if wanted && !last_wanted {
                Self::probe(&io, &config).await;
                let s = io.state.get();
                if s.installed && s.configured && !s.mounted && s.status != "signIn" && s.status != "error" {
                    Self::mount(&io, &config).await;
                }
                Self::refresh(&io, &config).await;
                Self::quota(&io, &config).await;
            } else if !wanted && last_wanted {
                unmount(&io).await;
            }
            last_wanted = wanted;
            tokio::select! {
                _ = every.tick(), if wanted => {
                    ticks += 1;
                    Self::refresh(&io, &config).await;
                    if ticks.is_multiple_of(40) { Self::quota(&io, &config).await; }
                }
                c = io.commands.recv() => {
                    let Some(c) = c else { return };
                    match c {
                        Command::Mount => {
                            let s = io.state.get();
                            if s.installed && s.configured { Self::mount(&io, &config).await; }
                        }
                        Command::Unmount => unmount(&io).await,
                        Command::Refresh => { Self::probe(&io, &config).await; Self::refresh(&io, &config).await; }
                        Command::Open => { crate::panels::claude::detach(&["xdg-open".into(), mount_point(&config)], None); }
                        Command::SignIn => {
                            let script = crate::services::claude::bridge::script("apple/icloud-drive-signin.sh");
                            let line = format!(
                                "export PATH={}; bash {} {} {}",
                                quote(&std::env::var("PATH").unwrap_or_default()),
                                quote(&script.to_string_lossy()),
                                quote(&remote(&config)),
                                quote(&config.apple.apple_id),
                            );
                            open_terminal(&line, &config.apps.terminal);
                        }
                    }
                }
                ch = io.config.changed() => { if ch.is_err() { return } }
            }
        }
    }
}

async fn unmount(io: &Io<Drive>) {
    let mut cmd = Process::new("systemctl");
    cmd.args(["--user", "stop", UNIT]);
    // systemd itself gives a stop that hangs up after a while
    output(cmd, 2 * LIMIT).await;
    io.state.modify(|s| {
        s.mounted = false;
        s.entries.clear();
        s.quota = None;
        s.status = "idle".into();
    });
}

#[cfg(test)]
mod tests;
