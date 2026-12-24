//! Flatpak apps and runtimes waiting for an update, read from the `flatpak` command line, and
//! what each new version asks for beyond the installed one. The parsing is pure; [`check`]
//! and the few other async functions run the command.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::run::{self, Output, run};
use super::text::plain;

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
    /// The remote has replaced it: an update installs this other app in its place. That
    /// waits for a yes too.
    pub moved: Option<Moved>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    /// `app/org.y/x86_64/stable`.
    pub reference: String,
    pub id: String,
}

impl App {
    pub fn asks_more(&self) -> bool {
        !self.more.is_empty() || self.moved.is_some()
    }
}

/// What the check found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    /// Waiting updates, apps before runtimes.
    pub apps: Vec<App>,
    /// Installed apps (not runtimes).
    pub installed: usize,
    /// Remotes that didn't answer: what waits there isn't in `apps`.
    pub silent: Vec<String>,
}

impl Report {
    pub fn to_fetch(&self) -> u64 {
        self.apps.iter().map(|a| a.size).sum()
    }
}

/// One thing a version may do that another may not, in words.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ask {
    /// How grave: 0 is running any program.
    pub rank: u8,
    /// Which permission this is: what is compared again at the install.
    pub key: String,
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
                name: plain(&name, 60),
                from: plain(&from, 30),
                to: plain(&to, 30),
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
                moved: None,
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

// ---- replaced and held back ------------------------------------------------------------

/// What each replaced ref of a remote points at: (origin, ref without its kind) to new ref.
type Replaced = BTreeMap<(String, String), String>;

fn parse_replaced(json: &str) -> Result<Replaced, String> {
    #[derive(Deserialize)]
    struct Offered {
        #[serde(default)]
        origin: String,
        #[serde(default, rename = "ref")]
        reference: String,
        #[serde(default)]
        options: String,
    }
    Ok(json_list::<Offered>(json)?
        .into_iter()
        .filter_map(|o| {
            // the last one: the reason a remote gives comes first and may look the same
            let new = o
                .options
                .split(',')
                .filter_map(|p| p.trim().strip_prefix("eol-rebase="))
                .next_back()?;
            Some(((o.origin, bare(&o.reference).to_owned()), new.to_owned()))
        })
        .collect())
}

/// Where `reference` ends up, following one replacement after another.
fn end_of(replaced: &Replaced, origin: &str, reference: &str) -> Option<String> {
    let at = |r: &str| replaced.get(&(origin.to_owned(), bare(r).to_owned()));
    let mut to = at(reference)?;
    for _ in 0..8 {
        match at(to) {
            Some(next) => to = next,
            None => break,
        }
    }
    Some(to.clone())
}

fn moved_to(reference: String) -> Moved {
    Moved {
        id: plain(bare(&reference).split('/').next().unwrap_or_default(), 60),
        reference,
    }
}

/// Mark the apps of `inst` that were replaced, and add those that have no other update:
/// `remote-ls --updates` leaves them out, `update` moves them all the same.
fn add_replaced(inst: Inst, apps: &mut Vec<App>, installed: &[Listed], replaced: &Replaced) {
    for here in installed {
        if inst_of(here) != Some(inst) || here.options.starts_with("runtime") {
            continue;
        }
        let Some(new) = end_of(replaced, &here.origin, &here.reference) else {
            continue;
        };
        let waiting = apps
            .iter_mut()
            .find(|a| a.inst == inst && bare(&a.reference) == here.reference);
        if let Some(app) = waiting {
            app.moved = Some(moved_to(new));
            continue;
        }
        let name = if here.name.is_empty() {
            &here.application_id
        } else {
            &here.name
        };
        let from = if here.version.is_empty() {
            short(&here.active_commit)
        } else {
            here.version.clone()
        };
        apps.push(App {
            id: here.application_id.clone(),
            name: plain(name, 60),
            from: plain(&from, 30),
            to: "replaced".into(),
            branch: here.branch.clone(),
            origin: here.origin.clone(),
            reference: format!("app/{}", here.reference),
            inst,
            runtime: false,
            size: 0,
            running: false,
            more: Vec::new(),
            moved: Some(moved_to(new)),
        });
    }
}

/// `flatpak mask`'s patterns, one to a line.
fn parse_masks(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((head, tail)) => text.strip_prefix(head).is_some_and(|rest| {
            rest.char_indices()
                .map(|(i, _)| i)
                .chain([rest.len()])
                .any(|i| glob(tail, &rest[i..]))
        }),
    }
}

/// Whether one of the patterns holds `reference` back: `[app/|runtime/]id[/arch[/branch]]`,
/// where `*` stands for any run of characters.
fn masked(patterns: &[String], reference: &str) -> bool {
    patterns.iter().any(|pattern| {
        let (kind, pattern) = match pattern.split_once('/') {
            Some((k @ ("app" | "runtime"), rest)) => (Some(k), rest),
            _ => (None, pattern.as_str()),
        };
        if kind.is_some_and(|k| !within(reference, k)) {
            return false;
        }
        let mut parts = bare(reference).split('/');
        pattern
            .split('/')
            .all(|p| parts.next().is_some_and(|part| p.is_empty() || glob(p, part)))
    })
}

// ---- permissions ----------------------------------------------------------------------

/// The permission parts of a ref's metadata (a key file).
#[derive(Debug, Default, PartialEq)]
pub struct Perms {
    /// `shared`, `sockets`, `devices`, `features` and USB entries.
    flags: BTreeSet<(String, String)>,
    /// The same, given only where a condition holds: (key, name, condition).
    when: BTreeSet<(String, String, String)>,
    /// Path to access: 1 read, 2 write, 3 write and create.
    files: BTreeMap<String, u8>,
    /// Paths it is kept out of (`!`), and USB devices hidden from it.
    refused: BTreeSet<String>,
    hidden: BTreeSet<String>,
    /// (bus, name) to policy: 1 see, 2 talk, 3 own.
    names: BTreeMap<(String, String), u8>,
    /// Other `[Policy ...]` entries.
    other: BTreeSet<(String, String)>,
    /// What isn't understood, as `key=value`.
    unknown: BTreeSet<String>,
}

/// What `flatpak info -m` and `remote-info -m` print, as it was before they wrote it out:
/// every unprintable character but the line end is `\x09`, `\u2028` or `\U000E0001`, and a
/// backslash is `\\`.
fn printed(out: &str) -> String {
    let mut text = String::with_capacity(out.len());
    let mut rest = out;
    while let Some(at) = rest.find('\\') {
        text.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let digits = match rest.chars().next() {
            Some('x') => 2,
            Some('u') => 4,
            Some('U') => 8,
            _ => 0,
        };
        let code = rest.get(1..1 + digits).filter(|_| digits > 0);
        if let Some(c) = code
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .and_then(char::from_u32)
        {
            text.push(c);
            rest = &rest[1 + digits..];
        } else {
            text.push('\\');
            rest = rest.strip_prefix('\\').unwrap_or(rest);
        }
    }
    text.push_str(rest);
    text
}

/// A key file as GLib reads it, which flatpak reads with.
struct KeyFile<'a> {
    /// Every key once, the last time it is given.
    keys: BTreeMap<(&'a str, &'a str), &'a str>,
    /// The lines GLib wouldn't take.
    bad: Vec<&'a str>,
}

/// Only ASCII space is space here, so a no-break space is part of a name. A line may end
/// in `\r\n`, space around `=` and before a line means nothing, and after `]` only spaces
/// and tabs may follow.
fn key_file(metadata: &str) -> KeyFile<'_> {
    let space = |c: char| c.is_ascii_whitespace();
    let mut file = KeyFile {
        keys: BTreeMap::new(),
        bad: Vec::new(),
    };
    let mut section = None;
    for whole in metadata.split('\n') {
        let line = whole
            .strip_suffix('\r')
            .unwrap_or(whole)
            .trim_start_matches(space);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, after)) = line.strip_prefix('[').and_then(|l| l.split_once(']'))
            && after.chars().all(|c| c == ' ' || c == '\t')
            && !name.contains(|c: char| c == '[' || c.is_control())
        {
            section = Some(name);
            continue;
        }
        match (section, line.split_once('=')) {
            (Some(section), Some((key, value))) if !key.is_empty() => {
                let key = key.trim_end_matches(space);
                file.keys.insert((section, key), value.trim_start_matches(space));
            }
            _ => file.bad.push(line),
        }
    }
    file
}

/// A key file's list: split at `;`, with its escapes undone.
fn list(value: &str) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        let item = items.last_mut().expect("never empty");
        match c {
            ';' => items.push(String::new()),
            '\\' => match chars.next() {
                Some('s') => item.push(' '),
                Some('n') => item.push('\n'),
                Some('t') => item.push('\t'),
                Some('r') => item.push('\r'),
                Some(other) => item.push(other),
                None => {}
            },
            c => item.push(c),
        }
    }
    items.retain(|i| !i.is_empty());
    items
}

/// One spelling for a path: `~` is `home`, `home/x` is `~/x`, extra slashes say nothing.
fn spelled(path: &str) -> String {
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let absolute = path.starts_with('/');
    if !absolute {
        match parts.first() {
            Some(&"~") if parts.len() == 1 => return "home".into(),
            Some(&"home") if parts.len() > 1 => parts[0] = "~",
            _ => {}
        }
    }
    let joined = parts.join("/");
    if absolute { format!("/{joined}") } else { joined }
}

/// A filesystem entry as flatpak reads it: the path ends at the first `:` (a backslash takes
/// the next character as it is), then `ro`, `rw` or `create`; any other ending means read and
/// write.
fn filesystem(entry: &str) -> (String, u8) {
    let mut path = String::new();
    let mut chars = entry.chars();
    while let Some(c) = chars.next() {
        match c {
            ':' => break,
            '\\' => path.extend(chars.next()),
            c => path.push(c),
        }
    }
    let level = match chars.as_str() {
        "ro" => 1,
        "create" => 3,
        _ => 2,
    };
    (path, level)
}

/// One permission after flatpak has read its whole list.
#[derive(Default)]
struct Grant {
    /// Given whatever else is so.
    plain: bool,
    /// Or only where one of these holds.
    when: Vec<String>,
    /// The last plain `x` may be there for a flatpak that doesn't know `if:x:...`.
    compat: bool,
    saved: Vec<String>,
}

/// A permission list in flatpak's order: `x` gives, `!x` takes back, and `if:x:c` gives only
/// where `c` holds (the plain `x` before it is for older flatpaks). The second half is what
/// flatpak wouldn't take.
fn grants(items: Vec<String>) -> (BTreeMap<String, Grant>, Vec<String>) {
    let mut grants: BTreeMap<String, Grant> = BTreeMap::new();
    let mut bad = Vec::new();
    for item in items {
        let parts: Vec<&str> = item.splitn(3, ':').collect();
        match parts[..] {
            ["if", name, condition] => {
                let grant = grants.entry(name.to_owned()).or_default();
                if grant.compat {
                    grant.plain = false;
                    grant.compat = false;
                    std::mem::swap(&mut grant.when, &mut grant.saved);
                    grant.saved.clear();
                }
                grant.when.push(condition.to_owned());
            }
            [name] if name != "if" => match name.strip_prefix('!') {
                Some(name) => {
                    // the plain grant only: flatpak keeps the conditions given before this
                    grants.entry(name.to_owned()).or_default().plain = false;
                }
                None => {
                    let grant = grants.entry(name.to_owned()).or_default();
                    grant.compat = true;
                    std::mem::swap(&mut grant.when, &mut grant.saved);
                    grant.plain = true;
                }
            },
            _ => bad.push(item),
        }
    }
    (grants, bad)
}

pub fn parse_perms(metadata: &str) -> Perms {
    let mut p = Perms::default();
    let file = key_file(metadata);
    p.unknown.extend(file.bad.iter().map(|line| (*line).to_owned()));
    for ((section, key), value) in file.keys {
        let unknown = |p: &mut Perms, values: Vec<String>| {
            for v in values {
                p.unknown.insert(format!("{key}={v}"));
            }
        };
        match section {
            "Context" => match key {
                "filesystems" => {
                    // in order: the last word on a path is the one that counts
                    for v in list(value) {
                        if let Some(refused) = v.strip_prefix('!') {
                            let path = spelled(&filesystem(refused).0);
                            p.files.remove(&path);
                            p.refused.insert(path);
                        } else {
                            let (path, level) = filesystem(&v);
                            let path = spelled(&path);
                            p.refused.remove(&path);
                            p.files.insert(path, level);
                        }
                    }
                }
                "shared" | "sockets" | "devices" | "features" => {
                    let (grants, bad) = grants(list(value));
                    unknown(&mut p, bad);
                    for (name, grant) in grants {
                        if grant.plain {
                            p.flags.insert((key.to_owned(), name));
                        } else {
                            for when in grant.when {
                                p.when.insert((key.to_owned(), name.clone(), when));
                            }
                        }
                    }
                }
                // its own folder and its own environment: nothing it couldn't reach
                "persistent" | "unset-environment" => {}
                _ => unknown(&mut p, list(value)),
            },
            "USB Devices" => match key {
                "enumerable-devices" => {
                    for v in list(value) {
                        p.flags.insert((key.to_owned(), v));
                    }
                }
                "hidden-devices" => p.hidden.extend(list(value)),
                _ => unknown(&mut p, list(value)),
            },
            s if s.ends_with("Bus Policy") => {
                let level = match value {
                    "none" => continue,
                    "see" => 1,
                    "talk" => 2,
                    "own" => 3,
                    _ => {
                        unknown(&mut p, vec![value.to_owned()]);
                        continue;
                    }
                };
                p.names.insert((s.to_owned(), key.to_owned()), level);
            }
            s if s.starts_with("Policy ") => {
                let mut given: Vec<String> = Vec::new();
                for v in list(value) {
                    let name = v.strip_prefix('!').unwrap_or(&v);
                    given.retain(|g| g != name);
                    if name == v {
                        given.push(v);
                    }
                }
                for v in given {
                    p.other.insert((format!("{s} {key}"), v));
                }
            }
            // what it is and what comes with it, not what it may do
            "Application" | "Runtime" | "Environment" | "ExtensionOf" | "Extra Data" | "Build" => {}
            s if s.starts_with("Extension ") => {}
            _ => unknown(&mut p, list(value)),
        }
    }
    p
}

/// The longest thing an app says that is drawn whole.
const SAID: usize = 120;

fn flag_words(key: &str, value: &str) -> (u8, String) {
    let (rank, words) = match (key, value) {
        ("sockets", "session-bus") => (0, "talk to every program in your session"),
        ("sockets", "system-bus") => (0, "talk to every system service"),
        ("sockets", "ssh-auth") => (2, "use your SSH keys"),
        ("sockets", "gpg-agent") => (2, "use your GPG keys"),
        ("sockets", "pcsc") => (2, "use smart cards"),
        ("sockets", "x11") => (2, "use X11, where it can watch other X11 windows and keys"),
        ("devices", "all") => (2, "use every device, camera and microphone included"),
        ("devices", "input") => (2, "read your input devices"),
        ("devices", "kvm") => (3, "run virtual machines"),
        ("devices", "usb") => (3, "use USB devices"),
        ("features", "devel") => (3, "trace and debug processes"),
        ("shared", "network") => (5, "use the network"),
        ("shared", "ipc") => (5, "share memory with other programs"),
        ("sockets", "fallback-x11") => (5, "use X11 where there is no Wayland"),
        ("sockets", "wayland") => (5, "show windows"),
        ("sockets", "pulseaudio") => (5, "play and record sound"),
        ("sockets", "cups") => (5, "print"),
        ("devices", "dri") => (5, "use the graphics card"),
        ("features", "bluetooth") => (5, "use Bluetooth"),
        _ => return (3, plain(&format!("{key}: {value}"), SAID)),
    };
    (rank, words.to_owned())
}

/// `xdg-documents` as a person writes it.
fn path_words(path: &str) -> String {
    match path {
        "home" => return "your home folder".into(),
        "host" => return "your files and the system's".into(),
        "host-etc" => return "the system's settings".into(),
        "host-os" => return "the system's programs".into(),
        "host-root" => return "every file on this computer".into(),
        _ => {}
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
    let whole = if rest.is_empty() {
        head.to_owned()
    } else {
        format!("{head}/{rest}")
    };
    plain(&whole, SAID)
}

/// `path` is `root` or lies in it.
fn within(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The folder `path` is in that neither `home` nor `host` shows: other apps' data, and
/// flatpak's own.
fn kept_apart(path: &str) -> Option<&str> {
    ["~/.var", "~/.local/share/flatpak", "xdg-data/flatpak"]
        .into_iter()
        .find(|root| within(path, root))
        .or_else(|| {
            (path.starts_with('/') && (path.contains("/.var") || path.contains("/flatpak"))).then_some(path)
        })
}

/// The access to `path` that the grants in `p` give, 0 for none. Refusals aren't looked at.
fn reach(p: &Perms, path: &str) -> u8 {
    let apart = kept_apart(path);
    let in_home = path.starts_with("~/") || path.starts_with("xdg-") && !within(path, "xdg-run");
    let in_host = path == "home"
        || in_home
        || ["/home", "/mnt", "/media", "/opt", "/srv", "/run/media"]
            .iter()
            .any(|root| within(path, root));
    p.files
        .iter()
        .filter(|(granted, _)| {
            let granted = granted.as_str();
            granted == path
                || within(path, granted) && apart.is_none_or(|a| within(granted, a))
                || apart.is_none() && (granted == "home" && in_home || granted == "host" && in_host)
        })
        .map(|(_, &level)| level)
        .max()
        .unwrap_or(0)
}

/// The policy `p` has for a name on a bus, its own or a wildcard's.
fn policy(p: &Perms, bus: &str, name: &str) -> u8 {
    p.names
        .iter()
        .filter(|((b, n), _)| {
            b == bus && (n == name || n.strip_suffix('*').is_some_and(|s| name.starts_with(s)))
        })
        .map(|(_, &level)| level)
        .max()
        .unwrap_or(0)
}

/// Talking to these starts any program, outside the sandbox.
fn starts_programs(bus: &str, name: &str) -> bool {
    bus.starts_with("Session")
        && ["org.freedesktop.Flatpak", "org.freedesktop.systemd1"]
            .iter()
            .any(|n| name == *n || name.strip_suffix('*').is_some_and(|s| n.starts_with(s)))
}

const RUN_ANY: &str = "run any program on this computer, outside its sandbox";

/// What `new` may do that `old` may not, the gravest first.
pub fn asks_more(old: &Perms, new: &Perms) -> Vec<Ask> {
    let mut more: Vec<Ask> = Vec::new();
    let mut ask = |rank: u8, key: String, what: String, before: Option<String>| {
        more.push(Ask {
            rank,
            what,
            before,
            key,
        });
    };
    // `all` already covered every single device, and `x11` its fallback
    let covered = |key: &str, value: &str| {
        old.flags.contains(&(key.to_owned(), value.to_owned()))
            || key == "devices" && old.flags.contains(&("devices".into(), "all".into()))
            || key == "sockets"
                && value == "fallback-x11"
                && old.flags.contains(&(key.to_owned(), "x11".into()))
    };
    for (key, value) in &new.flags {
        if !covered(key, value) {
            let (rank, what) = flag_words(key, value);
            let some = old.when.iter().any(|(k, v, _)| (k, v) == (key, value));
            let before = some.then(|| "only in some setups".to_owned());
            ask(rank, format!("{key}={value}"), what, before);
        }
    }
    for entry @ (key, value, when) in new.when.difference(&old.when) {
        if !covered(key, value) {
            let (rank, what) = flag_words(key, value);
            let (word, when) = match when.strip_prefix('!') {
                Some(not) => ("unless", not),
                None => ("if", entry.2.as_str()),
            };
            let what = format!("{what} ({word} {})", plain(when, SAID));
            ask(rank, format!("{key}=if:{value}:{}", entry.2), what, None);
        }
    }
    for (path, &level) in &new.files {
        let had = old.files.get(path).copied();
        let kept_out = old.refused.iter().any(|r| within(path, r));
        if !kept_out && reach(old, path) >= level {
            continue;
        }
        let verb = if level == 1 { "read" } else { "read and change" };
        let what = if path == "host" || path == "home" {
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
        let rank = if path.starts_with("host") || path == "home" {
            1
        } else {
            3
        };
        ask(rank, format!("file={path}:{level}"), what, before);
    }
    // a refusal that goes away, where something still reaches what it kept out
    for path in old.refused.difference(&new.refused) {
        let level = reach(new, path);
        if level > 0 && !new.files.contains_key(path) {
            let verb = if level == 1 { "read" } else { "read and change" };
            let what = format!("{verb} {}, which it was kept out of", path_words(path));
            ask(1, format!("lifted={path}"), what, None);
        }
    }
    for device in old.hidden.difference(&new.hidden) {
        let what = format!("use a USB device it was kept from: {}", plain(device, SAID));
        ask(3, format!("shown={device}"), what, None);
    }
    let mut runs = false;
    for ((bus, name), &level) in &new.names {
        if policy(old, bus, name) >= level {
            continue;
        }
        let key = format!("{bus} {name}={level}");
        if level >= 2 && starts_programs(bus, name) {
            if !runs {
                ask(0, key, RUN_ANY.to_owned(), None);
                runs = true;
            }
            continue;
        }
        let verb = match level {
            1 => "see",
            2 => "talk to",
            _ => "answer as",
        };
        let system = bus.starts_with("System");
        let which = if system { "the system service " } else { "" };
        let what = format!("{verb} {which}{}", plain(name, SAID));
        ask(if system { 3 } else { 4 }, key, what, None);
    }
    for (key, value) in new.other.difference(&old.other) {
        let what = plain(&format!("{key}: {value}"), SAID);
        ask(4, format!("{key}={value}"), what, None);
    }
    for entry in new.unknown.difference(&old.unknown) {
        let what = format!("something this shell doesn't know: {}", plain(entry, SAID));
        ask(3, format!("unknown {entry}"), what, None);
    }
    // stable: within one rank the order above stays
    more.sort_by_key(|a| a.rank);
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
        .filter(|&c| super::text::visible(c))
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

/// What `flatpak list` answered. `Ok(None)` only when there is no `flatpak` at all.
fn read_listed(there: bool, out: Option<Output>) -> Result<Option<Vec<Listed>>, String> {
    let Some(out) = out else {
        return if there {
            Err("flatpak didn't answer".into())
        } else {
            Ok(None)
        };
    };
    if !out.ok {
        return Err(failure(&out.stderr.lines().map(str::to_owned).collect::<Vec<_>>()).0);
    }
    json_list(&out.stdout).map(Some)
}

async fn installed() -> Result<Option<Vec<Listed>>, String> {
    let out = flatpak(
        &[
            "list",
            "--all",
            "-j",
            "--columns=application,name,version,branch,origin,installation,ref,options,active",
        ],
        QUICK,
    )
    .await;
    read_listed(run::there("flatpak"), out)
}

/// What flatpak says it would put in place of the app `id` on `branch`: every (id, branch)
/// it names, once. A remote's own words are printed too and could say the same, so none is
/// taken over another.
pub fn favored(out: &str, id: &str, branch: &str) -> Vec<(String, String)> {
    let start = format!("Info: app {id} branch {branch} is end-of-life, in favor of ");
    let mut found: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        if let Some((new, branch)) = line
            .strip_prefix(&start)
            .and_then(|rest| rest.trim_end().split_once(" branch "))
        {
            let target = (new.to_owned(), branch.to_owned());
            if !found.contains(&target) {
                found.push(target);
            }
        }
    }
    found
}

/// The longest chain of replacements that is followed.
const CHAIN: usize = 8;

/// Where `reference` ends up: the ids on the way and the last ref. `ask(ref, installed)` is
/// what flatpak says would replace a ref. `None`: it couldn't say, gave two answers, or
/// there is no end to it.
async fn follow<F: Future<Output = Option<Vec<(String, String)>>>>(
    reference: &str,
    ask: impl Fn(String, bool) -> F,
) -> Option<(Vec<String>, String)> {
    let arch = bare(reference).split('/').nth(1)?.to_owned();
    let mut at = reference.to_owned();
    let mut seen = vec![bare(reference).to_owned()];
    let mut via = Vec::new();
    loop {
        match ask(at.clone(), via.is_empty()).await?.as_slice() {
            [] => return Some((via, at)),
            [(id, branch)] if via.len() < CHAIN => {
                let next = format!("{id}/{arch}/{branch}");
                if seen.contains(&next) {
                    return None;
                }
                at = format!("app/{next}");
                seen.push(next);
                via.push(id.clone());
            }
            _ => return None,
        }
    }
}

/// What flatpak would put in `reference`'s place, asked without `-y` and with no terminal:
/// it answers its own questions with no and changes nothing. `None`: it couldn't say.
async fn would_replace(
    inst: Inst,
    origin: &str,
    reference: &str,
    installed: bool,
) -> Option<Vec<(String, String)>> {
    let mut parts = bare(reference).split('/');
    let (id, branch) = (parts.next()?, parts.nth(1)?);
    let update = ["update", inst.flag(), reference];
    let install = ["install", inst.flag(), origin, reference];
    let args: &[&str] = if installed { &update } else { &install };
    let mut out = flatpak(args, REMOTE).await?;
    // one on the way may be installed already
    if !installed && format!("{}{}", out.stdout, out.stderr).contains("is already installed") {
        out = flatpak(&update, REMOTE).await?;
    }
    let out = format!("{}\n{}", out.stdout, out.stderr);
    // it got as far as its last question, or there was nothing to ask
    [
        "Proceed with these changes",
        "Nothing to do.",
        "Nothing to update.",
    ]
    .iter()
    .any(|said| out.contains(said))
    .then(|| favored(&out, id, branch))
}

/// What `remote` says it has replaced, for the list of what waits.
async fn replaced(inst: Inst, remote: &str) -> Result<Replaced, String> {
    let args = [
        "remote-ls",
        inst.flag(),
        "-a",
        "-j",
        "--columns=origin,ref,options",
        remote,
    ];
    let out = flatpak(&args, REMOTE).await.ok_or("flatpak didn't answer")?;
    if !out.ok {
        return Err(check_error(remote, &out));
    }
    parse_replaced(&out.stdout)
}

/// What waits at `remote`, and what it says it has replaced.
async fn offered(inst: Inst, remote: &str) -> Result<(Vec<Waiting>, Replaced), String> {
    let out = flatpak(
        &[
            "remote-ls",
            inst.flag(),
            "--updates",
            "-j",
            "--columns=application,name,version,branch,origin,ref,commit,download-size",
            remote,
        ],
        REMOTE,
    )
    .await
    .ok_or("flatpak didn't answer")?;
    if !out.ok {
        return Err(check_error(remote, &out));
    }
    Ok((json_list(&out.stdout)?, replaced(inst, remote).await?))
}

/// The remotes of `inst` to ask, out of `flatpak remotes`' names: those something installed
/// came from. It leaves out the disabled ones, as flatpak does when asked about all of them.
fn remotes_to_ask(named: &str, inst: Inst, listed: &[Listed]) -> Vec<String> {
    named
        .lines()
        .map(str::trim)
        .filter(|name| {
            listed
                .iter()
                .any(|l| inst_of(l) == Some(inst) && l.origin == *name)
        })
        .map(str::to_owned)
        .collect()
}

/// What each remote says, asked on its own: asked together, flatpak gives up on all of them at
/// the first that fails. The second half is who failed, and how.
async fn each<T, F>(remotes: Vec<String>, ask: impl Fn(String) -> F) -> (Vec<T>, Vec<(String, String)>)
where
    F: Future<Output = Result<T, String>>,
{
    let (mut answers, mut failed) = (Vec::new(), Vec::new());
    for remote in remotes {
        match ask(remote.clone()).await {
            Ok(answer) => answers.push(answer),
            Err(why) => failed.push((remote, why)),
        }
    }
    (answers, failed)
}

/// The names to say didn't answer. When none did, the check failed.
fn silent(answered: usize, failed: Vec<(String, String)>) -> Result<Vec<String>, String> {
    match failed.first() {
        Some((_, why)) if answered == 0 => Err(why.clone()),
        _ => Ok(failed.into_iter().map(|(name, _)| plain(&name, 40)).collect()),
    }
}

/// The full commit a remote holds for `reference`, and its metadata.
async fn remote_metadata(inst: Inst, origin: &str, reference: &str) -> Option<(String, String)> {
    let out = flatpak(
        &["remote-info", inst.flag(), "-r", "-c", "-m", origin, reference],
        REMOTE,
    )
    .await?;
    if !out.ok {
        return None;
    }
    let (head, metadata) = out.stdout.split_once('\n')?;
    let metadata = printed(metadata);
    let commit = head.split_whitespace().nth(1)?;
    (commit.len() == 64 && commit.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (commit.to_owned(), metadata))
}

async fn installed_metadata(app: &App) -> Option<String> {
    let out = flatpak(&["info", app.inst.flag(), "-m", &app.reference], QUICK).await?;
    out.ok.then(|| printed(&out.stdout))
}

/// What an update of an app would do now.
#[derive(Debug, Clone, PartialEq)]
pub struct Compared {
    /// What the remote holds; `None` when it couldn't be asked.
    pub commit: Option<String>,
    pub asks: Vec<Ask>,
    /// The ref that would take its place.
    pub moved: Option<String>,
    /// The ids flatpak names on the way there.
    pub via: Vec<String>,
}

fn uncompared() -> Vec<Ask> {
    vec![Ask {
        rank: 0,
        key: "uncompared".into(),
        what: "something that couldn't be compared with what it had".into(),
        before: None,
    }]
}

/// What an update of `app` to what the remote holds now would add, and that commit. An app
/// that has been replaced is another app: all it may do is new. When either side can't be
/// read the answer is itself a question, never "nothing".
pub async fn compare(app: &App) -> Compared {
    let (inst, origin) = (app.inst, app.origin.clone());
    let found = follow(&app.reference, move |at, installed| {
        let origin = origin.clone();
        async move { would_replace(inst, &origin, &at, installed).await }
    })
    .await;
    let Some((via, target)) = found else {
        return Compared {
            commit: None,
            asks: uncompared(),
            moved: None,
            via: Vec::new(),
        };
    };
    let moved = (!via.is_empty()).then_some(target);
    let target = moved.as_deref().unwrap_or(&app.reference);
    let new = remote_metadata(app.inst, &app.origin, target).await;
    let (commit, new) = new.map_or((None, None), |(c, m)| (Some(c), Some(m)));
    let asks = match (&moved, installed_metadata(app).await, &new) {
        (Some(_), _, Some(new)) => asks_more(&Perms::default(), &parse_perms(new))
            .into_iter()
            .map(|a| Ask { before: None, ..a })
            .collect(),
        (None, Some(old), Some(new)) => asks_more(&parse_perms(&old), &parse_perms(new)),
        _ => uncompared(),
    };
    Compared {
        commit,
        asks,
        moved,
        via,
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
    installed().await.is_ok_and(|l| l.is_some_and(|l| !l.is_empty()))
}

/// What waits for an update. `Ok(None)`: no Flatpak here, or nothing installed.
pub async fn check() -> Result<Option<Report>, String> {
    let Some(listed) = installed().await? else {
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
        silent: Vec::new(),
    };
    let (mut answered, mut failed) = (0, Vec::new());
    for inst in [Inst::User, Inst::System] {
        if !listed.iter().any(|l| inst_of(l) == Some(inst)) {
            continue;
        }
        // version numbers and release notes come from the catalogue; a stale one still lists
        let _ = flatpak(&["update", inst.flag(), "--appstream"], REMOTE).await;
        let out = flatpak(&["remotes", inst.flag(), "--columns=name"], QUICK)
            .await
            .ok_or("flatpak didn't answer")?;
        if !out.ok {
            return Err(check_error("flatpak", &out));
        }
        let (answers, none) = each(remotes_to_ask(&out.stdout, inst, &listed), |remote| async move {
            offered(inst, &remote).await
        })
        .await;
        answered += answers.len();
        failed.extend(none);
        let mut apps = Vec::new();
        for (waiting, gone) in answers {
            apps.extend(join(inst, waiting, &listed));
            add_replaced(inst, &mut apps, &listed, &gone);
        }
        // held back with `flatpak mask`: an update would do nothing
        let masks = match flatpak(&["mask", inst.flag()], QUICK).await {
            Some(o) if o.ok => parse_masks(&o.stdout),
            _ => Vec::new(),
        };
        apps.retain(|a| !masked(&masks, &a.reference));
        report.apps.extend(apps);
    }
    report.silent = silent(answered, failed)?;
    let running = running_apps().await;
    for app in &mut report.apps {
        app.running = running.contains(&app.id);
        if !app.runtime {
            let found = compare(app).await;
            app.more = found.asks;
            // flatpak's own word, over what the list said
            if found.commit.is_some() {
                app.moved = found.moved.map(moved_to);
            }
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
