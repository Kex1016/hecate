//! Flatpak apps and runtimes waiting for an update, read from the `flatpak` command line, and
//! what each new version asks for beyond the installed one. The parsing is pure; [`check`]
//! and the few other async functions run the command.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::run::{Output, run};

/// Which installation a ref is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Inst {
    User,
    System,
}

impl Inst {
    pub fn flag(self) -> &'static str {
        match self {
            Inst::User => "--user",
            Inst::System => "--system",
        }
    }
}

/// One ref with a newer commit in its remote.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    /// The installed and the new version; a short commit where the app names none.
    pub from: String,
    pub to: String,
    pub branch: String,
    pub origin: String,
    /// The full ref, `app/org.x/x86_64/stable`.
    pub reference: String,
    pub inst: Inst,
    pub runtime: bool,
    /// Bytes to fetch.
    pub size: u64,
    /// Open now: the old version keeps running until it is closed.
    pub running: bool,
    /// What the new version may do that the installed one could not. An app with any of
    /// these waits for a yes of its own.
    pub more: Vec<Ask>,
}

impl App {
    pub fn asks_more(&self) -> bool {
        !self.more.is_empty()
    }
}

/// What the check found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    /// Waiting updates, apps before runtimes.
    pub apps: Vec<App>,
    /// Installed apps (not runtimes).
    pub installed: usize,
}

impl Report {
    pub fn to_fetch(&self) -> u64 {
        self.apps.iter().map(|a| a.size).sum()
    }
}

/// One thing a version may do that another may not, in words.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ask {
    /// "read and change everything in ~/documents"
    pub what: String,
    /// What the installed version had instead, when that says something: "read only".
    pub before: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    #[serde(default)]
    name: String,
    #[serde(default)]
    application_id: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    installation: String,
    #[serde(default, rename = "ref")]
    reference: String,
    #[serde(default)]
    options: String,
    #[serde(default)]
    active_commit: String,
}

#[derive(Debug, Deserialize)]
struct Waiting {
    #[serde(default)]
    name: String,
    #[serde(default)]
    application_id: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    origin: String,
    #[serde(default, rename = "ref")]
    reference: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    download_size: String,
}

/// flatpak prints nothing at all, not `[]`, when there is nothing to list.
fn json_list<T: for<'de> Deserialize<'de>>(text: &str) -> Result<Vec<T>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(text).map_err(|_| "couldn't read flatpak's answer".to_owned())
}

/// `192.5 kB` (flatpak counts in thousands, with a no-break space).
pub fn parse_size(s: &str) -> u64 {
    let s = s.replace('\u{a0}', " ");
    let mut parts = s.split_whitespace().filter(|p| *p != "<" && *p != "?");
    let Some(n) = parts.next().and_then(|n| n.replace(',', ".").parse::<f64>().ok()) else {
        return 0;
    };
    let scale = match parts.next() {
        Some("kB") => 1e3,
        Some("MB") => 1e6,
        Some("GB") => 1e9,
        Some("TB") => 1e12,
        _ => 1.,
    };
    (n * scale) as u64
}

fn short(commit: &str) -> String {
    commit.chars().take(7).collect()
}

/// The ref without its `app/` or `runtime/` kind, as `flatpak list` writes it.
fn bare(reference: &str) -> &str {
    reference
        .strip_prefix("app/")
        .or_else(|| reference.strip_prefix("runtime/"))
        .unwrap_or(reference)
}

/// The waiting refs of one installation, matched to what is installed there.
fn join(inst: Inst, waiting: Vec<Waiting>, installed: &[Listed]) -> Vec<App> {
    waiting
        .into_iter()
        .filter_map(|w| {
            let here = installed
                .iter()
                .find(|l| inst_of(l) == Some(inst) && l.reference == bare(&w.reference))?;
            let runtime = w.reference.starts_with("runtime/") || here.options.starts_with("runtime");
            let from = if here.version.is_empty() {
                short(&here.active_commit)
            } else {
                here.version.clone()
            };
            // an unchanged version number (a rebuild) is told apart by the commit
            let to = if w.version.is_empty() || w.version == here.version {
                short(&w.commit)
            } else {
                w.version
            };
            let name = if !w.name.is_empty() && !runtime {
                w.name
            } else if !here.name.is_empty() && !runtime {
                here.name.clone()
            } else {
                format!("{} {}", w.application_id, w.branch)
            };
            Some(App {
                id: w.application_id,
                name,
                from,
                to,
                branch: w.branch,
                origin: if w.origin.is_empty() {
                    here.origin.clone()
                } else {
                    w.origin
                },
                reference: w.reference,
                inst,
                runtime,
                size: parse_size(&w.download_size),
                running: false,
                more: Vec::new(),
            })
        })
        .collect()
}

fn inst_of(l: &Listed) -> Option<Inst> {
    match l.installation.as_str() {
        "user" => Some(Inst::User),
        "system" => Some(Inst::System),
        // a third installation someone configured: left to the command line
        _ => None,
    }
}

// ---- permissions ----------------------------------------------------------------------

/// The permission parts of a ref's metadata (a key file).
#[derive(Debug, Default, PartialEq)]
pub struct Perms {
    /// `shared`, `sockets`, `devices`, `features` and USB entries.
    flags: BTreeSet<(String, String)>,
    /// Path to access: 1 read, 2 write, 3 write and create.
    files: BTreeMap<String, u8>,
    /// (bus, name) to policy: 1 see, 2 talk, 3 own.
    names: BTreeMap<(String, String), u8>,
    /// Other `[Policy ...]` entries.
    other: BTreeSet<(String, String)>,
}

pub fn parse_perms(metadata: &str) -> Perms {
    let mut p = Perms::default();
    let mut section = "";
    for line in metadata.lines() {
        let line = line.trim();
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let values = value.split(';').filter(|v| !v.is_empty());
        match section {
            "Context" | "USB Devices" => match key {
                "filesystems" => {
                    for v in values.filter(|v| !v.starts_with('!')) {
                        let (path, level) = match v.rsplit_once(':') {
                            Some((path, "ro")) => (path, 1),
                            Some((path, "rw")) => (path, 2),
                            Some((path, "create")) => (path, 3),
                            _ => (v, 2),
                        };
                        p.files.insert(path.to_owned(), level);
                    }
                }
                "shared" | "sockets" | "devices" | "features" | "enumerable-devices" => {
                    for v in values.filter(|v| !v.starts_with('!')) {
                        p.flags.insert((key.to_owned(), v.to_owned()));
                    }
                }
                _ => {}
            },
            "Session Bus Policy" | "System Bus Policy" => {
                let level = match value {
                    "see" => 1,
                    "talk" => 2,
                    "own" => 3,
                    _ => 0,
                };
                if level > 0 {
                    p.names.insert((section.to_owned(), key.to_owned()), level);
                }
            }
            s if s.starts_with("Policy ") => {
                for v in values.filter(|v| !v.starts_with('!')) {
                    p.other.insert((format!("{s} {key}"), v.to_owned()));
                }
            }
            _ => {}
        }
    }
    p
}

fn flag_words(key: &str, value: &str) -> String {
    let words = match (key, value) {
        ("shared", "network") => "use the network",
        ("shared", "ipc") => "share memory with other programs",
        ("sockets", "x11") => "use X11, where it can watch other X11 windows and keys",
        ("sockets", "fallback-x11") => "use X11 where there is no Wayland",
        ("sockets", "wayland") => "show windows",
        ("sockets", "pulseaudio") => "play and record sound",
        ("sockets", "session-bus") => "talk to every program in your session",
        ("sockets", "system-bus") => "talk to every system service",
        ("sockets", "ssh-auth") => "use your SSH keys",
        ("sockets", "gpg-agent") => "use your GPG keys",
        ("sockets", "pcsc") => "use smart cards",
        ("sockets", "cups") => "print",
        ("devices", "all") => "use every device, camera and microphone included",
        ("devices", "dri") => "use the graphics card",
        ("devices", "input") => "read your input devices",
        ("devices", "kvm") => "run virtual machines",
        ("devices", "usb") => "use USB devices",
        ("features", "devel") => "trace and debug processes",
        ("features", "bluetooth") => "use Bluetooth",
        _ => return format!("{key}: {value}"),
    };
    words.to_owned()
}

/// `xdg-documents` as a person writes it.
fn path_words(path: &str) -> String {
    if path == "home" || path == "~" {
        return "your home folder".into();
    }
    if path == "host" {
        return "your files and the system's".into();
    }
    if path == "host-etc" {
        return "the system's settings".into();
    }
    if path == "host-os" {
        return "the system's programs".into();
    }
    let (head, rest) = path.split_once('/').unwrap_or((path, ""));
    let head = match head {
        "xdg-desktop" => "~/desktop",
        "xdg-documents" => "~/documents",
        "xdg-download" => "~/downloads",
        "xdg-music" => "~/music",
        "xdg-pictures" => "~/pictures",
        "xdg-videos" => "~/videos",
        "xdg-config" => "~/.config",
        "xdg-data" => "~/.local/share",
        "xdg-cache" => "~/.cache",
        "xdg-public-share" => "~/public",
        "xdg-templates" => "~/templates",
        "xdg-run" => "the session's runtime folder",
        other => other,
    };
    if rest.is_empty() {
        head.to_owned()
    } else {
        format!("{head}/{rest}")
    }
}

/// What `new` may do that `old` may not.
pub fn asks_more(old: &Perms, new: &Perms) -> Vec<Ask> {
    let mut more = Vec::new();
    for (key, value) in new.flags.difference(&old.flags) {
        // `all` already covered every single device
        let covered = key == "devices" && old.flags.contains(&("devices".into(), "all".into()))
            || key == "sockets"
                && value == "fallback-x11"
                && old.flags.contains(&(key.clone(), "x11".into()));
        if !covered {
            more.push(Ask {
                what: flag_words(key, value),
                before: None,
            });
        }
    }
    let wider = ["host", "home"];
    for (path, &level) in &new.files {
        let had = old.files.get(path).copied();
        // `home` covers paths in the home folder, `host` everything
        let under_home = path.starts_with("xdg-") && !path.starts_with("xdg-run") || path.starts_with("~/");
        let covered = had.is_some_and(|h| h >= level)
            || old
                .files
                .get("host")
                .is_some_and(|&h| h >= level && !path.starts_with("xdg-run"))
            || under_home && old.files.get("home").is_some_and(|&h| h >= level);
        if covered {
            continue;
        }
        let verb = if level == 1 { "read" } else { "read and change" };
        let what = if wider.contains(&path.as_str()) {
            format!("{verb} everything in {}", path_words(path))
        } else {
            format!("{verb} {}", path_words(path))
        };
        let before = match had {
            Some(1) => Some("read only".to_owned()),
            Some(_) => None,
            None if old.files.is_empty() => Some("only its own folder".to_owned()),
            None => None,
        };
        more.push(Ask { what, before });
    }
    for ((bus, name), &level) in &new.names {
        let had = old.names.get(&(bus.clone(), name.clone())).copied().unwrap_or(0);
        if had >= level {
            continue;
        }
        let what = if name == "org.freedesktop.Flatpak" && level >= 2 {
            "run any program on this computer, outside its sandbox".to_owned()
        } else {
            let verb = match level {
                1 => "see",
                2 => "talk to",
                _ => "answer as",
            };
            let which = if bus.starts_with("System") {
                "the system service "
            } else {
                ""
            };
            format!("{verb} {which}{name}")
        };
        more.push(Ask { what, before: None });
    }
    for (key, value) in new.other.difference(&old.other) {
        more.push(Ask {
            what: format!("{key}: {value}"),
            before: None,
        });
    }
    more
}

// ---- progress of an update --------------------------------------------------------------

/// What a line of `flatpak update` says about how far it is, 0 to 1: `Updating 2/3… ███ 40%`.
pub fn progress(line: &str) -> Option<f32> {
    let percent = line.split_whitespace().rev().find_map(|w| w.strip_suffix('%'))?;
    let percent: f32 = percent.parse().ok()?;
    let step = line
        .split_whitespace()
        .nth(1)
        .and_then(|w| w.trim_end_matches(['…', '.']).split_once('/'))
        .and_then(|(n, of)| Some((n.parse::<f32>().ok()?, of.parse::<f32>().ok()?)));
    let part = percent.clamp(0., 100.) / 100.;
    Some(match step {
        Some((n, of)) if of >= 1. && n >= 1. => ((n - 1. + part) / of).clamp(0., 1.),
        _ => part,
    })
}

/// The speed and time left a progress line ends with, `4.2 MB/s 00:06`, when it has them.
pub fn speed(line: &str) -> Option<String> {
    let line = line.replace('\u{a0}', " ");
    let after = line.rsplit_once('%')?.1.trim();
    (after.contains("/s") && !after.starts_with("0 "))
        .then(|| after.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Why an update failed, in a person's words, and whether it was the disk.
pub fn failure(lines: &[String]) -> (String, bool) {
    let all = lines.join("\n").to_lowercase();
    if all.contains("no space left") || all.contains("min-free-space") {
        return ("the disk is full".into(), true);
    }
    let why = lines
        .iter()
        .rev()
        .find_map(|l| {
            l.trim()
                .strip_prefix("error:")
                .or_else(|| l.trim().strip_prefix("Error:"))
        })
        .or_else(|| {
            lines
                .iter()
                .rev()
                .map(String::as_str)
                .find(|l| !l.trim().is_empty())
        })
        .unwrap_or("flatpak gave no reason");
    (why.trim().to_owned(), false)
}

/// Why a remote could not be asked.
fn check_error(origin: &str, out: &Output) -> String {
    let text = out.stderr.to_lowercase();
    let remote = if origin.is_empty() { "the remote" } else { origin };
    if [
        "could not connect",
        "resolve host",
        "resolving",
        "timed out",
        "while fetching",
    ]
    .iter()
    .any(|w| text.contains(w))
    {
        return format!("{remote} didn't answer");
    }
    out.stderr
        .lines()
        .find_map(|l| l.strip_prefix("error: "))
        .map_or_else(|| "flatpak failed".to_owned(), str::to_owned)
}

// ---- release notes ----------------------------------------------------------------------

/// What the remote's catalogue says about a new version.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notes {
    pub version: String,
    /// Unix seconds.
    pub released: Option<i64>,
    pub verified: bool,
    /// One line or bullet each.
    pub lines: Vec<String>,
}

/// The longest component read from a catalogue, and how many note lines are kept.
const COMPONENT_MAX: usize = 512 * 1024;
const NOTE_LINES: usize = 12;

fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Text as it may be drawn: no control characters, runs of space made one.
fn clean(s: &str) -> String {
    entities(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

/// The value of `name="..."` in a tag.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

/// The newest release's notes, and the verification mark, out of one component.
fn component_notes(component: &str) -> Notes {
    let mut notes = Notes {
        verified: component.contains("\"flathub::verification::verified\">true<"),
        ..Notes::default()
    };
    let Some(start) = component.find("<release ") else {
        return notes;
    };
    let release = &component[start..];
    let head_end = release.find('>').unwrap_or(release.len());
    let head = &release[..head_end];
    notes.version = attr(head, "version").map(clean).unwrap_or_default();
    notes.released = attr(head, "timestamp").and_then(|t| t.parse().ok());
    if head.ends_with('/') {
        return notes;
    }
    let body = &release[head_end..release.find("</release>").unwrap_or(release.len())];
    // the description without a language is the original
    let Some(from) = body.find("<description>") else {
        return notes;
    };
    let text = &body[from + "<description>".len()..];
    let text = &text[..text.find("</description>").unwrap_or(text.len())];
    let mut blocks = Vec::new();
    let mut rest = text;
    while blocks.len() < NOTE_LINES {
        let Some(end) = [rest.find("</p>"), rest.find("</li>")]
            .into_iter()
            .flatten()
            .min()
        else {
            break;
        };
        let block = &rest[..end];
        let open = block
            .rfind("<p>")
            .map(|i| i + 3)
            .into_iter()
            .chain(block.rfind("<li>").map(|i| i + 4))
            .max();
        let line = clean(&strip_tags(&block[open.unwrap_or(0)..]));
        if !line.is_empty() {
            blocks.push(line);
        }
        rest = &rest[end + 4..];
    }
    if blocks.is_empty() {
        let line = clean(&strip_tags(text));
        if !line.is_empty() {
            blocks.push(line);
        }
    }
    notes.lines = blocks;
    notes
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Find `id`'s component in a catalogue without holding the whole file (flathub's is tens of
/// megabytes).
fn find_component(catalogue: impl BufRead, id: &str) -> Option<String> {
    let wanted = [format!("<id>{id}</id>"), format!("<id>{id}.desktop</id>")];
    let mut found: Option<String> = None;
    for line in catalogue.lines() {
        let line = line.ok()?;
        match &mut found {
            None => {
                if let Some(at) = wanted.iter().find_map(|w| line.find(w.as_str())) {
                    found = Some(line[at..].to_owned() + "\n");
                }
            }
            Some(c) => {
                c.push_str(&line);
                c.push('\n');
            }
        }
        if let Some(c) = &mut found {
            if let Some(end) = c.find("</component>") {
                c.truncate(end);
                return found;
            }
            if c.len() > COMPONENT_MAX {
                return found;
            }
        }
    }
    found
}

fn catalogue_path(app: &App) -> Option<PathBuf> {
    let base = match app.inst {
        Inst::System => PathBuf::from("/var/lib/flatpak"),
        Inst::User => std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))?
            .join("flatpak"),
    };
    let arch = app.reference.split('/').nth(2)?;
    // names from flatpak itself, but they become a path: no separators, no dot-dot
    let plain = |s: &str| !s.is_empty() && !s.contains('/') && s != "..";
    (plain(&app.origin) && plain(arch)).then(|| {
        base.join("appstream")
            .join(&app.origin)
            .join(arch)
            .join("active/appstream.xml")
    })
}

/// The catalogue's notes for `app`, if it has any.
pub async fn notes(app: App) -> Option<Notes> {
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(catalogue_path(&app)?).ok()?;
        Some(component_notes(&find_component(BufReader::new(file), &app.id)?))
    })
    .await
    .ok()
    .flatten()
}

// ---- running flatpak --------------------------------------------------------------------

const QUICK: Duration = Duration::from_secs(60);
/// Asking a remote may mean fetching its index.
const REMOTE: Duration = Duration::from_secs(180);

async fn flatpak(args: &[&str], limit: Duration) -> Option<Output> {
    run("flatpak", args, "", limit).await
}

async fn installed() -> Option<Vec<Listed>> {
    let out = flatpak(
        &[
            "list",
            "--all",
            "-j",
            "--columns=application,name,version,branch,origin,installation,ref,options,active",
        ],
        QUICK,
    )
    .await?;
    out.ok.then(|| json_list(&out.stdout).ok()).flatten()
}

/// The full commit a remote holds for `app`, and the new version's metadata.
pub async fn remote_metadata(app: &App) -> Option<(String, String)> {
    let out = flatpak(
        &[
            "remote-info",
            app.inst.flag(),
            "-r",
            "-c",
            "-m",
            &app.origin,
            &app.reference,
        ],
        REMOTE,
    )
    .await?;
    if !out.ok {
        return None;
    }
    let (head, metadata) = out.stdout.split_once('\n')?;
    let commit = head.split_whitespace().nth(1)?;
    (commit.len() == 64 && commit.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (commit.to_owned(), metadata.to_owned()))
}

async fn installed_metadata(app: &App) -> Option<String> {
    let out = flatpak(&["info", app.inst.flag(), "-m", &app.reference], QUICK).await?;
    out.ok.then_some(out.stdout)
}

/// What an update of `app` to what the remote holds now would add, and that commit. When
/// either side can't be read the answer is itself a question, never "nothing".
pub async fn compare(app: &App) -> (Option<String>, Vec<Ask>) {
    let new = remote_metadata(app).await;
    let old = installed_metadata(app).await;
    match (old, new) {
        (Some(old), Some((commit, new))) => (Some(commit), asks_more(&parse_perms(&old), &parse_perms(&new))),
        (_, new) => (
            new.map(|n| n.0),
            vec![Ask {
                what: "something that couldn't be compared with what it had".into(),
                before: None,
            }],
        ),
    }
}

async fn running_apps() -> BTreeSet<String> {
    match flatpak(&["ps", "--columns=application"], QUICK).await {
        Some(o) if o.ok => o.stdout.lines().map(|l| l.trim().to_owned()).collect(),
        _ => BTreeSet::new(),
    }
}

/// Whether this machine has Flatpak with something installed.
pub async fn present() -> bool {
    installed().await.is_some_and(|l| !l.is_empty())
}

/// What waits for an update. `Ok(None)`: no Flatpak here, or nothing installed.
pub async fn check() -> Result<Option<Report>, String> {
    let Some(listed) = installed().await else {
        return Ok(None);
    };
    if listed.is_empty() {
        return Ok(None);
    }
    let mut report = Report {
        apps: Vec::new(),
        installed: listed
            .iter()
            .filter(|l| !l.options.starts_with("runtime"))
            .count(),
    };
    for inst in [Inst::User, Inst::System] {
        let Some(origin) = listed
            .iter()
            .find(|l| inst_of(l) == Some(inst))
            .map(|l| l.origin.clone())
        else {
            continue;
        };
        // version numbers and release notes come from the catalogue; a stale one still lists
        let _ = flatpak(&["update", inst.flag(), "--appstream"], REMOTE).await;
        let out = flatpak(
            &[
                "remote-ls",
                inst.flag(),
                "--updates",
                "-j",
                "--columns=application,name,version,branch,origin,ref,commit,download-size",
            ],
            REMOTE,
        )
        .await
        .ok_or("flatpak didn't answer")?;
        if !out.ok {
            return Err(check_error(&origin, &out));
        }
        report.apps.extend(join(inst, json_list(&out.stdout)?, &listed));
    }
    let running = running_apps().await;
    for app in &mut report.apps {
        app.running = running.contains(&app.id);
        if !app.runtime {
            app.more = compare(app).await.1;
        }
    }
    report.apps.sort_by_key(|a| a.runtime);
    Ok(Some(report))
}

/// A runtime nothing uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Unused {
    pub id: String,
    pub branch: String,
    pub inst: Inst,
    pub size: u64,
}

/// The rows of `uninstall --unused`'s question: ` 1.  org.x  24.08  r`.
fn parse_unused(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            w.next()?.strip_suffix('.')?.parse::<u32>().ok()?;
            let (id, branch, op) = (w.next()?, w.next()?, w.next()?);
            (op == "r").then(|| (id.to_owned(), branch.to_owned()))
        })
        .collect()
}

/// What `flatpak uninstall --unused` would take. Without a terminal on both ends flatpak
/// answers its own question with no, so asking changes nothing.
pub async fn unused() -> Vec<Unused> {
    #[derive(Deserialize)]
    struct Sized {
        #[serde(default, rename = "ref")]
        reference: String,
        #[serde(default)]
        installation: String,
        #[serde(default)]
        size: String,
    }
    let sizes: Vec<Sized> =
        match flatpak(&["list", "--all", "-j", "--columns=ref,installation,size"], QUICK).await {
            Some(o) if o.ok => json_list(&o.stdout).unwrap_or_default(),
            _ => return Vec::new(),
        };
    let mut found = Vec::new();
    for (inst, name) in [(Inst::User, "user"), (Inst::System, "system")] {
        if !sizes.iter().any(|s| s.installation == name) {
            continue;
        }
        let Some(out) = run("flatpak", &["uninstall", inst.flag(), "--unused"], "n\n", QUICK).await else {
            continue;
        };
        for (id, branch) in parse_unused(&out.stdout) {
            let size = sizes
                .iter()
                .find(|s| {
                    let mut r = s.reference.split('/');
                    s.installation == name && r.next() == Some(&id) && r.nth(1) == Some(&branch)
                })
                .map_or(0, |s| parse_size(&s.size));
            found.push(Unused {
                id,
                branch,
                inst,
                size,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests;
