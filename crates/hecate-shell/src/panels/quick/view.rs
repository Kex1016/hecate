//! The quick panel's one layout (the QuickPanel board): who and how long, the toggle chips,
//! the sliders, notifications, and the calendar, to-do and timer tabs at the bottom.

use haiiro_iced::draw;
use haiiro_iced::iced;
use haiiro_iced::press::{Status as PressStatus, press};
use haiiro_iced::tokens::Role;
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, Slider, TextInput, badge, body, by_id, caption, deco, dith, hr, label,
    rich, scroll, seg, segmented, text,
};
use iced::keyboard::{Key, key::Named};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::{Chip, Knob, ListKind, Message, Quick, Then, lists, timer, todo};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::notify::{age, clip_body, plain, refuses};
use crate::services::{network::WifiStatus, notifications};

/// The panel's width (`HTokens.quickPanelWidth`).
pub const WIDTH: f32 = 480.;
/// The gap to the screen's right and bottom edges.
const GAP: f32 = 24.;
/// How many cells of a notification's text fit a line: the panel less its frame, the list's
/// scrollbar and the card's padding.
const NOTE_COLS: usize = ((WIDTH - 40. - 10. - 20.) / haiiro_iced::tokens::CH) as usize;
/// The tabs' body: room for a calendar head and six weeks, so the notifications never jump.
const TAB_BODY: f32 = 188.;
/// The height the panel lays out in, with room for a tall tab; with less room (larger text)
/// it scrolls as a whole.
const FULL: f32 = 880.;
/// The scrollbar's room beside the panel when it does.
const BAR_ROOM: f32 = 10.;

/// What a ringing alarm's window adds to it, with the gap below.
pub(super) const RINGING: f32 = 150.;

/// The height the panel lays out in, `ringing` or not.
fn full(ringing: bool) -> f32 {
    if ringing { FULL + RINGING } else { FULL }
}

/// Whether a panel `full` units high has to scroll on a screen with `room` units.
fn scrolls(room: f32, full: f32, scale: f32) -> bool {
    scale > 1. && room < full
}

pub fn view<'a>(q: &'a Quick, ctx: &'a Ctx) -> Element<'a, Message> {
    let body: Element<'a, Message> = match q.list {
        Some(kind) => lists::view(q, kind, ctx),
        None => main(q, ctx),
    };
    // the ringing window keeps out of the panel's way, so the panel shows it, at the top where
    // it is seen on every tab however far that one scrolls
    let ringing = q
        .alarms
        .ringing(&ctx.config, q.now_ms)
        .map(|w| w.map(Message::Alarm));
    let mut panel = Frame::new()
        .label("hecate: ~/quick")
        .width(WIDTH)
        .height(Length::Fill)
        .gap(14.)
        .push(header(q));
    let rings = ringing.is_some();
    if let Some(window) = ringing {
        panel = panel.push(window);
    }
    let panel = panel.push(chips(q)).push(body).push(tabs(q, ctx));
    let room = crate::panels::session::screen(ctx).1 - crate::panels::pad::bar_height(ctx) - 2. * GAP;
    let full = full(rings);
    let panel: Element<'a, Message> = if scrolls(room, full, haiiro_iced::access::scale()) {
        scroll(container(panel).height(full).padding(Padding {
            right: BAR_ROOM,
            ..Padding::ZERO
        }))
        .width(WIDTH + BAR_ROOM)
        .height(Length::Fill)
        .into()
    } else {
        panel.into()
    };
    let shown = Pixelate::new(panel, q.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    // keep clicks inside the panel from closing it
    let guarded = mouse_area(shown).on_press(Message::Nop);
    stack![
        mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Message::Close),
        container(guarded)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .padding(Padding {
                top: GAP,
                right: GAP,
                bottom: GAP,
                left: 0.,
            }),
    ]
    .into()
}

// ── header ──────────────────────────────────────────────────────────────────────────────

fn header<'a>(q: &'a Quick) -> Element<'a, Message> {
    row![
        dith(haiiro_iced::dither::Dith::Pine).size(32., 32.),
        column![
            haiiro_iced::rich([
                haiiro_iced::seg(q.user.clone(), Ink::Pine),
                haiiro_iced::seg("@", Ink::Muted),
                haiiro_iced::seg(q.host.clone(), Ink::Text),
            ]),
            caption(format!("up {}", q.uptime)).ink(Ink::Muted),
        ]
        .width(Length::Fill),
        InkButton::new("lock")
            .ink(Ink::Muted)
            .on_press(Message::Then(Then::Lock)),
        InkButton::new("settings")
            .ink(Ink::Pine)
            .on_press(Message::Then(Then::Settings)),
        InkButton::new("power")
            .ink(Ink::Love)
            .on_press(Message::Then(Then::Power)),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

// ── chips ───────────────────────────────────────────────────────────────────────────────

const CHIP_PAD: Padding = Padding {
    top: 4.,
    right: 7.,
    bottom: 3.,
    left: 7.,
};

/// A toggle chip that fills its grid cell: solid with a check when on, dashed when off. A chip
/// with a list opens it on a right click or Shift+Enter, the Menu key.
fn chip<'a>(
    words: &str,
    on: bool,
    enabled: bool,
    which: Chip,
    list: Option<ListKind>,
) -> Element<'a, Message> {
    let shown = if on {
        format!("✓ {words}")
    } else {
        words.to_owned()
    };
    let mut p = press(text(Role::Caption, shown))
        .width(Length::Fill)
        .padding(CHIP_PAD)
        .on_press(Message::Toggle(which))
        .disabled(!enabled)
        .fg(move |s: PressStatus| {
            if on || s.hovered {
                Ink::Text.color()
            } else {
                Ink::InkMuted.color()
            }
        })
        .paint(move |r, b, s: PressStatus| {
            let lit = on || (s.hovered && !s.disabled);
            if lit {
                draw::outline(r, b, 1., draw::dim(Ink::Text.color(), s.disabled));
            } else {
                draw::dashed(r, b, 1., 2., draw::dim(Ink::InkMuted.color(), s.disabled));
            }
        });
    if let Some(kind) = list {
        p = p.keys(move |key, mods| match key {
            Key::Named(Named::ContextMenu) => Some(Message::Open(kind)),
            Key::Named(Named::Enter) if mods.shift() => Some(Message::Open(kind)),
            _ => None,
        });
        return mouse_area(Element::from(p))
            .on_right_press(Message::Open(kind))
            .into();
    }
    p.into()
}

fn chips<'a>(q: &'a Quick) -> Element<'a, Message> {
    let bt_ok = q.bt.available();
    let cells: Vec<Element<'a, Message>> = vec![
        chip(
            "wifi",
            q.net.wifi_status != WifiStatus::Disabled,
            true,
            Chip::Wifi,
            Some(ListKind::Wifi),
        ),
        chip(
            "bluetooth",
            q.bt.enabled(),
            bt_ok,
            Chip::Bluetooth,
            Some(ListKind::Bluetooth),
        ),
        chip(
            "vpn",
            q.vpn.connected() || q.ts.connected(),
            true,
            Chip::Vpn,
            Some(ListKind::Vpn),
        ),
        chip(
            "night light",
            q.night,
            true,
            Chip::NightLight,
            Some(ListKind::NightLight),
        ),
        chip("do not disturb", q.notes.silent, true, Chip::Dnd, None),
        chip("idle inhibit", q.idle.inhibit, true, Chip::IdleInhibit, None),
        chip("game mode", q.game_mode, true, Chip::GameMode, None),
        chip(
            "easyeffects",
            q.easy_active,
            q.easy_available,
            Chip::EasyEffects,
            None,
        ),
        chip(
            "mic off",
            q.audio.source().is_some_and(|s| s.mute),
            true,
            Chip::Mic,
            Some(ListKind::Source),
        ),
    ];
    let mut rows = Column::new().spacing(6);
    let mut it = cells.into_iter();
    loop {
        let r: Vec<Element<'a, Message>> = it.by_ref().take(3).collect();
        if r.is_empty() {
            break;
        }
        rows = rows.push(Row::with_children(r).spacing(6));
    }
    rows.into()
}

// ── sliders ─────────────────────────────────────────────────────────────────────────────

fn slider_row<'a>(
    q: &Quick,
    name: &str,
    detail: String,
    list: Option<ListKind>,
    value: Option<f32>,
    knob: Knob,
) -> Element<'a, Message> {
    let enabled = value.is_some();
    let shown = match q.drag {
        Some((k, v)) if k == knob => v,
        _ => value.unwrap_or(0.),
    };
    let number = if enabled {
        format!("{:.0}", shown)
    } else {
        "--".into()
    };
    let head = row![
        text(Role::Code, name.to_owned()),
        text(Role::Caption, detail).ink(Ink::Muted).truncate(),
        Space::new().width(Length::Fill),
        text(Role::Code, number).ink(Ink::InkMuted),
    ]
    .spacing(8);
    let head: Element<'a, Message> = match list {
        Some(kind) => press(head).on_press(Message::Open(kind)).focusable(false).into(),
        None => head.into(),
    };
    column![
        head,
        Slider::new(0.0..=100.0, shown, move |v| Message::Slide(knob, v))
            .step(1.)
            .disabled(!enabled)
            .on_release(Message::SlideEnd),
    ]
    .spacing(4)
    .into()
}

fn sliders<'a>(q: &'a Quick, ctx: &Ctx) -> Element<'a, Message> {
    let sink = q.audio.sink();
    let source = q.audio.source();
    column![
        slider_row(
            q,
            "vol",
            sink.map(|n| n.description.to_lowercase()).unwrap_or_default(),
            Some(ListKind::Sink),
            sink.map(|n| (n.volume * 100.) as f32),
            Knob::Volume,
        ),
        slider_row(
            q,
            "mic",
            String::new(),
            Some(ListKind::Source),
            source.map(|n| (n.volume * 100.) as f32),
            Knob::Mic,
        ),
        slider_row(
            q,
            "brightness",
            String::new(),
            Some(ListKind::NightLight),
            q.brightness(ctx).map(|b| (b * 100.) as f32),
            Knob::Brightness,
        ),
    ]
    .spacing(10)
    .into()
}

// ── the panel itself ────────────────────────────────────────────────────────────────────

fn main<'a>(q: &'a Quick, ctx: &Ctx) -> Element<'a, Message> {
    column![sliders(q, ctx), hr(), notification_list(q)]
        .spacing(14)
        .height(Length::Fill)
        .into()
}

fn notification_list<'a>(q: &'a Quick) -> Element<'a, Message> {
    let mut items: Vec<&notifications::Notification> = q.notes.list.iter().collect();
    items.sort_by_key(|n| std::cmp::Reverse(n.time));
    let mut head = Row::new().align_y(Alignment::Center).spacing(8);
    head = head.push(label("notifications"));
    if !items.is_empty() {
        head = head.push(badge(items.len().to_string(), Ink::Text));
    }
    head = head.push(Space::new().width(Length::Fill));
    if !items.is_empty() {
        head = head.push(InkButton::new("clear all").flat().on_press(Message::ClearAll));
    }
    let list: Element<'a, Message> = if items.is_empty() {
        body(if q.notes.silent {
            "Do not disturb is on. Whatever arrives waits here."
        } else {
            "Nothing new. The computer hums quietly."
        })
        .ink(Ink::Rose)
        .wrap()
        .width(Length::Fill)
        .into()
    } else {
        scroll(
            by_id(items.into_iter().map(|n| (n.id, card(q, n))))
                .spacing(10)
                .width(Length::Fill)
                .padding(Padding {
                    right: 10.,
                    ..Padding::ZERO
                }),
        )
        .height(Length::Fill)
        .into()
    };
    column![head, list].spacing(14).height(Length::Fill).into()
}

/// One notification: a hairline box with the app and how long ago, the summary and the body,
/// then its actions and dismiss. Low urgency is dashed, critical is love. Click runs the
/// default action; right or middle click dismisses.
fn card<'a>(q: &Quick, n: &'a notifications::Notification) -> Element<'a, Message> {
    let critical = n.urgency == notifications::Urgency::Critical;
    let low = n.urgency == notifications::Urgency::Low && !critical;
    let mut c = Column::new().spacing(4).width(Length::Fill);
    let app = if n.app_name.is_empty() {
        "notification".to_owned()
    } else {
        n.app_name.to_lowercase()
    };
    c = c.push(row![
        text(Role::Body, app)
            .ink(if critical { Ink::Love } else { Ink::Foam })
            .truncate()
            .width(Length::Fill),
        caption(age(n.time, q.now_ms)).ink(Ink::Muted),
    ]);
    // sender: message, or whichever of the two there is
    let summary = plain(&n.summary);
    let body_text = plain(&n.body);
    let is_path = body_text.starts_with(['~', '/']) && !body_text.contains(char::is_whitespace);
    let body_ink = if is_path { Ink::Iris } else { Ink::Text };
    let line = match (summary.is_empty(), body_text.is_empty()) {
        (true, true) => None,
        (true, false) => Some(vec![seg(clip_body(&body_text, NOTE_COLS, 0), body_ink)]),
        (false, true) => Some(vec![seg(summary, Ink::Text)]),
        (false, false) => {
            // where the summary ends on its last line, should it take more than one
            let taken = (haiiro_iced::text::cells(&summary) + 2) % NOTE_COLS;
            Some(vec![
                seg(summary, Ink::Pine),
                seg(": ", Ink::Text),
                seg(clip_body(&body_text, NOTE_COLS, taken), body_ink),
            ])
        }
    };
    if let Some(line) = line {
        c = c.push(rich(line));
    }
    // the buttons only when there are actions; "dismiss" comes with them, unless one of them
    // already says it (a calendar reminder's own)
    let actions: Vec<&notifications::Action> =
        n.actions.iter().filter(|a| a.identifier != "default").collect();
    if !actions.is_empty() {
        let mut buttons = Row::new().spacing(8);
        let mut dismisses = false;
        for (i, a) in actions.iter().enumerate() {
            let label = if a.text.is_empty() { &a.identifier } else { &a.text }.to_lowercase();
            let dismiss = label == "dismiss";
            dismisses |= dismiss;
            let press = if dismiss {
                Message::NoteDismiss
            } else {
                Message::NoteInvoke
            };
            let no = refuses(&label);
            let b = InkButton::new(label).on_press(press(n.id, a.identifier.clone()));
            buttons = buttons.push(match i {
                _ if dismiss => b.ink(Ink::Muted),
                _ if no => b.love(),
                0 => b.gold(),
                _ => b.flat(),
            });
        }
        if !dismisses {
            buttons = buttons.push(
                InkButton::new("dismiss")
                    .ink(Ink::Muted)
                    .on_press(Message::NoteDiscard(n.id)),
            );
        }
        c = c.push(buttons.wrap());
    }
    let boxed = deco(c).width(Length::Fill).padding(10.).under(move |r, b| {
        if critical {
            draw::outline(r, b, 1., Ink::Love);
        } else if low {
            draw::dashed(r, b, 1., 2., Ink::InkHairline.color());
        } else {
            draw::outline(r, b, 1., Ink::InkHairline);
        }
    });
    mouse_area(haiiro_iced::card(n.id, boxed).on_press(Message::NoteClick(n.id)))
        .on_right_press(Message::NoteDiscard(n.id))
        .on_middle_press(Message::NoteDiscard(n.id))
        .into()
}

// ── tabs ────────────────────────────────────────────────────────────────────────────────

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn tabs<'a>(q: &'a Quick, ctx: &'a Ctx) -> Element<'a, Message> {
    let mut head = Row::new().spacing(24).align_y(Alignment::Center);
    for t in super::Tab::ALL {
        let current = q.tab == t;
        let words = if current {
            format!("[{}]", t.name())
        } else {
            t.name().to_owned()
        };
        head = head.push(
            press(text(Role::Body, words).ink(if current { Ink::Pine } else { Ink::Muted }))
                .on_press(Message::Tab(t))
                .focusable(false),
        );
    }
    head = head.push(Space::new().width(Length::Fill));
    match q.tab {
        super::Tab::Calendar => {
            let this_month = q.cal == (q.now.year, q.now.month);
            head = head
                .push(InkButton::new("‹").flat().on_press(Message::CalShift(-1)))
                .push(
                    press(
                        caption(format!("{} {}", MONTHS[q.cal.1 as usize % 12], q.cal.0))
                            .ink(if this_month { Ink::Muted } else { Ink::Text }),
                    )
                    .on_press(Message::CalReset)
                    .focusable(false),
                )
                .push(InkButton::new("›").flat().on_press(Message::CalShift(1)));
        }
        super::Tab::Todo => {
            let left = q.todo.iter().filter(|t| !t.done).count();
            head = head.push(caption(format!("{left} left")).ink(Ink::Muted));
        }
        super::Tab::Timer => {}
    }
    let content: Element<'a, Message> = match q.tab {
        super::Tab::Calendar => calendar(q),
        super::Tab::Todo => todo_tab(q),
        super::Tab::Timer => timer_tab(q, ctx),
    };
    column![
        hr(),
        head,
        container(content)
            .height(
                if q.tab == super::Tab::Timer && q.timer_mode == super::ALARM_MODE {
                    super::alarm::BODY
                } else {
                    TAB_BODY
                }
            )
            .width(Length::Fill)
    ]
    .spacing(8)
    .into()
}

fn calendar<'a>(q: &Quick) -> Element<'a, Message> {
    let (year, month) = q.cal;
    let cells = crate::panels::bar::fmt::month_grid(year, month);
    let today = (q.now.year, q.now.month) == (year, month);
    let days: Vec<(String, haiiro_iced::Day)> = cells
        .into_iter()
        .enumerate()
        .map(|(i, (d, this))| {
            // the month ends with its last day: what is left of that week stays blank
            if !this && i >= 7 {
                return (String::new(), haiiro_iced::Day::Other);
            }
            let kind = if !this {
                haiiro_iced::Day::Other
            } else if today && d == q.now.day {
                haiiro_iced::Day::Today
            } else if q.asked_day == Some((year, month, d)) {
                // where a reminder's "open" pointed
                haiiro_iced::Day::Event
            } else {
                haiiro_iced::Day::Plain
            };
            (d.to_string(), kind)
        })
        .collect();
    haiiro_iced::shell::calendar(["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"], days)
}

fn todo_tab<'a>(q: &'a Quick) -> Element<'a, Message> {
    let input = TextInput::new(&q.todo_input)
        .id(super::TODO_FIELD)
        .prompt("todo", "add")
        .on_input(Message::TodoInput)
        .on_submit(Message::TodoAdd);
    let rows: Vec<Element<'a, Message>> = todo::ordered(&q.todo)
        .into_iter()
        .map(|(i, t)| {
            let done = t.done;
            row![
                press(
                    row![
                        text(Role::Body, if done { "[x]" } else { "[ ]" }).ink(if done {
                            Ink::Muted
                        } else {
                            Ink::Gold
                        }),
                        text(Role::Body, t.content.clone())
                            .ink(if done { Ink::Muted } else { Ink::Text })
                            .truncate()
                            .width(Length::Fill),
                    ]
                    .spacing(8),
                )
                .width(Length::Fill)
                .on_press(Message::TodoToggle(i)),
                InkButton::new("del")
                    .ink(Ink::Love)
                    .flat()
                    .on_press(Message::TodoDelete(i)),
            ]
            .align_y(Alignment::Center)
            .into()
        })
        .collect();
    let list: Element<'a, Message> = if rows.is_empty() {
        body("Nothing to do. You could rest, for once.")
            .ink(Ink::Rose)
            .wrap()
            .width(Length::Fill)
            .into()
    } else {
        scroll(Column::with_children(rows).width(Length::Fill).padding(Padding {
            right: 10.,
            ..Padding::ZERO
        }))
        .height(Length::Fill)
        .into()
    };
    column![input, list].spacing(4).height(Length::Fill).into()
}

fn timer_modes<'a>(q: &Quick) -> Element<'a, Message> {
    segmented(
        ["pomodoro", "stopwatch", "countdown", "alarm"],
        q.timer_mode,
        Message::TimerMode,
    )
}

fn timer_tab<'a>(q: &'a Quick, ctx: &'a Ctx) -> Element<'a, Message> {
    if q.timer_mode == super::ALARM_MODE {
        return column![timer_modes(q), q.alarms.view(q.now_ms).map(Message::Alarm),]
            .spacing(12)
            .height(Length::Fill)
            .into();
    }
    let t = &q.timers;
    let cfg = &ctx.config.time.pomodoro;
    let (running, time, sub) = match q.timer_mode {
        0 => (
            t.pomodoro.running,
            timer::format_seconds(t.pomodoro.left),
            format!(
                "{} · cycle {} of {}",
                t.pomodoro.phase(cfg),
                t.pomodoro.cycle + 1,
                cfg.cycles_before_long_break
            ),
        ),
        1 => (
            t.stopwatch.running,
            timer::stopwatch_text(t.stopwatch.time),
            match t.stopwatch.laps.last() {
                Some(last) => format!(
                    "{} laps, last {}",
                    t.stopwatch.laps.len(),
                    timer::stopwatch_text(*last)
                ),
                None => "no laps".into(),
            },
        ),
        _ => (
            t.countdown.running,
            timer::format_seconds(t.countdown.left),
            "add minutes, then start".into(),
        ),
    };
    let mut buttons = Row::new().spacing(12);
    buttons = buttons.push(
        InkButton::new(if running { "pause" } else { "start" })
            .gold()
            .on_press(Message::TimerToggle),
    );
    if q.timer_mode == 1 {
        buttons = buttons.push(
            InkButton::new("lap")
                .pine()
                .disabled(!t.stopwatch.running)
                .on_press(Message::TimerLap),
        );
    }
    if q.timer_mode == 2 {
        buttons = buttons
            .push(InkButton::new("+1m").pine().on_press(Message::TimerAdd(1)))
            .push(InkButton::new("+5m").pine().on_press(Message::TimerAdd(5)));
    }
    buttons = buttons.push(InkButton::new("reset").muted().on_press(Message::TimerReset));
    column![
        timer_modes(q),
        text(Role::Nav, time).ink(if running { Ink::Text } else { Ink::Subtle }),
        caption(sub).ink(Ink::Muted),
        Space::new().height(Length::Fill),
        buttons,
    ]
    .spacing(12)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use haiiro_iced::testing::{Ui, finger, press_stays};
    use iced::{Event, Point, mouse};

    use super::*;

    fn quick(ids: &[u32]) -> Quick {
        let list = ids
            .iter()
            .map(|id| notifications::Notification {
                id: *id,
                app_name: format!("app{id}"),
                summary: format!("note {id}"),
                time: i64::from(*id) * 1000,
                actions: vec![notifications::Action {
                    identifier: "open".into(),
                    text: "open".into(),
                }],
                ..Default::default()
            })
            .collect();
        Quick {
            notes: std::sync::Arc::new(notifications::State {
                list,
                ..Default::default()
            }),
            ..Quick::default()
        }
    }

    /// Devices, programs and profiles come and go while a button or a slider is held down.
    #[test]
    fn a_held_button_stays_with_its_line_in_the_lists() {
        use crate::services::{audio, bluetooth};
        let ctx = Ctx::new(Default::default());
        let with = |ids: &[u32]| {
            let mut q = quick(&[]);
            let device = |i: &u32| bluetooth::Device {
                path: format!("/d/{i}"),
                name: format!("device {i}"),
                paired: true,
                ..Default::default()
            };
            q.bt = std::sync::Arc::new(bluetooth::State {
                devices: ids.iter().map(device).collect(),
                ..Default::default()
            });
            let stream = |i: &u32| audio::Stream {
                index: *i,
                app_name: format!("app {i}"),
                ..Default::default()
            };
            q.audio = std::sync::Arc::new(audio::State {
                sink_inputs: ids.iter().map(stream).collect(),
                ..Default::default()
            });
            q
        };
        let (one, two) = (with(&[2]), with(&[1, 2]));
        for kind in [ListKind::Bluetooth, ListKind::Sink] {
            let list = |q| -> Element<'_, Message> { super::super::lists::view(q, kind, &ctx) };
            // the end of a drag names no program
            let line = |m: &Message| !matches!(m, Message::SlideEnd);
            press_stays(|| list(&one), || list(&two), line);
            press_stays(|| list(&two), || list(&one), line);
        }
    }

    /// One goes and another comes between two frames: the list is as long as before.
    #[test]
    fn a_held_button_stays_with_its_note_when_the_notes_change_places() {
        let (one, two) = (quick(&[1, 2]), quick(&[2, 3]));
        let mut pressed = 0;
        let mut alone = Ui::new(notification_list(&one));
        for y in (0..200).step_by(6) {
            for x in (0..400).step_by(20) {
                let p = Point::new(x as f32, y as f32);
                let cursor = mouse::Cursor::Available(p);
                let mut ui = Ui::new(notification_list(&one));
                // a card is pressed at once, a button when it is let go
                if !ui.send_at(cursor, &[finger(0, 'd', p)]).is_empty() {
                    continue;
                }
                ui.view(notification_list(&two));
                let moved = ui.send_at(cursor, &[finger(0, 'u', p)]);
                let click = [finger(0, 'd', p), finger(0, 'u', p)];
                pressed += alone.send_at(cursor, &click).len();
                // "clear all" is no note's
                assert!(
                    matches!(moved[..], [] | [Message::ClearAll]),
                    "answered {moved:?} at {p}"
                );
            }
        }
        assert!(pressed > 0);
    }

    /// The newest is on top: one that comes in pushes the others down.
    #[test]
    fn a_press_stays_with_its_note_when_another_comes_in() {
        let (one, two) = (quick(&[1]), quick(&[1, 2]));
        let left = mouse::Button::Left;
        let ways = |p| {
            [
                (
                    Event::Mouse(mouse::Event::ButtonPressed(left)),
                    Event::Mouse(mouse::Event::ButtonReleased(left)),
                ),
                (finger(0, 'd', p), finger(0, 'u', p)),
            ]
        };
        // the card, then its button
        let mut said = vec![];
        for p in [Point::new(60., 60.), Point::new(30., 90.)] {
            for (down, up) in ways(p) {
                let cursor = mouse::Cursor::Available(p);
                let mut ui = Ui::new(notification_list(&one));
                let alone = ui.send_at(cursor, &[down.clone(), up.clone()]);
                let mut ui = Ui::new(notification_list(&one));
                let mut pushed = ui.send_at(cursor, &[down]);
                ui.view(notification_list(&two));
                pushed.extend(ui.send_at(cursor, &[up]));
                said.push(format!("{alone:?} {pushed:?}"));
            }
        }
        assert_eq!(
            said,
            [
                "[NoteClick(1)] [NoteClick(1)]",
                "[NoteClick(1)] []",
                "[NoteInvoke(1, \"open\")] []",
                "[NoteInvoke(1, \"open\")] []",
            ]
        );
    }

    /// What the buttons of a list with one note send, clicked all over.
    fn buttons(actions: &[&str]) -> Vec<String> {
        let mut q = quick(&[1]);
        let mut notes = (*q.notes).clone();
        notes.list[0].actions = actions
            .iter()
            .map(|a| notifications::Action {
                identifier: (*a).into(),
                text: (*a).into(),
            })
            .collect();
        q.notes = std::sync::Arc::new(notes);
        let mut sent = std::collections::BTreeSet::new();
        for y in (0..200).step_by(6) {
            for x in (0..400).step_by(10) {
                let p = Point::new(x as f32, y as f32);
                let left = mouse::Button::Left;
                let mut ui = Ui::new(notification_list(&q));
                let said = ui.send_at(
                    mouse::Cursor::Available(p),
                    &[
                        Event::Mouse(mouse::Event::ButtonPressed(left)),
                        Event::Mouse(mouse::Event::ButtonReleased(left)),
                    ],
                );
                sent.extend(
                    said.iter()
                        .filter(|m| {
                            matches!(
                                m,
                                Message::NoteInvoke(..) | Message::NoteDismiss(..) | Message::NoteDiscard(_)
                            )
                        })
                        .map(|m| format!("{m:?}")),
                );
            }
        }
        sent.into_iter().collect()
    }

    #[test]
    fn a_note_with_a_dismiss_of_its_own_shows_no_second_one() {
        assert_eq!(
            buttons(&["snooze", "dismiss"]),
            ["NoteDismiss(1, \"dismiss\")", "NoteInvoke(1, \"snooze\")"]
        );
        assert_eq!(buttons(&["open"]), ["NoteDiscard(1)", "NoteInvoke(1, \"open\")"]);
    }
}
