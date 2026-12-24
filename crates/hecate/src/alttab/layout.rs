//! Where the switcher's parts go: a haiiro window ("hecate: ~/windows") with one card per
//! window in a row, and a footer of key hints. All in logical pixels, from the AltTab board
//! of the haiiro canvas (the QML switcher's numbers).

use smithay::utils::{Logical, Rectangle, Size};

use crate::render::label;
use crate::render::look::Look;

/// The double frame: a 2 px line, a 1 px gap, a 2 px line.
pub const FRAME: i32 = 5;
/// The frame's lines.
pub const LINE: i32 = 2;
/// From the panel's edge to its content: the frame, 5 px of padding and 10 more.
const INSET: i32 = FRAME + 5 + 10;
/// Where the notch label starts, from the frame's inner edge.
pub const NOTCH_OFFSET: i32 = 15;

pub const CARD_W: i32 = 220;
pub const CARD_GAP: i32 = 8;
/// Padding inside a card, around the preview and the caption.
pub const CARD_PAD: i32 = 8;
pub const PREVIEW_H: i32 = 130;
/// One caption line.
pub const LINE_H: i32 = label::NOTCH_HEIGHT;
/// The window's icon in the caption, and the room after it.
pub const ICON: i32 = 16;
pub const ICON_GAP: i32 = 5;
/// The preview's frame line; the selected preview gets a second one 3 px in.
pub const PREVIEW_LINE: i32 = 2;

/// The footer: a hairline, then the hints. Keycaps are one line high plus their 1 px box.
pub const KEYCAP_H: i32 = LINE_H + 2;
pub const FOOTER_H: i32 = 1 + 6 + KEYCAP_H + 2;
/// Space between the body and the footer, and between hints.
pub const FOOTER_GAP: i32 = 10;
pub const HINT_GAP: i32 = 16;

/// The panel's top edge, as a share of the output's height (the QML switcher's margin).
pub const TOP: f64 = 0.35;
/// The widest the row of cards gets, as a share of the output's width.
pub const MAX_WIDTH: f64 = 0.9;

/// Cards narrower than the text size asks for, as long as fewer than this many are in view.
const ENOUGH: i32 = 3;

/// The row of cards on one output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    look: Look,
    card: Size<i32, Logical>,
    preview_h: i32,
    /// How many whole cards fit.
    pub fit: usize,
}

impl Row {
    /// The row on an output `width` wide. Larger text makes the cards larger, but not so large
    /// that hardly any of them fit.
    pub fn new(width: i32, look: Look) -> Row {
        let gap = look.px(CARD_GAP);
        let room = (width as f64 * MAX_WIDTH).floor() as i32 - 2 * inset(look);
        let w = ((room + gap) / ENOUGH - gap).clamp(CARD_W, look.px(CARD_W));
        let pads = 2 * look.px(CARD_PAD);
        // The preview keeps its shape.
        let preview_h = PREVIEW_H * (w - pads) / (CARD_W - 2 * CARD_PAD);
        let h = pads + preview_h + look.px(CARD_PAD) + look.px(LINE_H);
        Row {
            look,
            card: (w, h).into(),
            preview_h,
            fit: ((room + gap) / (w + gap)).max(1) as usize,
        }
    }
}

/// From the panel's edge to its content.
fn inset(look: Look) -> i32 {
    FRAME + look.px(INSET - FRAME)
}

/// The first card to show so `index` is in view, moving as little as possible from
/// `first`: the ListView's `positionViewAtIndex(Contain)`.
pub fn scroll(first: usize, index: usize, fit: usize, count: usize) -> usize {
    let fit = fit.max(1);
    let last_start = count.saturating_sub(fit);
    let first = if index < first {
        index
    } else if index >= first + fit {
        index + 1 - fit
    } else {
        first
    };
    first.min(last_start)
}

/// One card on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card {
    /// Index in the switcher's list.
    pub index: usize,
    pub rect: Rectangle<i32, Logical>,
    /// The preview's box, frame included.
    pub preview: Rectangle<i32, Logical>,
    /// The caption line's top-left.
    pub caption: Rectangle<i32, Logical>,
}

/// Everything the switcher draws on one output, in global logical coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub output: String,
    pub panel: Rectangle<i32, Logical>,
    pub cards: Vec<Card>,
    /// The footer's area: below the hairline, inside the padding.
    pub footer: Rectangle<i32, Logical>,
}

impl Geometry {
    /// Lay the switcher out on an output at `output_geo`: `count` windows, the cards of `row` from
    /// `first` on, and a footer `footer_w` wide if there is room.
    pub fn new(
        output: String,
        output_geo: Rectangle<i32, Logical>,
        row: Row,
        count: usize,
        first: usize,
        footer_w: i32,
    ) -> Geometry {
        let px = |length| row.look.px(length);
        let (inset, pad, gap) = (inset(row.look), px(CARD_PAD), px(CARD_GAP));
        let (card, foot_h) = (row.card, px(FOOTER_H));
        let shown = count.saturating_sub(first).min(row.fit);
        let row_w = (shown as i32 * (card.w + gap) - gap).max(0);
        let body_w = (footer_w + px(20)).min(output_geo.size.w - 2 * inset).max(row_w);
        let w = body_w + 2 * inset;
        let h = inset + card.h + px(FOOTER_GAP) + foot_h + px(5) + FRAME;
        let x = output_geo.loc.x + (output_geo.size.w - w) / 2;
        let y = output_geo.loc.y + (output_geo.size.h as f64 * TOP).round() as i32;
        // Too tall for the output (a tiny one): keep it on screen.
        let y = y.min(output_geo.loc.y + (output_geo.size.h - h).max(0));
        let panel = Rectangle::new((x, y).into(), (w, h).into());
        let row_x = x + inset + (body_w - row_w) / 2;
        let cards = (0..shown)
            .map(|i| {
                let loc = (row_x + i as i32 * (card.w + gap), y + inset);
                let rect = Rectangle::new(loc.into(), card);
                let preview = Rectangle::new(
                    (loc.0 + pad, loc.1 + pad).into(),
                    (card.w - 2 * pad, row.preview_h).into(),
                );
                let caption = Rectangle::new(
                    (loc.0 + pad, loc.1 + pad + row.preview_h + pad).into(),
                    (card.w - 2 * pad, px(LINE_H)).into(),
                );
                Card {
                    index: first + i,
                    rect,
                    preview,
                    caption,
                }
            })
            .collect();
        let side = FRAME + px(5);
        let foot = (x + side, y + h - side - foot_h);
        let footer = Rectangle::new(foot.into(), (w - 2 * side, foot_h).into());
        Geometry {
            output,
            panel,
            cards,
            footer,
        }
    }

    /// The card under a point.
    pub fn card_at(&self, pos: smithay::utils::Point<f64, Logical>) -> Option<usize> {
        self.cards
            .iter()
            .find(|c| c.rect.to_f64().contains(pos))
            .map(|c| c.index)
    }
}

/// Where a window `size` goes inside `area`: as large as fits, aspect kept, centred.
pub fn fit(
    size: smithay::utils::Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    if size.w <= 0 || size.h <= 0 || area.size.w <= 0 || area.size.h <= 0 {
        return Rectangle::new(area.loc, (0, 0).into());
    }
    let zoom = (area.size.w as f64 / size.w as f64).min(area.size.h as f64 / size.h as f64);
    let w = ((size.w as f64 * zoom).round() as i32).clamp(1, area.size.w);
    let h = ((size.h as f64 * zoom).round() as i32).clamp(1, area.size.h);
    Rectangle::new(
        (
            area.loc.x + (area.size.w - w) / 2,
            area.loc.y + (area.size.h - h) / 2,
        )
            .into(),
        (w, h).into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((0, 0).into(), (w, h).into())
    }

    fn row(width: i32) -> Row {
        Row::new(width, Look::default())
    }

    fn geometry(w: i32, h: i32, count: usize, first: usize, footer_w: i32) -> Geometry {
        Geometry::new("o".into(), out(w, h), row(w), count, first, footer_w)
    }

    #[test]
    fn card_height_matches_the_board() {
        // 8 + 130 + 8 + one 18 px line + 8
        assert_eq!(row(1920).card.h, 172);
    }

    #[test]
    fn a_1920_output_fits_seven_cards() {
        // 0.9 × 1920 = 1728, less 40 of inset: 1688 → 7 × 228 − 8 = 1588 fits, 8 doesn't.
        assert_eq!(row(1920).fit, 7);
        assert_eq!(row(300).fit, 1, "always at least one");
    }

    #[test]
    fn the_panel_is_centred_at_a_third_of_the_height() {
        let g = geometry(1920, 1080, 3, 0, 300);
        let row = 3 * CARD_W + 2 * CARD_GAP;
        assert_eq!(g.panel.size.w, row + 2 * INSET);
        assert_eq!(g.panel.loc.x, (1920 - g.panel.size.w) / 2);
        assert_eq!(g.panel.loc.y, 378);
        assert_eq!(g.cards.len(), 3);
        assert_eq!(g.cards[0].rect.loc.x, g.panel.loc.x + INSET);
        assert_eq!(g.cards[1].rect.loc.x - g.cards[0].rect.loc.x, CARD_W + CARD_GAP);
        // The footer sits inside the frame, under the cards.
        assert!(g.footer.loc.y >= g.cards[0].rect.loc.y + 172 + FOOTER_GAP);
        assert_eq!(
            g.footer.loc.y + g.footer.size.h,
            g.panel.loc.y + g.panel.size.h - FRAME - 5
        );
    }

    #[test]
    fn a_wide_footer_widens_the_panel_and_centres_the_cards() {
        let g = geometry(1920, 1080, 1, 0, 500);
        assert_eq!(g.panel.size.w, 520 + 2 * INSET);
        let card = g.cards[0].rect;
        assert_eq!(card.loc.x - g.panel.loc.x, INSET + (520 - CARD_W) / 2);
    }

    #[test]
    fn only_whole_cards_from_first_are_laid_out() {
        let g = geometry(1920, 1080, 12, 4, 300);
        let idx: Vec<usize> = g.cards.iter().map(|c| c.index).collect();
        assert_eq!(idx, (4..11).collect::<Vec<_>>());
        assert!(g.panel.size.w <= 1920);
    }

    #[test]
    fn scrolling_keeps_the_selection_in_view() {
        assert_eq!(scroll(0, 3, 7, 12), 0);
        assert_eq!(scroll(0, 7, 7, 12), 1, "one past the end scrolls by one");
        assert_eq!(scroll(5, 2, 7, 12), 2, "back before the start");
        assert_eq!(scroll(0, 11, 7, 12), 5, "wrapping to the end");
        assert_eq!(scroll(5, 0, 7, 12), 0, "wrapping to the start");
        assert_eq!(scroll(9, 9, 7, 3), 0, "the list shrank");
    }

    #[test]
    fn card_at_finds_the_card_under_the_pointer() {
        let g = geometry(1920, 1080, 2, 0, 300);
        let c = g.cards[1].rect;
        let p = (c.loc.x as f64 + 5., c.loc.y as f64 + 5.).into();
        assert_eq!(g.card_at(p), Some(1));
        let gap = (
            g.cards[0].rect.loc.x as f64 + CARD_W as f64 + 2.,
            c.loc.y as f64 + 5.,
        )
            .into();
        assert_eq!(g.card_at(gap), None);
    }

    #[test]
    fn fit_keeps_the_aspect_and_centres() {
        let area = Rectangle::new((10, 20).into(), (200, 100).into());
        let r = fit((1920, 1080).into(), area);
        assert_eq!(r.size, (178, 100).into());
        assert_eq!(r.loc, (21, 20).into());
        let tall = fit((300, 900).into(), area);
        assert_eq!(tall.size, (33, 100).into());
        assert_eq!(fit((0, 10).into(), area).size, (0, 0).into());
    }

    #[test]
    fn a_short_output_keeps_the_panel_on_screen() {
        let g = geometry(800, 300, 2, 0, 300);
        assert!(g.panel.loc.y + g.panel.size.h <= 300);
        assert!(g.panel.loc.y >= 0);
    }
}
