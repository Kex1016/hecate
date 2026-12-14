//! Lens's rows, as plain data: who is capturing (the recorder's own recording and replay buffer,
//! then the bar's marks, which leave the shell's own helpers out), the library of finished
//! files, and the words each is drawn with. Nothing here touches the shell, so the tests need no
//! panel.

use std::path::{Path, PathBuf};

use crate::panels::bar::captures::{Mark, Stop as MarkStop};
use crate::panels::bar::fmt;
use crate::services::recorder::{ReplayPhase, State as Recorder};

// ---- who is capturing ------------------------------------------------------------------------

/// How a row is stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// A portal session, or hecate's sessions of one client (the bar's marks).
    Mark(MarkStop),
    /// Your recording: it finishes its file.
    Recording,
    /// The replay buffer: turned off in Settings › recording (the same switch).
    Replay,
}

/// The dot in front of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    /// Something sees the screen.
    Love,
    /// Something controls this PC.
    Gold,
    /// Kept in memory, or paused: nothing is written.
    Hollow,
}

/// One live capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Looker {
    pub name: String,
    /// What it takes: "shares DP-1", "records a region of DP-1".
    pub what: String,
    /// How, in a line: "screen cast through the portal".
    pub how: String,
    /// How long, "14 min" or a recording's clock; empty when it isn't known.
    pub since: String,
    pub dot: Dot,
    pub stop: Stop,
}

/// "memento" and "hecate-memento" are the same program to the person.
const OWN: &str = "memento";

/// `14 min`, `2 h`: how long a capture has run.
pub fn ago(seconds: u64) -> String {
    match seconds {
        0..=59 => "now".into(),
        60..=3599 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3600),
    }
}

fn hear(system: bool, microphone: bool) -> String {
    match (system, microphone) {
        (true, true) => "what you hear and the microphone".into(),
        (true, false) => "what you hear, no microphone".into(),
        (false, true) => "the microphone only".into(),
        (false, false) => "no sound".into(),
    }
}

/// Everything that captures now, in the order the panel lists it: your recording, the replay
/// buffer, what controls this PC (gold, the bar's first), then the others. `now_unix` is the
/// clock for "14 min"; `now` the monotonic one the recorder's clock reads.
pub fn lookers(marks: &[Mark], recorder: &Recorder, now_unix: u64, now: std::time::Instant) -> Vec<Looker> {
    let mut out = Vec::new();
    if let Some(r) = &recorder.recording {
        let paused = r.paused();
        let clock = hecate_memento_model::clock(r.elapsed(now).as_secs());
        out.push(Looker {
            name: OWN.into(),
            what: format!("records {}", r.request.label),
            how: format!(
                "your recording{} · {}",
                if paused { ", paused" } else { "" },
                hear(r.system_audio, r.microphone)
            ),
            since: clock,
            dot: if paused { Dot::Hollow } else { Dot::Love },
            stop: Stop::Recording,
        });
    }
    if matches!(recorder.replay.phase, ReplayPhase::Armed | ReplayPhase::Starting) {
        out.push(Looker {
            name: OWN.into(),
            what: format!(
                "keeps the last {} s of {}",
                recorder.replay.seconds,
                recorder.replay.output.as_deref().unwrap_or("the screen")
            ),
            how: "replay buffer · kept in memory, nothing is saved until you press the chord".into(),
            since: String::new(),
            dot: Dot::Hollow,
            stop: Stop::Replay,
        });
    }
    out.extend(marks.iter().map(|m| {
        let (what, how) = match (&m.stop, m.control) {
            (MarkStop::Portal(_), true) => (m.what.clone(), "remote control through the portal".to_owned()),
            (MarkStop::Portal(_), false) => (
                format!("shares {}", m.what),
                "screen cast through the portal".to_owned(),
            ),
            (MarkStop::Compositor(_), _) => (
                format!("captures {}", m.what),
                "not through the portal · stop ends this capture only".to_owned(),
            ),
        };
        Looker {
            name: m.name.clone(),
            what,
            how,
            since: if m.since > 0 && now_unix >= m.since {
                ago(now_unix - m.since)
            } else {
                String::new()
            },
            dot: if m.control { Dot::Gold } else { Dot::Love },
            stop: Stop::Mark(m.stop.clone()),
        }
    }));
    out
}

/// The panel's note under the list: why the screen stays lit.
pub const WHO_NOTE: &str = "While anything is listed here the bar shows the dot, and the screen neither locks nor turns off by itself.";

// ---- the library -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Recording,
    Clip,
    Shot,
}

impl Kind {
    /// The word on the tile.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Recording => "rec",
            Kind::Clip => "clip",
            Kind::Shot => "shot",
        }
    }

    pub fn video(self) -> bool {
        self != Kind::Shot
    }
}

/// One finished file.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    /// Modified, Unix seconds.
    pub modified: u64,
    pub bytes: u64,
    /// Length, for a video whose container says (MP4).
    pub seconds: Option<f64>,
    /// Picture size in pixels, when the file says.
    pub size: Option<(u32, u32)>,
}

impl Item {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The folders the library reads: recordings, clips and screenshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub recordings: PathBuf,
    pub clips: PathBuf,
    pub shots: PathBuf,
    /// Files that are being written right now: they aren't in the library yet.
    pub busy: Vec<PathBuf>,
}

/// How many items the library keeps.
pub const KEEP: usize = 60;

/// What a file in `dir` is, from its name: Memento's `rec-…`/`clip-…` videos and the
/// screenshots `screenshot-….png` (the region tool's and the pad menu's), nothing else.
pub fn classify(kind_dir: Kind, name: &str) -> Option<Kind> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.')?.1;
    let (prefix, exts): (&str, &[&str]) = match kind_dir {
        Kind::Recording => ("rec-", &["mp4", "mkv", "webm"]),
        Kind::Clip => ("clip-", &["mp4", "mkv", "webm"]),
        Kind::Shot => ("screenshot-", &["png", "jpg", "jpeg", "webp"]),
    };
    (lower.starts_with(prefix) && exts.contains(&ext)).then_some(kind_dir)
}

/// The newest [`KEEP`] finished files of the three folders, newest first. Blocks (a directory
/// read and a few small header reads): call it off the UI's thread. Symlinks are skipped, so
/// a link dropped into a folder can't point the panel (or its thumbnails and its delete) at a
/// file elsewhere.
pub fn scan(folders: &Folders) -> Vec<Item> {
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(Kind, PathBuf, u64, u64)> = Vec::new();
    for (kind, dir) in [
        (Kind::Recording, &folders.recordings),
        (Kind::Clip, &folders.clips),
        (Kind::Shot, &folders.shots),
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if classify(kind, &name).is_none() {
                continue;
            }
            // `DirEntry::metadata` doesn't follow a symlink
            let Ok(meta) = e.metadata() else { continue };
            if !meta.file_type().is_file() {
                continue;
            }
            let path = e.path();
            if folders.busy.contains(&path) || !seen.insert(path.clone()) {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            found.push((kind, path, modified, meta.len()));
        }
    }
    found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    found.truncate(KEEP);
    found
        .into_iter()
        .map(|(kind, path, modified, bytes)| {
            let (seconds, size) = if kind.video() {
                match crate::panels::lens::header::mp4(&path) {
                    Some(h) => (Some(h.seconds), h.size),
                    None => (None, None),
                }
            } else {
                (None, image::image_dimensions(&path).ok())
            };
            Item {
                path,
                kind,
                modified,
                bytes,
                seconds,
                size,
            }
        })
        .collect()
}

/// `today`, `yesterday` or `9 dec`, from days since the epoch in local time.
fn day_word(day: i64, today: i64, month: u32, mday: u32) -> String {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    match today - day {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => format!("{mday} {}", MONTHS[(month as usize).min(12).saturating_sub(1)]),
    }
}

/// Local calendar fields of a Unix time: (days since the epoch, hour, minute, month 1-12,
/// day of month).
pub fn local(secs: u64) -> (i64, u32, u32, u32, u32) {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r writes only into the struct it is given; both pointers are valid.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    (
        (t as i64 + tm.tm_gmtoff).div_euclid(86_400),
        tm.tm_hour as u32,
        tm.tm_min as u32,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
    )
}

/// The tile's caption: `clip 21:02` today, `rec yesterday`, `shot 9 dec`.
pub fn caption(item: &Item, now_unix: u64) -> String {
    let (day, h, m, month, mday) = local(item.modified);
    let (today, ..) = local(now_unix);
    let when = match day_word(day, today, month, mday).as_str() {
        "today" => format!("{h:02}:{m:02}"),
        other => other.to_owned(),
    };
    format!("{} {when}", item.kind.word())
}

/// The line under the grid for the selected file: name, size in pixels, length, bytes.
pub fn details(item: &Item) -> String {
    let mut parts = Vec::new();
    if let Some((w, h)) = item.size {
        parts.push(format!("{w}×{h}"));
    }
    if let Some(s) = item.seconds {
        parts.push(hecate_memento_model::clock(s.round() as u64));
    }
    parts.push(hecate_memento_model::human_bytes(item.bytes));
    parts.join(" · ")
}

/// The badge on a video tile: its length, `0:30` or `12:04`.
pub fn badge(item: &Item) -> Option<String> {
    let s = item.seconds?;
    let whole = s.round() as u64;
    Some(if whole >= 3600 {
        hecate_memento_model::clock(whole)
    } else {
        format!("{}:{:02}", whole / 60, whole % 60)
    })
}

/// The items whose name or kind word contains every word of `query`.
pub fn filtered<'a>(items: &'a [Item], query: &str) -> Vec<&'a Item> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    items
        .iter()
        .filter(|i| {
            let hay = format!("{} {}", i.name().to_lowercase(), i.kind.word());
            words.iter().all(|w| hay.contains(w))
        })
        .collect()
}

/// A path is a file the library may act on: one of the folders' own regular files by name, not
/// a symlink. Checked again right before an action, because the list is older than the click.
pub fn actionable(folders: &Folders, path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return false;
    };
    let Some(dir) = path.parent() else { return false };
    let kind = [
        (Kind::Recording, &folders.recordings),
        (Kind::Clip, &folders.clips),
        (Kind::Shot, &folders.shots),
    ]
    .into_iter()
    .find(|(k, d)| d.as_path() == dir && classify(*k, &name).is_some())
    .map(|(k, _)| k);
    kind.is_some()
        && std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false)
}

// ---- the record window -----------------------------------------------------------------------

/// What one tile of the record window records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A whole screen.
    Screen(String),
    /// A window, picked from a list (its id and the label it was picked by).
    Window(Option<(u64, String)>),
    /// A part of the screen, drawn with the region tool.
    Region,
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Screen(n) => n.clone(),
            Source::Window(Some((_, l))) => l.clone(),
            Source::Window(None) => "a window…".into(),
            Source::Region => "a region…".into(),
        }
    }
}

/// The record window's tiles: every screen, then a window, then a region. A screen that mirrors
/// another (no area of its own) is left out.
pub fn sources(
    outputs: &std::collections::BTreeMap<String, hecate_ipc::Output>,
    window: &Option<(u64, String)>,
) -> Vec<Source> {
    let mut all: Vec<Source> = outputs
        .values()
        .filter(|o| o.mirror.is_none())
        .map(|o| Source::Screen(o.name.clone()))
        .collect();
    all.push(Source::Window(window.clone()));
    all.push(Source::Region);
    all
}

/// The windows worth offering to record: not minimized-away shell surfaces, newest focus first,
/// each with the label its frame has.
pub fn windows(all: &[hecate_ipc::Window]) -> Vec<(u64, String)> {
    let mut list: Vec<&hecate_ipc::Window> = all.iter().filter(|w| !w.is_minimized || w.is_focused).collect();
    list.sort_by_key(|w| std::cmp::Reverse(w.focus_serial));
    list.into_iter()
        .map(|w| {
            (
                w.id,
                fmt::window_label(
                    w.app_id.as_deref().unwrap_or(""),
                    w.title.as_deref().unwrap_or(""),
                ),
            )
        })
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

/// `30 s`, `2 min`: a replay length in words.
pub fn seconds_word(seconds: u32) -> String {
    if seconds >= 120 && seconds.is_multiple_of(60) {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

/// The replay buffer's line: "the last 30 s, 68 MiB".
pub fn replay_note(seconds: u32, bytes: u64) -> String {
    format!(
        "the last {}, {}",
        seconds_word(seconds),
        hecate_memento_model::human_bytes(bytes)
    )
}
