//! Reliquary's look: the board's window (`reliquary: ~/clipboard`, the prompt, the rows with
//! pictures as thumbnails, the whole entry under the list, the hint strip) and, on F1, the
//! "what it never keeps" window under it.

use haiiro_iced::iced;
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::{BAR_HEIGHT, CH, LINE};
use haiiro_iced::{Frame, Ink, Pixelate, Role, TextInput, draw, hint, hr, keycap, press};
use iced::widget::{Column, Row, Space, column, container, mouse_area, rich_text, row, span, stack};
use iced::{Alignment, Element, Length, Padding};

use super::model::{self, Row as Entry};
use super::{FIELD, LIST, Message, Reliquary};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;
use crate::services::clipboard::store::Kind;

/// The window's width.
const WIDTH: f32 = 720.;
/// Where it sits, from the output's top.
const TOP: f32 = 120.;
const STACK_GAP: f32 = 32.;
const ROW: f32 = 28.;
const IMAGE_ROW: f32 = 100.;
/// What the "never keeps" window takes.
const INFO_HEIGHT: f32 = 230.;
/// Pixel size of a thumbnail's slot.
const THUMB: (f32, f32) = (160., 90.);

fn row_height(r: &Entry<'_>) -> f32 {
    if r.entry.kind == Kind::Image {
        IMAGE_ROW
    } else {
        ROW
    }
}

/// Where row `index` is in the list and how tall it is; `None` past the end.
pub fn row_box(rows: &[Entry<'_>], index: usize) -> Option<(f32, f32)> {
    let mut y = 0.;
    for (i, r) in rows.iter().enumerate() {
        let h = row_height(r);
        if i == index {
            return Some((y, h));
        }
        y += h;
    }
    None
}

fn content_height(rows: &[Entry<'_>]) -> f32 {
    rows.iter().map(row_height).sum()
}

pub fn view<'a>(r: &'a Reliquary, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    let height = surface
        .output
        .as_ref()
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref())
        .map_or(1080., |g| haiiro_iced::access::px(g.height as f32));
    let list_max = (height
        - TOP
        - 160.
        - if r.detail { 200. } else { 0. }
        - if r.info { INFO_HEIGHT + STACK_GAP } else { 0. })
    .max(160.);

    let main = Pixelate::new(window(r, ctx, list_max), r.open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let info = Pixelate::new(info_window(ctx), r.open && r.info)
        .index(1)
        .reduced_motion(reduced);
    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(false, r.open.then_some(Message::Close)),
    ];
    let windows = container(column![main, info].spacing(STACK_GAP))
        .padding(Padding {
            top: TOP,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    stack![veil, windows].into()
}

fn prompt<'a>(r: &'a Reliquary) -> Element<'a, Message> {
    let segs: Vec<Seg> = vec![
        seg("@ ", Ink::Love),
        seg("~/clipboard ", Ink::Foam),
        seg("» ", Ink::Rose),
        seg("grep ", Ink::Gold),
    ];
    row![
        haiiro_iced::rich(segs),
        TextInput::new(&r.query)
            .id(FIELD)
            .show_focus(false)
            .on_input(Message::Input),
    ]
    .align_y(Alignment::Center)
    .into()
}

pub(super) fn window<'a>(r: &'a Reliquary, ctx: &'a Ctx, list_max: f32) -> Element<'a, Message> {
    let rows = r.rows();
    let mut frame = Frame::new()
        .label("reliquary: ~/clipboard")
        .width(WIDTH)
        .gap(10.)
        .push(prompt(r))
        .push(hr());
    if rows.is_empty() {
        frame = frame.push(haiiro_iced::caption(empty_words(r)).ink(Ink::InkMuted));
    } else {
        let list = haiiro_iced::list::scroll(rows_view(r, &rows))
            .id(iced::widget::Id::new(LIST))
            .height(content_height(&rows).min(list_max))
            .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height));
        frame = frame.push(list);
    }
    frame = frame.push(haiiro_iced::caption(status_line(r, ctx)).ink(Ink::InkMuted));
    if r.detail
        && let Some(e) = rows.get(r.selected)
    {
        frame = frame.push(hr()).push(whole_entry(r, e));
    }
    for (k, d) in hints(r) {
        frame = frame.foot(hint(k, d));
    }
    frame.into()
}

fn empty_words(r: &Reliquary) -> String {
    match &r.state.status {
        crate::services::Status::Unavailable(why) => format!("the history isn't running: {why}"),
        _ if !r.query.trim().is_empty() => "nothing copied matches".into(),
        _ => "nothing copied yet".into(),
    }
}

fn status_line(r: &Reliquary, ctx: &Ctx) -> String {
    model::footer(
        r.state.entries.len(),
        ctx.config.clipboard.max,
        ctx.config.clipboard.days,
    )
}

fn hints(r: &Reliquary) -> Vec<(String, String)> {
    vec![
        ("enter".to_owned(), "paste".to_owned()),
        ("1-9".into(), "pick".into()),
        ("ctrl p".into(), "pin".into()),
        ("del".into(), "forget".into()),
        ("ctrl del".into(), "clear".into()),
        ("tab".into(), if r.detail { "the list" } else { "whole" }.into()),
        ("f1".into(), "never kept".into()),
    ]
}

/// The text of one entry: what it is, then its words.
fn whole_entry<'a>(r: &'a Reliquary, e: &Entry<'a>) -> Element<'a, Message> {
    let entry = e.entry;
    let (body, cut) = match (&r.full, entry.kind) {
        (Some((id, text)), _) if *id == entry.id => model::excerpt(text, super::DETAIL_CHARS),
        (_, Kind::Image) => (
            match entry.dimensions {
                Some((w, h)) => format!("a picture, {w}×{h}"),
                None => "a picture".to_owned(),
            },
            false,
        ),
        _ => (entry.preview.clone(), false),
    };
    let chars = r
        .full
        .as_ref()
        .filter(|(id, _)| *id == entry.id)
        .map_or(entry.preview.chars().count(), |(_, t)| t.chars().count());
    let small = format!(
        "{} · {}{} · copied {}",
        model::kind_word(entry.kind),
        if entry.kind == Kind::Image {
            model::size_text(entry.size)
        } else {
            format!("{chars} characters")
        },
        if cut { " (cut here)" } else { "" },
        model::when(entry.time, model::now_ms()),
    );
    column![
        haiiro_iced::label("the whole entry"),
        haiiro_iced::body(body).wrap().width(Length::Fill),
        haiiro_iced::caption(small).ink(Ink::InkMuted),
    ]
    .spacing(8.)
    .into()
}

fn rows_view<'a>(r: &'a Reliquary, rows: &[Entry<'a>]) -> Element<'a, Message> {
    let now = model::now_ms();
    let items = rows
        .iter()
        .enumerate()
        .map(|(i, e)| entry_row(r, e, i, r.selected == i, now));
    Column::with_children(items).width(Length::Fill).into()
}

/// The row's text with the part that matched in foam.
fn match_segs(text: &str, matched: Option<(usize, usize)>, ink: Ink) -> Vec<Seg> {
    match matched {
        Some((a, b)) if b <= text.len() && text.is_char_boundary(a) && text.is_char_boundary(b) => {
            vec![
                seg(&text[..a], ink),
                seg(&text[a..b], Ink::Foam),
                seg(&text[b..], ink),
            ]
        }
        _ => vec![seg(text, ink)],
    }
}

fn one_line<'a>(segs: Vec<Seg>) -> Element<'a, Message> {
    let spans: Vec<_> = segs
        .into_iter()
        .filter(|s| !s.text.is_empty())
        .map(|s| span::<(), iced::Font>(s.text).color_maybe(s.ink.map(Ink::color)))
        .collect();
    container(
        rich_text(spans)
            .font(haiiro_iced::fonts::MONO)
            .size(Role::Body.size())
            .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(LINE)))
            .wrapping(iced::widget::text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true)
    .into()
}

/// A picture's thumbnail in its slot, or an empty frame while it decodes (or can't).
fn thumb<'a>(r: &'a Reliquary, id: u64) -> Element<'a, Message> {
    let slot: Element<'a, Message> = match r.thumbs.get(&id) {
        Some(Some(handle)) => iced::widget::image(handle.clone())
            .width(THUMB.0)
            .height(THUMB.1)
            .content_fit(iced::ContentFit::Contain)
            .into(),
        _ => Space::new().width(THUMB.0).height(THUMB.1).into(),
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

fn entry_row<'a>(
    r: &'a Reliquary,
    e: &Entry<'a>,
    index: usize,
    selected: bool,
    now: u64,
) -> Element<'a, Message> {
    let entry = e.entry;
    let mut items: Vec<Element<'a, Message>> = vec![
        haiiro_iced::body(if selected { "»" } else { "" })
            .ink(Ink::Rose)
            .width(CH)
            .into(),
    ];
    let (glyph, ink) = if entry.pinned {
        ("★".to_owned(), Ink::Gold)
    } else if e.number > 0 {
        (e.number.to_string(), Ink::Muted)
    } else {
        (String::new(), Ink::Muted)
    };
    items.push(haiiro_iced::body(glyph).ink(ink).width(CH).into());
    match entry.kind {
        Kind::Image => {
            items.push(thumb(r, entry.id));
            items.push(haiiro_iced::body("image").ink(Ink::Iris).into());
            if let Some((w, h)) = entry.dimensions {
                items.push(haiiro_iced::body(format!("{w}×{h}")).ink(Ink::Muted).into());
            }
            items.push(Space::new().width(Length::Fill).into());
        }
        Kind::Uris => {
            items.push(haiiro_iced::body("files").ink(Ink::Iris).into());
            items.push(one_line(match_segs(&entry.preview, e.matched, Ink::Muted)));
        }
        Kind::Text => items.push(one_line(match_segs(&entry.preview, e.matched, Ink::Text))),
    }
    let mut small = model::meta(entry, now);
    if entry.pinned {
        small = format!("pinned · {small}");
    }
    items.push(haiiro_iced::caption(small).ink(Ink::InkMuted).into());
    if selected {
        items.push(keycap("enter"));
    }
    let body = press(Row::with_children(items).spacing(12.).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding(Padding::from([5., 8.]))
        .on_press(Message::Activate(entry.id))
        .focusable(false)
        .paint(move |rd, b, s| {
            if selected {
                draw::rect(rd, b, Ink::Overlay);
            } else if s.hovered {
                draw::rect(rd, b, Ink::HighlightMed);
            }
        });
    mouse_area(body).on_enter(Message::Hover(index)).into()
}

/// What the history never keeps, on F1: the honest list, including what it can't tell.
fn info_window<'a>(ctx: &Ctx) -> Element<'a, Message> {
    let c = &ctx.config.clipboard;
    let line = |glyph: &str, ink: Ink, what: String, verdict: &str| -> Element<'a, Message> {
        row![
            haiiro_iced::body(glyph.to_owned()).ink(ink).width(CH),
            haiiro_iced::body(what).wrap().width(Length::Fill),
            haiiro_iced::body(verdict.to_owned()).ink(Ink::Muted),
        ]
        .spacing(12.)
        .align_y(Alignment::Center)
        .into()
    };
    let apps = if c.ignore.is_empty() {
        "no app is skipped (the list is empty)".to_owned()
    } else {
        format!("copies made in {}", c.ignore.join(", "))
    };
    Frame::new()
        .label("reliquary: what it never keeps")
        .width(WIDTH)
        .gap(8.)
        .push(line(
            "×",
            Ink::Love,
            "anything marked secret by the app that copied it".into(),
            "skipped",
        ))
        .push(line("×", Ink::Love, apps, "skipped"))
        .push(line(
            "×",
            Ink::Love,
            "the middle-click selection".into(),
            "never kept",
        ))
        .push(line(
            "‖",
            Ink::Gold,
            "copies while the screen is locked".into(),
            "paused",
        ))
        .push(line(
            "·",
            Ink::Muted,
            "pictures and text over 10 MiB".into(),
            "skipped",
        ))
        .push(line(
            "!",
            Ink::Gold,
            "a password copied from a web page (a browser's saved logins) carries no mark".into(),
            "kept",
        ))
        .foot(hint("f1", "close"))
        .into()
}
