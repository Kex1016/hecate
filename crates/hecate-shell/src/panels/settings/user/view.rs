//! Drawing Settings › you, after the You and YouStates boards.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{
    Dith, Frame, Ink, InkButton, TextInput, caption, deco, dith, draw, pixel, rich, seg, spin, text,
};
use iced::widget::image::{self, Handle};
use iced::widget::{Column, Space, column, container, mouse_area, row};
use iced::{Alignment, Element, Length, Rectangle};

use super::super::region::facts::Os;
use super::super::source::Mark;
use super::super::view::PAGE_CURSOR;
use super::super::{PAGE_SCROLL, Settings, Zone};
use super::fingers::{self, Reader};
use super::parts::{Line, heading, value};
use super::passwd::Refused;
use super::{
    AGAIN_ID, CropForm, Field, Form, LearnForm, Msg, NAME_ID, NAME_LEN, Open, PREVIEWS, PasswordForm, Row,
    State,
};

/// The large picture, inside its frame.
pub const FACE: u32 = 92;
/// The small one of the previews.
pub const FACE_SMALL: u32 = 36;

/// The box of the name.
const NAME_WIDTH: f32 = 200.;

/// The fingerprint of the board, 16 pixels square.
const PRINT: [&str; 12] = [
    "    ########    ",
    "   #        #   ",
    "  #  ######  #  ",
    "  # #      # #  ",
    "  # # #### # #  ",
    "  # # #  # # #  ",
    "  # # #  # # #  ",
    "  # # # ## # #  ",
    "  # # #    # #  ",
    "  # # ######  # ",
    "  # #           ",
    "  # ##########  ",
];

pub fn page<'a>(p: &'a State, s: &'a Settings) -> Element<'a, Msg> {
    let on = s.zone == Zone::Page;
    let left = Column::new()
        .push(head(p, s, on))
        .push(rows(p, s, on))
        .width(Length::FillPortion(11));
    let right = Column::new()
        .push(heading("where it shows", "", true))
        .push(shows(p, s))
        .width(Length::FillPortion(10));
    haiiro_iced::scroll(crate::panels::common::sides(
        vec![(left.into(), 11), (right.into(), 10)],
        36.,
    ))
    .id(PAGE_SCROLL)
    .height(Length::Fill)
    .into()
}

/// A picture in its two-pixel frame, or the pine ground there is without one.
fn face<'a>(img: Option<&Handle>, side: f32) -> Element<'a, Msg> {
    let inner: Element<'a, Msg> = match img {
        Some(h) => pixels(h, side, side),
        None => dith(Dith::Pine).size(side, side).into(),
    };
    deco(inner)
        .padding(2.)
        .under(|r, b| draw::outline(r, b, 2., Ink::Text))
        .into()
}

fn pixels<'a>(h: &Handle, w: f32, height: f32) -> Element<'a, Msg> {
    image::Image::new(h.clone())
        .width(w)
        .height(height)
        .filter_method(image::FilterMethod::Nearest)
        .into()
}

fn head<'a>(p: &'a State, s: &'a Settings, on: bool) -> Element<'a, Msg> {
    let selected = on && p.row == Row::Picture;
    let nix = p.seen.face.as_ref().is_some_and(|f| f.nix);
    let mut buttons = row![].spacing(8.).align_y(Alignment::Center);
    if nix {
        buttons = buttons.push(value("from your Nix config", Ink::Subtle, Some(Mark::NixOnly)));
    } else {
        buttons = buttons.push(
            InkButton::new("choose a picture c")
                .ink(Ink::HighlightHigh)
                .on_press(Msg::Open(Open::Picture)),
        );
        if p.seen.face.is_some() {
            buttons = buttons.push(
                InkButton::new("remove it r")
                    .ink(Ink::HighlightHigh)
                    .on_press(Msg::Open(Open::RemovePicture)),
            );
        }
    }
    let who = column![
        text(Role::Body, p.shown_name(s)).size(32.),
        text(Role::Body, format!("{}@{}", p.seen.name, p.seen.host)).ink(Ink::Subtle),
        Space::new().height(2.),
        buttons,
    ]
    .spacing(6.);
    let marker = text(Role::Body, if selected { "»" } else { "" })
        .ink(Ink::Rose)
        .width(CH);
    let picture = face(p.seen.faces.as_ref().map(|f| &f.big), FACE as f32);
    let line = deco(row![picture, who].spacing(20.).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding([8., 8.])
        .under(move |r, b| {
            if selected {
                draw::rect(r, b, Ink::Overlay);
            }
        });
    let picture_row = mouse_area(row![marker, line]).on_press(Msg::Row(Row::Picture));
    // the id the page scrolls to when the keys are on this row
    let picture_row: Element<'a, Msg> = if selected {
        container(picture_row).id(PAGE_CURSOR).into()
    } else {
        picture_row.into()
    };
    let mut col = Column::new().push(picture_row);
    match &p.form {
        Form::Crop(f) => col = col.push(open(crop(f))),
        Form::Remove { busy } => {
            col = col.push(open(ask(
                "Take the picture away? The file ~/.face is deleted.",
                "remove it enter",
                "keep it esc",
                *busy,
            )));
        }
        _ => {}
    }
    push_said(col, p, Row::Picture).into()
}

/// Where a form sits: under its row, in line with the row's words.
fn open<'a>(form: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(form)
        .padding(iced::Padding {
            top: 8.,
            right: 8.,
            bottom: 12.,
            left: CH + 8.,
        })
        .width(Length::Fill)
        .into()
}

/// What the last thing done under `row` came to.
fn push_said<'a>(col: Column<'a, Msg>, p: &'a State, row: Row) -> Column<'a, Msg> {
    match &p.said {
        Some((words, ink)) if p.row == row => {
            let glyph = if *ink == Ink::Foam { "✓ " } else { "" };
            col.push(open(band(*ink, vec![seg(format!("{glyph}{words}"), *ink)])))
        }
        _ => col,
    }
}

/// One line on overlay with a bar of its ink.
fn band<'a>(ink: Ink, words: Vec<haiiro_iced::Seg>) -> Element<'a, Msg> {
    deco(rich(words))
        .width(Length::Fill)
        .padding([6., 12.])
        .under(move |r, b| {
            draw::rect(r, b, Ink::Overlay);
            draw::rect(r, Rectangle { width: 3., ..b }, ink);
        })
        .into()
}

fn button<'a>(label: &str, m: Msg) -> InkButton<'a, Msg> {
    InkButton::new(label).ink(Ink::HighlightHigh).on_press(m)
}

/// A yes or no in place, love because it takes something away.
fn ask<'a>(words: &str, yes: &str, no: &str, busy: bool) -> Element<'a, Msg> {
    Frame::new()
        .love()
        .gap(10.)
        .width(Length::Fill)
        .push(text(Role::Body, words).wrap().width(Length::Fill))
        .push(
            row![
                InkButton::new(yes).love().disabled(busy).on_press(Msg::Submit),
                button(no, Msg::Cancel).disabled(busy),
            ]
            .spacing(8.),
        )
        .into()
}

fn rows<'a>(p: &'a State, s: &'a Settings, on: bool) -> Column<'a, Msg> {
    let at = |r: Row| on && p.row == r;
    let cakeos = p.seen.os == Os::CakeOs;
    let nix = (p.seen.os != Os::Other).then_some(Mark::NixOnly);

    let editing = match &p.form {
        Form::Name(t) => Some(t.as_str()),
        _ => None,
    };
    let field: Element<'a, Msg> = match editing {
        Some(name) => TextInput::new(name)
            .boxed()
            .id(NAME_ID)
            .max_len(NAME_LEN)
            .placeholder(p.seen.name.clone())
            .on_input(Msg::NameInput)
            .width(NAME_WIDTH)
            .into(),
        None => mouse_area(
            deco(text(Role::Body, p.shown_name(s)))
                .width(NAME_WIDTH)
                .padding([6., 8.])
                .under(|r, b| {
                    draw::rect(r, b, Ink::Base);
                    draw::outline(r, b, 1., Ink::HighlightHigh);
                }),
        )
        .on_press(Msg::Open(Open::Name))
        .into(),
    };
    let mut col = Column::new()
        .push(
            Line::new("name", field)
                .desc("what the shell calls you")
                .selected(at(Row::Name))
                .on_press(Msg::Row(Row::Name)),
        )
        .push(
            Line::new("user name", value(p.seen.name.clone(), Ink::Text, nix))
                .desc("never changes here")
                .option(match p.seen.os {
                    Os::CakeOs => Some("cakeos.primaryUser".to_owned()),
                    Os::NixOs => Some(format!("users.users.{}", p.seen.name)),
                    Os::Other => None,
                })
                .selected(at(Row::UserName))
                .on_press(Msg::Row(Row::UserName)),
        )
        .push(heading("getting in", "", false));

    let age = p.seen.age.map(|a| a.words()).unwrap_or_default();
    col = col.push(
        Line::new(
            "password",
            row![
                text(Role::Body, age).ink(Ink::Subtle),
                button("change it p", Msg::Open(Open::Password)).disabled(p.seen.program.is_none()),
            ]
            .spacing(16.)
            .align_y(Alignment::Center),
        )
        .first()
        .selected(at(Row::Password))
        .on_press(Msg::Row(Row::Password)),
    );
    if let Form::Password(f) = &p.form {
        col = col.push(open(password(f)));
    }
    col = push_said(col, p, Row::Password);

    col = col.push(finger_line(p, at(Row::Fingers)));
    match &p.form {
        Form::Learn(f) => col = col.push(open(learn(f))),
        Form::Forget { at, busy } => {
            let name = p.saved().get(*at).map_or("", |f| fingers::name(f));
            let which: Element<'a, Msg> = if p.saved().len() > 1 {
                spin(name, 14, Msg::Turn)
            } else {
                text(Role::Body, name.to_owned()).into()
            };
            col = col.push(open(
                column![
                    which,
                    ask(
                        "Forget this finger? It no longer opens the lock screen.",
                        "remove it enter",
                        "keep it esc",
                        *busy,
                    ),
                ]
                .spacing(8.),
            ));
        }
        _ => {}
    }
    col = push_said(col, p, Row::Fingers);

    if p.seen.os != Os::Other {
        let words = match p.seen.auto {
            Some(true) => "on",
            Some(false) => "off",
            None => "",
        };
        col = col.push(
            Line::new("log in without asking", value(words, Ink::Text, nix))
                .option(Some(if cakeos {
                    "cakeos.autoLogin"
                } else {
                    "services.displayManager.autoLogin"
                }))
                .selected(at(Row::AutoLogin))
                .on_press(Msg::Row(Row::AutoLogin)),
        );
    }
    col
}

fn finger_line<'a>(p: &'a State, selected: bool) -> Line<'a, Msg> {
    let there = matches!(p.reader, Reader::Saved(_));
    let words = match &p.reader {
        Reader::Unknown => "…".to_owned(),
        Reader::Missing => "no reader found".into(),
        Reader::Broken(e) => e.clone(),
        Reader::Saved(v) if v.is_empty() => "none yet".into(),
        Reader::Saved(v) => v.iter().map(|f| fingers::name(f)).collect::<Vec<_>>().join(", "),
    };
    let mut control = row![text(Role::Body, words).ink(if there { Ink::Subtle } else { Ink::Muted })]
        .spacing(16.)
        .align_y(Alignment::Center);
    if there {
        control = control.push(button("add a finger f", Msg::Open(Open::Learn)));
    }
    Line::new("fingerprints", control)
        .desc("they open the lock screen")
        .dim(!there)
        .selected(selected)
        .on_press(Msg::Row(Row::Fingers))
}

// ── the password ─────────────────────────────────────────────────────────────────────────

fn password<'a>(f: &'a PasswordForm) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(6.).width(Length::Fill);
    for field in f.fields() {
        let field = *field;
        let words = match field {
            Field::Now => "now",
            Field::New => "new",
            Field::Again => "again",
        };
        let bad = match &f.refused {
            Some(Refused::Now(_)) => field == Field::Now,
            Some(Refused::New(_)) => field != Field::Now,
            _ => false,
        };
        let input = TextInput::new(f.text(field))
            .boxed()
            .secret()
            .id(match field {
                Field::Again => AGAIN_ID,
                f => f.id(),
            })
            .bad(bad)
            .disabled(f.busy)
            .on_input(move |t| Msg::Typed(field, t.into()))
            .width(Length::Fill);
        col = col.push(
            row![text(Role::Body, words).ink(Ink::Subtle).width(CH * 10.), input]
                .spacing(12.)
                .align_y(Alignment::Center),
        );
    }
    if let Some(why) = &f.refused {
        col = col.push(band(
            Ink::Love,
            vec![
                seg("not changed", Ink::Love),
                seg(" · ", Ink::Muted),
                seg(why.words(), Ink::Text),
            ],
        ));
    }
    let mut buttons = row![
        InkButton::new("change enter")
            .foam()
            .disabled(f.busy || f.refused.is_some())
            .on_press(Msg::Submit),
        button("cancel esc", Msg::Cancel).disabled(f.busy),
    ]
    .spacing(8.)
    .align_y(Alignment::Center);
    if f.busy {
        buttons = buttons.push(text(Role::Body, "asking the system…").ink(Ink::Rose));
    }
    Frame::new()
        .tone(if f.refused.is_some() { Ink::Love } else { Ink::Pine })
        .padding(14.)
        .gap(12.)
        .width(Length::Fill)
        .push(col)
        .push(buttons)
        .into()
}

// ── fingerprints ─────────────────────────────────────────────────────────────────────────

fn print<'a>(ink: Ink) -> Element<'a, Msg> {
    pixel::shape(32., 32., move |r, b| {
        for (y, line) in PRINT.iter().enumerate() {
            for (x, c) in line.chars().enumerate() {
                if c == '#' {
                    let at = Rectangle {
                        x: b.x.round() + x as f32 * 2.,
                        y: b.y.round() + (y + 1) as f32 * 2.,
                        width: 2.,
                        height: 2.,
                    };
                    draw::rect(r, at, ink);
                }
            }
        }
    })
}

/// One cell a touch: foam when it was good, a rose outline for the one that is next.
fn steps<'a>(all: u32, good: u32) -> Element<'a, Msg> {
    const W: f32 = 28.;
    const GAP: f32 = 4.;
    // a reader that wants many touches gets narrower cells
    let w = (W + GAP).min(360. / all.max(1) as f32).floor() - GAP;
    let w = w.max(4.);
    pixel::shape(all as f32 * (w + GAP) - GAP, 10., move |r, b| {
        for i in 0..all {
            let cell = Rectangle {
                x: b.x.round() + i as f32 * (w + GAP),
                y: b.y.round(),
                width: w,
                height: 10.,
            };
            if i < good {
                draw::rect(r, cell, Ink::Foam);
            } else {
                draw::rect(r, cell, Ink::HighlightMed);
                draw::outline(r, cell, 1., if i == good { Ink::Rose } else { Ink::Text });
            }
        }
    })
}

fn learn<'a>(f: &'a LearnForm) -> Element<'a, Msg> {
    let ink = match (&f.failed, f.again) {
        (Some(_), _) => Ink::Love,
        (_, Some(_)) => Ink::Gold,
        _ => Ink::Text,
    };
    let name = fingers::name(f.finger());
    let which: Element<'a, Msg> = if f.going {
        text(Role::Body, name).into()
    } else {
        spin(name, 14, Msg::Turn)
    };
    let below: Element<'a, Msg> = if let Some(why) = &f.failed {
        text(Role::Body, format!("not saved · {why}"))
            .ink(Ink::Love)
            .wrap()
            .width(Length::Fill)
            .into()
    } else if f.going && f.stages == 0 {
        text(Role::Body, "waiting for the reader; it may ask for your password")
            .ink(Ink::Rose)
            .into()
    } else if f.going {
        let words = match f.again {
            Some(what) => text(Role::Body, what).ink(Ink::Gold),
            None => text(
                Role::Body,
                format!("touch {} of {}", (f.good + 1).min(f.stages), f.stages),
            )
            .ink(Ink::Subtle),
        };
        row![steps(f.stages, f.good), words.wrap().width(Length::Fill)]
            .spacing(12.)
            .align_y(Alignment::Center)
            .into()
    } else {
        caption("you are asked for your password first")
            .ink(Ink::Subtle)
            .into()
    };
    let buttons = if f.going {
        row![
            button("stop esc", Msg::Cancel),
            caption("nothing is kept").ink(Ink::Subtle)
        ]
    } else {
        row![
            InkButton::new("start enter")
                .foam()
                .disabled(f.failed.is_some())
                .on_press(Msg::Submit),
            button("back esc", Msg::Cancel),
        ]
    };
    Frame::new()
        .tone(match ink {
            Ink::Text => Ink::Pine,
            i => i,
        })
        .padding(14.)
        .gap(12.)
        .width(Length::Fill)
        .push(row![print(ink), which].spacing(12.).align_y(Alignment::Center))
        .push(below)
        .push(buttons.spacing(8.).align_y(Alignment::Center))
        .into()
}

// ── the picture ──────────────────────────────────────────────────────────────────────────

fn crop<'a>(f: &'a CropForm) -> Element<'a, Msg> {
    let (w, h) = (f.small.0.width() as f32, f.small.0.height() as f32);
    let mut faces = row![].spacing(10.).align_y(Alignment::Center);
    for (h, side) in f.faces.iter().zip(PREVIEWS) {
        faces = faces.push(face(Some(h), side as f32));
    }
    let side = column![
        faces,
        caption("as it will show:\nsquare, in the palette")
            .ink(Ink::Subtle)
            .wrap(),
    ]
    .spacing(10.);
    Frame::new()
        .padding(14.)
        .gap(12.)
        .width(Length::Fill)
        .push(
            row![pixels(&f.pane, w, h), side]
                .spacing(16.)
                .align_y(Alignment::Center),
        )
        .push(
            row![
                InkButton::new("keep enter")
                    .foam()
                    .disabled(f.busy)
                    .on_press(Msg::Submit),
                button("back esc", Msg::Cancel),
            ]
            .spacing(8.),
        )
        .into()
}

// ── where it shows ───────────────────────────────────────────────────────────────────────

/// The places that say who you are. Each is drawn here only once its own panel really shows
/// your name and picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    QuickPanel,
    LoginScreen,
    LockScreen,
    SessionMenu,
}

impl Place {
    const ALL: [Place; 4] = [
        Place::QuickPanel,
        Place::LoginScreen,
        Place::LockScreen,
        Place::SessionMenu,
    ];

    /// (it shows your name, it shows your picture). The task that teaches a panel to show them
    /// (with [`super::picture::portrait`] and `profile.displayName`) says so here.
    fn shows(self) -> (bool, bool) {
        match self {
            Place::QuickPanel => (true, false),
            Place::LoginScreen | Place::LockScreen | Place::SessionMenu => (false, false),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Place::QuickPanel => "quick panel",
            Place::LoginScreen => "login screen",
            Place::LockScreen => "lock screen",
            Place::SessionMenu => "session menu",
        }
    }
}

fn shows<'a>(p: &'a State, s: &'a Settings) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(14.).padding(iced::Padding {
        top: 8.,
        right: 8.,
        bottom: 0.,
        left: CH,
    });
    for place in Place::ALL {
        let (name, picture) = place.shows();
        if !name {
            continue;
        }
        let who = p.shown_name(s);
        let words: Element<'a, Msg> = match place {
            Place::LoginScreen | Place::LockScreen => text(Role::Body, who).into(),
            Place::QuickPanel | Place::SessionMenu => rich([
                seg(who, Ink::Pine),
                seg("@", Ink::Muted),
                seg(p.seen.host.clone(), Ink::Text),
            ]),
        };
        let aside = match place {
            Place::LoginScreen | Place::LockScreen => "type your password",
            _ => "",
        };
        col = col.push(
            column![
                text(Role::Label, place.name()).ink(Ink::InkMuted),
                deco(
                    row![
                        picture.then(|| face(p.seen.faces.as_ref().map(|f| &f.small), FACE_SMALL as f32)),
                        words,
                        Space::new().width(Length::Fill),
                        text(Role::Body, aside).ink(Ink::Subtle),
                    ]
                    .spacing(12.)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([10., 12.])
                .under(|r, b| draw::outline(r, b, 1., Ink::HighlightMed)),
            ]
            .spacing(4.),
        );
    }
    col.push(
        caption("The picture is ~/.face, which other desktops and login screens read too.")
            .ink(Ink::Subtle)
            .wrap()
            .width(Length::Fill),
    )
    .into()
}
