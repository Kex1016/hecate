//! The timer tab's fourth mode: the alarms, the next one on top, and the form that makes or
//! changes one. The alarms themselves live in the scheduler ([`crate::services::schedule`]);
//! this is its face in the quick panel, and the keyboard's way to answer a ringing one.

use std::sync::Arc;

use haiiro_iced::draw;
use haiiro_iced::press::press;
use haiiro_iced::tokens::{CH, Ink, Role};
use haiiro_iced::{InkButton, TextInput, caption, chip, deco, scroll, text};
use iced::keyboard::{Key, key::Named};
use iced::widget::{Column, Row, Space, column, row};
use iced::{Element, Length, Padding};

use crate::config::Config;
use crate::panels::widgets::time::Ms;
use crate::services::Handle;
use crate::services::schedule::alarms::{Alarm, DAYS, MAX_LABEL, day_word, days_label, in_words};
use crate::services::schedule::reminders::clean;
use crate::services::schedule::{self, Command, Schedule, ringing_window, sound};

pub const LABEL_FIELD: &str = "quick-alarm-label";
/// The tab is taller while it shows alarms than for the other modes.
pub const BODY: f32 = 300.;
/// Label characters a row has room for.
const ROW_LABEL: usize = 24;

#[derive(Debug, Default)]
pub struct Alarms {
    pub state: Arc<schedule::State>,
    /// The selected row.
    pub at: usize,
    /// The alarm being made (id 0) or changed.
    pub form: Option<Alarm>,
}

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<schedule::State>),
    Select(usize),
    Toggle(u64),
    New,
    Edit,
    Delete,
    Hour(i32),
    Minute(i32),
    Label(String),
    Day(usize),
    Sound(i32),
    Hear,
    Save,
    Cancel,
    Snooze(u64),
    Stop(u64),
    ClearMissed,
}

/// What `update` asks of the panel.
#[derive(Debug, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// Put the focus in the label field.
    FocusLabel,
}

/// Whether the scheduler is switched on (nothing here starts it).
pub fn running() -> bool {
    Handle::<Schedule>::is_running()
}

fn send(command: Command) {
    if running() {
        Handle::<Schedule>::get().send(command);
    }
}

impl Alarms {
    fn selected(&self) -> Option<&Alarm> {
        self.state.alarms.get(self.at)
    }

    pub fn update(&mut self, message: Message, config: &Config) -> Then {
        match message {
            Message::State(s) => {
                // the engine sorts them by time: the same alarm can be in another row now
                let id = self.selected().map(|a| a.id);
                self.state = s;
                let last = self.state.alarms.len().saturating_sub(1);
                let row = self.state.alarms.iter().position(|a| Some(a.id) == id);
                self.at = row.unwrap_or(self.at.min(last));
            }
            Message::Select(i) => self.at = i.min(self.state.alarms.len().saturating_sub(1)),
            Message::Toggle(id) => send(Command::Toggle(id)),
            Message::New => {
                self.form = Some(Alarm {
                    sound: config.schedule.alarm_sound.clone(),
                    ..Alarm::default()
                });
                return Then::FocusLabel;
            }
            Message::Edit => {
                if let Some(a) = self.selected() {
                    self.form = Some(a.clone());
                    return Then::FocusLabel;
                }
            }
            Message::Delete => {
                if let Some(a) = self.selected() {
                    send(Command::Delete(a.id));
                }
            }
            Message::Hour(by) => {
                if let Some(f) = &mut self.form {
                    f.hour = (f.hour as i32 + by).rem_euclid(24) as u32;
                }
            }
            Message::Minute(by) => {
                if let Some(f) = &mut self.form {
                    f.minute = (f.minute as i32 + by).rem_euclid(60) as u32;
                }
            }
            Message::Label(label) => {
                if let Some(f) = &mut self.form {
                    f.label = label.chars().take(MAX_LABEL).collect();
                }
            }
            Message::Day(d) => {
                if let Some(f) = &mut self.form {
                    f.days ^= 1 << d;
                }
            }
            Message::Sound(by) => {
                if let Some(f) = &mut self.form {
                    let n = sound::SOUNDS.len() as i32;
                    let at = sound::SOUNDS.iter().position(|s| *s == f.sound).unwrap_or(0) as i32;
                    f.sound = sound::SOUNDS[(at + by).rem_euclid(n) as usize].to_owned();
                }
            }
            Message::Hear => {
                if let Some(f) = &self.form {
                    sound::play(&f.sound, config);
                }
            }
            Message::Save => {
                if let Some(mut f) = self.form.take() {
                    // saving turns it on: nobody sets an alarm to leave it off
                    f.on = true;
                    send(Command::Save(f));
                }
            }
            Message::Cancel => self.form = None,
            Message::Snooze(id) => send(Command::Snooze(id)),
            Message::Stop(id) => send(Command::Stop(id)),
            Message::ClearMissed => send(Command::ClearMissed),
        }
        Then::Nothing
    }

    /// The list's keys, and Enter in the form. `None`: not one of ours.
    pub fn key(&self, key: &Key) -> Option<Message> {
        if self.form.is_some() {
            return matches!(key.as_ref(), Key::Named(Named::Enter)).then_some(Message::Save);
        }
        let last = self.state.alarms.len().saturating_sub(1);
        match key.as_ref() {
            Key::Named(Named::ArrowUp) => Some(Message::Select(self.at.saturating_sub(1))),
            Key::Named(Named::ArrowDown) => Some(Message::Select((self.at + 1).min(last))),
            Key::Named(Named::Space) => self.selected().map(|a| Message::Toggle(a.id)),
            Key::Named(Named::Enter) => self.selected().map(|_| Message::Edit),
            Key::Named(Named::Delete) => self.selected().map(|_| Message::Delete),
            Key::Character("n") => Some(Message::New),
            _ => None,
        }
    }

    pub fn view<'a>(&'a self, now: Ms) -> Element<'a, Message> {
        if !running() {
            return caption("Alarms are switched off.").ink(Ink::Muted).into();
        }
        match &self.form {
            Some(f) => form(f),
            None => self.list(now),
        }
    }

    /// The window of the alarm that rings, to answer it from inside the panel.
    pub fn ringing<'a>(&'a self, config: &'a Config, now: Ms) -> Option<Element<'a, Message>> {
        let ringing = &self.state.ringing;
        ringing.first().map(|r| {
            ringing_window(
                r,
                ringing.len() - 1,
                now,
                &config.schedule,
                Message::Snooze(r.id),
                Message::Stop(r.id),
            )
        })
    }

    fn list<'a>(&'a self, now: Ms) -> Element<'a, Message> {
        let s = &self.state;
        let mut top = Column::new().spacing(8.);
        // a ringing one is at the top of the panel
        if s.ringing.is_empty()
            && let Some((at, label)) = next(s, now)
        {
            let l = crate::panels::widgets::time::Local::at(at);
            top = top.push(
                row![
                    text(Role::Body, "next").ink(Ink::Muted),
                    text(Role::Body, l.hhmm(false)).ink(Ink::Gold),
                    text(Role::Body, clean(&label, ROW_LABEL)),
                    text(Role::Body, in_words(now, at)).ink(Ink::Muted),
                ]
                .spacing(CH),
            );
        }
        if !s.missed.is_empty() {
            let mut missed = Column::new().spacing(2.);
            for m in s.missed.iter().rev().take(2) {
                let l = crate::panels::widgets::time::Local::at(m.at);
                let what = if m.label.is_empty() {
                    "alarm".to_owned()
                } else {
                    clean(&m.label, ROW_LABEL)
                };
                missed = missed.push(
                    caption(format!(
                        "missed {} {what}, {}",
                        l.hhmm(false),
                        day_word(m.at, now)
                    ))
                    .ink(Ink::Love),
                );
            }
            top = top.push(
                row![
                    missed.width(Length::Fill),
                    InkButton::new("ok").flat().on_press(Message::ClearMissed)
                ]
                .align_y(iced::Alignment::Center),
            );
        }
        if s.alarms.is_empty() {
            return column![
                top,
                text(Role::Body, "No alarm yet.").ink(Ink::Muted),
                Space::new().height(Length::Fill),
                InkButton::new("new").gold().on_press(Message::New),
            ]
            .spacing(8.)
            .height(Length::Fill)
            .into();
        }
        let rows = s.alarms.iter().enumerate().map(|(i, a)| self.row(i, a, now));
        let foot = row![
            InkButton::new("new").gold().on_press(Message::New),
            InkButton::new("edit").muted().on_press(Message::Edit),
            InkButton::new("delete").love().on_press(Message::Delete),
            Space::new().width(Length::Fill),
            caption("space turns it on or off").ink(Ink::InkMuted),
        ]
        .spacing(CH)
        .align_y(iced::Alignment::Center);
        column![
            top,
            scroll(Column::with_children(rows).width(Length::Fill).padding(Padding {
                right: 10.,
                ..Padding::ZERO
            }))
            .height(Length::Fill),
            foot,
        ]
        .spacing(8.)
        .height(Length::Fill)
        .into()
    }

    fn row<'a>(&'a self, i: usize, a: &'a Alarm, now: Ms) -> Element<'a, Message> {
        let snoozed = self.state.snoozed_until(a.id);
        let on = a.on || snoozed.is_some();
        let ink = if on { Ink::Text } else { Ink::Muted };
        let days = match (snoozed, a.days) {
            (Some(at), _) => format!(
                "snoozed to {}",
                crate::panels::widgets::time::Local::at(at).hhmm(false)
            ),
            (None, 0) if on => match a.next_after(now) {
                Some(at) => format!("once, {}", day_word(at, now)),
                None => "once".into(),
            },
            (None, days) => days_label(days),
        };
        let switch = press(chip(if on { "on" } else { "off" }, on))
            .on_press(Message::Toggle(a.id))
            .focusable(false);
        let selected = i == self.at;
        press(
            row![
                text(Role::Body, a.time()).ink(ink),
                text(Role::Body, clean(&a.label, ROW_LABEL))
                    .ink(ink)
                    .width(Length::Fill),
                caption(days).ink(Ink::InkMuted),
                switch,
            ]
            .spacing(2. * CH)
            .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4., 4.])
        .focusable(false)
        .paint(move |r, b, _| {
            if selected {
                draw::rect(r, b, Ink::Overlay);
            }
        })
        .on_press(Message::Select(i))
        .into()
    }
}

/// The next alarm to ring, a snoozed one included.
fn next(s: &schedule::State, now: Ms) -> Option<(Ms, String)> {
    let set = s
        .alarms
        .iter()
        .filter(|a| a.on)
        .filter_map(|a| Some((a.next_after(now)?, a.label.clone())));
    set.chain(s.snoozed.iter().map(|r| (r.at, r.label.clone())))
        .min_by_key(|(at, _)| *at)
}

/// `‹ 07 ›`: one focus stop; the arrows of the keyboard step it.
fn digits<'a>(value: u32, click: i32, step: impl Fn(i32) -> Message + Clone + 'a) -> Element<'a, Message> {
    let arrow = |glyph: &'static str, by: i32| {
        press(text(Role::Nav, glyph).ink(Ink::Muted))
            .on_press(step(by))
            .focusable(false)
    };
    let keys = step.clone();
    press(
        row![
            arrow("‹", -click),
            text(Role::Nav, format!("{value:02}")).ink(Ink::Gold),
            arrow("›", click),
        ]
        .spacing(CH),
    )
    .keys(move |key, _| match key {
        Key::Named(Named::ArrowLeft) => Some(keys(-click)),
        Key::Named(Named::ArrowRight) => Some(keys(click)),
        Key::Named(Named::ArrowDown) => Some(keys(-1)),
        Key::Named(Named::ArrowUp) => Some(keys(1)),
        _ => None,
    })
    .into()
}

fn day_chip<'a>(name: &'static str, on: bool, message: Message) -> Element<'a, Message> {
    press(
        deco(text(Role::Caption, name))
            .padding([3., 5.])
            .fg(if on { Ink::Text } else { Ink::InkMuted })
            .under(move |r, b| {
                if on {
                    draw::outline(r, b, 1., Ink::Text);
                } else {
                    draw::dashed(r, b, 1., 2., Ink::InkMuted.color());
                }
            }),
    )
    .on_press(message)
    .into()
}

fn form<'a>(f: &'a Alarm) -> Element<'a, Message> {
    let field = |name: &'static str, control: Element<'a, Message>| {
        row![text(Role::Body, name).ink(Ink::Muted).width(8. * CH), control]
            .spacing(CH)
            .align_y(iced::Alignment::Center)
    };
    let time = row![
        digits(f.hour, 1, Message::Hour),
        text(Role::Nav, ":").ink(Ink::Muted),
        digits(f.minute, 5, Message::Minute),
    ]
    .spacing(2. * CH)
    .align_y(iced::Alignment::Center);
    let label = TextInput::new(&f.label)
        .id(LABEL_FIELD)
        .placeholder("what it is for")
        .on_input(Message::Label)
        .on_submit(Message::Save);
    let days = Row::with_children(
        DAYS.iter()
            .enumerate()
            .map(|(d, name)| day_chip(name, f.days & (1 << d) != 0, Message::Day(d))),
    )
    .spacing(4.);
    let sound = row![
        haiiro_iced::spin(f.sound.clone(), 5, Message::Sound),
        InkButton::new("hear it").muted().on_press(Message::Hear),
    ]
    .spacing(2. * CH)
    .align_y(iced::Alignment::Center);
    column![
        time,
        field("label", label.into()),
        field("repeat", days.into()),
        field("sound", sound.into()),
        caption("No day picked: it rings once, then turns itself off.").ink(Ink::InkMuted),
        Space::new().height(Length::Fill),
        row![
            InkButton::new("save").gold().on_press(Message::Save),
            InkButton::new("cancel").muted().on_press(Message::Cancel),
        ]
        .spacing(CH),
    ]
    .spacing(8.)
    .height(Length::Fill)
    .into()
}
