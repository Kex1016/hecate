//! What the updater reads out of `update-cakeos`: the `check --json` answer, the age of a
//! commit, and the stages and progress in the `apply` log. No I/O, so it is all testable.

use serde::Deserialize;

use crate::services::updates::flatpak::App;
use crate::services::updates::{fwupd, text};

/// Why an app waits for its own yes: the overview's words and the apps page's shorter ones.
pub fn held(a: &App) -> Option<(&'static str, &'static str)> {
    if a.moved.is_some() {
        Some(("replaced by another app", "replaced"))
    } else if a.asks_more() {
        Some(("asks for more than before", "asks for more"))
    } else {
        None
    }
}

/// The line under the apps when some remotes couldn't be asked.
pub fn silent_note(silent: &[String]) -> Option<String> {
    let (last, rest) = silent.split_last()?;
    let names = if rest.is_empty() {
        last.clone()
    } else {
        format!("{} and {last}", rest.join(", "))
    };
    Some(format!("couldn't ask {names}: what waits there isn't listed"))
}

/// What an app's question says: the heading, everything it may newly do (the gravest first,
/// as they come) and the words on the yes.
pub fn app_question(a: &App) -> (String, Vec<String>, &'static str) {
    let mut lines: Vec<String> = a
        .more
        .iter()
        .map(|m| match &m.before {
            Some(before) => format!("+ {} · before: {before}", m.what),
            None => format!("+ {}", m.what),
        })
        .collect();
    match &a.moved {
        Some(moved) => {
            if lines.is_empty() {
                lines.push("It asks for no permissions.".into());
            }
            let heading = format!("{} has been replaced by {}.", a.name, moved.id);
            (heading, lines, "replace it")
        }
        None => (
            format!("{} {} asks for more than {} had.", a.name, a.to, a.from),
            lines,
            "update it anyway",
        ),
    }
}

/// A line of a command's output, made safe to draw.
pub fn said(line: &str) -> String {
    text::plain(line, 200)
}

/// The firmware question, line by line; `true` marks a warning. These take the place of
/// what `fwupdmgr --assume-yes` skips.
pub fn firmware_words(d: &fwupd::Device) -> Vec<(String, bool)> {
    let mut said = Vec::new();
    if d.affects_fde {
        said.push((
            "This can lock an encrypted disk: it may ask for the volume recovery key at the next start. \
             Have that key at hand, or say not now."
                .to_owned(),
            true,
        ));
    }
    let mut how = if d.capsule {
        "It is queued, and installs at the next restart, before the system starts. Don't switch the PC \
         off while it runs."
    } else if d.reboot {
        "It is written now and takes over at the next restart. Don't switch the PC off while it writes."
    } else {
        "It is written now. Don't unplug it or switch the PC off while it writes."
    }
    .to_owned();
    if !d.affects_fde {
        how.push_str(" Your files are not touched.");
    }
    said.push((how, false));
    if d.unusable && !d.capsule {
        said.push((
            format!(
                "{} and what is connected to it may not work while it is written.",
                d.name
            ),
            false,
        ));
    }
    if !d.also.is_empty() {
        said.push((format!("The same file also writes {}.", d.also.join(", ")), false));
    }
    said
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Commit {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub installed: Option<String>,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub latest: Option<String>,
    /// `None`: the installed version is unknown (updating records it).
    #[serde(default)]
    pub behind: Option<i64>,
    #[serde(default)]
    pub commits: Vec<Commit>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Status {
    /// What `update-cakeos check --json` printed; an unreadable answer is an error status.
    pub fn parse(text: Option<&str>) -> Status {
        match text.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => {
                serde_json::from_str(t).unwrap_or_else(|_| Status::failed("Couldn't read the update check"))
            }
            None => Status::failed("Couldn't run the update check"),
        }
    }

    pub fn failed(why: &str) -> Status {
        Status {
            error: Some(why.to_owned()),
            ..Status::default()
        }
    }
}

/// Seconds since the epoch of `2025-01-02T03:04:05Z` (any `+00:00` or fraction is ignored; the
/// API only sends UTC).
pub fn parse_iso(iso: &str) -> Option<i64> {
    let (date, time) = iso.split_once('T')?;
    let mut d = date.split('-').map(|n| n.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let time = time.trim_end_matches('Z');
    let time = time.split(['+', '.']).next()?;
    let mut t = time.split(':').map(|n| n.parse::<i64>().ok());
    let (h, mi, s) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
    // days from civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + s)
}

/// `5m`, `2h`, `5d`: how long ago a commit landed.
pub fn ago(iso: &str, now_s: i64) -> String {
    let Some(then) = parse_iso(iso) else {
        return String::new();
    };
    let minutes = ((now_s - then) / 60).max(0);
    if minutes < 60 {
        format!("{minutes}m")
    } else if minutes < 60 * 24 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}d", minutes / (60 * 24))
    }
}

/// `412 MiB`, `1.1 GiB`.
pub fn size(bytes: u64) -> String {
    const MIB: f64 = 1024. * 1024.;
    let mib = bytes as f64 / MIB;
    if bytes == 0 {
        String::new()
    } else if mib < 1. {
        "< 1 MiB".into()
    } else if mib < 1024. {
        format!("{mib:.0} MiB")
    } else {
        format!("{:.1} GiB", mib / 1024.)
    }
}

fn local(secs: i64) -> Option<libc::tm> {
    // SAFETY: localtime_r writes the `tm` we own.
    unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&t, &mut tm).is_null()).then_some(tm)
    }
}

/// `20 dec`, in the machine's time zone.
pub fn day(secs: i64) -> String {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    local(secs).map_or_else(String::new, |tm| {
        format!("{} {}", tm.tm_mday, MONTHS[tm.tm_mon.clamp(0, 11) as usize])
    })
}

/// `21:30`.
pub fn clock(secs: i64) -> String {
    local(secs).map_or_else(String::new, |tm| format!("{:02}:{:02}", tm.tm_hour, tm.tm_min))
}

/// `21:30` today, `20 dec 21:30` before that.
pub fn when(secs: i64, now: i64) -> String {
    if day(secs) == day(now) && now - secs < 24 * 60 * 60 {
        clock(secs)
    } else {
        format!("{} {}", day(secs), clock(secs))
    }
}

/// Bytes free on the file system holding `path`.
pub fn free_space(path: &str) -> Option<u64> {
    let path = std::ffi::CString::new(path).ok()?;
    // SAFETY: statvfs reads the path and writes the struct we own.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut s) == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
}

/// The log of one `apply`, trimmed to its last 400 lines. What is said once (how far it is, how
/// many derivations there are) is kept apart: a long build pushes it out.
#[derive(Debug, Clone, Default)]
pub struct Log {
    pub lines: Vec<String>,
    /// The last `==> ` line, which names what it is doing.
    pub status: String,
    building: bool,
    rebuilt: bool,
    /// Of the last "these 12 derivations will be built", and how many began since.
    total: usize,
    begun: usize,
}

const LIMIT: usize = 400;
/// The most of a line that is kept.
const LONGEST: usize = 400;

impl Log {
    pub fn push(&mut self, line: &str) {
        // builders and packages write this
        let line = text::plain(line, LONGEST);
        if let Some(s) = line.strip_prefix("==> ") {
            self.status = s.to_owned();
            self.building |= s.starts_with("Rebuilding");
            self.rebuilt |= s.starts_with("Rebuild completed");
        }
        if let Some(n) = derivations(&line) {
            (self.total, self.begun) = (n, 0);
        } else if line.starts_with("building '") {
            self.begun += 1;
        }
        self.lines.push(line);
        if self.lines.len() > LIMIT {
            self.lines.drain(..self.lines.len() - LIMIT);
        }
    }

    pub fn build_started(&self) -> bool {
        self.building
    }

    pub fn rebuild_done(&self) -> bool {
        self.rebuilt
    }

    pub fn drv_total(&self) -> usize {
        self.total
    }

    pub fn drv_done(&self) -> usize {
        self.begun.min(self.total)
    }

    /// sudo refused the password.
    pub fn wrong_password(&self) -> bool {
        self.lines.iter().any(|l| {
            let l = l.to_lowercase();
            l.contains("incorrect password")
                || l.contains("try again")
                || l.contains("no password was provided")
        })
    }

    /// The last thing that went wrong: a `!!! ` line or `error:`.
    pub fn error(&self) -> Option<String> {
        self.lines.iter().rev().find_map(|l| {
            if let Some(e) = l.strip_prefix("!!! ") {
                Some(e.to_owned())
            } else if l.to_lowercase().starts_with("error:") {
                Some(l.clone())
            } else {
                None
            }
        })
    }
}

/// The number in "these 12 derivations will be built".
fn derivations(line: &str) -> Option<usize> {
    let (n, tail) = line.strip_prefix("these ")?.split_once(' ')?;
    let tail = tail
        .strip_prefix("derivation")?
        .trim_start_matches('s')
        .trim_start();
    tail.starts_with("will be built").then(|| n.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_check() {
        let s = Status::parse(Some(
            r#"{"installed":"abcdef123","branch":"main","latest":"fedcba987","behind":2,"commits":[{"sha":"fedcba987","subject":"fix","author":"x","date":"2025-01-02T03:04:05Z"}]}"#,
        ));
        assert_eq!((s.behind, s.commits.len()), (Some(2), 1));
        let unknown = Status::parse(Some(r#"{"branch":"main","behind":null,"commits":[]}"#));
        assert_eq!(unknown.behind, None);
        assert_eq!(
            Status::parse(Some(r#"{"error":"offline"}"#)).error.as_deref(),
            Some("offline")
        );
        assert!(Status::parse(Some("garbage")).error.is_some());
        assert!(Status::parse(None).error.is_some());
    }

    #[test]
    fn dates_and_ages() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(parse_iso("2024-02-29T12:30:15+00:00"), Some(1_709_209_815));
        assert_eq!(parse_iso("nope"), None);
        let then = parse_iso("2025-01-02T03:04:05Z").unwrap();
        assert_eq!(ago("2025-01-02T03:04:05Z", then + 5 * 60), "5m");
        assert_eq!(ago("2025-01-02T03:04:05Z", then + 3 * 3600 + 10), "3h");
        assert_eq!(ago("2025-01-02T03:04:05Z", then + 5 * 86400), "5d");
        assert_eq!(ago("2025-01-02T03:04:05Z", then - 100), "0m");
    }

    #[test]
    fn follows_the_log() {
        let mut log = Log::default();
        for l in [
            "==> Syncing",
            "==> Rebuilding the system",
            "these 3 derivations will be built:",
            "building '/nix/store/a.drv'...",
            "building '/nix/store/b.drv'...",
        ] {
            log.push(l);
        }
        assert!(log.build_started() && !log.rebuild_done());
        assert_eq!((log.drv_total(), log.drv_done()), (3, 2));
        assert_eq!(log.status, "Rebuilding the system");
        log.push("this derivation will be built:");
        log.push("==> Rebuild completed");
        assert!(log.rebuild_done());
        let mut one = Log::default();
        one.push("these 1 derivation will be built:");
        assert_eq!(one.drv_total(), 1);
    }

    #[test]
    fn spots_a_wrong_password_and_the_error() {
        let mut log = Log::default();
        log.push("Sorry, try again.");
        assert!(log.wrong_password());
        let mut log = Log::default();
        log.push("!!! the build broke");
        log.push("error: builder failed");
        assert_eq!(log.error().as_deref(), Some("error: builder failed"));
        log.push("!!! disk full");
        assert_eq!(log.error().as_deref(), Some("disk full"));
    }

    #[test]
    fn the_log_keeps_its_last_400_lines() {
        let mut log = Log::default();
        for i in 0..450 {
            log.push(&format!("line {i}"));
        }
        assert_eq!((log.lines.len(), log.lines[0].as_str()), (400, "line 50"));
    }

    /// The count comes once, before thousands of lines.
    #[test]
    fn a_long_build_keeps_its_count_and_its_stage() {
        let mut log = Log::default();
        log.push("==> Rebuilding the system");
        log.push("these 900 derivations will be built:");
        for i in 0..800 {
            log.push(&format!("building '/nix/store/{i}.drv'..."));
            log.push("a line");
        }
        assert!(log.build_started());
        assert_eq!((log.drv_total(), log.drv_done()), (900, 800));
    }

    #[test]
    fn what_a_builder_prints_is_made_safe_to_draw() {
        let mut log = Log::default();
        log.push(&format!("!!! a\u{202e}b\u{1b}c {}", "x".repeat(5000)));
        assert!(log.lines[0].starts_with("!!! abc x") && log.lines[0].chars().count() == LONGEST);
        assert!(!log.error().unwrap().contains('\u{202e}'));
    }
}
