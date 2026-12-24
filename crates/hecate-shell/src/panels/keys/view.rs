//! The cheat sheet as its board draws it: three columns, what matches lit and the rest dim in
//! its place, and on Tab what a pressed set of keys does.

use haiiro_iced::iced;
use haiiro_iced::shell::narration;
use haiiro_iced::tokens::{BAR_HEIGHT, CH, LINE};
use haiiro_iced::{Frame, Ink, Pixelate, Role, TextInput, caption, deco, draw, hint, hr, seg, text};
use iced::widget::{Column, Row, Space, column, container, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::names::Group;
use super::sheet::Line;
use super::{FIELD, Find, Keys, Message, SCROLL, look};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;

/// The surface that says a program reads the keyboard, and its size.
pub const NOTE: &str = "note";
pub const NOTE_SIZE: (u32, u32) = (560, 56);

/// The window's width: the board's, and up to the wider one with room on both sides.
const WIDTH: f32 = 1200.;
const WIDER: f32 = 1360.;
const TOP: f32 = BAR_HEIGHT + 24.;
const ROW: f32 = 22.;
/// The keys' part of a column.
const KEYS: f32 = 176.;
const GUTTER: f32 = 36.;
/// What the window takes besides the columns.
const AROUND: f32 = 150.;

/// The columns, by group.
const COLUMNS: [&[Group]; 3] = [
    &[Group::Windows, Group::Spaces],
    &[Group::Shell, Group::Capture],
    &[Group::Session, Group::Sound, Group::Yours, Group::Apps],
];

pub fn view<'a>(k: &'a Keys, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    if surface.key == NOTE {
        return note(k);
    }
    let (width, height) = surface
        .output
        .as_ref()
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref())
        .map_or((1920., 1080.), |g| {
            use haiiro_iced::access::px;
            (px(g.width as f32), px(g.height as f32))
        });
    let width = (width - 240.).clamp(WIDTH, WIDER).min(width - 48.);
    let window = Pixelate::new(window(k, width, height - TOP - AROUND), k.open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(false, k.open.then_some(Message::Close)),
    ];
    let window = container(window)
        .padding(Padding {
            top: TOP,
            left: 24.,
            right: 24.,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    stack![veil, window].into()
}

fn note<'a>(k: &'a Keys) -> Element<'a, Message> {
    let who = k.reader.as_deref().unwrap_or("a program");
    deco(
        row![
            text(Role::Body, who).ink(Ink::Gold),
            text(Role::Body, "reads the next keys you press").ink(Ink::Text),
            Space::new().width(Length::Fill),
            hint("esc", "stops it"),
        ]
        .spacing(CH)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding([16., 16.])
    .under(|r, b| draw::double_frame(r, b, Ink::Gold.color(), Ink::Surface.color()))
    .into()
}

fn window<'a>(k: &'a Keys, width: f32, tallest: f32) -> Element<'a, Message> {
    let right = if k.query.is_empty() {
        haiiro_iced::rich([
            seg(format!("{} binds · ", k.count()), Ink::Subtle),
            seg("* ", Ink::Rose),
            seg("yours", Ink::Subtle),
        ])
    } else {
        text(Role::Body, format!("{} of {}", k.matching(), k.count()))
            .ink(Ink::Subtle)
            .into()
    };
    let prompt = row![
        haiiro_iced::rich([
            seg("@ ", Ink::Love),
            seg("~ ", Ink::Foam),
            seg("» ", Ink::Rose),
            seg("keys ", Ink::Gold),
        ]),
        TextInput::new(&k.query)
            .id(FIELD)
            .show_focus(false)
            .on_input(Message::Input)
            .on_submit(Message::Settings),
        Space::new().width(2. * CH),
        right,
    ]
    .align_y(Alignment::Center);
    let mut frame = Frame::new()
        .label("keys")
        .width(Length::Fill)
        .max_width(width)
        .gap(10.)
        .push(prompt);
    if let Some(find) = &k.find {
        frame = frame.push(found(find));
    }
    if let Some(why) = &k.why {
        frame = frame.push(narration(why.clone(), true));
    }
    let tall = COLUMNS
        .map(|c| column_height(k, c))
        .into_iter()
        .fold(0., f32::max);
    // frame, columns and a line's own padding aside, what is left for a name
    let column = (width - 40. - 2. * GUTTER) / 3.;
    let room = ((column - KEYS - 8.) / CH) as usize;
    let columns = Row::with_children(COLUMNS.map(|groups| sheet_column(k, groups, room)))
        .spacing(GUTTER)
        .width(Length::Fill);
    frame = frame.push(
        haiiro_iced::list::scroll(columns)
            .id(SCROLL)
            .height(tall.min(tallest)),
    );
    frame
        .foot(hint("type", "filter"))
        .foot(hint("tab", "find by key"))
        .foot(hint("enter", "change them in settings"))
        .foot(hint("esc", "close"))
        .foot_right(caption("the same keys again close it too").ink(Ink::Subtle))
        .into()
}

/// A group's heading, and the space above all but a column's first.
const HEAD: f32 = 32.;
const GAP: f32 = 10.;

fn column_height(k: &Keys, groups: &[Group]) -> f32 {
    let heights = groups
        .iter()
        .filter_map(|g| k.sections.iter().find(|(s, _)| s == g))
        .map(|(_, lines)| HEAD + lines.len() as f32 * ROW);
    heights.reduce(|a, b| a + GAP + b).unwrap_or_default()
}

/// Where the topmost line that a search found is, with a little above it; the top when
/// nothing is typed or found.
pub fn first_match(k: &Keys) -> f32 {
    if k.query.trim().is_empty() {
        return 0.;
    }
    let in_column = |groups: &[Group]| {
        let mut y = 0.;
        for g in groups {
            let Some((_, lines)) = k.sections.iter().find(|(s, _)| s == g) else {
                continue;
            };
            if let Some(i) = lines.iter().position(|l| l.matches(&k.query)) {
                return Some(y + HEAD + i as f32 * ROW);
            }
            y += HEAD + lines.len() as f32 * ROW + GAP;
        }
        None
    };
    let top = COLUMNS.iter().filter_map(|c| in_column(c)).reduce(f32::min);
    (top.unwrap_or_default() - HEAD - ROW).max(0.)
}

fn sheet_column<'a>(k: &'a Keys, groups: &[Group], room: usize) -> Element<'a, Message> {
    let mut col = Column::new().width(Length::FillPortion(1)).spacing(GAP);
    for g in groups {
        let Some((_, lines)) = k.sections.iter().find(|(s, _)| s == g) else {
            continue;
        };
        let word = match g {
            Group::Spaces => "workspaces",
            g => g.word(),
        };
        let head = column![haiiro_iced::label(word).ink(Ink::Subtle), hr()];
        let mut group = column![container(head).height(HEAD)];
        for l in lines {
            group = group.push(line(l, &k.query, room));
        }
        col = col.push(group);
    }
    col.into()
}

/// `name` in `room` letters.
fn cut(name: &str, room: usize) -> String {
    if name.chars().count() <= room {
        return name.to_owned();
    }
    let kept: String = name.chars().take(room.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

fn line<'a>(l: &'a Line, query: &str, room: usize) -> Element<'a, Message> {
    let typed = !query.trim().is_empty();
    let lit = l.matches(query);
    let ink = |ink: Ink| if lit { ink } else { Ink::HighlightHigh };
    let query = if lit { query } else { "" };
    let mut keys = row![look::marked(&l.keys, query, ink(Ink::Gold))];
    if l.yours {
        keys = keys.push(text(Role::Body, " *").ink(ink(Ink::Rose)));
    }
    let content = row![
        container(keys).width(KEYS).clip(true),
        container(look::marked(&cut(&l.name, room), query, ink(Ink::Text)))
            .width(Length::Fill)
            .clip(true),
    ]
    .align_y(Alignment::Center)
    .height(ROW);
    deco(content)
        .width(Length::Fill)
        .padding([0., 4.])
        .under(move |r, b| {
            if typed && lit {
                draw::rect(r, b, Ink::Overlay)
            }
        })
        .into()
}

fn found<'a>(find: &'a Find) -> Element<'a, Message> {
    let says: Element<'a, Message> = match find {
        None => row![
            text(Role::Body, "press the keys ").ink(Ink::Subtle),
            deco(Space::new().width(CH).height(LINE)).under(|r, b| draw::rect(r, b, Ink::Text)),
            Space::new().width(Length::Fill),
            hint("esc", "cancel"),
        ]
        .into(),
        Some(Err(why)) => text(Role::Body, why.clone()).ink(Ink::Gold).into(),
        Some(Ok((keys, on))) => {
            let does = match on.first() {
                None => haiiro_iced::rich([seg("free, nothing uses them", Ink::Foam)]),
                Some(first) => {
                    let mut segs = vec![
                        seg(first.name.clone(), Ink::Text),
                        seg(format!(" ({})", first.layer.word()), Ink::Subtle),
                    ];
                    let others: Vec<&str> = on.iter().skip(1).map(|h| h.name.as_str()).collect();
                    if !others.is_empty() {
                        let words = format!(", instead of {}", others.join(", "));
                        segs.push(seg(words, Ink::Subtle));
                    }
                    haiiro_iced::rich(segs)
                }
            };
            row![
                look::caps(keys),
                does,
                Space::new().width(Length::Fill),
                hint("tab", "other keys")
            ]
            .spacing(2. * CH)
            .align_y(Alignment::Center)
            .into()
        }
    };
    deco(says)
        .width(Length::Fill)
        .padding([6., CH])
        .under(|r, b| {
            draw::rect(r, b, Ink::Base);
            draw::outline(r, b, 1., Ink::Rose);
        })
        .into()
}
