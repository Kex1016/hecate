//! What each widget draws, free (`widgets/free/*Free.qml`) and in a window
//! (`widgets/desk/*Widget.qml`, `widgets/system/*Widget.qml`), and the two right-click menus.

use haiiro_iced::iced;
use haiiro_iced::pixel::{self, shape};
use haiiro_iced::{
    Frame, FreeWidget, Ink, InkButton, Job, PromptLine, Role, TextInput, chip, display, draw, frame, free,
    free_art, progress, text,
};
use iced::widget::{Space, column, container, image, mouse_area, row, stack};
use iced::{Alignment, Element, Length};

use super::desk::tap;
use super::sources::{self, Repo, Updates};
use super::state::{CATALOG, Form};
use super::time::{self, Local};
use super::{Field, Menu, Message, Widgets, narration, sky};
use crate::core::panel::Ctx;
use crate::services::mpris;

type El<'a> = Element<'a, Message>;

/// What a view reads.
pub struct V<'a> {
    pub w: &'a Widgets,
    pub ctx: &'a Ctx,
    pub now: Local,
}

impl V<'_> {
    /// The 12-hour clock (`DateTime.use12HourFormat`: the time format has `ap`).
    fn h12(&self) -> bool {
        let f = &self.ctx.config.time.format;
        f.contains("ap") || f.contains("AP")
    }

    pub fn clock(&self, ms: time::Ms) -> String {
        Local::at(ms).hhmm(self.h12())
    }

    fn location(&self) -> Option<sky::Location> {
        let w = self.w.data.weather.as_ref()?;
        Some(sky::Location {
            lat: w.lat?,
            lon: w.lon?,
        })
    }

    fn battery(&self) -> Option<&crate::services::upower::Device> {
        self.w.data.upower.as_ref().and_then(|u| u.battery())
    }

    fn narration(&self) -> String {
        let b = self.battery();
        let low = self.ctx.config.battery.low as f64;
        let full = self.ctx.config.battery.full as f64;
        let facts = narration::Facts {
            uptime_hours: self.w.data.machine.uptime_hours,
            weather: self
                .w
                .data
                .weather
                .as_ref()
                .map(|w| w.description.clone())
                .unwrap_or_default(),
            battery_low: b.is_some_and(|b| !b.is_charging() && b.percentage <= low),
            battery_full: b.is_some_and(|b| b.is_charging() && b.percentage >= full),
            next_event: self
                .w
                .data
                .next_event
                .as_ref()
                .map(|e| (e.title.clone(), e.start)),
        };
        narration::line(&self.now, &facts)
    }

    pub fn player(&self) -> Option<&mpris::Player> {
        self.w.data.mpris.as_ref().and_then(|m| m.active())
    }
}

/// A free widget's body with no prompt line (the display clock).
fn bare<'a>(body: impl Into<El<'a>>, clearing: bool) -> El<'a> {
    haiiro_iced::deco(body)
        .fg(Ink::Text)
        .layered()
        .under(move |r, b| {
            if clearing {
                haiiro_iced::free::paint_clearing(r, b)
            }
        })
        .into()
}

/// The `.widget` window, 360 wide.
fn win<'a>(label: impl Into<String>) -> Frame<'a, Message> {
    frame(label).widget().width(360)
}

/// The block cursor in `ink`.
fn cursor<'a>(ink: Ink) -> El<'a> {
    shape(8., 16., move |r, b| draw::rect(r, b, ink))
}

/// A text field on the desk: the keyboard comes to the layer while the pointer is over it, and
/// stays while it is being edited.
fn field<'a>(input: impl Into<El<'a>>, which: Field) -> El<'a> {
    mouse_area(tap(input, Message::Edit(Some(which))))
        .on_enter(Message::HoverField(true))
        .on_exit(Message::HoverField(false))
        .interaction(iced::mouse::Interaction::Text)
        .into()
}

/// A row of free text pieces, no gaps.
fn line<'a>(pieces: impl IntoIterator<Item = El<'a>>) -> El<'a> {
    row(pieces).align_y(Alignment::End).into()
}

/// The pieces of a widget: free or windowed.
pub fn view<'a>(v: &V<'a>, key: &str, free: bool, clearing: bool) -> Option<El<'a>> {
    let e: El<'a> = match (key, free) {
        ("clock", true) => clock_free(v, clearing),
        ("clock", false) => clock_window(v),
        ("vgaClock", true) => vga_free(v, clearing),
        ("vgaClock", false) => vga_window(v),
        ("sheet", true) => sheet_free(v, clearing),
        ("sheet", false) => sheet_window(v),
        ("sky", true) => sky_free(v, clearing),
        ("sky", false) => sky_window(v),
        ("countdown", true) => countdown_free(v, clearing),
        ("countdown", false) => countdown_window(v),
        ("todo", true) => todo_free(v, clearing),
        ("todo", false) => todo_window(v),
        ("timer", true) => timer_free(v, clearing),
        ("timer", false) => timer_window(v),
        ("note", true) => note_free(v, clearing),
        ("note", false) => note_window(v),
        ("narrator", true) => narrator_free(v, clearing),
        ("narrator", false) => narrator_window(v),
        ("power", true) => power_free(v, clearing),
        ("power", false) => power_window(v),
        ("weather", true) => weather_free(v, clearing),
        ("weather", false) => weather_window(v),
        ("nowPlaying", true) => playing_free(v, clearing),
        ("nowPlaying", false) => playing_window(v),
        ("meters", true) => meters_free(v, clearing),
        ("meters", false) => meters_window(v),
        ("network", true) => network_free(v, clearing),
        ("network", false) => network_window(v),
        ("disks", true) => disks_free(v, clearing),
        ("disks", false) => disks_window(v),
        ("repos", true) => repos_free(v, clearing),
        ("repos", false) => repos_window(v),
        ("updates", true) => updates_free(v, clearing),
        ("updates", false) => updates_window(v),
        _ => {
            return super::claude_views::view(v, key, free, clearing)
                .or_else(|| super::apple_views::view(v, key, free, clearing));
        }
    };
    Some(e)
}

// ── clocks ──────────────────────────────────────────────────────────────────────────────────

fn suffix(v: &V) -> &'static str {
    match (v.h12(), v.now.am()) {
        (false, _) => "",
        (true, true) => " am",
        (true, false) => " pm",
    }
}

fn clock_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let n = v.now;
    let mut col = column![
        display(format!("{}{}", n.hhmm(v.h12()), suffix(v)), 150.).shadow(2.),
        free(Role::Nav, n.long_date()),
        pixel::day_ruler(n.hour as usize, false),
    ]
    .spacing(10);
    // The narration can name the next event: not under the lock screen (R4 #4).
    if v.ctx.config.background.clock.narration && !v.ctx.locking {
        col = col.push(
            row![free(Role::Code, v.narration()).ink(Ink::Rose), cursor(Ink::Rose)]
                .spacing(8)
                .align_y(Alignment::Center),
        );
    }
    bare(col, clearing)
}

fn clock_window<'a>(v: &V<'a>) -> El<'a> {
    let n = v.now;
    column![
        display(format!("{}{}", n.hhmm(v.h12()), suffix(v)), 150.).title_shadow(),
        text(Role::Nav, n.long_date()),
    ]
    .spacing(10)
    .align_x(Alignment::Center)
    .padding([0., 4.])
    .into()
}

fn week_line(n: &Local) -> String {
    format!(
        "week {} · day {} of {}",
        n.iso_week(),
        n.day_of_year(),
        n.days_in_year()
    )
}

fn vga_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let n = v.now;
    let mut time = vec![
        free(Role::Nav, n.hhmm(v.h12())).into(),
        free(Role::Nav, format!(":{:02}", n.second))
            .ink(Ink::Subtle)
            .into(),
    ];
    if v.h12() {
        time.push(Space::new().width(8).into());
        time.push(
            free(Role::Caption, if n.am() { "am" } else { "pm" })
                .ink(Ink::Subtle)
                .into(),
        );
    }
    FreeWidget::new("date")
        .clearing(clearing)
        .push(line(time))
        .push(line([
            free(Role::Body, format!("{} ", n.weekday_name())).into(),
            free(Role::Body, n.day.to_string()).ink(Ink::Foam).into(),
            free(Role::Body, format!(" {}", n.month_name())).into(),
        ]))
        .push(pixel::day_ruler(n.hour as usize, true))
        .push(free(Role::Code, week_line(&n)).ink(Ink::Subtle))
        .into()
}

fn vga_window<'a>(v: &V<'a>) -> El<'a> {
    let n = v.now;
    let mut time = vec![
        text(Role::Nav, n.hhmm(v.h12())).into(),
        text(Role::Nav, format!(":{:02}", n.second))
            .ink(Ink::Muted)
            .into(),
    ];
    if v.h12() {
        time.push(Space::new().width(8).into());
        time.push(
            text(Role::Caption, if n.am() { "am" } else { "pm" })
                .ink(Ink::Muted)
                .into(),
        );
    }
    win("date")
        .push(line(time))
        .push(line([
            text(Role::Body, format!("{} ", n.weekday_name())).into(),
            text(Role::Body, n.day.to_string()).ink(Ink::Foam).into(),
            text(Role::Body, format!(" {}", n.month_name())).into(),
        ]))
        .push(text(Role::Caption, week_line(&n)).ink(Ink::Muted))
        .into()
}

// ── whoami ──────────────────────────────────────────────────────────────────────────────────

fn sheet_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let m = &v.w.data.machine;
    let exp = v.now.day_progress();
    let class = if m.host.is_empty() {
        v.w.saved.klass()
    } else {
        format!("{} of {}", v.w.saved.klass(), m.host)
    };
    FreeWidget::new("whoami")
        .clearing(clearing)
        .art(haiiro_iced::checker(Ink::Pine, iced::Color::TRANSPARENT).size(96., 96.))
        .push(display(m.user.clone(), 64.).ink(Ink::Pine).shadow(2.))
        .push(
            row![
                free(Role::Code, "lv").ink(Ink::Subtle),
                free(Role::Code, m.version.clone()),
                free(Role::Code, "·").ink(Ink::Subtle),
                free(Role::Code, class),
            ]
            .spacing(8),
        )
        .push(
            row![
                haiiro_iced::cells(10, (exp * 10.).round() as usize),
                free(Role::Caption, format!("exp {}%", (exp * 100.).round())).ink(Ink::Subtle),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .into()
}

fn sheet_window<'a>(v: &V<'a>) -> El<'a> {
    let m = &v.w.data.machine;
    let exp = v.now.day_progress();
    let key_w = 7. * Role::Code.ch() + 12.;
    let rows = [
        ("race", v.w.saved.race()),
        ("class", v.w.saved.klass()),
        ("realm", m.host.clone()),
        ("level", m.version.clone()),
    ];
    let mut f = win("whoami").push(
        row![
            haiiro_iced::checker(Ink::Pine, Ink::Surface).size(48., 48.),
            text(Role::Nav, m.user.clone())
                .ink(Ink::Pine)
                .width(Length::Fill)
                .truncate(),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    );
    let kv = column(
        rows.into_iter()
            .filter(|(_, val)| !val.is_empty())
            .map(|(k, val)| {
                row![
                    text(Role::Code, k).ink(Ink::InkMuted).width(key_w),
                    text(Role::Code, val).width(Length::Fill).truncate(),
                ]
                .into()
            }),
    )
    .spacing(3);
    f = f.push(kv);
    f.push(progress(
        "exp · today",
        format!("{}%", (exp * 100.).round()),
        Job::Running(exp),
    ))
    .into()
}

// ── sky ─────────────────────────────────────────────────────────────────────────────────────

fn sky_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let moon = sky::moon(v.now.ms);
    let s = sky::sky(v.now.ms, v.location());
    FreeWidget::new("sky")
        .clearing(clearing)
        .art(pixel::moon(moon.illum as f32, moon.waxing()))
        .push(
            row![
                free(Role::Body, moon.name),
                free(Role::Body, format!("{}%", (moon.illum * 100.).round())).ink(Ink::Subtle),
            ]
            .spacing(8),
        )
        .push(pixel::sun_path(s.progress, s.is_day))
        .push(
            row![
                free(Role::Code, format!("set {}", v.clock(s.next_set))).ink(Ink::Subtle),
                free(Role::Code, format!("rise {}", v.clock(s.next_rise))).ink(Ink::Subtle),
            ]
            .spacing(32),
        )
        .push(
            free(
                Role::Code,
                format!("hour of {} until {}", s.planet, v.clock(s.planet_until)),
            )
            .ink(Ink::Subtle),
        )
        .into()
}

fn sky_window<'a>(v: &V<'a>) -> El<'a> {
    let moon = sky::moon(v.now.ms);
    let s = sky::sky(v.now.ms, v.location());
    let (first, second) = if s.is_day {
        (
            format!("set {}", v.clock(s.next_set)),
            format!(" · rise {}", v.clock(s.next_rise)),
        )
    } else {
        (
            format!("rise {}", v.clock(s.next_rise)),
            format!(" · set {}", v.clock(s.next_set)),
        )
    };
    win("sky")
        .push(line([
            text(Role::Body, format!("{} ", moon.glyph()))
                .ink(Ink::Gold)
                .into(),
            text(Role::Body, moon.name).into(),
            text(Role::Body, format!(" · {}%", (moon.illum * 100.).round()))
                .ink(Ink::Muted)
                .into(),
        ]))
        .push(line([
            text(Role::Body, "☼ ").ink(Ink::Gold).into(),
            text(Role::Body, first).into(),
            text(Role::Body, second).ink(Ink::Muted).into(),
        ]))
        .push(
            text(
                Role::Body,
                format!("hour of {} until {}", s.planet, v.clock(s.planet_until)),
            )
            .ink(Ink::Muted),
        )
        .push(text(Role::Body, moon.line()).ink(Ink::Rose).wrap())
        .into()
}

// ── countdown ───────────────────────────────────────────────────────────────────────────────

/// The next event, while it hasn't been on for a minute.
fn upcoming<'a>(v: &V<'a>) -> Option<(&'a sources::NextEvent, time::Ms)> {
    let e = v.w.data.next_event.as_ref()?;
    let left = e.start - v.now.ms;
    (left > -60_000).then_some((e, left))
}

fn when(e: &sources::NextEvent) -> String {
    let d = Local::at(e.start);
    format!("{} · {:02}:{:02}", d.short_date(), d.hour, d.minute)
}

fn countdown_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let next = upcoming(v);
    let mut f = FreeWidget::new("next")
        .clearing(clearing)
        .push(
            free(
                Role::Nav,
                next.map(|(e, _)| e.title.clone())
                    .unwrap_or("nothing planned".into()),
            )
            .ink(Ink::Gold)
            .width(Length::Fixed(360.))
            .truncate(),
        )
        .push(
            display(next.map(|(_, l)| time::span(l)).unwrap_or("—".into()), 96.)
                .ink(Ink::Gold)
                .shadow(2.),
        );
    if let Some((_, left)) = next {
        let hours = (left / time::HOUR).clamp(0, 48) as usize;
        f = f.push(haiiro_iced::cells(48, hours).wrap(24).ink(Ink::Gold));
    }
    let caption = match next {
        Some((e, _)) => format!("{} · one square an hour", when(e)),
        None => "no event in your calendar".into(),
    };
    f.push(free(Role::Caption, caption).ink(Ink::Subtle)).into()
}

fn countdown_window<'a>(v: &V<'a>) -> El<'a> {
    let next = upcoming(v);
    let caption = match next {
        Some((e, _)) if !e.source.is_empty() => format!("{} · from {}", when(e), e.source),
        Some((e, _)) => when(e),
        None => "no event in your calendar".into(),
    };
    win("")
        .gold()
        .label_segs([haiiro_iced::text::seg("next", Ink::Gold)])
        .push(
            text(
                Role::Body,
                next.map(|(e, _)| e.title.clone())
                    .unwrap_or("nothing planned".into()),
            )
            .ink(Ink::Gold)
            .width(Length::Fill)
            .truncate(),
        )
        .push(text(
            Role::Nav,
            next.map(|(_, l)| time::span(l)).unwrap_or("—".into()),
        ))
        .push(text(Role::Caption, caption).ink(Ink::Muted))
        .into()
}

// ── todo ────────────────────────────────────────────────────────────────────────────────────

fn todo_input<'a>(v: &V<'a>, placeholder: &str) -> El<'a> {
    field(
        TextInput::new(&v.w.todo_input)
            .placeholder(placeholder)
            .on_input(Message::TodoInput)
            .on_submit(Message::TodoSubmit)
            .id("widgets-todo")
            .show_focus(false),
        Field::Todo,
    )
}

fn todo_count(v: &V) -> String {
    let list = &v.w.data.todo;
    format!(
        "{} of {} · enter adds one",
        list.iter().filter(|t| t.done).count(),
        list.len()
    )
}

fn todo_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let list = &v.w.data.todo;
    let num_w = 2. * Role::Caption.ch();
    let mut lines = column![].spacing(2).width(300);
    for (i, t) in list.iter().enumerate() {
        let words = free(Role::Body, t.content.clone()).ink(if t.done { Ink::Subtle } else { Ink::Text });
        let r = row![
            free(Role::Caption, (i + 1).to_string())
                .ink(Ink::HighlightHigh)
                .width(num_w)
                .right(),
            pixel::pixel_check(t.done, Message::TodoToggle(i, t.content.clone())),
            words,
        ]
        .spacing(10)
        .height(24)
        .align_y(Alignment::Center);
        lines = lines.push(
            mouse_area(r)
                .on_press(Message::TodoToggle(i, t.content.clone()))
                .on_right_press(Message::TodoDelete(i, t.content.clone()))
                .interaction(iced::mouse::Interaction::Pointer),
        );
    }
    let ch = Role::Body.ch();
    let placeholder = if list.is_empty() {
        "nothing to do · + add one"
    } else {
        "+"
    };
    lines = lines.push(
        row![
            Space::new().width(2. * ch),
            free(Role::Body, "~").ink(Ink::Pine).width(2. * ch),
            todo_input(v, placeholder),
        ]
        .height(24)
        .align_y(Alignment::Center),
    );
    FreeWidget::new("vim ~/todo.md")
        .clearing(clearing)
        .push(lines)
        .push(free(Role::Caption, todo_count(v)).ink(Ink::Subtle))
        .into()
}

fn todo_window<'a>(v: &V<'a>) -> El<'a> {
    let list = &v.w.data.todo;
    let chips = list.iter().enumerate().map(|(i, t)| {
        mouse_area(chip(t.content.clone(), t.done))
            .on_press(Message::TodoToggle(i, t.content.clone()))
            .on_right_press(Message::TodoDelete(i, t.content.clone()))
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    });
    let mut f = frame("vim: ~/todo.md").widget().width(380);
    if list.is_empty() {
        f = f.push(text(Role::Body, "nothing to do").ink(Ink::Muted));
    } else {
        f = f.push(row(chips).spacing(8).wrap().vertical_spacing(8));
    }
    f.push(
        row![text(Role::Caption, "+").ink(Ink::Gold), todo_input(v, "")]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .push(text(Role::Caption, todo_count(v)).ink(Ink::Muted))
    .into()
}

// ── timer ───────────────────────────────────────────────────────────────────────────────────

struct Timer {
    mode: &'static str,
    total: i64,
    left: i64,
    round: String,
    running: bool,
}

fn timer(v: &V) -> Timer {
    let laps = sources::Laps::from(&v.ctx.config);
    let p = v.w.data.pomodoro;
    Timer {
        mode: p.mode(laps),
        total: p.lap(laps).max(1),
        left: v.w.pomodoro_left(v.ctx).max(0),
        round: format!("{} of {}", p.cycle + 1, laps.cycles),
        running: p.running,
    }
}

fn timer_buttons<'a>(t: &Timer) -> El<'a> {
    row![
        InkButton::new(if t.running { "pause" } else { "start" })
            .gold()
            .on_press(Message::PomodoroToggle),
        InkButton::new("reset").muted().on_press(Message::PomodoroReset),
    ]
    .spacing(8)
    .into()
}

fn timer_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let t = timer(v);
    let ink = if t.mode == "focus" { Ink::Gold } else { Ink::Foam };
    let done = (((1. - t.left as f64 / t.total as f64) * 60.).floor() as i64).clamp(0, 60) as usize;
    let face = column![
        free(Role::Nav, time::mmss(t.left)).ink(ink),
        free(Role::Caption, format!("{} · {}", t.mode, t.round)).ink(Ink::Subtle),
    ]
    .spacing(4)
    .align_x(Alignment::Center);
    FreeWidget::new(format!("timer: {}", t.mode))
        .clearing(clearing)
        .push(stack![
            pixel::ring(done, ink),
            container(face).center(Length::Fill)
        ])
        .push(timer_buttons(&t))
        .into()
}

fn timer_window<'a>(v: &V<'a>) -> El<'a> {
    let t = timer(v);
    frame(format!("timer: {}", t.mode))
        .widget()
        .width(380)
        .push(text(Role::Nav, time::mmss(t.left)).ink(Ink::Gold))
        .push(haiiro_iced::level(1. - t.left as f32 / t.total as f32))
        .push(
            row![
                chip("focus", t.mode == "focus"),
                chip("break", t.mode == "break"),
                chip("long", t.mode == "long"),
            ]
            .spacing(6),
        )
        .push(text(Role::Caption, format!("round {}", t.round)).ink(Ink::Muted))
        .push(timer_buttons(&t))
        .into()
}

// ── note ────────────────────────────────────────────────────────────────────────────────────

fn note_area<'a>(v: &V<'a>, rows: usize) -> El<'a> {
    field(
        TextInput::area(&v.w.data.note, rows)
            .on_input(Message::NoteInput)
            .id("widgets-note")
            .show_focus(false),
        Field::Note,
    )
}

fn note_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    FreeWidget::new("cat ~/notes/scratch.md")
        .clearing(clearing)
        .push(container(note_area(v, 6)).width(260))
        .into()
}

fn note_window<'a>(v: &V<'a>) -> El<'a> {
    win("cat ~/notes/scratch.md").push(note_area(v, 4)).into()
}

// ── fortune ─────────────────────────────────────────────────────────────────────────────────

fn narrator_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let words = v.narration();
    let width = (haiiro_iced::text::cells(&words) as f32 * Role::Nav.ch()).min(520.);
    FreeWidget::new("fortune")
        .clearing(clearing)
        .push(
            row![
                free(Role::Nav, words).ink(Ink::Rose).wrap().width(width),
                container(cursor(Ink::Rose)).padding(iced::Padding {
                    bottom: 7.,
                    ..iced::Padding::ZERO
                }),
            ]
            .spacing(8)
            .align_y(Alignment::End),
        )
        .into()
}

fn narrator_window<'a>(v: &V<'a>) -> El<'a> {
    frame("fortune")
        .widget()
        .width(460)
        .push(haiiro_iced::rich(PromptLine::shell("~", "fortune").segments()))
        .push(text(Role::Body, v.narration()).ink(Ink::Rose).wrap())
        .into()
}

// ── power ───────────────────────────────────────────────────────────────────────────────────

const PROFILES: [(&str, &str); 3] = [
    ("saver", "power-saver"),
    ("balanced", "balanced"),
    ("perf", "performance"),
];

fn power_span(b: &crate::services::upower::Device) -> String {
    let secs = if b.is_charging() {
        b.time_to_full
    } else {
        b.time_to_empty
    };
    if secs <= 0 {
        return String::new();
    }
    let m = (secs as f64 / 60.).round() as i64;
    format!("{}h {:02}m", m / 60, m % 60)
}

fn profiles<'a>(v: &V<'a>, chips: bool) -> El<'a> {
    let p = v.w.data.profiles.as_ref();
    let current = p.map(|p| p.active.as_str()).unwrap_or("");
    let perf = p.is_some_and(|p| p.performance);
    let items = PROFILES
        .iter()
        .filter(|(_, id)| *id != "performance" || perf)
        .map(|(name, id)| {
            let on = current == *id;
            let msg = Message::SetProfile((*id).to_owned());
            if chips {
                mouse_area(chip(*name, on))
                    .on_press(msg)
                    .interaction(iced::mouse::Interaction::Pointer)
                    .into()
            } else {
                let b = InkButton::new(*name).on_press(msg);
                if on { b.pine().into() } else { b.flat().into() }
            }
        });
    row(items).spacing(if chips { 6 } else { 4 }).into()
}

fn power_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let mut f = FreeWidget::new("power").clearing(clearing);
    match v.battery() {
        Some(b) => {
            let pct = (b.percentage / 100.) as f32;
            let low = !b.is_charging() && b.percentage <= v.ctx.config.battery.low as f64;
            f = f.push(
                row![
                    pixel::battery(pct, if low { Ink::Love } else { Ink::Foam }, 5.),
                    display(format!("{}%", b.percentage.round()), 72.).shadow(2.),
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            );
            let span = power_span(b);
            if !span.is_empty() || b.is_charging() {
                let mut words = String::new();
                if b.is_charging() {
                    words.push_str("charging · ");
                }
                words.push_str(&span);
                if !span.is_empty() {
                    words.push_str(if b.is_charging() { " to full" } else { " left" });
                }
                f = f.push(free(Role::Code, words).ink(Ink::Subtle));
            }
        }
        None => f = f.push(free(Role::Nav, "on mains power")),
    }
    f.push(profiles(v, false)).into()
}

fn power_window<'a>(v: &V<'a>) -> El<'a> {
    let mut f = win("power");
    match v.battery() {
        Some(b) => {
            let span = power_span(b);
            f = f
                .push(line([
                    text(Role::Nav, format!("{}%", b.percentage.round())).into(),
                    text(
                        Role::Body,
                        if span.is_empty() {
                            String::new()
                        } else {
                            format!(" · {span}")
                        },
                    )
                    .ink(Ink::Muted)
                    .into(),
                    text(Role::Body, if b.is_charging() { " · charging" } else { "" })
                        .ink(Ink::Gold)
                        .into(),
                ]))
                .push(haiiro_iced::level((b.percentage / 100.) as f32));
        }
        None => f = f.push(text(Role::Body, "on mains power")),
    }
    f.push(profiles(v, true)).into()
}

// ── weather ─────────────────────────────────────────────────────────────────────────────────

fn weather_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let mut f = FreeWidget::new("weather").clearing(clearing);
    match &v.w.data.weather {
        Some(w) => {
            f = f.push(
                row![
                    display(format!("{}°", w.temp), 120.).shadow(2.),
                    container(free(Role::Body, w.description.clone()).ink(Ink::Foam)).padding(
                        iced::Padding {
                            bottom: 18.,
                            ..iced::Padding::ZERO
                        }
                    ),
                ]
                .spacing(16)
                .align_y(Alignment::End),
            );
            if !w.hourly.is_empty() {
                f = f.push(pixel::rain(w.hourly.clone()));
            }
        }
        None => f = f.push(free(Role::Body, "no weather yet").ink(Ink::Muted)),
    }
    f.into()
}

fn weather_window<'a>(v: &V<'a>) -> El<'a> {
    let mut f = win("weather");
    match &v.w.data.weather {
        Some(w) => {
            f = f.push(
                row![
                    text(Role::Nav, format!("{}°", w.temp)),
                    text(Role::Body, w.description.clone())
                        .ink(Ink::Foam)
                        .width(Length::Fill)
                        .truncate(),
                ]
                .spacing(Role::Body.ch())
                .align_y(Alignment::End),
            );
            if !w.hourly.is_empty() {
                f = f
                    .push(pixel::hourly(
                        w.hourly
                            .iter()
                            .map(|(h, r)| (h.clone(), f32::from(*r) / 100.))
                            .collect(),
                    ))
                    .push(text(Role::Caption, "rain chance per hour").ink(Ink::Muted));
            }
        }
        None => f = f.push(text(Role::Body, "no weather yet").ink(Ink::Muted)),
    }
    f.into()
}

// ── now playing ─────────────────────────────────────────────────────────────────────────────

fn mm_ss(us: i64) -> String {
    let s = (us / 1_000_000).max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn cover<'a>(v: &V<'a>, side: f32) -> El<'a> {
    let handle = v
        .player()
        .and_then(|p| v.w.data.art.get(&p.track.art_url))
        .and_then(Option::as_ref);
    match handle {
        Some(h) => image(h.clone())
            .width(side)
            .height(side)
            .content_fit(iced::ContentFit::Cover)
            .filter_method(image::FilterMethod::Nearest)
            .into(),
        None => haiiro_iced::checker(Ink::Muted, Ink::Base)
            .size(side, side)
            .big()
            .into(),
    }
}

fn playing_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let p = v.player();
    let label = p.map(|p| p.identity.to_lowercase()).unwrap_or("media".into());
    let mut f = FreeWidget::new(label)
        .mark("♪")
        .clearing(clearing)
        .art(free_art(cover(v, 112.)));
    match p.filter(|p| !p.track.title.is_empty()) {
        Some(p) => {
            let col = 232.;
            let pos = p.position_at(v.now.ms);
            let len = p.track.length;
            let fraction = if len > 0 { pos as f32 / len as f32 } else { 0. };
            let ctl = p.can_control;
            f = f
                .push(free(Role::Nav, p.track.title.clone()).width(col).truncate())
                .push(
                    free(Role::Code, p.track.artist.clone())
                        .ink(Ink::Foam)
                        .width(col)
                        .truncate(),
                )
                .push(
                    container(pixel::playline(fraction))
                        .width(col)
                        .padding(iced::Padding {
                            top: 6.,
                            ..iced::Padding::ZERO
                        }),
                )
                .push(
                    row![
                        haiiro_iced::transport(
                            p.is_playing(),
                            (ctl && p.can_go_previous)
                                .then_some(Message::Transport(mpris::Command::Previous(None))),
                            p.can_toggle()
                                .then_some(Message::Transport(mpris::Command::PlayPause(None))),
                            (ctl && p.can_go_next).then_some(Message::Transport(mpris::Command::Next(None))),
                            false,
                        ),
                        free(Role::Code, format!("{} / {}", mm_ss(pos), mm_ss(len))).ink(Ink::Subtle),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                );
        }
        None => f = f.push(free(Role::Body, "nothing playing").ink(Ink::Muted)),
    }
    f.into()
}

fn playing_window<'a>(v: &V<'a>) -> El<'a> {
    let p = v.player();
    let name = p.map(|p| p.identity.to_lowercase()).unwrap_or("media".into());
    let f = win("").label_segs([haiiro_iced::text::seg(format!("♪ {name}"), Ink::Iris)]);
    let body: El<'a> = match p.filter(|p| !p.track.title.is_empty()) {
        Some(p) => {
            let len = p.track.length;
            let fraction = if len > 0 {
                p.position_at(v.now.ms) as f32 / len as f32
            } else {
                0.
            };
            let r = row![
                cover(v, 72.),
                column![
                    text(Role::Body, p.track.title.clone())
                        .width(Length::Fill)
                        .truncate(),
                    text(Role::Code, p.track.artist.clone())
                        .ink(Ink::Foam)
                        .width(Length::Fill)
                        .truncate(),
                    Space::new().height(Length::Fill),
                    haiiro_iced::level(fraction),
                ]
                .spacing(4)
                .height(72),
            ]
            .spacing(12);
            let toggle = p.can_toggle();
            let mut m = mouse_area(r);
            if toggle {
                m = m.on_press(Message::Transport(mpris::Command::PlayPause(None)));
            }
            m.into()
        }
        None => text(Role::Body, "nothing playing").ink(Ink::Muted).into(),
    };
    f.push(body).into()
}

// ── meters, network, disks ──────────────────────────────────────────────────────────────────

fn percent(v: f32) -> String {
    format!("{:>3}%", (v.clamp(0., 1.) * 100.).round())
}

fn meter_list(v: &V) -> Vec<(&'static str, f32)> {
    let d = &v.w.data;
    let mut m = vec![("cpu", d.cpu), ("ram", d.mem)];
    if let Some(g) = d.gpu {
        m.push(("gpu", g));
    }
    m
}

fn meters_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let mut f = FreeWidget::new("htop").clearing(clearing);
    for (name, value) in meter_list(v) {
        f = f.push(
            row![
                free(Role::Body, name).ink(Ink::Subtle),
                pixel::text_bar(value, 20, Ink::Text),
                free(Role::Body, percent(value)).ink(Ink::Foam),
            ]
            .spacing(Role::Body.ch()),
        );
    }
    f.into()
}

fn meters_window<'a>(v: &V<'a>) -> El<'a> {
    let bars = meter_list(v)
        .into_iter()
        .map(|(name, value)| progress(name, percent(value).trim().to_owned(), Job::Running(value)));
    win("htop").push(column(bars).spacing(10)).into()
}

/// The last `n` of `values`, zeros in front, each over the larger of its max and 32 kB/s.
pub(super) fn tail(values: &[f64], n: usize) -> Vec<f32> {
    let max = values.iter().copied().fold(32_000., f64::max);
    let v = &values[values.len().saturating_sub(n)..];
    std::iter::repeat_n(0., n - v.len())
        .chain(v.iter().map(|x| (x / max) as f32))
        .collect()
}

fn net_label(v: &V) -> String {
    if v.w.data.iface.is_empty() {
        "net".into()
    } else {
        format!("net: {}", v.w.data.iface)
    }
}

fn network_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let d = &v.w.data;
    FreeWidget::new(net_label(v))
        .clearing(clearing)
        .push(free(Role::Body, format!("↓ {}", sources::format_rate(d.rx))).ink(Ink::Foam))
        .push(pixel::mirror(tail(&d.rx_hist, 30), tail(&d.tx_hist, 30)))
        .push(free(Role::Body, format!("↑ {}", sources::format_rate(d.tx))).ink(Ink::Iris))
        .into()
}

fn network_window<'a>(v: &V<'a>) -> El<'a> {
    let d = &v.w.data;
    win(net_label(v))
        .push(
            row![
                text(Role::Body, format!("↓ {}", sources::format_rate(d.rx))).ink(Ink::Foam),
                text(Role::Body, format!("↑ {}", sources::format_rate(d.tx))).ink(Ink::Iris),
            ]
            .spacing(2. * Role::Body.ch()),
        )
        .push(container(pixel::spark(tail(&d.rx_hist, 42), false)).align_right(Length::Fill))
        .into()
}

const DISK_ROWS: usize = 6;

fn disks_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let disks = v.w.data.disks.as_deref().unwrap_or_default();
    let mut f = FreeWidget::new("df -h").clearing(clearing).width(360);
    if disks.is_empty() {
        return f.push(free(Role::Code, "no disks found").ink(Ink::Muted)).into();
    }
    let rows = disks.iter().take(DISK_ROWS).map(|d| {
        let ink = if d.fraction > 0.9 { Ink::Love } else { Ink::Text };
        row![
            free(Role::Body, d.mount.clone()).ink(ink).width(64).truncate(),
            Space::new().width(16),
            haiiro_iced::cells(25, (d.fraction * 25.).round() as usize)
                .ink(ink)
                .large(),
        ]
        .align_y(Alignment::Center)
        .into()
    });
    f = f.push(container(column(rows).spacing(10)).padding(iced::Padding {
        top: 4.,
        ..iced::Padding::ZERO
    }));
    f.push(free(Role::Caption, "one square is 4% · love over 90%").ink(Ink::Subtle))
        .into()
}

fn disks_window<'a>(v: &V<'a>) -> El<'a> {
    let disks = v.w.data.disks.as_deref().unwrap_or_default();
    if disks.is_empty() {
        return win("df -h")
            .push(text(Role::Body, "no disks found").ink(Ink::Muted))
            .into();
    }
    let bars = disks.iter().take(DISK_ROWS).map(|d| {
        let usage = sources::disk_usage(d);
        // a full disk in love: the failed look carries the count in love
        let job = if d.fraction > 0.9 {
            Job::Failed(d.fraction, usage.clone())
        } else {
            Job::Running(d.fraction)
        };
        progress(d.mount.clone(), usage, job)
    });
    win("df -h").push(column(bars).spacing(10)).into()
}

// ── repos ───────────────────────────────────────────────────────────────────────────────────

const REPO_ROWS: usize = 8;

fn shown_path(v: &V) -> String {
    let p = sources::repos_dir(&v.ctx.config);
    let home = super::state::home().to_string_lossy().into_owned();
    match p.strip_prefix(&format!("{home}/")) {
        Some(rest) => format!("~/{rest}"),
        None => p,
    }
}

/// What a repo's line says, and in which ink (free, window).
fn repo_status(r: &Repo) -> (String, Ink, Ink) {
    if r.changed > 0 {
        (format!("{} changed", r.changed), Ink::Love, Ink::Love)
    } else if r.ahead > 0 {
        let mut s = format!("↑{} unpushed", r.ahead);
        if r.behind > 0 {
            s.push_str(&format!(" ↓{}", r.behind));
        }
        (s, Ink::Gold, Ink::Gold)
    } else if r.behind > 0 {
        (format!("↓{} behind", r.behind), Ink::Gold, Ink::Gold)
    } else {
        ("clean".into(), Ink::Subtle, Ink::Muted)
    }
}

/// A clickable line with the overlay band under it while hovered.
fn repo_line<'a>(content: impl Into<El<'a>>, path: &str, pad: f32) -> El<'a> {
    haiiro_iced::press(content)
        .on_press(Message::OpenRepo(path.to_owned()))
        .width(Length::Fill)
        .show_focus(false)
        .focusable(false)
        .paint(move |r, b, s| {
            if s.hovered {
                draw::rect(
                    r,
                    iced::Rectangle {
                        x: b.x - pad,
                        width: b.width + 2. * pad,
                        ..b
                    },
                    Ink::Overlay,
                );
            }
        })
        .into()
}

fn repos_foot(n: usize, click: &str) -> String {
    if n > REPO_ROWS {
        format!("{} more · {click}", n - REPO_ROWS)
    } else {
        click.to_owned()
    }
}

fn repos_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let path = shown_path(v);
    let repos = v.w.data.repos.as_deref().unwrap_or_default();
    let f = FreeWidget::new(format!("git status {path}"))
        .clearing(clearing)
        .width(360);
    if repos.is_empty() {
        let words = if v.w.data.repos_loading || v.w.data.repos.is_none() {
            "reading…".to_owned()
        } else {
            format!("no checkouts in {path}")
        };
        return f.push(free(Role::Code, words).ink(Ink::Muted)).into();
    }
    let shown = &repos[..repos.len().min(REPO_ROWS)];
    let cw = Role::Code.ch();
    let name_w = shown
        .iter()
        .map(|r| r.name.chars().count())
        .max()
        .unwrap_or(4)
        .max(4) as f32
        * cw
        + 2.;
    let branch_w = shown
        .iter()
        .map(|r| r.branch.chars().count())
        .max()
        .unwrap_or(4)
        .max(4) as f32
        * cw
        + 2.;
    let mut lines = column![free(Role::Code, path.clone())];
    for (i, r) in shown.iter().enumerate() {
        let (words, ink, _) = repo_status(r);
        let last = i + 1 == shown.len();
        let l = row![
            free(Role::Code, if last { "└─" } else { "├─" }).ink(Ink::Muted),
            free(Role::Code, r.name.clone()).width(name_w).truncate(),
            free(Role::Code, r.branch.clone())
                .ink(Ink::Pine)
                .width(branch_w)
                .truncate(),
            free(Role::Code, words).ink(ink),
        ]
        .spacing(cw);
        lines = lines.push(repo_line(l, &r.path, 4.));
    }
    f.push(lines)
        .push(
            free(
                Role::Caption,
                repos_foot(repos.len(), "click a line: a terminal there"),
            )
            .ink(Ink::Subtle),
        )
        .into()
}

fn repos_window<'a>(v: &V<'a>) -> El<'a> {
    let path = shown_path(v);
    let repos = v.w.data.repos.as_deref().unwrap_or_default();
    let f = win(format!("git status: {path}"));
    if repos.is_empty() {
        let words = if v.w.data.repos_loading || v.w.data.repos.is_none() {
            "reading…".to_owned()
        } else {
            format!("no checkouts in {path}")
        };
        return f.push(text(Role::Code, words).ink(Ink::Muted)).into();
    }
    let cw = Role::Code.ch();
    let rows = repos.iter().take(REPO_ROWS).map(|r| {
        let (words, _, ink) = repo_status(r);
        repo_line(
            row![
                text(Role::Code, r.name.clone())
                    .ink(Ink::Foam)
                    .width(Length::Shrink),
                text(Role::Code, r.branch.clone())
                    .ink(Ink::Pine)
                    .width(Length::Fill)
                    .truncate(),
                text(Role::Code, words).ink(ink),
            ]
            .spacing(cw),
            &r.path,
            cw,
        )
    });
    f.push(column(rows).spacing(4))
        .push(
            text(
                Role::Caption,
                repos_foot(repos.len(), "click: open a terminal there"),
            )
            .ink(Ink::Muted),
        )
        .into()
}

// ── updates ─────────────────────────────────────────────────────────────────────────────────

const COMMIT_ROWS: usize = 3;

struct Check<'a> {
    commits: &'a [sources::Commit],
    /// The installed revision is known to the check (no error).
    known: bool,
    behind: bool,
    installed: String,
    /// The line under the graph; empty for none.
    words: String,
    error: bool,
}

fn check<'a>(v: &V<'a>, window: bool) -> Check<'a> {
    let d = &v.w.data;
    let mut c = Check {
        commits: &[],
        known: false,
        behind: false,
        installed: String::new(),
        words: String::new(),
        error: false,
    };
    match &d.updates {
        None if d.updates_checking => c.words = "checking…".into(),
        None => c.words = "not checked yet".into(),
        Some(Updates::Unavailable) => c.words = "no updater on this system".into(),
        Some(Updates::Packages(0)) => c.words = "up to date".into(),
        Some(Updates::Packages(n)) => c.words = format!("{n} packages to update"),
        Some(Updates::Error(e)) => {
            c.words = e.to_lowercase();
            c.error = true;
        }
        Some(Updates::CakeOs {
            installed,
            behind,
            commits,
        }) => {
            c.commits = commits;
            c.known = true;
            c.behind = behind.is_none_or(|b| b > 0);
            c.installed = installed.chars().take(7).collect();
            c.words = match behind {
                Some(0) => "cakeos is up to date".into(),
                None if window => "installed version unknown".into(),
                _ if window && commits.len() > COMMIT_ROWS => {
                    format!("and {} more", commits.len() - COMMIT_ROWS)
                }
                _ => String::new(),
            };
        }
    }
    c
}

fn update_button<'a>(c: &Check) -> Option<El<'a>> {
    c.behind.then(|| {
        InkButton::new("update")
            .gold()
            .on_press(Message::OpenUpdater)
            .into()
    })
}

fn updates_free<'a>(v: &V<'a>, clearing: bool) -> El<'a> {
    let c = check(v, false);
    let gap = Role::HeadingSm.ch();
    let mut graph = column![];
    for commit in c.commits.iter().take(COMMIT_ROWS) {
        graph = graph.push(
            row![
                free(Role::Code, "*").ink(Ink::Gold),
                free(Role::Code, commit.sha.chars().take(7).collect::<String>()).ink(Ink::Gold),
                free(Role::Code, sources::subject(&commit.subject))
                    .width(Length::Fill)
                    .truncate(),
            ]
            .spacing(gap),
        );
    }
    if c.behind {
        let mut r = row![free(Role::Code, "¦").ink(Ink::Muted)].spacing(gap);
        if c.commits.len() > COMMIT_ROWS {
            r = r.push(
                free(Role::Code, format!("and {} more", c.commits.len() - COMMIT_ROWS)).ink(Ink::Muted),
            );
        }
        graph = graph.push(r);
    }
    if c.known {
        let installed = if c.installed.is_empty() {
            "unknown".to_owned()
        } else {
            c.installed.clone()
        };
        graph = graph.push(
            row![
                free(Role::Code, "*").ink(Ink::Pine),
                free(Role::Code, installed).ink(Ink::Pine),
                free(Role::Code, "installed").ink(Ink::Subtle),
            ]
            .spacing(gap),
        );
    }
    if !c.words.is_empty() {
        graph = graph.push(
            free(Role::Code, c.words.clone())
                .ink(if c.error { Ink::Love } else { Ink::Muted })
                .width(Length::Fill)
                .truncate(),
        );
    }
    let mut f = FreeWidget::new("git log --graph")
        .clearing(clearing)
        .width(360)
        .push(graph);
    if let Some(b) = update_button(&c) {
        f = f.push(container(b).padding(iced::Padding {
            top: 6.,
            ..iced::Padding::ZERO
        }));
    }
    f.into()
}

fn updates_window<'a>(v: &V<'a>) -> El<'a> {
    let c = check(v, true);
    let gap = Role::HeadingSm.ch();
    let mut f = win("git log");
    for commit in c.commits.iter().take(COMMIT_ROWS) {
        f = f.push(
            row![
                text(Role::Code, commit.sha.chars().take(7).collect::<String>()).ink(Ink::Gold),
                text(Role::Code, sources::subject(&commit.subject))
                    .width(Length::Fill)
                    .truncate(),
            ]
            .spacing(gap),
        );
    }
    if !c.words.is_empty() {
        f = f.push(
            text(Role::Code, c.words.clone())
                .ink(if c.error { Ink::Love } else { Ink::Muted })
                .width(Length::Fill)
                .truncate(),
        );
    }
    if let Some(b) = update_button(&c) {
        f = f.push(b);
    }
    f.into()
}

// ── menus ───────────────────────────────────────────────────────────────────────────────────

/// The right-click menus: add or remove widgets, or one widget's form.
pub fn menu<'a>(v: &V<'a>, m: &Menu) -> El<'a> {
    let note = |words: &'static str| text(Role::Caption, words).ink(Ink::Subtle);
    match m.widget {
        None => {
            let style = v.w.style(v.ctx);
            let claude = Widgets::claude(v.ctx);
            let chips = CATALOG.iter().filter(|e| super::ported(e.key)).map(|e| {
                let on = v.w.saved.is_enabled(e.key, style, claude);
                mouse_area(chip(e.name.to_lowercase(), on))
                    .on_press(Message::Toggle(e.key))
                    .interaction(iced::mouse::Interaction::Pointer)
                    .into()
            });
            frame("widgets")
                .widget()
                .width(460)
                .push(row(chips).spacing(8).wrap().vertical_spacing(8))
                .foot(note("click to add or remove"))
                .into()
        }
        Some(i) => {
            let e = &CATALOG[i];
            let to_window = v.w.form(e.key, v.ctx) == Form::Free;
            let (words, form) = if to_window {
                ("show as window", Form::Window)
            } else {
                ("show free", Form::Free)
            };
            let mut f = frame(e.name.to_lowercase()).widget().width(320);
            if to_window || e.free {
                f = f.push(
                    InkButton::new(words)
                        .muted()
                        .on_press(Message::SetForm(e.key, form)),
                );
            }
            f.foot(note("just this one; the rest follow settings")).into()
        }
    }
}
