//! Pictures for what is shown in place of a page.

use haiiro_iced::iced::widget::space;
use haiiro_iced::iced::{Element, Point, Rectangle, Size};
use haiiro_iced::{Ink, draw};

/// A lock: `#` in the text's colour, `a` in the accent.
pub const LOCK: [&str; 12] = [
    "....####....",
    "...#....#...",
    "..#......#..",
    "..#......#..",
    "############",
    "#aaaaaaaaaa#",
    "#aaaa##aaaa#",
    "#aaaa##aaaa#",
    "#aaaaa#aaaa#",
    "#aaaaaaaaaa#",
    "#aaaaaaaaaa#",
    "############",
];
/// A torn page.
pub const TORN: [&str; 12] = [
    "#########...",
    "#aaaaaaa##..",
    "#aaaaaaa#.#.",
    "#aaaaaaa####",
    "#aaaaaaaaaa#",
    "#a#aaa#aaa##",
    "#.#...#....#",
    "...#a#.#a#..",
    "#a#aaa#aaa##",
    "#aaaaaaaaaa#",
    "#aaaaaaaaaa#",
    "############",
];

/// One of them, 36 pixels a side.
pub fn picture<'a, M: 'a>(rows: &'static [&'static str; 12], accent: Ink) -> Element<'a, M> {
    haiiro_iced::deco(space().width(36).height(36))
        .under(move |renderer, bounds| {
            const CELL: f32 = 3.;
            for (y, row) in rows.iter().enumerate() {
                for (x, cell) in row.bytes().enumerate() {
                    let ink = match cell {
                        b'#' => Ink::Text,
                        b'a' => accent,
                        _ => continue,
                    };
                    let at = Point::new(bounds.x + x as f32 * CELL, bounds.y + y as f32 * CELL);
                    draw::rect(renderer, Rectangle::new(at, Size::new(CELL, CELL)), ink.color());
                }
            }
        })
        .into()
}
