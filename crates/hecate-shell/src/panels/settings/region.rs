//! Settings › region and look: where the machine is, its language, formats and fonts, each with
//! the Nix option that changes it, and the cursor, whose size changes here.
//!
//! The system's values are only shown: they belong to the Nix config, and a change made behind
//! its back would be gone with the next rebuild.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, keycap, scroll, segmented, text};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, container, row};
use iced::{Alignment, Element, Length, Task};
use serde_json::json;
use std::borrow::Cow;

use super::model::{Body, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use super::source::{self, Mark};
use super::user::parts::{self, Line, heading, value};
use super::{PAGE_SCROLL, Settings};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::panels::{common, launcher::apps};

pub mod facts;
use facts::{Facts, Os};

section! {
    /// The shell's own settings for this page (`region`).
    pub struct Region {}
}

pub const PAGE: Page = Page {
    id: "region and look",
    group: Group::Shell,
    keywords: "time zone locale language formats clock fonts cursor size",
    note: "the system's values change with a rebuild",
    body: Body::Slot(SlotId::Region),
    hidden: false,
};

const SIZE: &str = "cursor.size";
/// The sizes the haiiro cursor is drawn for: whole screen pixels per art pixel.
const SIZES: [i64; 3] = [24, 32, 48];
/// hecate's own default.
const PLAIN_SIZE: i64 = 24;

const FORMAT: &str = "time.format";
const CLOCKS: [&str; 2] = ["hh:mm", "h:mm ap"];

/// The rows, in the order j and k walk them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Row {
    #[default]
    Zone,
    Language,
    Formats,
    Clock,
    Interface,
    Mono,
    Sans,
    Serif,
    Theme,
    Size,
}

const ROWS: [Row; 10] = [
    Row::Zone,
    Row::Language,
    Row::Formats,
    Row::Clock,
    Row::Interface,
    Row::Mono,
    Row::Sans,
    Row::Serif,
    Row::Theme,
    Row::Size,
];

impl Row {
    /// How far down its column the row is, 0 to 1.
    fn depth(self) -> f32 {
        match self {
            // the short second column
            Row::Theme | Row::Size => 0.,
            r => r as u8 as f32 / Row::Serif as u8 as f32,
        }
    }
}

#[derive(Default)]
pub struct State {
    facts: Facts,
    row: Row,
    /// The option `y` just copied.
    copied: Option<Row>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Facts(Box<Facts>),
    Row(Row),
    Clock(usize),
    Size(usize),
}

/// An attribute's name as Nix takes it: quoted when it is not a plain word.
fn nix_name(name: &str) -> Cow<'_, str> {
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-'".contains(c));
    if plain {
        name.into()
    } else {
        format!("\"{name}\"").into()
    }
}

/// The cursor size in use, or about to be.
fn size(s: &Settings) -> i64 {
    s.hecate
        .edits
        .get(SIZE)
        // what hecate reports lags behind a change until it has reloaded, the Nix config doesn't
        .or_else(|| s.hecate.nix.value(SIZE))
        .and_then(serde_json::Value::as_i64)
        .or_else(|| s.hecate.value(SIZE, &json!(PLAIN_SIZE)).as_i64())
        .unwrap_or(PLAIN_SIZE)
}

/// The size one step along; a size between two goes to its neighbour.
fn next_size(now: i64, by: i32) -> i64 {
    let next = if by > 0 {
        SIZES.iter().find(|s| **s > now)
    } else {
        SIZES.iter().rev().find(|s| **s < now)
    };
    next.copied().unwrap_or(now)
}

fn size_mark(s: &Settings) -> Option<Mark> {
    s.hecate.nix.mark(SIZE, s.hecate.edits.get(SIZE))
}

/// Whether the shell's clocks show 12 hours.
fn twelve(s: &Settings) -> bool {
    s.get(FORMAT)
        .as_str()
        .is_some_and(|f| f.contains("ap") || f.contains("AP"))
}

/// Tells running GTK and Qt apps the new cursor size, where their tools are installed: hecate
/// draws the cursor itself only for apps that ask it to.
fn tell_apps(size: i64) {
    if cfg!(test) {
        return;
    }
    apps::sh_args(
        "command -v gsettings >/dev/null && gsettings set org.gnome.desktop.interface cursor-size \"$1\"; \
         command -v kwriteconfig6 >/dev/null && kwriteconfig6 --notify --file kcminputrc --group Mouse --key cursorSize \"$1\"",
        &[&size.to_string()],
    );
}

impl State {
    /// The Nix option a row names, on this system.
    pub fn option(&self, row: Row) -> Option<Cow<'static, str>> {
        let cakeos = match self.facts.os {
            Os::CakeOs => true,
            Os::NixOs => false,
            Os::Other => return None,
        };
        let name = match row {
            Row::Zone if cakeos => "cakeos.timeZone",
            Row::Zone => "time.timeZone",
            Row::Language => "i18n.defaultLocale",
            Row::Formats => "i18n.extraLocaleSettings",
            Row::Mono => "fonts.fontconfig.defaultFonts.monospace",
            Row::Sans => "fonts.fontconfig.defaultFonts.sansSerif",
            Row::Serif => "fonts.fontconfig.defaultFonts.serif",
            // Home Manager's, in a file that is NixOS's
            Row::Theme if cakeos => {
                let user = nix_name(&self.facts.user);
                return Some(format!("home-manager.users.{user}.cakeos.cursor.enable").into());
            }
            Row::Theme => "wayland.windowManager.hecate.settings.cursor.theme",
            Row::Clock | Row::Interface | Row::Size => return None,
        };
        Some(name.into())
    }

    fn walk(&mut self, by: isize) -> Task<Msg> {
        let at = ROWS.iter().position(|r| *r == self.row).unwrap_or(0);
        self.row = ROWS[at.saturating_add_signed(by).min(ROWS.len() - 1)];
        self.copied = None;
        parts::reveal(self.row.depth())
    }

    fn set_size(&mut self, s: &mut Settings, to: i64, mark: Option<Mark>) {
        if mark == Some(Mark::NixOnly) || to == size(s) {
            return;
        }
        // the Nix config's own value is not a change to keep
        let nix = s.hecate.nix.value(SIZE).and_then(serde_json::Value::as_i64);
        let changed = if nix == Some(to) {
            s.hecate.unset(SIZE)
        } else {
            s.hecate.set(SIZE, json!(to))
        };
        if changed {
            self.reload(s);
        }
    }

    fn step_size(&mut self, s: &mut Settings, by: i32, mark: Option<Mark>) {
        let to = next_size(size(s), by);
        self.set_size(s, to, mark);
    }

    fn reload(&self, s: &mut Settings) {
        let task = s.schedule_reload();
        s.pending.push(task);
        tell_apps(size(s));
    }

    fn set_clock(&mut self, s: &mut Settings, to: usize) {
        if usize::from(twelve(s)) != to {
            s.write_cfg(FORMAT, json!(CLOCKS[to.min(1)]));
        }
    }

    /// ← → on the row: false when it has nothing to change.
    fn step(&mut self, s: &mut Settings, by: i32) -> bool {
        match self.row {
            Row::Clock => self.set_clock(s, usize::from(by > 0)),
            Row::Size => {
                let mark = size_mark(s);
                self.step_size(s, by, mark);
            }
            _ => return false,
        }
        true
    }

    /// `x`: the row's change is dropped.
    fn back(&mut self, s: &mut Settings) {
        if self.row == Row::Size && s.hecate.unset(SIZE) {
            self.reload(s);
        }
    }

    /// Enter: this machine's Nix file, in Scribe.
    fn open_file(&self) {
        if self.option(self.row).is_some()
            && let Some(f) = &self.facts.machine_file
            && !cfg!(test)
        {
            apps::spawn(&["hecate-scribe".to_owned(), f.to_string_lossy().into_owned()]);
        }
    }

    /// A row that only shows what the system says.
    fn told<'a>(&self, on: bool, row: Row, name: &str, desc: &str, says: &str) -> Line<'a, Msg> {
        let says = if says.is_empty() { "unknown" } else { says };
        let option = self.option(row);
        let mark = option.is_some().then_some(Mark::NixOnly);
        let words = match (option, self.copied == Some(row)) {
            (Some(o), true) => Some(format!("{o} · copied")),
            (o, _) => o.map(Cow::into_owned),
        };
        Line::new(name, value(says, Ink::Text, mark))
            .desc(desc)
            .option(words)
            .selected(on && self.row == row)
            .on_press(Msg::Row(row))
    }

    fn system_column<'a>(&'a self, s: &'a Settings, on: bool) -> Column<'a, Msg> {
        let f = &self.facts;
        let clock = segmented(["24h", "12h"], usize::from(twelve(s)), Msg::Clock);
        Column::new()
            .push(heading("region", "read from the system", true))
            .push(
                self.told(
                    on,
                    Row::Zone,
                    "time zone",
                    "the clock, calendars and night light follow it",
                    &f.zone,
                )
                .first(),
            )
            .push(self.told(on, Row::Language, "language", "the words apps use", &f.language))
            .push(self.told(
                on,
                Row::Formats,
                "formats",
                "dates, numbers, paper, first day of the week",
                &f.formats,
            ))
            .push(
                Line::new("clock", clock)
                    .desc("the shell's own clocks; apps follow formats")
                    .selected(on && self.row == Row::Clock)
                    .on_press(Msg::Row(Row::Clock)),
            )
            .push(heading("fonts", "read from the system", false))
            .push(
                self.told(
                    on,
                    Row::Interface,
                    "interface",
                    "the shell and its apps; part of haiiro, not a setting",
                    "IBM VGA 8x16",
                )
                .first(),
            )
            .push(self.told(on, Row::Mono, "monospace", "terminals and code", &f.mono))
            .push(self.told(on, Row::Sans, "sans-serif", "web pages and other apps", &f.sans))
            .push(self.told(on, Row::Serif, "serif", "long texts in apps", &f.serif))
    }

    fn look_column<'a>(&'a self, s: &'a Settings, on: bool) -> Column<'a, Msg> {
        let theme = s.hecate.value("cursor.theme", &json!(""));
        let theme = match theme.as_str().unwrap_or_default() {
            "" => "the system's",
            t if t.eq_ignore_ascii_case("haiiro") => "haiiro pixel",
            t => t,
        };
        let mut col = Column::new()
            .push(heading("cursor", "saved to ~/.config/hecate/shell.toml", true))
            .push(
                self.told(on, Row::Theme, "theme", "the pointer hecate draws", theme)
                    .first(),
            )
            .push(self.size_line(s, on));
        if self.facts.os != Os::Other {
            col = col.push(heading("what the marks mean", "", false)).push(legend());
        }
        col
    }

    fn size_line<'a>(&self, s: &Settings, on: bool) -> Line<'a, Msg> {
        let (now, mark) = (size(s), size_mark(s));
        let at = SIZES.iter().position(|z| *z == now).unwrap_or(usize::MAX);
        let mut control = row![segmented(SIZES.map(|z| z.to_string()), at, Msg::Size)]
            .spacing(CH * 1.5)
            .align_y(Alignment::Center);
        if let Some(m) = mark {
            control = control.push(source::badge(m));
        }
        let mut line = Line::new("size", control)
            .selected(on && self.row == Row::Size)
            .on_press(Msg::Row(Row::Size));
        let nix = s.hecate.nix.value(SIZE).and_then(serde_json::Value::as_i64);
        line = match (mark, nix) {
            (Some(Mark::Yours), Some(n)) => line
                .desc(format!("whole pixels per art pixel; your Nix config says {n}"))
                .under(
                    row![
                        keycap("x"),
                        haiiro_iced::caption("goes back to it").ink(Ink::Subtle)
                    ]
                    .spacing(CH)
                    .align_y(Alignment::Center),
                ),
            (Some(Mark::NixOnly), _) => line.desc("your Nix config sets it after the shell's own file"),
            _ if at == usize::MAX => line.desc(format!("it is {now} now, which these don't have")),
            _ => line.desc("whole pixels per art pixel; new windows pick it up"),
        };
        line
    }
}

/// What the marks mean, for the only page that explains them.
fn legend<'a>() -> Element<'a, Msg> {
    let entry = |mark: Option<Mark>, words: &'static str| {
        let m: Element<'a, Msg> = match mark {
            Some(m) => source::badge(m),
            None => iced::widget::Space::new().into(),
        };
        row![
            container(m).width(Length::Fixed(CH * 7.)),
            text(Role::Body, words)
                .ink(Ink::Subtle)
                .wrap()
                .width(Length::Fill),
        ]
        .spacing(CH)
    };
    Column::new()
        .spacing(12.)
        .padding(iced::Padding {
            top: 10.,
            right: 8.,
            bottom: 0.,
            left: CH + 8.,
        })
        .push(entry(
            Some(Mark::Nix),
            "The value comes from your Nix config. Change it here and the page keeps your value in shell.toml, which is read last.",
        ))
        .push(entry(
            Some(Mark::Yours),
            "You changed it here, and it differs from the Nix config. x drops your value.",
        ))
        .push(entry(
            Some(Mark::NixOnly),
            "Only the Nix config can change it. The row names the option: y copies it, enter opens this machine's file in Scribe.",
        ))
        .push(entry(None, "No mark: nothing in your Nix config sets it. The page owns it."))
        .into()
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        (
            "region",
            "time zone",
            "The clock, calendars and night light follow it.",
        ),
        ("region", "language", "The words apps use."),
        (
            "region",
            "formats",
            "Dates, numbers, paper, first day of the week.",
        ),
        ("region", "clock", "24h or 12h."),
        ("fonts", "monospace", "The font of terminals and code."),
        ("fonts", "sans-serif", "The font of web pages and other apps."),
        ("fonts", "serif", "The font of long texts."),
        ("cursor", "cursor theme", "The pointer hecate draws."),
        ("cursor", "cursor size", "24, 32 or 48 pixels."),
    ];

    fn meta(&self, _: &Settings) -> Option<String> {
        (!self.facts.zone.is_empty()).then(|| facts::city(&self.facts.zone))
    }

    fn draws(&self) -> bool {
        true
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("j k", "row"),
            ("h l", "change"),
            ("x", "back to the Nix value"),
            ("y", "copy the option"),
            ("/", "search"),
        ]
    }

    fn from_pointer(msg: &Msg) -> bool {
        !matches!(msg, Msg::Facts(_))
    }

    fn shown(&mut self, _: &mut Settings, _: &Ctx) -> Task<Msg> {
        self.copied = None;
        Task::perform(
            async {
                crate::services::hub::runtime()
                    .spawn_blocking(|| {
                        let mut f = facts::read(std::path::Path::new("/"), |k| std::env::var(k).ok());
                        facts::fonts(&mut f);
                        f.user = super::user::whoami();
                        f
                    })
                    .await
                    .unwrap_or_default()
            },
            |f| Msg::Facts(Box::new(f)),
        )
    }

    fn update(&mut self, s: &mut Settings, msg: Msg, _: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Facts(f) => self.facts = *f,
            Msg::Row(r) => {
                self.row = r;
                self.copied = None;
            }
            Msg::Clock(i) => {
                self.row = Row::Clock;
                self.set_clock(s, i);
            }
            Msg::Size(i) => {
                self.row = Row::Size;
                let mark = size_mark(s);
                if let Some(to) = SIZES.get(i) {
                    self.set_size(s, *to, mark);
                }
            }
        }
        Task::none()
    }

    fn key(
        &mut self,
        s: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        _: &Ctx,
    ) -> Keyed<Msg> {
        if mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        match key.as_ref() {
            Key::Named(Named::Escape) => return Keyed::Back,
            Key::Named(Named::Tab) | Key::Character("/") => return Keyed::Pass,
            // a control that had the focus took it
            _ if captured => {}
            Key::Named(Named::ArrowDown) | Key::Character("j") => return Keyed::Done(self.walk(1)),
            Key::Named(Named::ArrowUp) | Key::Character("k") => return Keyed::Done(self.walk(-1)),
            Key::Named(Named::ArrowLeft) if !self.step(s, -1) => return Keyed::Back,
            Key::Character("h") => {
                self.step(s, -1);
            }
            Key::Named(Named::ArrowRight) | Key::Character("l") => {
                self.step(s, 1);
            }
            Key::Character("x") => self.back(s),
            Key::Character("y") => {
                if let Some(o) = self.option(self.row) {
                    if !cfg!(test) {
                        common::copy_text(&o);
                    }
                    self.copied = Some(self.row);
                }
            }
            Key::Named(Named::Enter) => self.open_file(),
            _ => {}
        }
        Keyed::Done(Task::none())
    }

    fn view<'a>(&'a self, s: &'a Settings, _: &'a Ctx) -> Element<'a, Msg> {
        let on = s.zone == super::Zone::Page;
        scroll(
            row![
                self.system_column(s, on).width(Length::FillPortion(1)),
                self.look_column(s, on).width(Length::FillPortion(1)),
            ]
            .spacing(40.)
            .width(Length::Fill),
        )
        .id(PAGE_SCROLL)
        .height(Length::Fill)
        .into()
    }
}

#[cfg(test)]
mod tests;
