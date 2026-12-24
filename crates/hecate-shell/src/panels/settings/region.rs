//! Settings › region and look: where the machine is, its language, formats and fonts, each with
//! the Nix option that changes it, and the cursor, whose size changes here.
//!
//! The system's values are only shown: they belong to the Nix config, and a change made behind
//! its back would be gone with the next rebuild.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, Toggle, keycap, scroll, segmented, text};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, container, row};
use iced::{Alignment, Element, Length, Task};
use serde_json::{Value, json};
use std::borrow::Cow;

use super::model::{Body, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use super::source::{self, Mark, option::nix_name};
use super::user::parts::{self, Line, heading, value};
use super::{PAGE_SCROLL, Settings};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::panels::launcher::apps;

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

const TYPING: &str = "cursor.hide_while_typing";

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
    Typing,
}

const ROWS: [Row; 11] = [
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
    Row::Typing,
];

impl Row {
    /// The key of hecate's config a row changes.
    fn key(self) -> Option<&'static str> {
        match self {
            Row::Size => Some(SIZE),
            Row::Typing => Some(TYPING),
            _ => None,
        }
    }

    /// How far down its column the row is, 0 to 1.
    fn depth(self) -> f32 {
        match self {
            // the short second column
            Row::Theme | Row::Size | Row::Typing => 0.,
            r => r as u8 as f32 / Row::Serif as u8 as f32,
        }
    }
}

#[derive(Default)]
pub struct State {
    facts: Facts,
    row: Row,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Facts(Box<Facts>),
    Row(Row),
    Clock(usize),
    Size(usize),
    Typing(bool),
}

/// The value of a cursor key in use, or about to be.
fn now(s: &Settings, key: &str) -> Value {
    // what hecate reports lags behind a change until it has reloaded, the Nix config doesn't
    let nix = s.hecate.nix.value(key);
    let set = match mark_of(s, key) {
        Some(Mark::NixOnly) => nix,
        _ => s.hecate.edits.get(key).or(nix),
    };
    set.cloned().unwrap_or_else(|| s.hecate.value(key, &Value::Null))
}

fn mark_of(s: &Settings, key: &str) -> Option<Mark> {
    s.hecate.nix.mark(key, s.hecate.edits.get(key))
}

/// The cursor size.
fn size(s: &Settings) -> i64 {
    now(s, SIZE).as_i64().unwrap_or(PLAIN_SIZE)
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

/// Whether the pointer hides while typing.
fn hides(s: &Settings) -> bool {
    now(s, TYPING).as_bool().unwrap_or(false)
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
            Row::Clock | Row::Interface | Row::Size | Row::Typing => return None,
        };
        Some(name.into())
    }

    /// The option of a row that only the Nix config can change now.
    fn option_now(&self, s: &Settings, row: Row) -> Option<Cow<'static, str>> {
        if row.key().and_then(|k| mark_of(s, k)) == Some(Mark::NixOnly) {
            return Some(s.hecate.nix.only_option().to_owned().into());
        }
        self.option(row)
    }

    fn walk(&mut self, by: isize) -> Task<Msg> {
        let at = ROWS.iter().position(|r| *r == self.row).unwrap_or(0);
        self.row = ROWS[at.saturating_add_signed(by).min(ROWS.len() - 1)];
        parts::reveal(self.row.depth())
    }

    fn set_size(&mut self, s: &mut Settings, to: i64, mark: Option<Mark>) {
        if mark == Some(Mark::NixOnly) || to == size(s) {
            return;
        }
        if s.hecate.set(SIZE, json!(to)) {
            self.reload(s);
            tell_apps(size(s));
        }
    }

    fn set_hides(&mut self, s: &mut Settings, to: bool) {
        if mark_of(s, TYPING) != Some(Mark::NixOnly) && s.hecate.set(TYPING, json!(to)) {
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
                let mark = mark_of(s, SIZE);
                self.step_size(s, by, mark);
            }
            Row::Typing => self.set_hides(s, by > 0),
            _ => return false,
        }
        true
    }

    /// `x`: the row's change is dropped.
    fn back(&mut self, s: &mut Settings) {
        if self.row.key().is_some_and(|k| s.hecate.unset(k)) {
            self.reload(s);
            if self.row == Row::Size {
                tell_apps(size(s));
            }
        }
    }

    /// A row that only shows what the system says.
    fn told<'a>(
        &self,
        s: &Settings,
        on: bool,
        row: Row,
        name: &str,
        desc: &str,
        says: &str,
    ) -> Line<'a, Msg> {
        let says = if says.is_empty() { "unknown" } else { says };
        let option = self.option(row);
        let mark = option.is_some().then_some(Mark::NixOnly);
        let selected = on && self.row == row;
        let words = option.map(|o| s.options.words(&o, selected));
        Line::new(name, value(says, Ink::Text, mark))
            .desc(desc)
            .option(words)
            .selected(selected)
            .on_press(Msg::Row(row))
    }

    fn system_column<'a>(&'a self, s: &'a Settings, on: bool) -> Column<'a, Msg> {
        let f = &self.facts;
        let clock = segmented(["24h", "12h"], usize::from(twelve(s)), Msg::Clock);
        Column::new()
            .push(heading("region", "read from the system", true))
            .push(
                self.told(
                    s,
                    on,
                    Row::Zone,
                    "time zone",
                    "the clock, calendars and night light follow it",
                    &f.zone,
                )
                .first(),
            )
            .push(self.told(
                s,
                on,
                Row::Language,
                "language",
                "the words apps use",
                &f.language,
            ))
            .push(self.told(
                s,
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
                    s,
                    on,
                    Row::Interface,
                    "interface",
                    "the shell and its apps; part of haiiro, not a setting",
                    "IBM VGA 8x16",
                )
                .first(),
            )
            .push(self.told(s, on, Row::Mono, "monospace", "terminals and code", &f.mono))
            .push(self.told(
                s,
                on,
                Row::Sans,
                "sans-serif",
                "web pages and other apps",
                &f.sans,
            ))
            .push(self.told(s, on, Row::Serif, "serif", "long texts in apps", &f.serif))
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
                self.told(s, on, Row::Theme, "theme", "the pointer hecate draws", theme)
                    .first(),
            )
            .push(self.size_line(s, on))
            .push(self.typing_line(s, on));
        if self.facts.os != Os::Other {
            col = col.push(heading("what the marks mean", "", false)).push(legend());
        }
        col
    }

    fn size_line<'a>(&self, s: &Settings, on: bool) -> Line<'a, Msg> {
        let now = size(s);
        let at = SIZES.iter().position(|z| *z == now).unwrap_or(usize::MAX);
        let control = match mark_of(s, SIZE) {
            Some(Mark::NixOnly) => text(Role::Body, now.to_string()).into(),
            _ => segmented(SIZES.map(|z| z.to_string()), at, Msg::Size),
        };
        let desc = if at == usize::MAX {
            format!("it is {now} now, which these don't have")
        } else {
            "whole pixels per art pixel; new windows pick it up".into()
        };
        self.cursor_line(s, on, Row::Size, "size", control, &desc)
    }

    fn typing_line<'a>(&self, s: &Settings, on: bool) -> Line<'a, Msg> {
        let control = match mark_of(s, TYPING) {
            Some(Mark::NixOnly) => text(Role::Body, on_off(hides(s))).into(),
            _ => Toggle::new(hides(s))
                .words("on", "off")
                .on_toggle(Msg::Typing)
                .into(),
        };
        let desc = "the pointer comes back when it moves";
        self.cursor_line(s, on, Row::Typing, "hide while typing", control, desc)
    }

    /// A row that changes hecate's config, with its mark and what goes with that.
    fn cursor_line<'a>(
        &self,
        s: &Settings,
        on: bool,
        row: Row,
        name: &str,
        control: Element<'a, Msg>,
        desc: &str,
    ) -> Line<'a, Msg> {
        let key = row.key().unwrap_or_default();
        let mark = mark_of(s, key);
        let mut control = row![control].spacing(CH * 1.5).align_y(Alignment::Center);
        if let Some(m) = mark {
            control = control.push(source::badge(m));
        }
        let selected = on && self.row == row;
        let line = Line::new(name, control)
            .selected(selected)
            .on_press(Msg::Row(row));
        match (mark, s.hecate.nix.value(key)) {
            (Some(Mark::Yours), Some(nix)) => {
                let nix = nix
                    .as_bool()
                    .map_or_else(|| nix.to_string(), |b| on_off(b).into());
                let what = desc.split(';').next().unwrap_or_default();
                line.desc(format!("{what}; your Nix config says {nix}")).under(
                    row![
                        keycap("x"),
                        haiiro_iced::caption("goes back to it").ink(Ink::Subtle)
                    ]
                    .spacing(CH)
                    .align_y(Alignment::Center),
                )
            }
            (Some(Mark::NixOnly), _) => line
                .desc("your Nix config sets it after the shell's own file")
                .option(self.option_now(s, row).map(|o| s.options.words(&o, selected))),
            _ => line.desc(desc),
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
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
        (
            "cursor",
            "hide while typing",
            "The pointer comes back when it moves.",
        ),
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
                s.options.forget();
            }
            Msg::Clock(i) => {
                self.row = Row::Clock;
                self.set_clock(s, i);
            }
            Msg::Typing(to) => {
                self.row = Row::Typing;
                self.set_hides(s, to);
            }
            Msg::Size(i) => {
                self.row = Row::Size;
                let mark = mark_of(s, SIZE);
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
            _ => {
                if let Some(o) = self.option_now(s, self.row) {
                    s.options.key(&o, key);
                } else if self.row == Row::Typing
                    && matches!(key.as_ref(), Key::Named(Named::Space | Named::Enter))
                {
                    let to = !hides(s);
                    self.set_hides(s, to);
                }
            }
        }
        Keyed::Done(Task::none())
    }

    fn view<'a>(&'a self, s: &'a Settings, _: &'a Ctx) -> Element<'a, Msg> {
        let on = s.zone == super::Zone::Page;
        scroll(crate::panels::common::sides(
            vec![
                (self.system_column(s, on).width(Length::FillPortion(1)).into(), 1),
                (self.look_column(s, on).width(Length::FillPortion(1)).into(), 1),
            ],
            40.,
        ))
        .id(PAGE_SCROLL)
        .height(Length::Fill)
        .into()
    }
}

#[cfg(test)]
mod tests;
