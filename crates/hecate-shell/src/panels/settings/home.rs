//! The dashboard's home page, in blocks: the host name as a display title with the narrator's
//! line and the clock above four columns of filled blocks (surface, hard base shadow, no
//! outline), each labelled with the command that would print it. `» fastfetch` carries the
//! system's marks: the distribution's logo beside hecate's moon, or the moon alone.
//!
//! Resources and network are read from `/proc` and `/sys` once a second while the page is
//! shown. The month and the todo list are the QML services' own files. The weather is the
//! widgets' fetch, behind the same switch (`bar.weather.enable` and a city).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::pixel;
use haiiro_iced::shell::{Day, calendar};
use haiiro_iced::text::{display, rich_role, seg};
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, InkButton, deco, draw, free, text};
use iced::widget::{Column, Space, column, container, row};
use iced::{Alignment, Element, Length, Padding, Rectangle};
use serde_json::Value;

use super::{Message, Settings, calendars};
use crate::core::panel::Ctx;
use crate::panels::bar::fmt::{self, Now};
use crate::panels::bar::resources;
use crate::panels::distro_logo;
use crate::panels::widgets::sources::Weather;
use crate::panels::widgets::time::{self as wtime, Local};
use crate::services::mpris::Player;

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
    pub up_history: Vec<f64>,
    net_prev: Option<(u64, u64, Option<Instant>)>,
    pub iface: String,
    pub uptime: u64,
    pub todo: Vec<TodoItem>,
    /// `YYYY-MM-DD` of every shown event.
    pub event_days: Vec<String>,
    /// The player the media panel would show.
    pub player: Option<Player>,
    pub notifications: usize,
    pub weather: Option<Weather>,
    /// When the weather was last asked for.
    pub weather_at: Option<Instant>,
}

/// How long a fetched weather stands before the home asks again.
pub const WEATHER_EVERY: Duration = Duration::from_secs(15 * 60);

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

/// Seconds of network history: one 8px column each.
const HISTORY: usize = 30;

impl Data {
    /// Whether the weather should be fetched now: it's switched on and the last ask is older
    /// than [`WEATHER_EVERY`]. Marks the ask, so a second call right after says no.
    pub fn weather_due(&mut self, on: bool) -> bool {
        if !on {
            self.weather = None;
            return false;
        }
        if self.weather_at.is_some_and(|t| t.elapsed() < WEATHER_EVERY) {
            return false;
        }
        self.weather_at = Some(Instant::now());
        true
    }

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
                self.up_history.push(self.up);
                for h in [&mut self.history, &mut self.up_history] {
                    if h.len() > HISTORY {
                        h.remove(0);
                    }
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
        self.todo = std::fs::read_to_string(todo_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .map(|all| items(&all))
            .unwrap_or_default();
        let events: Vec<Value> = std::fs::read_to_string(state.join("events.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        self.event_days = events
            .iter()
            .filter(|e| shown_event(accounts, e))
            .filter_map(|e| e.get("start").and_then(Value::as_str))
            .filter_map(|s| s.get(..10).map(str::to_owned))
            .collect();
        self.tick();
    }

    /// Flips a todo item and writes the file back (`Todo.markDone`/`markUnfinished`).
    pub fn flip_todo(&mut self, index: usize, item: &TodoItem) -> Result<(), String> {
        self.todo = flip(&todo_path(), index, item)?;
        Ok(())
    }
}

fn todo_path() -> PathBuf {
    calendars::state_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
        .join("todo.json")
}

fn items(all: &[Value]) -> Vec<TodoItem> {
    all.iter()
        .map(|v| TodoItem {
            content: v
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            done: v.get("done").and_then(Value::as_bool).unwrap_or(false),
        })
        .collect()
}

/// Turns over `item`, which was shown at `index`, in the list as it is now, and returns the list.
fn flip(path: &Path, index: usize, item: &TodoItem) -> Result<Vec<TodoItem>, String> {
    let words = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let text = std::fs::read(path).map_err(|e| words(&e))?;
    let mut all: Vec<Value> = serde_json::from_slice(&text).map_err(|e| words(&e))?;
    let now = items(&all);
    let at = if now.get(index) == Some(item) {
        Some(index)
    } else {
        now.iter().position(|i| i == item)
    };
    let Some(o) = at.and_then(|i| all[i].as_object_mut()) else {
        // gone, or done by someone else: the list says so
        return Ok(now);
    };
    o.insert("done".into(), Value::Bool(!item.done));
    let text = serde_json::to_string(&all).map_err(|e| words(&e))?;
    crate::config::replace(path, text.as_bytes()).map_err(|e| words(&e))?;
    Ok(items(&all))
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

/// The shadow under a block, as the free widgets' art (`shadow-title`).
const SHADOW: f32 = 8.;

/// A block: a surface fill on an 8px hard base shadow, no outline, the command that would
/// print it as its label (`» htop`). A message makes the whole block a button.
fn block<'a>(
    label: impl Into<String>,
    mark: Option<&str>,
    body: Element<'a, Message>,
    msg: Option<Message>,
    fill: bool,
) -> Element<'a, Message> {
    let mut head = Vec::new();
    if let Some(m) = mark {
        head.push(seg(format!("{m} "), Ink::Iris));
    }
    head.push(seg("» ", Ink::Rose));
    head.push(seg(label.into(), Ink::Subtle));
    let inner = column![rich_role(Role::Caption, head), body].spacing(8.);
    let b = deco(inner)
        .width(Length::Fill)
        .height(if fill { Length::Fill } else { Length::Shrink })
        .padding(Padding {
            top: 24.,
            right: 28. + SHADOW,
            bottom: 24. + SHADOW,
            left: 28.,
        })
        .fg(Ink::Text)
        .under(|r, b| {
            let w = b.width - SHADOW;
            let h = b.height - SHADOW;
            draw::rect(
                r,
                Rectangle {
                    x: b.x + SHADOW,
                    y: b.y + SHADOW,
                    width: w,
                    height: h,
                },
                Ink::Base,
            );
            draw::rect(
                r,
                Rectangle {
                    x: b.x,
                    y: b.y,
                    width: w,
                    height: h,
                },
                Ink::Surface,
            );
        });
    match msg {
        Some(m) => haiiro_iced::card(0, b).on_press(m).into(),
        None => b.into(),
    }
}

pub fn view<'a>(s: &'a Settings, ctx: &'a Ctx) -> Element<'a, Message> {
    // larger text on a small screen: smaller titles
    let small = super::view::small(ctx);
    // where the four columns don't fit, at any text size: two, or one, and the page scrolls
    let (width, height) = crate::panels::session::screen(ctx);
    let logo = distro_logo::distro().map(|logo| (logo.width * distro_logo::scale_for(logo, 240., 8)) as f32);
    let scrolls = small || super::view::two_column_home(width, height, logo);
    let title = if small { 64. } else { 120. };
    let d = &s.home_data;
    let now = Now::local();
    let local = Local::now();
    let who = who(s);
    let host = if s.info.hostname.is_empty() {
        "hecate".to_owned()
    } else {
        s.info.hostname.clone()
    };
    let clock_format = fmt::clock_format(s.get("time.format").as_str().unwrap_or("hh:mm"), false);
    let time = fmt::qt_format(&now, &clock_format);

    let left = column![
        free(Role::Caption, "» hostname").ink(Ink::Subtle),
        display(host, title).shadow(SHADOW),
        if small {
            Element::from(
                haiiro_iced::body(narration(&who, now.hour, d.notifications))
                    .ink(Ink::Rose)
                    .wrap()
                    .width(Length::Fill),
            )
        } else if scrolls {
            // wraps: a narrow screen would have it run under the date
            Element::from(
                free(Role::Nav, narration(&who, now.hour, d.notifications))
                    .ink(Ink::Rose)
                    .wrap()
                    .width(Length::Fill),
            )
        } else {
            row![
                free(Role::Nav, narration(&who, now.hour, d.notifications)).ink(Ink::Rose),
                pixel::shape(8., 16., |r, b| draw::rect(r, b, Ink::Rose)),
            ]
            .spacing(8.)
            .align_y(Alignment::Center)
            .into()
        },
    ]
    .spacing(10.)
    .width(Length::Fill);
    let right = column![
        free(Role::Caption, "» date").ink(Ink::Subtle),
        display(time, title).shadow(SHADOW),
        haiiro_iced::text::rich_role(
            Role::Nav,
            [
                seg(format!("{} ", local.weekday_name()), Ink::Text),
                seg(local.day.to_string(), Ink::Pine),
                seg(format!(" {}", local.month_name()), Ink::Text),
            ],
        ),
        pixel::day_ruler(now.hour as usize, false),
        free(Role::Caption, week_line(&local)).ink(Ink::Subtle),
    ]
    .spacing(8.)
    .align_x(Alignment::End);
    let header: Element<'a, Message> = if small {
        row![left, right.width(Length::Shrink)]
            .spacing(16.)
            .align_y(Alignment::End)
            .into()
    } else {
        row![left, right].spacing(48.).align_y(Alignment::End).into()
    };

    // the last block of a column takes what is left of its height, where there is a height
    let tall = !scrolls;
    let system = vec![
        block(
            "fastfetch",
            None,
            fastfetch(s, small),
            Some(Message::Open("about")),
            false,
        ),
        block("weather", None, weather(s), Some(Message::Open("services")), tall),
    ];
    let machine = vec![
        block("htop", None, htop(d), None, false),
        block(
            format!("net: {}", if d.iface.is_empty() { "offline" } else { &d.iface }),
            None,
            network(d),
            None,
            false,
        ),
        block(
            if s.cakeos_installed {
                "git log --graph"
            } else {
                "updates"
            },
            None,
            updates(s),
            None,
            tall,
        ),
    ];
    let mine = vec![
        block(
            d.player
                .as_ref()
                .map(|p| p.short_name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "media".into()),
            Some("♪"),
            playing(d),
            Some(Message::OpenPanel("media")),
            false,
        ),
        block("vim ~/todo.md", None, todo(d), None, tall),
    ];
    let days = vec![block(
        "cal",
        None,
        month(s, &now),
        Some(Message::Open("calendars")),
        tall,
    )];
    let col = |parts: Vec<Element<'a, Message>>, portion: u16| -> Column<'a, Message> {
        Column::with_children(parts)
            .spacing(if scrolls { 16. } else { 32. })
            .width(Length::FillPortion(portion))
    };
    if scrolls {
        let one = system.into_iter().chain(mine).collect();
        let two = machine.into_iter().chain(days).collect();
        let body = crate::panels::common::sides(vec![(col(one, 1).into(), 1), (col(two, 1).into(), 1)], 16.);
        return haiiro_iced::scroll(column![header, body].spacing(16.))
            .id(iced::widget::Id::new(super::HOME_SCROLL))
            .height(Length::Fill)
            .into();
    }
    let body = row![
        col(system, 12).height(Length::Fill),
        col(machine, 10).height(Length::Fill),
        col(mine, 10).height(Length::Fill),
        col(days, 9).height(Length::Fill),
    ]
    .spacing(32.)
    .height(Length::Fill);
    column![header, body].spacing(40.).height(Length::Fill).into()
}

fn who(s: &Settings) -> String {
    match s.get("profile.displayName").as_str() {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => s.info.username.clone(),
    }
}

fn week_line(n: &Local) -> String {
    format!(
        "week {} · day {} of {}",
        n.iso_week(),
        n.day_of_year(),
        n.days_in_year()
    )
}

/// The eight inks, fastfetch's colour blocks.
const INKS: [Ink; 8] = [
    Ink::Muted,
    Ink::Love,
    Ink::Gold,
    Ink::Rose,
    Ink::Pine,
    Ink::Foam,
    Ink::Iris,
    Ink::Text,
];

fn swatch<'a>() -> Element<'a, Message> {
    pixel::shape(8. * 16. + 7. * 4. + 2., 18., |r, b| {
        for (i, ink) in INKS.iter().enumerate() {
            let x = b.x.round() + i as f32 * 20.;
            let y = b.y.round();
            draw::rect(
                r,
                Rectangle {
                    x: x + 2.,
                    y: y + 2.,
                    width: 16.,
                    height: 16.,
                },
                Ink::Base,
            );
            draw::rect(
                r,
                Rectangle {
                    x,
                    y,
                    width: 16.,
                    height: 16.,
                },
                *ink,
            );
        }
    })
}

/// `» fastfetch`: the system's marks, then its lines. With a distribution's logo the logo is
/// the art and hecate's moon sits beside the wordmark; without one the moon is the art.
fn fastfetch<'a>(s: &'a Settings, small: bool) -> Element<'a, Message> {
    let d = &s.home_data;
    let moon = distro_logo::moon();
    let (art, mark): (Element<'a, Message>, Element<'a, Message>) = match distro_logo::distro() {
        Some(logo) => (
            distro_logo::view(
                logo,
                distro_logo::scale_for(logo, if small { 96. } else { 240. }, 8),
            ),
            row![distro_logo::view(moon, 4), display("hecate", 64.).shadow(SHADOW)]
                .spacing(16.)
                .align_y(Alignment::Center)
                .into(),
        ),
        None => (
            container(distro_logo::view(moon, if small { 4 } else { 8 }))
                .padding(Padding {
                    top: 28.,
                    ..Padding::ZERO
                })
                .into(),
            display("hecate", 64.).shadow(SHADOW).into(),
        ),
    };
    let on: Element<'a, Message> = if s.info.distro.is_empty() {
        Space::new().height(0).into()
    } else {
        rich_role(
            Role::Code,
            [seg("on ", Ink::Subtle), seg(s.info.distro.clone(), Ink::Gold)],
        )
    };
    let up = fmt::duration(d.uptime as i64).replace(", ", " ");
    let rows: Vec<(&str, String)> = vec![
        ("user", who(s)),
        ("kernel", s.info.kernel.clone()),
        ("shell", s.info.shell.clone()),
        ("pkgs", s.info.packages.clone()),
        ("up", up),
    ];
    let mut kv = Column::new().spacing(2.);
    for (k, v) in rows {
        kv = kv.push(
            row![
                container(text(Role::Code, k.to_owned()).ink(Ink::Subtle)).width(Length::Fixed(CH * 7.)),
                text(Role::Code, if v.is_empty() { "…".to_owned() } else { v })
                    .truncate()
                    .width(Length::Fill),
            ]
            .spacing(12.),
        );
    }
    row![
        art,
        column![mark, on, kv, swatch()].spacing(8.).width(Length::Fill)
    ]
    .spacing(32.)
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

fn frac(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (used as f32 / total as f32).clamp(0.0, 1.0)
    }
}

/// `» htop`: htop's own bars in text, the disk in gold once it is over 80%.
fn htop<'a>(d: &Data) -> Element<'a, Message> {
    let line = |name: &str, value: f32, words: String, ink: Ink| -> Element<'a, Message> {
        row![
            container(text(Role::Code, name.to_owned()).ink(Ink::Subtle)).width(Length::Fixed(CH * 5.)),
            pixel::text_bar(value, 24, ink),
            text(Role::Code, words).ink(ink),
        ]
        .spacing(CH)
        .into()
    };
    let disk = frac(d.disk_used, d.disk_total);
    let mut col = Column::new().spacing(4.);
    col = col.push(line(
        "cpu",
        d.cpu as f32,
        format!("{}%", (d.cpu * 100.0).round() as i64),
        Ink::Foam,
    ));
    col = col.push(line(
        "ram",
        frac(d.mem_used, d.mem_total),
        format!(
            "{} / {}G",
            gib(d.mem_used),
            (d.mem_total as f64 / 1_048_576.0).round() as i64
        ),
        Ink::Foam,
    ));
    if let Some(g) = d.gpu_busy {
        col = col.push(line("gpu", g as f32 / 100.0, format!("{g}%"), Ink::Foam));
    }
    col.push(line(
        "disk",
        disk,
        format!(
            "{} / {}G",
            (d.disk_used as f64 / 1_048_576.0).round() as i64,
            (d.disk_total as f64 / 1_048_576.0).round() as i64
        ),
        if disk > 0.8 { Ink::Gold } else { Ink::Foam },
    ))
    .into()
}

/// The last minute of traffic, each series scaled to its own peak.
fn scaled(h: &[f64]) -> Vec<f32> {
    let max = h.iter().copied().fold(1.0, f64::max);
    h.iter().map(|v| (v / max) as f32).collect()
}

/// [`scaled`], padded on the left with empty seconds so the spark is always [`HISTORY`] wide.
fn padded(h: &[f64]) -> Vec<f32> {
    let mut v = vec![0.; HISTORY.saturating_sub(h.len())];
    v.extend(scaled(h));
    v
}

fn network<'a>(d: &Data) -> Element<'a, Message> {
    column![
        text(Role::Code, format!("↓ {}", rate(d.down))).ink(Ink::Foam),
        pixel::mirror(padded(&d.history), padded(&d.up_history)),
        text(Role::Code, format!("↑ {}", rate(d.up))).ink(Ink::Iris),
    ]
    .spacing(6.)
    .into()
}

fn weather<'a>(s: &'a Settings) -> Element<'a, Message> {
    let on = s.get("bar.weather.enable").as_bool().unwrap_or(false);
    match &s.home_data.weather {
        Some(w) => {
            let mut col = Column::new().spacing(8.).push(
                row![
                    display(format!("{}°", w.temp), 96.).shadow(SHADOW),
                    text(Role::Body, w.description.clone()).ink(Ink::Foam),
                ]
                .spacing(16.)
                .align_y(Alignment::End),
            );
            if !w.hourly.is_empty() {
                col = col.push(pixel::rain(w.hourly.clone()));
            }
            col.into()
        }
        None => haiiro_iced::body(if on {
            "No weather yet."
        } else {
            "Weather is off. Turn it on in settings › services."
        })
        .ink(Ink::Rose)
        .wrap()
        .width(Length::Fill)
        .into(),
    }
}

fn mm_ss(us: i64) -> String {
    let s = (us / 1_000_000).max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

fn playing<'a>(d: &Data) -> Element<'a, Message> {
    let Some(p) = d.player.as_ref().filter(|p| !p.track.title.is_empty()) else {
        return haiiro_iced::body("Nothing is playing.").ink(Ink::Rose).into();
    };
    let pos = p.position_at(wtime::now_ms());
    let len = p.track.length;
    let fraction = if len > 0 { pos as f32 / len as f32 } else { 0. };
    let state = if p.is_playing() { "playing" } else { "paused" };
    let times = if len > 0 {
        format!("{state} · {} / {}", mm_ss(pos), mm_ss(len))
    } else {
        state.to_owned()
    };
    row![
        haiiro_iced::free_art(haiiro_iced::checker(Ink::Muted, Ink::Base).size(112., 112.).big()),
        column![
            text(Role::Nav, p.track.title.clone())
                .truncate()
                .width(Length::Fill),
            text(Role::Code, p.track.artist.clone())
                .ink(Ink::Foam)
                .truncate()
                .width(Length::Fill),
            container(pixel::playline(fraction)).padding(Padding {
                top: 6.,
                ..Padding::ZERO
            }),
            text(Role::Caption, times).ink(Ink::Subtle),
        ]
        .spacing(4.)
        .width(Length::Fill),
    ]
    .spacing(16.)
    .into()
}

fn month<'a>(s: &'a Settings, now: &Now) -> Element<'a, Message> {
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
    let local = Local::now();
    column![
        rich_role(
            Role::Nav,
            [
                seg(format!("{} ", local.month_name()), Ink::Text),
                seg(now.year.to_string(), Ink::Subtle),
            ],
        ),
        calendar(["mo", "tu", "we", "th", "fr", "sa", "su"], days),
    ]
    .spacing(12.)
    .into()
}

fn todo<'a>(d: &Data) -> Element<'a, Message> {
    if d.todo.is_empty() {
        return haiiro_iced::body("Nothing to do.").ink(Ink::Rose).into();
    }
    let mut col = Column::new().spacing(2.);
    for (i, t) in d.todo.iter().take(6).enumerate() {
        col = col.push(
            row![
                container(text(Role::Caption, (i + 1).to_string()).ink(Ink::HighlightHigh))
                    .width(Length::Fixed(CH * 2.))
                    .align_x(Alignment::End),
                pixel::todo(t.content.clone(), t.done, Message::FlipTodo(i, t.clone())),
            ]
            .spacing(10.)
            .align_y(Alignment::Center),
        );
    }
    let done = d.todo.iter().filter(|t| t.done).count();
    col.push(text(Role::Body, "~").ink(Ink::Pine))
        .push(text(Role::Caption, format!("{done} of {}", d.todo.len())).ink(Ink::Subtle))
        .into()
}

fn updates<'a>(s: &'a Settings) -> Element<'a, Message> {
    let status = s.cakeos.as_ref();
    let mut col = Column::new().spacing(4.);
    let commits = status
        .and_then(|c| c.get("commits"))
        .and_then(Value::as_array)
        .filter(|c| !c.is_empty());
    match commits {
        Some(commits) => {
            for c in commits.iter().take(4) {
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
                        text(Role::Code, "*").ink(Ink::Rose),
                        text(Role::Code, sha).ink(Ink::Gold),
                        text(Role::Code, subject).truncate().width(Length::Fill)
                    ]
                    .spacing(CH),
                );
            }
            if let Some(installed) = status.and_then(|c| c.get("installed")).and_then(Value::as_str) {
                col = col.push(text(Role::Code, "|").ink(Ink::Subtle)).push(
                    row![
                        text(Role::Code, "*").ink(Ink::Pine),
                        text(Role::Code, installed.chars().take(7).collect::<String>()).ink(Ink::Pine),
                        text(Role::Code, "installed").ink(Ink::Subtle),
                    ]
                    .spacing(CH),
                );
            }
        }
        None => {
            let words = if !s.cakeos_installed {
                "Updates come from your system's package manager."
            } else if status.and_then(|c| c.get("error")).is_some() {
                "The update check failed. Try again from the updater."
            } else {
                "CakeOS is up to date."
            };
            col = col.push(haiiro_iced::body(words).ink(Ink::Rose).wrap().width(Length::Fill));
        }
    }
    if s.cakeos_installed {
        let behind = s.behind();
        col = col.push(Space::new().height(4)).push(
            InkButton::new(if behind > 0 {
                format!("open updater · {behind}")
            } else {
                "check".to_owned()
            })
            .ink(if behind > 0 { Ink::C3 } else { Ink::C1 })
            .on_press(Message::OpenPanel("updater")),
        );
    }
    col.into()
}

#[cfg(test)]
mod home_tests {
    use super::*;

    #[test]
    fn weather_is_asked_once_per_window_and_never_when_off() {
        let mut d = Data::default();
        assert!(!d.weather_due(false), "off: never fetched");
        assert!(d.weather_due(true), "on: the first ask goes out");
        assert!(!d.weather_due(true), "a second ask right after waits");
        d.weather_at = Some(Instant::now() - WEATHER_EVERY - Duration::from_secs(1));
        assert!(d.weather_due(true), "after the window it asks again");
    }

    /// The quick panel and the widgets write the same list while the home is open.
    #[test]
    fn a_click_turns_over_the_item_it_was_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("todo.json");
        let item = |content: &str, done| TodoItem {
            content: content.into(),
            done,
        };
        std::fs::write(
            &path,
            r#"[{"content":"new","done":false},{"content":"tea","done":false,"due":"today"}]"#,
        )
        .unwrap();
        // it was the first when it was drawn
        let now = flip(&path, 0, &item("tea", false)).unwrap();
        assert_eq!(now, [item("new", false), item("tea", true)]);
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            file[1],
            serde_json::json!({"content":"tea","done":true,"due":"today"})
        );
        // gone meanwhile: nothing else is turned over
        assert_eq!(flip(&path, 0, &item("milk", false)).unwrap(), now);
        // two of the same: the one that was clicked
        std::fs::write(&path, r#"[{"content":"a"},{"content":"a"}]"#).unwrap();
        let now = flip(&path, 1, &item("a", false)).unwrap();
        assert_eq!(now, [item("a", false), item("a", true)]);
        for broken in ["", "[{", "{}"] {
            std::fs::write(&path, broken).unwrap();
            assert!(flip(&path, 0, &item("a", false)).is_err(), "{broken:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }
    }

    #[test]
    fn switching_the_weather_off_drops_what_was_shown() {
        let mut d = Data {
            weather: Some(Weather::default()),
            ..Data::default()
        };
        assert!(!d.weather_due(false));
        assert!(d.weather.is_none());
    }

    #[test]
    fn traffic_is_scaled_to_its_own_peak() {
        assert_eq!(scaled(&[0., 512., 1024.]), vec![0., 0.5, 1.]);
        assert_eq!(scaled(&[]), Vec::<f32>::new());
        assert_eq!(
            scaled(&[0.5]),
            vec![0.5],
            "under one byte a second stays under the floor of 1"
        );
    }

    #[test]
    fn the_spark_is_always_a_full_minute_wide() {
        assert_eq!(padded(&[]).len(), HISTORY);
        let p = padded(&[2., 4.]);
        assert_eq!(p.len(), HISTORY);
        assert_eq!(&p[HISTORY - 2..], &[0.5, 1.]);
    }
}
