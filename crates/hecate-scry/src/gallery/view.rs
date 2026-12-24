//! The gallery's two looks: the grid (the ScryGallery board) and the strip under the single
//! view (ScrySingle). Both draw only what is on screen; thumbnails come from [`Thumbs`].

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;

/// Lengths of the videos and tracks played this session (a video's poster has none).
pub type Lengths = HashMap<PathBuf, f64>;

use crate::gallery::Kind;
use haiiro_iced::iced::widget::{Column, Row, container, image, mouse_area, responsive, space, stack};
use haiiro_iced::iced::{Alignment, Background, Border, ContentFit, Element, Length, Padding, mouse};
use haiiro_iced::{Dith, Ink, Role, dith, rich, seg, swipes, text};

use super::{Gallery, Item, Thumbs};
use crate::app::Message;

/// Space around the grid and between tiles.
pub const PAD: f32 = 16.;
pub const GAP: f32 = 16.;
/// The name line under a tile's picture.
pub const NAME_H: f32 = 24.;
/// The strip's tiles.
pub const STRIP_W: f32 = 112.;
pub const STRIP_H: f32 = 64.;
/// A font's tile: every one reads "Ag", so its name goes under it.
pub const FONT_STRIP_W: f32 = 150.;
const FONT_NAME_H: f32 = 16.;
/// The strip's height, words included.
pub const STRIP: f32 = STRIP_H + 16.;

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

/// The glyph before a name, by kind.
pub fn glyph(k: Kind) -> &'static str {
    match k {
        Kind::Image => "▣",
        Kind::Video => "▷",
        Kind::Audio => "♪",
        Kind::Font => "A",
    }
}

/// The picture height of a tile `w` wide (16:9, as the board's).
pub fn picture_height(w: f32) -> f32 {
    (w * 9. / 16.).round()
}

/// Columns and rows that fit in `size`, for tiles `tile_w` wide.
pub fn fit(width: f32, height: f32, tile_w: f32) -> (usize, usize) {
    let cols = ((width - 2. * PAD + GAP) / (tile_w + GAP)).floor().max(1.) as usize;
    let th = picture_height(tile_w) + NAME_H;
    let rows = ((height - PAD + GAP) / (th + GAP)).floor().max(1.) as usize;
    (cols, rows)
}

/// The first row to draw: the stored one, moved so the cursor shows (a resize can leave it
/// out until the next key).
pub fn top_row(g: &Gallery, cols: usize, rows: usize) -> usize {
    let row = g.cursor() / cols.max(1);
    let mut top = g.top_row;
    if row < top {
        top = row;
    } else if row >= top + rows {
        top = row + 1 - rows;
    }
    top
}

/// What stands in for a thumbnail that isn't there (yet, or at all).
fn card<'a>(it: &Item, pending: bool, w: f32, h: f32) -> Element<'a, Message> {
    let word = match it.kind {
        Kind::Image => "picture",
        Kind::Video => "video",
        Kind::Audio => "audio",
        Kind::Font => "font",
    };
    let label: Element<'a, Message> = if pending {
        space::horizontal().into()
    } else {
        fill(text(Role::Caption, word).ink(Ink::Subtle), Ink::Base)
            .padding(Padding::from([2., 6.]))
            .into()
    };
    stack![
        dith(if pending { Dith::Muted } else { Dith::Low }),
        container(label).center(Length::Fill),
    ]
    .width(w)
    .height(h)
    .into()
}

/// One tile's picture: the thumbnail on base, or the card; a video's length over it.
fn picture<'a>(
    it: &Item,
    thumbs: &Thumbs,
    lengths: Option<&Lengths>,
    w: f32,
    h: f32,
    cover: bool,
) -> Element<'a, Message> {
    let base: Element<'a, Message> = match thumbs.get(&it.path).filter(|t| t.width > 0 && t.height > 0) {
        Some(t) => fill(
            image(t.handle.clone())
                .content_fit(if cover {
                    ContentFit::Cover
                } else {
                    ContentFit::Contain
                })
                .width(w)
                .height(h),
            Ink::Base,
        )
        .width(w)
        .height(h)
        .into(),
        None => card(
            it,
            !thumbs.is_none(&it.path) && thumbs.get(&it.path).is_none(),
            w,
            h,
        ),
    };
    let length = thumbs
        .get(&it.path)
        .and_then(|t| t.duration)
        .or_else(|| lengths?.get(&it.path).copied());
    match (it.kind, length) {
        (Kind::Video, Some(d)) if w > 120. => stack![
            base,
            container(
                fill(
                    rich::<Message>([seg("▷ ", Ink::Text), seg(hecate_scry::info::clock(d), Ink::Text)]),
                    Ink::Base
                )
                .padding(Padding::from([2., 6.]))
            )
            .padding(8)
            .align_bottom(Length::Fill)
            .align_left(Length::Fill),
        ]
        .into(),
        _ => base,
    }
}

/// One grid tile: picture, name, the cursor's rose frame and the mark's gold corner.
fn tile<'a>(
    g: &Gallery,
    i: usize,
    it: &Item,
    thumbs: &Thumbs,
    lengths: &Lengths,
    w: f32,
) -> Element<'a, Message> {
    let ph = picture_height(w);
    let on = i == g.cursor();
    let marked = g.marks.contains(&it.path);
    let name = Row::new()
        .push(text(Role::Caption, glyph(it.kind)).ink(Ink::Subtle))
        .push(
            text(Role::Caption, it.name())
                .ink(if on { Ink::Text } else { Ink::Subtle })
                .truncate(),
        )
        .spacing(6)
        .padding(Padding::from([4., 4.]))
        .height(NAME_H)
        .align_y(Alignment::Center);
    let body = Column::new()
        .push(picture(it, thumbs, Some(lengths), w, ph, true))
        .push(name);
    let framed = container(body).padding(2).style(move |_| container::Style {
        border: Border {
            color: if on {
                Ink::Rose.color()
            } else {
                haiiro_iced::iced::Color::TRANSPARENT
            },
            width: 2.,
            radius: 0.into(),
        },
        ..container::Style::default()
    });
    let mut layers = stack![framed];
    if marked {
        layers = layers.push(
            container(fill(space::horizontal(), Ink::Gold).width(8).height(8))
                .padding(Padding::from([0., 0.]))
                .align_top(Length::Fill)
                .align_left(Length::Fill),
        );
    }
    haiiro_iced::card(&it.path, layers)
        .on_press(Message::Pick(i))
        .on_double(Message::GridOpen(i))
        .into()
}

/// The grid, filling what it is given. `layout` keeps the columns and rows it drew, for the
/// keys (up/down move a row, page a screen).
pub fn grid<'a>(
    g: &'a Gallery,
    thumbs: &'a Thumbs,
    lengths: &'a Lengths,
    layout: &'a Cell<(usize, usize)>,
) -> Element<'a, Message> {
    responsive(move |size| {
        let w = g.tile_width();
        let (cols, rows) = fit(size.width, size.height, w);
        layout.set((cols, rows));
        if g.is_empty() {
            let words = if g.filter.is_some() {
                "nothing here matches the filter"
            } else {
                "nothing to show here"
            };
            return container(text(Role::Body, words).ink(Ink::Muted))
                .center(Length::Fill)
                .into();
        }
        let top = top_row(g, cols, rows);
        let mut col = Column::new().spacing(GAP).padding(Padding::from([PAD, PAD]));
        // One more row than fits, cut by the clip, so the wheel shows what comes.
        for r in top..=top + rows {
            let mut row = Row::new().spacing(GAP);
            let mut any = false;
            for c in 0..cols {
                let i = r * cols + c;
                if let Some(it) = g.get(i) {
                    row = row.push(tile(g, i, it, thumbs, lengths, w));
                    any = true;
                }
            }
            if !any {
                break;
            }
            col = col.push(row);
        }
        let th = picture_height(w) + NAME_H + GAP;
        let shown = container(col).width(Length::Fill).height(Length::Fill).clip(true);
        mouse_area(swipes(shown, th, |rows| Message::GridWheel(rows as f32)))
            .on_scroll(move |d| {
                Message::GridWheel(match d {
                    mouse::ScrollDelta::Lines { y, .. } => -y,
                    mouse::ScrollDelta::Pixels { y, .. } => -y / th,
                })
            })
            .into()
    })
    .into()
}

/// The files that fit in a strip `width` wide, centred on the cursor: `(first, count)`.
pub fn strip_window(len: usize, cursor: usize, width: f32, words: f32, tile: f32) -> (usize, usize) {
    let n = (((width - words - 2. * PAD + 8.) / (tile + 8.)).floor().max(1.) as usize).min(len);
    let first = cursor.saturating_sub(n / 2).min(len.saturating_sub(n));
    (first, n)
}

/// The strip under the single view: the files around the one on show, and how many of how
/// many it shows.
pub fn strip<'a>(g: &'a Gallery, thumbs: &'a Thumbs, sorted_like_satchel: bool) -> Element<'a, Message> {
    // `responsive` fills what it is given: the container keeps it to the strip's height.
    container(responsive(move |size| {
        let words_w = 240.;
        let fonts = g.fonts_only();
        let tile = if fonts { FONT_STRIP_W } else { STRIP_W };
        let (first, n) = strip_window(g.len(), g.cursor(), size.width, words_w, tile);
        let mut row = Row::new().spacing(8).align_y(Alignment::Center);
        for i in first..first + n {
            let Some(it) = g.get(i) else { break };
            let on = i == g.cursor();
            let art: Element<'a, Message> = if fonts {
                Column::new()
                    .push(picture(it, thumbs, None, tile, STRIP_H - FONT_NAME_H, false))
                    .push(
                        container(
                            text(Role::Caption, it.name())
                                .ink(if on { Ink::Text } else { Ink::InkMuted })
                                .truncate(),
                        )
                        .center_x(tile)
                        .height(FONT_NAME_H)
                        .clip(true),
                    )
                    .into()
            } else {
                picture(it, thumbs, None, tile, STRIP_H, true)
            };
            let pic = container(art).padding(2).style(move |_| container::Style {
                border: Border {
                    color: if on {
                        Ink::Rose.color()
                    } else {
                        haiiro_iced::iced::Color::TRANSPARENT
                    },
                    width: 2.,
                    radius: 0.into(),
                },
                ..container::Style::default()
            });
            let mut layers = stack![pic];
            if g.marks.contains(&it.path) {
                layers = layers.push(
                    container(fill(space::horizontal(), Ink::Gold).width(6).height(6))
                        .align_top(Length::Fill)
                        .align_left(Length::Fill),
                );
            }
            row = row.push(
                mouse_area(layers)
                    .on_press(Message::StripPick(i))
                    .interaction(mouse::Interaction::Pointer),
            );
        }
        let how = if sorted_like_satchel {
            "sorted as satchel sorts"
        } else {
            "in the order given"
        };
        let count = if g.fonts_only() {
            format!("{} font{} here", g.len(), if g.len() == 1 { "" } else { "s" })
        } else {
            format!("{n} of {} shown", g.len())
        };
        let words = Column::new()
            .push(text(Role::Caption, count).ink(Ink::Subtle))
            .push(text(Role::Caption, how).ink(Ink::InkMuted))
            .width(words_w)
            .align_x(Alignment::End);
        container(
            Row::new()
                .push(row)
                .push(space::horizontal())
                .push(words)
                .align_y(Alignment::Center),
        )
        .padding(Padding::from([8., PAD]))
        .width(Length::Fill)
        .height(STRIP)
        .into()
    }))
    .width(Length::Fill)
    .height(STRIP)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_fits_whole_tiles() {
        // 236 wide tiles + 16 gaps in 1280: (1280 - 32 + 16) / 252 = 5.
        assert_eq!(fit(1280., 700., 236.).0, 5);
        // 133 + 24 + 16 = 173 per row: (700 - 16 + 16) / 173 = 4.
        assert_eq!(fit(1280., 700., 236.).1, 4);
        assert_eq!(fit(100., 50., 340.), (1, 1));
    }

    #[test]
    fn the_strip_centres_the_cursor() {
        assert_eq!(strip_window(22, 10, 1280., 240., STRIP_W), (6, 8));
        assert_eq!(strip_window(22, 0, 1280., 240., STRIP_W), (0, 8));
        assert_eq!(strip_window(22, 21, 1280., 240., STRIP_W), (14, 8));
        assert_eq!(strip_window(3, 1, 1280., 240., STRIP_W), (0, 3));
        // Fonts have wider tiles, for their names.
        assert_eq!(strip_window(22, 10, 1280., 240., FONT_STRIP_W), (7, 6));
    }
}
