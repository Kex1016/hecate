//! The dialogs, after the PortalDialogs and PortalControl boards: who asks (iris), for what
//! (gold), a rose line saying what kind of question it is, the choices, and two answers.

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, ListRow, Role, Seg, SettingRow, Toggle, hr, seg};
use iced::advanced::text::{LineHeight, Wrapping};
use iced::widget::image::FilterMethod;
use iced::widget::{Space, column, container, image, rich_text, row, span};
use iced::{Element, Length};

use super::chord::words;
use super::question::{Access, Chooser, Kind, Question, Shortcuts, Wallpaper};
use super::{Message, PREVIEW};
use crate::core::panel::Ctx;
use crate::panels::common;

/// Words that wrap, inside a word too where it is longer than the line: an address or a name a
/// program chose can't run out of the frame.
fn wrapped<'a>(role: Role, segs: impl IntoIterator<Item = Seg>) -> Element<'a, Message> {
    let spans: Vec<_> = segs
        .into_iter()
        .map(|s| span::<(), iced::Font>(s.text).color_maybe(s.ink.map(Ink::color)))
        .collect();
    rich_text(spans)
        .font(haiiro_iced::fonts::MONO)
        .size(role.size())
        .line_height(LineHeight::Absolute(iced::Pixels(role.line_box())))
        .wrapping(Wrapping::WordOrGlyph)
        .width(Length::Fill)
        .into()
}

fn say<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    wrapped(Role::Body, [seg(words.into(), ink)])
}

fn note<'a>(words: impl Into<String>) -> Element<'a, Message> {
    wrapped(Role::Caption, [seg(words.into(), Ink::Subtle)])
}

/// "zen wants to use the camera." with an optional subtle line under it.
fn who<'a>(app: &str, verb: &str, what: &str, sub: &str) -> Element<'a, Message> {
    let line = [
        seg(app.to_owned(), Ink::Iris),
        seg(format!(" {verb} "), Ink::Text),
        seg(what.to_owned(), Ink::Gold),
        seg(".", Ink::Text),
    ];
    let mut c = column![wrapped(Role::Body, line)].spacing(2.);
    if !sub.is_empty() {
        c = c.push(note(sub.to_owned()));
    }
    c.into()
}

fn info<'a>(head: impl Into<String>, rest: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    let line = wrapped(
        Role::Body,
        [
            seg(head.into(), ink),
            seg("  ", Ink::Text),
            seg(rest.into(), Ink::Subtle),
        ],
    );
    haiiro_iced::deco(container(line).padding([4., 12.]).width(Length::Fill))
        .under(move |r, b| {
            haiiro_iced::draw::rect(r, b, Ink::Surface.color());
            haiiro_iced::draw::rect(r, iced::Rectangle { width: 3., ..b }, ink.color());
        })
        .into()
}

fn on_off<'a>(on: bool, f: impl Fn(bool) -> Message + 'a) -> Element<'a, Message> {
    Toggle::new(on).words("on", "off").on_toggle(f).into()
}

fn buttons<'a>(yes: InkButton<'a, Message>, no: InkButton<'a, Message>, busy: bool) -> Element<'a, Message> {
    let (yes, no) = if busy {
        (yes.disabled(true), no.disabled(true))
    } else {
        (yes, no)
    };
    row![yes, no].spacing(8.).into()
}

/// The body that scrolls and what stays under it, and how wide the dialog is.
pub(super) struct Parts<'a> {
    pub width: f32,
    pub body: Element<'a, Message>,
    pub answers: Element<'a, Message>,
    pub hints: Vec<(String, String)>,
}

pub(super) fn keys(hints: &[(&str, &str)]) -> Vec<(String, String)> {
    hints
        .iter()
        .map(|(k, d)| ((*k).to_owned(), (*d).to_owned()))
        .collect()
}

/// A list that scrolls in a dialog of its own once it is as tall as `tallest`.
fn capped<'a>(list: impl Into<Element<'a, Message>>, id: &'static str, tallest: f32) -> Element<'a, Message> {
    container(
        haiiro_iced::scroll(list)
            .id(iced::widget::Id::new(id))
            .height(Length::Shrink),
    )
    .max_height(tallest)
    .into()
}

pub fn dialog<'a>(q: &'a Question, ctx: &'a Ctx, busy: bool, asked: u64, seen: bool) -> Element<'a, Message> {
    // Who it really is, first: the name in the words below is the program's own choice.
    let mut top = column![];
    let id = q.app.true_id();
    if !id.is_empty() {
        top = top.push(note(format!("app id {id}")));
    }
    let tallest = list_max(crate::panels::session::screen(ctx).1);
    let parts = match &q.kind {
        Kind::Access(a) => access(q, a),
        Kind::Chooser(c) => chooser(q, c, tallest),
        Kind::Shortcuts(s) => shortcuts(q, s),
        Kind::Background(b) => {
            let body = column![
                say("A program is still running with no window.", Ink::Rose),
                who(
                    &q.app.name,
                    "closed its last window and",
                    "keeps running",
                    &b.comment.to_lowercase()
                ),
                hr(),
                SettingRow::new(format!("remember for {}", q.app.name))
                    .first()
                    .description(if b.remember {
                        "the portal keeps this answer"
                    } else {
                        "only this time: asked again next time"
                    })
                    .control(on_off(b.remember, Message::Remember)),
            ]
            .spacing(12.);
            Parts {
                width: 600.,
                body: body.into(),
                answers: buttons(
                    InkButton::new("let it run").gold().on_press(Message::Yes),
                    InkButton::new("close it").love().on_press(Message::No),
                    busy,
                ),
                hints: keys(&[("y", "let it run"), ("n", "close it"), ("r", "remember")]),
            }
        }
        Kind::Wallpaper(w) => wallpaper(q, w, ctx, busy),
        Kind::Remote(r) => super::remote::remote(q, r),
        Kind::Capture(c) => super::remote::capture(q, c),
    };
    Frame::new()
        .label(q.title())
        .gold()
        .width(parts.width)
        .padding(0.)
        .push(common::asking(
            top.push(parts.body),
            parts.answers,
            parts.hints,
            super::MIDDLE,
            asked,
            seen,
            Message::Seen,
        ))
        .into()
}

/// The height a list in a dialog gets on a screen `screen` units high: three rows at least.
fn list_max(screen: f32) -> f32 {
    (screen - 330.).max(3. * 28.)
}

fn access<'a>(q: &'a Question, a: &'a Access) -> Parts<'a> {
    let mut body = column![say("A program asks for something only you can give.", Ink::Rose)].spacing(12.);
    let asks = [
        seg(q.app.name.clone(), Ink::Iris),
        seg(" asks: ", Ink::Text),
        seg(a.title.clone(), Ink::Gold),
    ];
    let mut what = column![wrapped(Role::Body, asks)].spacing(2.);
    if !a.subtitle.is_empty() {
        what = what.push(note(a.subtitle.clone()));
    }
    if !a.body.is_empty() {
        what = what.push(say(a.body.clone(), Ink::Muted));
    }
    body = body.push(what);
    if !a.choices.is_empty() {
        body = body.push(hr());
        for (i, c) in a.choices.iter().enumerate() {
            let control: Element<'a, Message> = if c.options.is_empty() {
                on_off(c.value == "true", move |on| Message::Choice(i, on.to_string()))
            } else {
                let selected = c.options.iter().position(|(id, _)| *id == c.value).unwrap_or(0);
                let ids: Vec<String> = c.options.iter().map(|(id, _)| id.clone()).collect();
                haiiro_iced::segmented(
                    c.options.iter().map(|(_, l)| l.to_lowercase()),
                    selected,
                    move |n| Message::Choice(i, ids.get(n).cloned().unwrap_or_default()),
                )
            };
            body = body.push(SettingRow::new(c.label.to_lowercase()).first().control(control));
        }
    }
    Parts {
        width: 600.,
        body: body.into(),
        answers: buttons(
            InkButton::new(a.grant.clone()).gold().on_press(Message::Yes),
            InkButton::new(a.deny.clone()).love().on_press(Message::No),
            false,
        ),
        hints: keys(&[("y", &a.grant), ("n", &a.deny)]),
    }
}

fn chooser<'a>(q: &'a Question, c: &'a Chooser, tallest: f32) -> Parts<'a> {
    let kind = c
        .filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .filter(|e| e.len() <= 8)
        .unwrap_or_else(|| c.content_type.clone());
    // an address says its site first: the long part after or before it is the program's to choose
    let (what, address) = if !c.filename.is_empty() {
        (&c.filename, "")
    } else {
        (&c.link, c.uri.as_str())
    };
    let line = [
        seg(what.clone(), Ink::Iris),
        seg(format!("  {}", c.content_type), Ink::Subtle),
        seg(format!(" · {} asks", q.app.name), Ink::Subtle),
    ];
    let mut thing = column![wrapped(Role::Body, line)].spacing(2.);
    if !address.is_empty() {
        thing = thing.push(note(address));
        if c.unsure {
            thing = thing.push(note(
                "This address can't be read, so it isn't sure where it goes.",
            ));
        }
    }
    let mut body = column![say("Which program should open this?", Ink::Rose), thing].spacing(12.);
    if c.apps.is_empty() {
        body = body.push(say("No installed program says it opens this.", Ink::Muted));
    } else {
        let rows = c.apps.iter().enumerate().map(|(i, app)| {
            let meta = if app.default {
                "the default".to_owned()
            } else if app.last {
                format!("used last for {kind}")
            } else {
                String::new()
            };
            let mut label = app.name.to_lowercase();
            if !app.comment.is_empty() {
                label = format!("{label}  {}", app.comment.to_lowercase());
            }
            let mut r = ListRow::new(label)
                .leading(haiiro_iced::label(format!("{}", i + 1)).ink(Ink::Muted))
                .selected(i == c.cursor)
                .on_press(Message::Pick(i));
            if !meta.is_empty() {
                r = r.meta(meta);
            }
            r.into()
        });
        body = body.push(capped(haiiro_iced::list(rows), super::LIST, tallest));
    }
    body = body.push(hr()).push(
        SettingRow::new(format!("always use this for {kind}"))
            .first()
            .description("kept in ~/.config/hecate-mimeapps.list; the Nix defaults stay as they are")
            .control(on_off(c.always, Message::Always)),
    );
    let answers = row![
        InkButton::new("open")
            .gold()
            .disabled(c.apps.is_empty())
            .on_press(Message::Yes),
        Space::new().width(8.),
        InkButton::new("cancel").muted().on_press(Message::Cancel),
    ];
    Parts {
        width: 660.,
        body: body.into(),
        answers: answers.into(),
        hints: keys(&[
            ("j k", "row"),
            ("1-9", "pick"),
            ("a", "always"),
            ("enter", "open"),
            ("esc", "cancel"),
        ]),
    }
}

fn cell<'a>(e: impl Into<Element<'a, Message>>, width: f32) -> Element<'a, Message> {
    container(e).width(width).into()
}

fn shortcuts<'a>(q: &'a Question, s: &'a Shortcuts) -> Parts<'a> {
    let n = s.rows.len();
    let mut body = column![].spacing(12.);
    if s.configure {
        body = body.push(say(
            "Change the keys this program gets while it is in the background.",
            Ink::Rose,
        ));
    } else {
        body = body
            .push(say(
                "A program wants keys that work while it is in the background.",
                Ink::Rose,
            ))
            .push(who(
                &q.app.name,
                "asks for",
                &format!("{n} global shortcut{}", if n == 1 { "" } else { "s" }),
                "",
            ));
    }
    let head = row![
        cell(haiiro_iced::label("WHAT").ink(Ink::Subtle), 220.),
        cell(haiiro_iced::label("IT ASKS FOR").ink(Ink::Subtle), 140.),
        cell(haiiro_iced::label("YOU GIVE").ink(Ink::Subtle), 160.),
    ]
    .spacing(8.);
    let mut table = column![].spacing(2.);
    for (i, r) in s.rows.iter().enumerate() {
        let here = i == s.cursor;
        let listening = here && s.listening;
        let given: Element<'a, Message> = if listening {
            haiiro_iced::body("press a chord…").ink(Ink::Gold).into()
        } else if r.key.is_empty() {
            haiiro_iced::body("none").ink(Ink::Subtle).into()
        } else {
            haiiro_iced::body(words(&r.key)).ink(Ink::Text).into()
        };
        let given = haiiro_iced::deco(container(given).padding([0., 8.])).under(move |rd, b| {
            let ink = if listening { Ink::Gold } else { Ink::InkHairline };
            haiiro_iced::draw::outline(rd, b, 1., ink.color());
        });
        let (state, ink) = if !r.error.is_empty() {
            ("taken", Ink::Love)
        } else if r.key.is_empty() {
            ("left unbound", Ink::Subtle)
        } else if r.changed {
            ("yours now", Ink::Gold)
        } else {
            ("free", Ink::Foam)
        };
        let desc = if r.description.is_empty() {
            super::question::cut(&r.id, 160)
        } else {
            r.description.to_lowercase()
        };
        let line = row![
            cell(
                say(desc, if r.key.is_empty() { Ink::Subtle } else { Ink::Text }),
                220.
            ),
            cell(say(words(&r.asked), Ink::Subtle), 140.),
            cell(haiiro_iced::press(given).on_press(Message::Listen(i)), 160.),
            container(haiiro_iced::body(state).ink(ink)).align_right(Length::Fill),
        ]
        .spacing(8.)
        .align_y(iced::Alignment::Center);
        let line = haiiro_iced::press(container(line).padding([3., 8.]).width(Length::Fill))
            .on_press(Message::Row(i));
        let line: Element<'a, Message> = if here {
            haiiro_iced::deco(line)
                .under(|rd, b| haiiro_iced::draw::rect(rd, b, Ink::Overlay.color()))
                .into()
        } else {
            line.into()
        };
        table = table.push(line);
    }
    // no scroll of their own: a yes binds every row, so the end of the body waits for them all
    body = body.push(column![head, table].spacing(2.));
    if let Some(r) = s.rows.get(s.cursor).filter(|r| !r.error.is_empty()) {
        body = body.push(info(
            r.error.clone(),
            "press another chord in the field",
            Ink::Love,
        ));
    }
    let bound = s.bound();
    let bind = if s.configure {
        format!("keep {bound}")
    } else {
        format!("bind {bound}")
    };
    let answers = row![
        InkButton::new(bind).gold().on_press(Message::Yes),
        InkButton::new(if s.configure {
            "drop them all"
        } else {
            "none of them"
        })
        .love()
        .on_press(Message::No),
        container(note("change them later in Settings › shortcuts")).align_right(Length::Fill),
    ]
    .spacing(8.)
    .align_y(iced::Alignment::Center);
    Parts {
        width: 700.,
        body: body.into(),
        answers: answers.into(),
        hints: keys(&[
            ("j k", "row"),
            ("enter", "then press the chord"),
            ("del", "leave unbound"),
            ("y", "bind"),
            ("n", "none"),
        ]),
    }
}

fn wallpaper<'a>(q: &'a Question, w: &'a Wallpaper, ctx: &'a Ctx, busy: bool) -> Parts<'a> {
    // the picture as it is stands in until the dithered one is there
    let dithered = w.dithered.as_ref().and_then(Option::as_ref).filter(|_| w.dither);
    let plain = w.plain.as_ref().and_then(Option::as_ref);
    let shown = dithered
        .map(|h| (h, FilterMethod::Nearest))
        .or_else(|| plain.map(|h| (h, FilterMethod::Linear)));
    let picture: Element<'a, Message> = match shown {
        Some((h, filter)) => image(h.clone())
            .width(PREVIEW.0)
            .height(PREVIEW.1)
            .content_fit(iced::ContentFit::Cover)
            .filter_method(filter)
            .into(),
        None => container(note(if w.unreadable() {
            "can't show this picture"
        } else {
            ""
        }))
        .width(PREVIEW.0)
        .height(PREVIEW.1)
        .padding(8.)
        .into(),
    };
    let picture = haiiro_iced::deco(container(picture).padding(1.))
        .under(|r, b| haiiro_iced::draw::outline(r, b, 1., Ink::InkHairline.color()));
    let mut places: Vec<String> = vec!["every screen".into()];
    places.extend(w.outputs.iter().cloned());
    let side = column![
        who(
            &q.app.name,
            "wants to set",
            &w.name,
            if w.dither {
                "shown dithered to haiiro, as it would be"
            } else {
                "shown as it is"
            },
        ),
        SettingRow::new("where")
            .first()
            .control(haiiro_iced::segmented(places, w.place, Message::Place)),
        SettingRow::new("dither to haiiro").control(on_off(w.dither, Message::Dither)),
    ]
    .spacing(8.)
    .width(Length::Fill);
    let mut body = column![
        say("A program wants to change your background.", Ink::Rose),
        row![picture, side].spacing(14.),
    ]
    .spacing(12.);
    if ctx.config.background.mode != "wallpaper" {
        body = body.push(info(
            "your background is the blobs",
            "this switches it to wallpaper mode",
            Ink::Iris,
        ));
    } else if ctx.config.background.source != "folder" {
        body = body.push(info(
            "your wallpaper comes from an album",
            "this sets one picture instead",
            Ink::Iris,
        ));
    }
    if w.set_on == "both" {
        body = body.push(note("The lock screen keeps the blobs; only the desktop changes."));
    }
    if !w.error.is_empty() {
        body = body.push(info("couldn't set it", w.error.clone(), Ink::Love));
    }
    Parts {
        width: 660.,
        body: body.into(),
        answers: buttons(
            InkButton::new(if busy { "setting…" } else { "set it" })
                .gold()
                .disabled(w.unreadable())
                .on_press(Message::Yes),
            InkButton::new("keep mine").muted().on_press(Message::No),
            busy,
        ),
        hints: keys(&[
            ("y", "set it"),
            ("n", "keep mine"),
            ("s", "screen"),
            ("d", "dither"),
        ]),
    }
}
