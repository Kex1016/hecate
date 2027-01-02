//! `ClaudeUsage.qml` + `scripts/ai/claude-usage.py`: how much of this five-hour window's token
//! allowance Claude Code has used, from its own transcripts under `~/.claude/projects`.
//!
//! Polled every `bar.aiUsage.updateInterval` seconds while someone holds the service (the
//! sessions panel, while it is open). The scan reads only files touched in the last ten hours.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::services::hub::{Io, Service};

const WINDOW: i64 = 5 * 3600;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// A scan has finished.
    pub known: bool,
    /// Input, output and cache-creation tokens in the current window.
    pub tokens: u64,
    /// When the window ends (epoch seconds), 0 with no window open.
    pub resets_at: i64,
    /// `bar.aiUsage.tokenLimit`.
    pub limit: u64,
}

impl State {
    /// How full the window is, 0 to 1.
    pub fn fraction(&self) -> f64 {
        if self.limit == 0 {
            0.
        } else {
            (self.tokens as f64 / self.limit as f64).min(1.)
        }
    }

    /// The panel shows the bar when there is a limit and an open window.
    pub fn shown(&self) -> bool {
        self.limit > 0 && self.resets_at > 0
    }
}

#[derive(Debug)]
pub enum Command {
    Refresh,
}

pub struct Usage;

impl Service for Usage {
    const NAME: &'static str = "claude-usage";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        loop {
            let (limit, every) = {
                let c = io.config.borrow();
                (
                    c.bar.ai_usage.token_limit.max(0) as u64,
                    c.bar.ai_usage.update_interval.clamp(5, 3600) as u64,
                )
            };
            let home = projects_dir();
            let scan = super::super::hub::runtime()
                .spawn_blocking(move || scan(&home, now()))
                .await;
            if let Ok((tokens, resets_at)) = scan {
                io.state.set(State {
                    known: true,
                    tokens,
                    resets_at,
                    limit,
                });
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(every)) => {}
                c = io.commands.recv() => { if c.is_none() { return } }
                _ = io.config.changed() => {}
            }
        }
    }
}

fn projects_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude/projects")
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// (tokens in the window now, when it resets).
pub fn scan(projects: &Path, now: i64) -> (u64, i64) {
    let mut entries: HashMap<(String, String), (i64, u64)> = HashMap::new();
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return (0, 0);
    };
    for dir in dirs.flatten() {
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let modified = file
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if now - modified > WINDOW * 2 {
                continue;
            }
            read_file(&path, now, &mut entries);
        }
    }
    window(entries.into_values().collect(), now)
}

fn read_file(path: &Path, now: i64, entries: &mut HashMap<(String, String), (i64, u64)>) {
    let Ok(bytes) = std::fs::read(path) else { return };
    for line in String::from_utf8_lossy(&bytes).lines() {
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = v.get("timestamp").and_then(Value::as_str).and_then(parse_time) else {
            continue;
        };
        if now - ts > WINDOW * 2 {
            continue;
        }
        let Some(message) = v.get("message") else { continue };
        let Some(usage) = message.get("usage") else {
            continue;
        };
        let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
        let tokens = n("input_tokens") + n("output_tokens") + n("cache_creation_input_tokens");
        let id = message.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
        let request = v
            .get("requestId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        entries.insert((id, request), (ts, tokens));
    }
}

/// Five-hour windows: one starts at the hour of the first message after the last one ended.
pub fn window(mut entries: Vec<(i64, u64)>, now: i64) -> (u64, i64) {
    entries.sort();
    let (mut tokens, mut start): (u64, Option<i64>) = (0, None);
    for (ts, count) in entries {
        if start.is_none_or(|s| ts >= s + WINDOW) {
            start = Some(ts - ts.rem_euclid(3600));
            tokens = 0;
        }
        tokens += count;
    }
    match start {
        Some(s) if now < s + WINDOW => (tokens, s + WINDOW),
        _ => (0, 0),
    }
}

/// `2026-12-08T09:15:01.123Z` (or with an offset) as epoch seconds.
pub fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') {
        return None;
    }
    let num = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    // days since 1970-01-01 (Howard Hinnant's civil algorithm)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut t = days * 86_400 + h * 3600 + mi * 60 + sec;
    // an offset instead of Z
    let rest = &s[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(sign @ ('+' | '-')) = rest.chars().next() {
        let off = rest[1..].replace(':', "");
        if off.len() >= 4 {
            let oh: i64 = off.get(0..2)?.parse().ok()?;
            let om: i64 = off.get(2..4)?.parse().ok()?;
            let secs = oh * 3600 + om * 60;
            t -= if sign == '+' { secs } else { -secs };
        }
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2000-03-01T00:00:00.000Z"), Some(951_868_800));
        assert_eq!(parse_time("2026-12-08T09:15:01.123Z"), Some(1_796_721_301));
        assert_eq!(parse_time("2026-12-08T11:15:01+02:00"), Some(1_796_721_301));
        assert_eq!(parse_time("nope"), None);
        assert_eq!(parse_time("2026-12-08T09:15:01+1é2"), None);
    }

    #[test]
    fn windows_start_on_the_hour_and_last_five() {
        let h = 3600;
        let base = 1_000 * h;
        // two messages in one window, then one after it ended
        let e = vec![(base + 10 * 60, 100), (base + 2 * h, 50), (base + 6 * h + 5, 7)];
        assert_eq!(window(e.clone(), base + 6 * h + 100), (7, base + 11 * h));
        // the first window while it is open
        assert_eq!(window(e[..2].to_vec(), base + 3 * h), (150, base + 5 * h));
        // nothing open once the last window ran out
        assert_eq!(window(e[..2].to_vec(), base + 5 * h), (0, 0));
        assert_eq!(window(vec![], 5), (0, 0));
    }

    #[test]
    fn the_scan_reads_transcripts_once_per_message() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("proj");
        std::fs::create_dir(&p).unwrap();
        let t = |ts: &str, id: &str, i: u64, o: u64| {
            format!(
                "{{\"timestamp\":\"{ts}\",\"requestId\":\"r\",\"message\":{{\"id\":\"{id}\",\"usage\":{{\"input_tokens\":{i},\"output_tokens\":{o},\"cache_creation_input_tokens\":1,\"cache_read_input_tokens\":999}}}}}}"
            )
        };
        let text = [
            t("2026-12-08T09:00:00Z", "a", 10, 20),
            // the same message streamed twice counts once, the latest wins
            t("2026-12-08T09:00:01Z", "a", 11, 21),
            "{\"type\":\"user\"}".to_owned(),
            "not json with \"usage\"".to_owned(),
        ]
        .join("\n");
        std::fs::write(p.join("s.jsonl"), text).unwrap();
        // the scan skips files untouched for ten hours, by the clock `now` stands for
        let at =
            std::time::UNIX_EPOCH + Duration::from_secs(parse_time("2026-12-08T09:30:00Z").unwrap() as u64);
        std::fs::File::options()
            .write(true)
            .open(p.join("s.jsonl"))
            .unwrap()
            .set_modified(at)
            .unwrap();
        std::fs::write(p.join("other.txt"), "x").unwrap();
        let now = parse_time("2026-12-08T10:00:00Z").unwrap();
        assert_eq!(
            scan(dir.path(), now),
            (33, parse_time("2026-12-08T14:00:00Z").unwrap())
        );
        assert_eq!(scan(&dir.path().join("missing"), now), (0, 0));
    }

    #[test]
    fn the_bar_needs_a_limit_and_a_window() {
        let mut s = State {
            known: true,
            tokens: 500,
            resets_at: 10,
            limit: 1000,
        };
        assert!(s.shown());
        assert_eq!(s.fraction(), 0.5);
        s.tokens = 5000;
        assert_eq!(s.fraction(), 1.);
        s.limit = 0;
        assert!(!s.shown());
        assert_eq!(s.fraction(), 0.);
    }
}
