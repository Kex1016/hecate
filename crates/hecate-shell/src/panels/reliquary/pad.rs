//! Reliquary's pad layout (the "reliquary, by pad" board): the same list in 64px rows (100px
//! for a picture). A puts the entry back, X pins it, Y forgets it, Menu puts the caret in the
//! search field (the board's View, which the kit's commands don't report; the two-stick
//! keyboard arrives with the Ley pages, W2).

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Look};
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, TextInput, scroll};
use iced::widget::{Column, Row, Space, column, container, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::model;
use super::{FIELD, FIELD_ID, Message, Reliquary};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::clipboard::store::Kind;

/// The pad layout's width.
pub const WIDTH: f32 = 1160.;
const TOP: f32 = 70.;
/// Rows shown before the list scrolls.
const SHOWN: usize = 7;
const IMAGE_ROW: f32 = 100.;

pub fn row_id(index: usize) -> pad::Id {
    pad::Id::new(format!("reliquary-row-{index}"))
}

/// The row index a pad id stands for.
pub fn row_index(id: &pad::Id) -> Option<usize> {
    id.as_str().strip_prefix("reliquary-row-")?.parse().ok()
}

/// Whether the search field has the keyboard: the pad focus is on it (or nowhere yet).
pub fn typing(r: &Reliquary) -> bool {
    r.open && r.pad.focused().is_none_or(|id| id.as_str() == FIELD_ID)
}

pub fn actions(r: &Reliquary) -> Actions {
    if typing(r) {
        Actions::new().moves("entries").b("leave the field")
    } else {
        Actions::new()
            .a("paste")
            .x("pin")
            .y("forget")
            .menu("find")
            .b("close")
    }
}

fn field<'a>(r: &'a Reliquary) -> Element<'a, Message> {
    let mut segs: Vec<Seg> = vec![
        seg("@ ", Ink::Love),
        seg("~/clipboard ", Ink::Foam),
        seg("» ", Ink::Rose),
    ];
    if r.query.is_empty() && !typing(r) {
        segs.push(seg("Menu to search", Ink::Muted));
    }
    let input = TextInput::new(&r.query)
        .id(FIELD)
        .show_focus(false)
        .on_input(Message::Input);
    let content = row![
        haiiro_iced::rich_role(haiiro_iced::Role::Body, segs),
        container(input).width(Length::Fill),
    ]
    .spacing(8.)
    .align_y(Alignment::Center);
    r.pad
        .item(
            FIELD_ID,
            container(content)
                .height(pp::ROW)
                .padding(Padding::from([0., 20.]))
                .align_y(Alignment::Center),
        )
        .look(Look::Cell)
        .on_a(Message::PadField)
        .into()
}

fn thumb<'a>(r: &'a Reliquary, id: u64) -> Element<'a, Message> {
    let slot: Element<'a, Message> = match r.thumbs.get(&id) {
        Some(Some(h)) => iced::widget::image(h.clone())
            .width(160.)
            .height(90.)
            .content_fit(iced::ContentFit::Contain)
            .into(),
        _ => Space::new().width(160.).height(90.).into(),
    };
    container(slot)
        .style(|_| container::Style {
            border: iced::Border {
                color: Ink::Subtle.color(),
                width: 2.,
                radius: 0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn results<'a>(r: &'a Reliquary) -> Element<'a, Message> {
    let rows = r.rows();
    let now = model::now_ms();
    let mut col = Column::new().spacing(6.).width(Length::Fill);
    for (i, e) in rows.iter().enumerate().take(40) {
        let entry = e.entry;
        let meta = model::meta(entry, now);
        let number = if entry.pinned {
            ("★".to_owned(), Ink::Gold)
        } else if e.number > 0 {
            (e.number.to_string(), Ink::Muted)
        } else {
            (String::new(), Ink::Muted)
        };
        let content: Element<'a, Message> = if entry.kind == Kind::Image {
            let mut line = Row::new().spacing(20.).align_y(Alignment::Center);
            line = line.push(haiiro_iced::body(number.0).size(pp::MD).ink(number.1).width(24.));
            line = line.push(thumb(r, entry.id));
            line = line.push(haiiro_iced::body("image").size(pp::MD).ink(Ink::Iris));
            if let Some((w, h)) = entry.dimensions {
                line = line.push(haiiro_iced::body(format!("{w}×{h}")).size(pp::MD).ink(Ink::Muted));
            }
            line = line.push(Space::new().width(Length::Fill));
            line = line.push(haiiro_iced::body(meta).size(pp::SM).ink(Ink::Subtle));
            container(line)
                .height(IMAGE_ROW)
                .width(Length::Fill)
                .padding(Padding::from([0., 20.]))
                .align_y(Alignment::Center)
                .into()
        } else {
            let mut label = entry.preview.clone();
            if label.chars().count() > 80 {
                label = label.chars().take(79).collect::<String>() + "…";
            }
            let mut line = Row::new().spacing(20.).align_y(Alignment::Center);
            line = line.push(haiiro_iced::body(number.0).size(pp::MD).ink(number.1).width(24.));
            line = line.push(haiiro_iced::body(label).size(pp::MD).ink(Ink::Text));
            line = line.push(Space::new().width(Length::Fill));
            line = line.push(haiiro_iced::body(meta).size(pp::SM).ink(Ink::Subtle));
            container(line)
                .height(pp::ROW)
                .width(Length::Fill)
                .padding(Padding::from([0., 20.]))
                .align_y(Alignment::Center)
                .into()
        };
        col = col.push(
            r.pad
                .item(row_id(i), content)
                .look(Look::Row)
                .on_a(Message::Activate(e.entry.id))
                .on_x(Message::Pin(e.entry.id)),
        );
    }
    if rows.is_empty() {
        let words = if r.query.is_empty() {
            "Nothing copied yet."
        } else {
            "Nothing copied matches."
        };
        col = col.push(
            container(haiiro_iced::body(words).size(pp::MD).ink(Ink::Muted))
                .padding(Padding::from([16., 20.])),
        );
    }
    scroll(col).height(Length::Shrink).into()
}

/// The history in pad layout, centred under the pad bar.
pub fn view<'a>(r: &'a Reliquary, ctx: &'a Ctx) -> Element<'a, Message> {
    let body = column![
        field(r),
        container(results(r)).max_height((pp::ROW + 6.) * SHOWN as f32 + 40.),
    ]
    .spacing(14.);
    let keys: &[(&str, &str)] = if typing(r) { &[("type", "filter")] } else { &[] };
    let window = pp::frame(
        "reliquary: ~/clipboard",
        WIDTH,
        body,
        keys,
        &actions(r),
        pp::kind(ctx),
    );
    let shown = Pixelate::new(window, r.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    stack![
        column![
            Space::new().height(pp::BAR),
            common::veil(false, r.open.then_some(Message::Close)),
        ],
        container(shown)
            .padding(Padding {
                top: pp::BAR + TOP,
                ..Padding::ZERO
            })
            .width(Length::Fill)
            .align_x(Alignment::Center),
    ]
    .into()
}
