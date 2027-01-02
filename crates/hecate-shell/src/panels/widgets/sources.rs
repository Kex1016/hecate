//! What the widgets show, read the way the QML services read it: the to-do file, the
//! pomodoro in `states.json`, the next calendar event, the scratch note, `/proc`, `df`, the
//! weather, the repos under `~/src`, the CakeOS update check and the power profile.
//!
//! Files are shared with the QML shell (its quick panel edits the same to-do list and
//! pomodoro), so every write keeps the keys it doesn't know and every file is watched.
//! Parsing is plain functions; reading and running things is async, on the tokio executor
//! iced already uses.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::process::Command;

use super::state::{home, state_dir};
use super::time::Ms;

mod git;

// ── files ───────────────────────────────────────────────────────────────────────────────────

/// `Directories.todoPath`.
pub fn todo_file() -> PathBuf {
    state_dir().join("user/todo.json")
}

/// `Persistent.qml`'s file.
pub fn states_file() -> PathBuf {
    state_dir().join("states.json")
}

/// Written by the calendar service: `{ "title": "...", "start": "<ISO 8601 or epoch ms>" }`.
pub fn next_event_file() -> PathBuf {
    state_dir().join("user/next-event.json")
}

/// `DesktopWidgets.notePath`.
pub fn note_file() -> PathBuf {
    home().join("notes/scratch.md")
}

/// Writes `text` to `path` through a temporary file beside it.
pub fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "{}.native-tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

// ── to-do ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Todo {
    pub content: String,
    pub done: bool,
}

pub fn parse_todo(text: &str) -> Vec<Todo> {
    serde_json::from_str::<Vec<Value>>(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            Some(Todo {
                content: v.get("content")?.as_str()?.to_owned(),
                done: v.get("done").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

/// `JSON.stringify(list)` as `Todo.qml` writes it.
pub fn todo_text(list: &[Todo]) -> String {
    let v: Vec<Value> = list
        .iter()
        .map(|t| json!({ "content": t.content, "done": t.done }))
        .collect();
    serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())
}

// ── pomodoro ────────────────────────────────────────────────────────────────────────────────

/// `Persistent.states.timer.pomodoro`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pomodoro {
    pub running: bool,
    /// Epoch seconds the lap started at (moved forward on a resume).
    pub start: i64,
    pub is_break: bool,
    pub cycle: i64,
}

/// The lengths from the config (`time.pomodoro`), seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Laps {
    pub focus: i64,
    pub brk: i64,
    pub long: i64,
    pub cycles: i64,
}

impl Laps {
    pub fn from(config: &crate::config::Config) -> Laps {
        let p = &config.time.pomodoro;
        Laps {
            focus: p.focus.max(1),
            brk: p.break_time.max(1),
            long: p.long_break.max(1),
            cycles: p.cycles_before_long_break.max(1),
        }
    }
}

impl Pomodoro {
    pub fn parse(states: &Value) -> Pomodoro {
        let p = &states["timer"]["pomodoro"];
        Pomodoro {
            running: p["running"].as_bool().unwrap_or(false),
            start: p["start"].as_i64().unwrap_or(0),
            is_break: p["isBreak"].as_bool().unwrap_or(false),
            cycle: p["cycle"].as_i64().unwrap_or(0),
        }
    }

    pub fn is_long(&self, laps: Laps) -> bool {
        self.is_break && self.cycle + 1 == laps.cycles
    }

    /// "focus", "break" or "long".
    pub fn mode(&self, laps: Laps) -> &'static str {
        if self.is_long(laps) {
            "long"
        } else if self.is_break {
            "break"
        } else {
            "focus"
        }
    }

    pub fn lap(&self, laps: Laps) -> i64 {
        if self.is_long(laps) {
            laps.long
        } else if self.is_break {
            laps.brk
        } else {
            laps.focus
        }
    }

    /// Seconds left: counted from `start` while running. A paused timer keeps what
    /// `TimerService` last showed, which `start` records the same way (`now + left - lap`
    /// when it resumes), so a stopped one shows the whole lap until it was started once.
    pub fn left(&self, laps: Laps, now: i64, paused_left: Option<i64>) -> i64 {
        if self.running {
            (self.lap(laps) - (now - self.start)).max(0)
        } else {
            paused_left
                .unwrap_or_else(|| self.lap(laps))
                .clamp(0, self.lap(laps))
        }
    }

    /// `togglePomodoro`.
    pub fn toggle(&mut self, laps: Laps, now: i64, left: i64) {
        self.running = !self.running;
        if self.running {
            self.start = now + left - self.lap(laps);
        }
    }

    /// `resetPomodoro`.
    pub fn reset(&mut self, now: i64) {
        *self = Pomodoro {
            running: false,
            is_break: false,
            start: now,
            cycle: 0,
        };
    }

    /// `refreshPomodoro`'s switch between focus and break, when a lap ran out: the new lap's
    /// words for the notification, or `None` when nothing changed.
    pub fn advance(&mut self, laps: Laps, now: i64) -> Option<String> {
        if !self.running || now < self.start + self.lap(laps) {
            return None;
        }
        self.is_break = !self.is_break;
        self.start = now;
        let words = if self.is_long(laps) {
            format!("🌿 Long break: {} minutes", laps.long / 60)
        } else if self.is_break {
            format!("☕ Break: {} minutes", laps.brk / 60)
        } else {
            format!("🔴 Focus: {} minutes", laps.focus / 60)
        };
        if !self.is_break {
            self.cycle = (self.cycle + 1) % laps.cycles;
        }
        Some(words)
    }

    /// Puts it back into `states.json`, keeping every other key.
    pub fn write_into(&self, states: &mut Value) {
        if !states.is_object() {
            *states = json!({});
        }
        let timer = states
            .as_object_mut()
            .expect("an object")
            .entry("timer")
            .or_insert_with(|| json!({}));
        if !timer.is_object() {
            *timer = json!({});
        }
        let p = timer
            .as_object_mut()
            .expect("an object")
            .entry("pomodoro")
            .or_insert_with(|| json!({}));
        if !p.is_object() {
            *p = json!({});
        }
        p["running"] = json!(self.running);
        p["start"] = json!(self.start);
        p["isBreak"] = json!(self.is_break);
        p["cycle"] = json!(self.cycle);
    }
}

pub fn read_states() -> Value {
    std::fs::read(states_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

// ── next event ──────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct NextEvent {
    pub title: String,
    pub start: Ms,
    pub source: String,
}

pub fn parse_next_event(text: &str) -> Option<NextEvent> {
    let v: Value = serde_json::from_str(text).ok()?;
    let start = match &v["start"] {
        Value::Number(n) => n.as_f64()? as Ms,
        Value::String(s) => parse_iso(s)?,
        _ => return None,
    };
    Some(NextEvent {
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        start,
        source: v["source"].as_str().unwrap_or("calendar").to_owned(),
    })
}

/// An ISO 8601 date-time as `Date.parse` takes it: `YYYY-MM-DD`, then `THH:MM[:SS[.sss]]`,
/// then `Z` or `±HH:MM`; without a zone a date-time is local and a bare date is UTC.
pub fn parse_iso(s: &str) -> Option<Ms> {
    let s = s.trim();
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i32>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    if s.len() == 10 {
        return Some(super::time::days_from_civil(y, (mo - 1) as u32, d as u32) * super::time::DAY);
    }
    let rest = s.get(11..)?;
    let (h, mi) = (
        rest.get(0..2)?.parse::<i32>().ok()?,
        rest.get(3..5)?.parse::<i32>().ok()?,
    );
    let mut i = 5;
    let mut sec = 0.;
    if rest.get(i..i + 1) == Some(":") {
        let end = rest[i + 1..]
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map_or(rest.len(), |e| e + i + 1);
        sec = rest[i + 1..end].parse::<f64>().ok()?;
        i = end;
    }
    let zone = &rest[i..];
    let offset_min: Option<i64> = match zone {
        "" => None,
        "Z" | "z" => Some(0),
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let z = z.strip_prefix(['+', '-'])?;
            let (zh, zm) = (
                z.get(0..2)?.parse::<i64>().ok()?,
                z.get(z.len().checked_sub(2)?..)?.parse::<i64>().ok()?,
            );
            Some(sign * (zh * 60 + zm))
        }
    };
    let sec_ms = (sec * 1000.).round() as Ms;
    match offset_min {
        Some(off) => {
            let days = super::time::days_from_civil(y, (mo - 1) as u32, d as u32);
            Some(days * super::time::DAY + (h as Ms * 60 + mi as Ms - off) * 60_000 + sec_ms)
        }
        None => Some(super::time::Local::make(y, mo - 1, d, h, mi) + sec_ms),
    }
}

// ── this machine ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Machine {
    pub user: String,
    pub host: String,
    /// `VERSION_ID` from os-release: the character sheet's level.
    pub version: String,
    pub uptime_hours: u64,
}

pub fn os_version(os_release: &str) -> String {
    os_release
        .lines()
        .find_map(|l| l.strip_prefix("VERSION_ID="))
        .map(|v| v.trim().trim_matches('"').to_owned())
        .unwrap_or_default()
}

pub async fn machine() -> Machine {
    let read = |p: &'static str| async move { tokio::fs::read_to_string(p).await.unwrap_or_default() };
    let host = read("/etc/hostname").await;
    let host = if host.trim().is_empty() {
        read("/proc/sys/kernel/hostname").await
    } else {
        host
    };
    Machine {
        user: crate::panels::common::user(),
        host: host.trim().to_owned(),
        version: os_version(&read("/etc/os-release").await),
        uptime_hours: super::narration::uptime_hours(&read("/proc/uptime").await),
    }
}

// ── resources ───────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub mount: String,
    /// KiB.
    pub total: u64,
    pub used: u64,
    /// What `df -h` shows as Use%: used out of what the user can fill.
    pub fraction: f32,
}

/// `df -k --output=source,fstype,size,used,avail,target`, as `ResourceUsage.qml` reads it:
/// real disks only, one line per device (the shortest mount), `/` first.
pub fn parse_df(out: &str) -> Vec<Disk> {
    const SKIP: [&str; 7] = [
        "squashfs", "iso9660", "overlay", "tmpfs", "devtmpfs", "efivarfs", "ramfs",
    ];
    let mut by_source: Vec<(String, Disk)> = Vec::new();
    for line in out.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let (source, fstype) = (f[0], f[1]);
        let (Ok(size), Ok(used), Ok(avail)) = (f[2].parse::<u64>(), f[3].parse::<u64>(), f[4].parse::<u64>())
        else {
            continue;
        };
        let mount = f[5..].join(" ");
        if !source.starts_with("/dev/") || source.starts_with("/dev/loop") || SKIP.contains(&fstype) {
            continue;
        }
        if mount == "/boot" || mount.starts_with("/boot/") || mount == "/efi" || size == 0 {
            continue;
        }
        let disk = Disk {
            fraction: used as f32 / (used + avail).max(1) as f32,
            mount,
            total: size,
            used,
        };
        match by_source.iter_mut().find(|(s, _)| s == source) {
            Some((_, prev)) if prev.mount.len() <= disk.mount.len() => {}
            Some((_, prev)) => *prev = disk,
            None => by_source.push((source.to_owned(), disk)),
        }
    }
    let mut disks: Vec<Disk> = by_source.into_iter().map(|(_, d)| d).collect();
    disks.sort_by(|a, b| match (a.mount == "/", b.mount == "/") {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.mount.cmp(&b.mount),
    });
    disks
}

/// "412 / 931G", "1.7 / 1.8T": both in the total's unit.
pub fn disk_usage(d: &Disk) -> String {
    const UNITS: [&str; 5] = ["K", "M", "G", "T", "P"];
    let (mut total, mut used, mut i) = (d.total as f64, d.used as f64, 0);
    while total >= 1024. && i < UNITS.len() - 1 {
        total /= 1024.;
        used /= 1024.;
        i += 1;
    }
    let fmt = |v: f64| {
        if v >= 10. {
            format!("{}", v.round())
        } else {
            format!("{v:.1}")
        }
    };
    format!("{} / {}{}", fmt(used), fmt(total), UNITS[i])
}

/// "12 KB/s", "1.4 MB/s" (`ResourceUsage.formatRate`).
pub fn format_rate(bytes_per_second: f64) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let (mut v, mut i) = (bytes_per_second.max(0.), 0);
    while v >= 1000. && i < UNITS.len() - 1 {
        v /= 1000.;
        i += 1;
    }
    if i == 0 || v >= 100. {
        format!("{} {}", v.round(), UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// The default route's interface (`/proc/net/route`), else the busiest one that isn't `lo`,
/// and its byte counters (`/proc/net/dev`).
pub fn net_counters(route: &str, dev: &str) -> Option<(String, u64, u64)> {
    let default = route
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|f| f.len() > 2 && f[1] == "00000000")
        .map(|f| f[0].to_owned());
    let devs: Vec<(String, u64, u64)> = dev
        .lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.trim().split_once(':')?;
            let f: Vec<u64> = rest.split_whitespace().map(|n| n.parse().unwrap_or(0)).collect();
            Some((name.trim().to_owned(), *f.first()?, *f.get(8)?))
        })
        .collect();
    if let Some(d) = default.and_then(|name| devs.iter().find(|d| d.0 == name)) {
        return Some(d.clone());
    }
    devs.into_iter().filter(|d| d.0 != "lo").max_by_key(|d| d.1 + d.2)
}

/// One sample of everything the system widgets show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    pub usage: crate::panels::bar::resources::Usage,
    /// 0..1, when the driver says how busy the GPU is.
    pub gpu: Option<f32>,
    pub net: Option<(String, u64, u64)>,
    pub at: Ms,
    /// Read only every tenth sample (`df` is slower).
    pub disks: Option<Vec<Disk>>,
}

/// Where the GPU's busy figure comes from.
pub fn gpu_file() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut cards: Vec<PathBuf> = dir
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit()))
        })
        .map(|p| p.join("device/gpu_busy_percent"))
        .filter(|p| std::fs::read_to_string(p).is_ok())
        .collect();
    cards.sort();
    cards.into_iter().next()
}

pub async fn sample(last: (u64, u64), disks: bool, gpu: Option<PathBuf>) -> Sample {
    let usage = crate::panels::bar::resources::sample(last).await;
    let read = |p: &'static str| async move { tokio::fs::read_to_string(p).await.unwrap_or_default() };
    let net = net_counters(&read("/proc/net/route").await, &read("/proc/net/dev").await);
    let gpu = match gpu {
        Some(p) => tokio::fs::read_to_string(p)
            .await
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .map(|v| (v / 100.).clamp(0., 1.)),
        None => None,
    };
    let disks = if disks {
        let out = Command::new("df")
            .args(["-k", "--output=source,fstype,size,used,avail,target"])
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .output()
            .await
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        out.map(|o| parse_df(&o))
    } else {
        None
    };
    Sample {
        usage,
        gpu,
        net,
        at: super::time::now_ms(),
        disks,
    }
}

// ── weather ─────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Weather {
    /// Rounded, in the unit asked for.
    pub temp: i64,
    /// "light rain".
    pub description: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// The next hours: (hour "22", chance of rain 0..100).
    pub hourly: Vec<(String, u8)>,
}

/// OpenWeather's current weather (`Weather.refineData`).
pub fn parse_current(text: &str) -> Option<Weather> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("cod").is_some_and(|c| c != 200 && c != "200") {
        return None;
    }
    let temp = v["main"]["temp"].as_f64()?;
    Some(Weather {
        temp: temp.round() as i64,
        description: v["weather"][0]["description"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase(),
        lat: v["coord"]["lat"].as_f64(),
        lon: v["coord"]["lon"].as_f64(),
        hourly: Vec::new(),
    })
}

/// Open-Meteo's hourly forecast (`Weather.refineHourly`).
pub fn parse_hourly(text: &str, count: usize) -> Vec<(String, u8)> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let h = &v["hourly"];
    let Some(times) = h["time"].as_array() else {
        return Vec::new();
    };
    times
        .iter()
        .enumerate()
        .take(count)
        .map(|(i, t)| {
            let hour = t.as_str().and_then(|s| s.get(11..13)).unwrap_or("").to_owned();
            let rain = h["precipitation_probability"][i]
                .as_f64()
                .unwrap_or(0.)
                .clamp(0., 100.) as u8;
            (hour, rain)
        })
        .collect()
}

/// The address goes in on stdin: it has the key, and every user can read a command line.
async fn curl(url: &str) -> Option<String> {
    use tokio::io::AsyncWriteExt;
    let mut child = Command::new("curl")
        .args(["-sf", "--max-time", "20", "-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let config = crate::panels::settings::calendars::curl_config(&[("url", Some(url))]);
    let mut stdin = child.stdin.take()?;
    stdin.write_all(config.as_bytes()).await.ok()?;
    drop(stdin);
    let out = child.wait_with_output().await.ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The OpenWeather key: the user's own from the keyring (`apiKeys.openweather`), else the
/// shell's shared one.
async fn weather_key() -> String {
    const SHARED: &str = "8b05d62206f459e1d298cbe5844d7d87";
    let out = Command::new("secret-tool")
        .args(["lookup", "application", "illogical-impulse"])
        .output()
        .await;
    out.ok()
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v["apiKeys"]["openweather"].as_str().map(str::to_owned))
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| SHARED.to_owned())
}

/// The weather for `city`, or at `at` (lat, lon) when the location is known.
pub async fn weather(city: String, at: Option<(f64, f64)>, uscs: bool) -> Option<Weather> {
    let units = if uscs { "imperial" } else { "metric" };
    let place = match at {
        Some((lat, lon)) => format!("lat={lat}&lon={lon}"),
        None if !city.trim().is_empty() => format!(
            "q={}",
            percent_encoding::utf8_percent_encode(
                &city.split_whitespace().collect::<Vec<_>>().join(" "),
                percent_encoding::NON_ALPHANUMERIC
            )
        ),
        None => return None,
    };
    let key = weather_key().await;
    let url = format!("https://api.openweathermap.org/data/2.5/weather?{place}&units={units}&appid={key}");
    let mut w = parse_current(&curl(&url).await?)?;
    let (lat, lon) = at.or(w.lat.zip(w.lon))?;
    let mut url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.3}&longitude={lon:.3}\
         &hourly=precipitation_probability,temperature_2m&forecast_hours=7&timezone=auto"
    );
    if uscs {
        url.push_str("&temperature_unit=fahrenheit");
    }
    if let Some(text) = curl(&url).await {
        w.hourly = parse_hourly(&text, 7);
    }
    w.lat = Some(lat);
    w.lon = Some(lon);
    Some(w)
}

// ── repos ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub path: String,
    pub name: String,
    pub branch: String,
    pub changed: u32,
    pub ahead: u32,
    pub behind: u32,
}

impl Repo {
    /// 0 changed, 1 ahead, 2 behind, 3 clean: the ones that need you first.
    pub fn rank(&self) -> u8 {
        if self.changed > 0 {
            0
        } else if self.ahead > 0 {
            1
        } else if self.behind > 0 {
            2
        } else {
            3
        }
    }
}

/// `Repos.path`: `repos.path` with `~/` expanded.
pub fn repos_dir(config: &crate::config::Config) -> String {
    let p = if config.repos.path.is_empty() {
        "~/src"
    } else {
        &config.repos.path
    };
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home().display()),
        None => p.to_owned(),
    }
}

/// Every checkout under `dir`, and one level down in the folders that aren't checkouts.
fn checkouts(dir: &Path) -> Vec<PathBuf> {
    let folders = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };
    let is_checkout = |p: &PathBuf| p.join(".git").exists();
    let mut found = Vec::new();
    for d in folders(dir) {
        if is_checkout(&d) {
            found.push(d);
        } else {
            found.extend(folders(&d).into_iter().filter(is_checkout));
        }
    }
    found
}

/// Reads `git status --porcelain=v2 --branch` of the checkout `path` under `dir`.
pub fn parse_status(out: &str, path: &str, dir: &str) -> Option<Repo> {
    let header = |name: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix("# branch.")?.strip_prefix(name)?.strip_prefix(' '))
    };
    let head = header("head")?;
    let (ahead, behind) = header("ab").and_then(|ab| ab.split_once(' ')).unwrap_or_default();
    let count = |n: &str| n.get(1..).and_then(|n| n.parse().ok()).unwrap_or(0);
    Some(Repo {
        path: path.to_owned(),
        name: path
            .strip_prefix(dir)
            .unwrap_or(path)
            .trim_start_matches('/')
            .to_owned(),
        branch: if head == "(detached)" {
            "detached".into()
        } else {
            head.to_owned()
        },
        changed: out
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count() as u32,
        ahead: count(ahead),
        behind: count(behind),
    })
}

/// The ones that need you first, then by name.
pub fn sort_repos(repos: &mut [Repo]) {
    repos.sort_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| a.name.cmp(&b.name)));
}

/// The repos every minute (fetching every 30 minutes when `fetch` is on), sending a list only
/// when it differs from the last one sent: the desk redraws on every message.
pub fn repos_watch(dir: String, fetch: bool) -> impl futures::Stream<Item = Vec<Repo>> + use<> {
    iced::stream::channel(
        1,
        async move |mut out: futures::channel::mpsc::Sender<Vec<Repo>>| {
            use futures::SinkExt;
            let mut last: Option<Vec<Repo>> = None;
            let mut fetched = std::time::Instant::now();
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                let due = fetch && fetched.elapsed() >= std::time::Duration::from_secs(30 * 60);
                if due {
                    fetched = std::time::Instant::now();
                }
                let now = repos(dir.clone(), due).await;
                if last.as_ref() == Some(&now) {
                    continue;
                }
                last = Some(now.clone());
                if out.send(now).await.is_err() {
                    return;
                }
            }
        },
    )
}

/// The checkouts' status; `fetch` first fetches their remotes (never prompting). Runs no command
/// that a checkout's own config or hooks name ([`git`]).
pub async fn repos(dir: String, fetch: bool) -> Vec<Repo> {
    repos_with(dir, fetch, &[]).await
}

/// [`repos`], with `env` added to every git.
async fn repos_with(dir: String, fetch: bool, env: &[(&'static str, std::ffi::OsString)]) -> Vec<Repo> {
    let root = PathBuf::from(&dir);
    let found = tokio::task::spawn_blocking(move || checkouts(&root))
        .await
        .unwrap_or_default();
    let mut repos = Vec::new();
    for path in found {
        let Some(checkout) = git::Checkout::open(&path, env).await else {
            continue;
        };
        if fetch {
            checkout.fetch().await;
        }
        if let Some(out) = checkout.status().await {
            repos.extend(parse_status(
                &String::from_utf8_lossy(&out),
                &path.to_string_lossy(),
                &dir,
            ));
        }
    }
    sort_repos(&mut repos);
    repos
}

/// Opens the user's terminal in `path` (`Repos.openTerminal`).
pub fn open_terminal(terminal: &str, path: &str) {
    crate::panels::claude::detach(&["sh".into(), "-c".into(), terminal.into()], Some(path));
}

// ── updates ─────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
}

/// The last `update-cakeos check --json`.
#[derive(Debug, Clone, PartialEq)]
pub enum Updates {
    /// Not CakeOS and no `checkupdates`.
    Unavailable,
    /// Arch: packages to update.
    Packages(u64),
    CakeOs {
        installed: String,
        /// `None`: the installed version is unknown (counts as behind).
        behind: Option<u64>,
        commits: Vec<Commit>,
    },
    Error(String),
}

pub fn parse_cakeos_check(text: &str) -> Updates {
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return Updates::Error("Couldn't read the update check".into());
    };
    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
        return Updates::Error(e.as_str().map(str::to_owned).unwrap_or_else(|| e.to_string()));
    }
    Updates::CakeOs {
        installed: v["installed"].as_str().unwrap_or_default().to_owned(),
        behind: v["behind"].as_u64(),
        commits: v["commits"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| Commit {
                        sha: c["sha"].as_str().unwrap_or_default().to_owned(),
                        subject: c["subject"].as_str().unwrap_or_default().to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// "fix(greetd): keep gpu on handover" -> "keep gpu on handover".
pub fn subject(s: &str) -> String {
    let first = s.lines().next().unwrap_or_default();
    let b = first.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == 0 {
        return first.to_owned();
    }
    if b.get(i) == Some(&b'(') {
        match first[i + 1..].find(')') {
            Some(j) => i += j + 2,
            None => return first.to_owned(),
        }
    }
    if b.get(i) == Some(&b'!') {
        i += 1;
    }
    if b.get(i) != Some(&b':') {
        return first.to_owned();
    }
    first[i + 1..].trim_start().to_owned()
}

/// Runs the check (`Updates.qml`): CakeOS's updater when `/etc/cakeos` holds the flake, else
/// Arch's `checkupdates`.
pub async fn check_updates() -> Updates {
    let user = crate::panels::common::user();
    let home = home();
    let path = format!(
        "{}:/run/current-system/sw/bin:/etc/profiles/per-user/{user}/bin:{}/.nix-profile/bin",
        std::env::var("PATH").unwrap_or_default(),
        home.display()
    );
    let find = Command::new("sh")
        .args([
            "-c",
            r#"u=$(command -v update-cakeos || echo "$HOME/.local/bin/update-cakeos")
if [ -f /etc/cakeos/flake.nix ] && [ -x "$u" ]; then echo "cakeos $u"; exit 0; fi
command -v checkupdates >/dev/null && echo arch"#,
        ])
        .env("PATH", &path)
        .output()
        .await;
    let found = find
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    if let Some(updater) = found.strip_prefix("cakeos ") {
        let out = Command::new(updater)
            .args(["check", "--json"])
            .env("PATH", &path)
            .output()
            .await;
        return match out {
            Ok(o) => parse_cakeos_check(&String::from_utf8_lossy(&o.stdout)),
            Err(e) => Updates::Error(e.to_string()),
        };
    }
    if found == "arch" {
        let out = Command::new("bash")
            .args(["-c", "checkupdates 2>/dev/null | wc -l"])
            .output()
            .await;
        let n = out
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
            .unwrap_or(0);
        return Updates::Packages(n);
    }
    Updates::Unavailable
}

// ── power profiles ──────────────────────────────────────────────────────────────────────────

/// power-profiles-daemon: the profile now and whether "performance" is offered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profiles {
    pub active: String,
    pub performance: bool,
}

const PROFILE_NAMES: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];

async fn profiles_proxy() -> Option<zbus::Proxy<'static>> {
    let conn = zbus::Connection::system().await.ok()?;
    for (name, path) in PROFILE_NAMES {
        let Ok(proxy) = zbus::Proxy::new(&conn, name, path, name).await else {
            continue;
        };
        if proxy.get_property::<String>("ActiveProfile").await.is_ok() {
            return Some(proxy);
        }
    }
    None
}

pub async fn profiles() -> Option<Profiles> {
    let proxy = profiles_proxy().await?;
    let active = proxy.get_property::<String>("ActiveProfile").await.ok()?;
    let list = proxy
        .get_property::<Vec<std::collections::HashMap<String, zbus::zvariant::OwnedValue>>>("Profiles")
        .await
        .unwrap_or_default();
    let performance = list.iter().any(|p| {
        p.get("Profile")
            .and_then(|v| String::try_from(v.clone()).ok())
            .is_some_and(|s| s == "performance")
    });
    Some(Profiles { active, performance })
}

pub async fn set_profile(profile: String) -> Option<Profiles> {
    if let Some(proxy) = profiles_proxy().await
        && let Err(e) = proxy.set_property("ActiveProfile", profile.as_str()).await
    {
        tracing::warn!("widgets: power profile {profile}: {e}");
    }
    profiles().await
}

#[cfg(test)]
mod tests;
