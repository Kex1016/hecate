//! The dashboard's home page (`DashHome.qml` and its tiles): the host name as a display title,
//! the narrator's line, the clock, then the stat panel: system, resources, network and weather
//! on top; now playing, the month, todo and updates under them.
//!
//! Resources and network are read from `/proc` and `/sys` once a second while the page is
//! shown. The month and the todo list are the QML services' own files. The weather tile has no
//! service behind it yet (the weather fetch is still QML's).

use std::time::Instant;

use haiiro_iced::iced;
use haiiro_iced::shell::{Day, calendar, heading};
use haiiro_iced::slider::{Job, progress};
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, InkButton, Toggle, caption, deco, draw, text};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row};
use iced::{Alignment, Element, Length, Padding};
use serde_json::Value;

use super::{Message, Settings, calendars};
use crate::core::panel::Ctx;
use crate::panels::bar::fmt::{self, Now};
use crate::panels::bar::resources;
use crate::services::mpris::Playback;

#[derive(Debug, Clone, PartialEq)]
pub struct TodoItem {
    pub content: String,
    pub done: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Data {
    pub cpu: f64,
    cpu_prev: Option<(u64, u64)>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub gpu_busy: Option<u32>,
    pub disk_used: u64,
    pub disk_total: u64,
    pub down: f64,
    pub up: f64,
    pub history: Vec<f64>,
    net_prev: Option<(u64, u64, Option<Instant>)>,
    pub iface: String,
    pub uptime: u64,
    pub todo: Vec<TodoItem>,
    /// `YYYY-MM-DD` of every shown event.
    pub event_days: Vec<String>,
    /// (title, artist, playing)
    pub playing: Option<(String, String, bool)>,
    pub notifications: usize,
}

fn net_totals(dev: &str) -> (u64, u64) {
    let (mut rx, mut tx) = (0u64, 0u64);
    for line in dev.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == "lo"
            || ["veth", "docker", "br-", "virbr"]
                .iter()
                .any(|p| name.starts_with(p))
        {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        rx += f.first().copied().unwrap_or(0);
        tx += f.get(8).copied().unwrap_or(0);
    }
    (rx, tx)
}

/// `12.3 MB/s`, `340 KB/s`, `12 B/s`.
pub fn rate(bytes: f64) -> String {
    if bytes >= 1_048_576.0 {
        format!("{:.1} MB/s", bytes / 1_048_576.0)
    } else if bytes >= 1024.0 {
        format!("{} KB/s", (bytes / 1024.0).round() as i64)
    } else {
        format!("{} B/s", bytes.round() as i64)
    }
}

/// Disk use of `/`, in kB.
fn disk() -> (u64, u64) {
    // SAFETY: statvfs fills a struct we own for a NUL-terminated path.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c"/".as_ptr(), &mut s) != 0 {
            return (0, 0);
        }
        let unit = s.f_frsize / 1024;
        let total = s.f_blocks * unit;
        let free = s.f_bavail * unit;
        (total.saturating_sub(free), total)
    }
}

fn default_iface() -> String {
    std::fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|t| {
            t.lines()
                .skip(1)
                .find(|l| l.split_whitespace().nth(1) == Some("00000000"))
                .and_then(|l| l.split_whitespace().next().map(str::to_owned))
        })
        .unwrap_or_default()
}

impl Data {
    /// Reads what changes every second.
    pub fn tick(&mut self) {
        if let Ok(stat) = std::fs::read_to_string("/proc/stat")
            && let Some((busy, total)) = resources::cpu_counters(&stat)
        {
            if let Some((pb, pt)) = self.cpu_prev
                && total > pt
            {
                self.cpu = (busy.saturating_sub(pb)) as f64 / (total - pt) as f64;
            }
            self.cpu_prev = Some((busy, total));
        }
        if let Ok(mi) = std::fs::read_to_string("/proc/meminfo") {
            let (used, total, _, _) = resources::memory(&mi);
            self.mem_used = used;
            self.mem_total = total;
        }
        self.gpu_busy = std::fs::read_to_string("/sys/class/drm/card0/device/gpu_busy_percent")
            .ok()
            .and_then(|t| t.trim().parse().ok());
        (self.disk_used, self.disk_total) = disk();
        if let Ok(dev) = std::fs::read_to_string("/proc/net/dev") {
            let (rx, tx) = net_totals(&dev);
            let now = Instant::now();
            if let Some((prx, ptx, Some(t))) = self.net_prev {
                let dt = now.duration_since(t).as_secs_f64().max(0.001);
                self.down = (rx.saturating_sub(prx)) as f64 / dt;
                self.up = (tx.saturating_sub(ptx)) as f64 / dt;
                self.history.push(self.down);
                if self.history.len() > 22 {
                    self.history.remove(0);
                }
            }
            self.net_prev = Some((rx, tx, Some(now)));
        }
        self.iface = default_iface();
        self.uptime = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| t.split_whitespace().next().and_then(|n| n.parse::<f64>().ok()))
            .map_or(0, |s| s as u64);
    }

    /// Reads what only changes now and then: the todo list and the month's events.
    pub fn refresh(&mut self, accounts: &[calendars::Account]) {
        let state = calendars::state_dir();
        let user = state
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default();
        self.todo = std::fs::read_to_string(user.join("todo.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .map(|v| TodoItem {
                content: v
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                done: v.get("done").and_then(Value::as_bool).unwrap_or(false),
            })
            .collect();
        let events: Vec<Value> = std::fs::read_to_string(state.join("events.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        self.event_days = events
            .iter()
            .filter(|e| shown_event(accounts, e))
            .filter_map(|e| e.get("start").and_then(Value::as_str))
            .filter(|s| s.len() >= 10)
            .map(|s| s[..10].to_owned())
            .collect();
        self.tick();
    }

    /// Flips a todo item and writes the file back (`Todo.markDone`/`markUnfinished`).
    pub fn flip_todo(&mut self, index: usize) {
        let Some(item) = self.todo.get_mut(index) else {
            return;
        };
        item.done = !item.done;
        let path = calendars::state_dir()
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default()
            .join("todo.json");
        let mut all: Vec<Value> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if let Some(v) = all.get_mut(index)
            && let Some(o) = v.as_object_mut()
        {
            o.insert("done".into(), Value::Bool(self.todo[index].done));
            let _ = std::fs::write(&path, serde_json::to_string(&all).unwrap_or_default());
        }
    }
}

/// `CalendarAccounts.shownEvent`: events of a hidden calendar stay out.
fn shown_event(accounts: &[calendars::Account], e: &Value) -> bool {
    let id = e.get("accountId").and_then(Value::as_str).unwrap_or_default();
    let href = e.get("href").and_then(Value::as_str).unwrap_or_default();
    let Some(a) = accounts.iter().find(|a| a.id == id) else {
        return true;
    };
    a.calendars
        .iter()
        .find(|c| c.href == href)
        .is_none_or(|c| c.shown)
}

fn greeting(hour: u32) -> &'static str {
    match hour {
        0..=4 => "Good night",
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

fn count_word(n: usize) -> String {
    const WORDS: [&str; 11] = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    WORDS.get(n).map_or_else(|| n.to_string(), |w| (*w).to_owned())
}

pub fn narration(who: &str, hour: u32, notifications: usize) -> String {
    let waits = if notifications == 0 {
        "nothing waits for you.".to_owned()
    } else {
        format!(
            "{} notification{} wait{} for you.",
            count_word(notifications),
            if notifications == 1 { "" } else { "s" },
            if notifications == 1 { "s" } else { "" }
        )
    };
    format!("{}, {who}. The machine hums; {waits}", greeting(hour))
}

fn tile<'a>(
    title: &str,
    sub: String,
    body: Element<'a, Message>,
    portion: u16,
    msg: Option<Message>,
) -> Element<'a, Message> {
    let mut head = Row::new()
        .spacing(8.)
        .align_y(Alignment::Center)
        .push(text(Role::HeadingSm, title.to_owned()));
    if !sub.is_empty() {
        head = head.push(caption(sub).ink(Ink::InkMuted));
    }
    let inner = column![head, body].spacing(8.).height(Length::Fill);
    let t = deco(inner)
        .width(Length::FillPortion(portion))
        .height(Length::Fill)
        .padding(16.)
        .over(|r, b| draw::outline(r, b, 1., Ink::Text));
    match msg {
        Some(m) => mouse_area(t).on_press(m).into(),
        None => t.into(),
    }
}

fn kv<'a>(label: &str, value: String, ink: Ink) -> Element<'a, Message> {
    column![
        text(Role::Label, label.to_owned()).ink(Ink::InkMuted),
        text(Role::ValueLg, value).ink(ink),
    ]
    .into()
}

pub fn view<'a>(s: &'a Settings, _ctx: &'a Ctx) -> Element<'a, Message> {
    let d = &s.home_data;
    let now = Now::local();
    let who = {
        let n = s.get("profile.displayName");
        match n.as_str() {
            Some(n) if !n.is_empty() => n.to_owned(),
            _ => s.info.username.clone(),
        }
    };
    let host = if s.info.hostname.is_empty() {
        "hecate".to_owned()
    } else {
        s.info.hostname.clone()
    };
    let clock_format = fmt::clock_format(s.get("time.format").as_str().unwrap_or("hh:mm"), false);
    let time = fmt::qt_format(&now, &clock_format);
    let date = fmt::qt_format(&now, "ddd d MMM yyyy").to_lowercase();
    let header = row![
        column![
            haiiro_iced::shell::display_title(host, 120.),
            haiiro_iced::body(narration(&who, now.hour, d.notifications))
                .ink(Ink::Rose)
                .truncate()
                .width(Length::Fill),
        ]
        .spacing(8.)
        .width(Length::Fill),
        column![text(Role::Nav, time), text(Role::Body, date).ink(Ink::Muted)].align_x(Alignment::End),
        logo(),
    ]
    .spacing(24.)
    .align_y(Alignment::End);

    let top = Row::new()
        .push(tile(
            "system",
            String::new(),
            system(s),
            2,
            Some(Message::Open("about")),
        ))
        .push(tile("resources", String::new(), resources_tile(d), 2, None))
        .push(tile("network", network_sub(d), network(d), 2, None))
        .push(tile(
            "weather",
            String::new(),
            weather(s),
            2,
            Some(Message::Open("services")),
        ))
        .height(Length::FillPortion(1));
    let bottom = Row::new()
        .push(tile(
            "now playing",
            String::new(),
            playing(d),
            3,
            Some(Message::OpenPanel("media")),
        ))
        .push(tile(
            "calendar",
            String::new(),
            month(s, &now),
            2,
            Some(Message::Open("calendars")),
        ))
        .push(tile("todo", todo_sub(d), todo(d), 1, None))
        .push(tile("updates", updates_badge(s), updates(s), 2, None))
        .height(Length::FillPortion(1));
    let panel = deco(column![top, bottom].width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .under(|r, b| draw::rect(r, b, Ink::Surface));
    column![header, panel].spacing(18.).height(Length::Fill).into()
}

fn logo<'a>() -> Element<'a, Message> {
    deco(container(text(Role::Body, "灰色").ink(Ink::Pine)).padding(20.))
        .under(|r, b| draw::rect(r, b, Ink::Base))
        .over(|r, b| draw::outline(r, b, 2., Ink::Pine))
        .into()
}

fn system<'a>(s: &'a Settings) -> Element<'a, Message> {
    let d = &s.home_data;
    let who = match s.get("profile.displayName").as_str() {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => s.info.username.clone(),
    };
    let up = format!("up {}", fmt::duration(d.uptime as i64).replace(", ", " "));
    let rows: Vec<(&str, String)> = vec![
        ("os", s.info.distro.clone()),
        ("kernel", s.info.kernel.clone()),
        ("shell", s.info.shell.clone()),
        ("pkgs", s.info.packages.clone()),
    ];
    let mut col = Column::new().spacing(4.);
    for (k, v) in rows {
        col = col.push(
            row![
                container(text(Role::Label, k.to_owned()).ink(Ink::InkMuted)).width(Length::Fixed(CH * 7.)),
                text(Role::Code, if v.is_empty() { "…".to_owned() } else { v })
                    .truncate()
                    .width(Length::Fill),
            ]
            .spacing(12.),
        );
    }
    column![
        row![
            haiiro_iced::dith(haiiro_iced::Dith::Pine).width(48.).height(48.),
            column![
                text(Role::ValueLg, who).ink(Ink::Pine),
                caption(up).ink(Ink::Muted)
            ],
        ]
        .spacing(12.),
        col,
    ]
    .spacing(8.)
    .into()
}

fn gib(kb: u64) -> String {
    let g = kb as f64 / 1_048_576.0;
    if kb >= 10 * 1_048_576 {
        format!("{}", g.round() as i64)
    } else {
        format!("{g:.1}")
    }
}

fn resources_tile<'a>(d: &Data) -> Element<'a, Message> {
    let frac = |used: u64, total: u64| {
        if total == 0 {
            0.0
        } else {
            (used as f32 / total as f32).clamp(0.0, 1.0)
        }
    };
    let mut bars: Vec<Element<'a, Message>> = vec![
        progress(
            "cpu",
            format!("{}%", (d.cpu * 100.0).round() as i64),
            Job::Running(d.cpu as f32),
        ),
        progress(
            "ram",
            format!(
                "{} / {}G",
                gib(d.mem_used),
                (d.mem_total as f64 / 1_048_576.0).round() as i64
            ),
            Job::Running(frac(d.mem_used, d.mem_total)),
        ),
    ];
    if let Some(g) = d.gpu_busy {
        bars.push(progress("gpu", format!("{g}%"), Job::Running(g as f32 / 100.0)));
    }
    bars.push(progress(
        "disk /",
        format!(
            "{} / {}G",
            (d.disk_used as f64 / 1_048_576.0).round() as i64,
            (d.disk_total as f64 / 1_048_576.0).round() as i64
        ),
        Job::Running(frac(d.disk_used, d.disk_total)),
    ));
    haiiro_iced::progress_stack(bars)
}

fn network_sub(d: &Data) -> String {
    if d.iface.is_empty() {
        "offline".into()
    } else {
        d.iface.clone()
    }
}

fn network<'a>(d: &Data) -> Element<'a, Message> {
    let max = d.history.iter().copied().fold(1.0, f64::max);
    let spark: String = d
        .history
        .iter()
        .map(|v| ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][((v / max) * 7.0).round().clamp(0.0, 7.0) as usize])
        .collect();
    column![
        row![
            kv("down", rate(d.down), Ink::Foam),
            kv("up", rate(d.up), Ink::Iris)
        ]
        .spacing(24.),
        text(Role::Body, spark).ink(Ink::Foam),
    ]
    .spacing(8.)
    .into()
}

fn weather<'a>(s: &'a Settings) -> Element<'a, Message> {
    let on = s.get("bar.weather.enable").as_bool().unwrap_or(false);
    haiiro_iced::body(if on {
        "The weather is fetched by the QML shell for now."
    } else {
        "Weather is off. Turn it on in settings › services."
    })
    .ink(Ink::Rose)
    .wrap()
    .width(Length::Fill)
    .into()
}

fn playing<'a>(d: &Data) -> Element<'a, Message> {
    match &d.playing {
        Some((title, artist, on)) => column![
            text(Role::Body, title.clone())
                .ink(Ink::Text)
                .truncate()
                .width(Length::Fill),
            text(Role::Code, artist.clone())
                .ink(Ink::Muted)
                .truncate()
                .width(Length::Fill),
            caption(if *on { "playing" } else { "paused" }).ink(Ink::Foam),
        ]
        .spacing(4.)
        .into(),
        None => haiiro_iced::body("Nothing is playing.").ink(Ink::Rose).into(),
    }
}

fn month<'a>(s: &'a Settings, now: &Now) -> Element<'a, Message> {
    let _ = s;
    let grid = fmt::month_grid(now.year, now.month);
    let days: Vec<(String, Day)> = grid
        .iter()
        .map(|(d, this)| {
            let kind = if !this {
                Day::Other
            } else if *d == now.day {
                Day::Today
            } else if s
                .home_data
                .event_days
                .iter()
                .any(|e| *e == format!("{:04}-{:02}-{:02}", now.year, now.month + 1, d))
            {
                Day::Event
            } else {
                Day::Plain
            };
            (d.to_string(), kind)
        })
        .collect();
    calendar(["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"], days)
}

fn todo_sub(d: &Data) -> String {
    if d.todo.is_empty() {
        String::new()
    } else {
        format!("{} / {}", d.todo.iter().filter(|t| t.done).count(), d.todo.len())
    }
}

fn todo<'a>(d: &Data) -> Element<'a, Message> {
    if d.todo.is_empty() {
        return haiiro_iced::body("Nothing to do.").ink(Ink::Rose).into();
    }
    let mut col = Column::new().spacing(4.);
    for (i, t) in d.todo.iter().take(5).enumerate() {
        col = col.push(
            Toggle::new(t.done)
                .words(t.content.clone(), t.content.clone())
                .on_toggle(move |_| Message::FlipTodo(i)),
        );
    }
    col.into()
}

fn updates_badge(s: &Settings) -> String {
    let b = s.behind();
    if b > 0 { b.to_string() } else { String::new() }
}

fn updates<'a>(s: &'a Settings) -> Element<'a, Message> {
    let status = s.cakeos.as_ref();
    let mut col = Column::new().spacing(4.);
    if let Some(commits) = status.and_then(|c| c.get("commits")).and_then(Value::as_array) {
        for c in commits.iter().take(3) {
            let sha: String = c
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(7)
                .collect();
            let subject = c.get("subject").and_then(Value::as_str).unwrap_or("").to_owned();
            col = col.push(
                row![
                    text(Role::Code, sha).ink(Ink::Gold),
                    text(Role::Code, subject).truncate().width(Length::Fill)
                ]
                .spacing(CH),
            );
        }
    }
    let empty = status
        .and_then(|c| c.get("commits"))
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if empty {
        let words = if !s.cakeos_installed {
            "Updates come from your system's package manager."
        } else if status.and_then(|c| c.get("error")).is_some() {
            "The update check failed. Try again from the updater."
        } else {
            "CakeOS is up to date."
        };
        col = col.push(haiiro_iced::body(words).ink(Ink::Rose).wrap().width(Length::Fill));
    }
    let mut buttons = Row::new().spacing(8.);
    if s.cakeos_installed {
        buttons = buttons.push(
            InkButton::new(if s.behind() > 0 { "open updater" } else { "check" })
                .ink(if s.behind() > 0 { Ink::C3 } else { Ink::C1 })
                .on_press(Message::OpenPanel("updater")),
        );
    }
    column![col, Space::new().height(Length::Fill), buttons]
        .spacing(8.)
        .height(Length::Fill)
        .into()
}

#[allow(dead_code)]
fn unused(_: Padding) {
    let _ = heading::<Message>("", true);
    let _ = Playback::Playing;
}
