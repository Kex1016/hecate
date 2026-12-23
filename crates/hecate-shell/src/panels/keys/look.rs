//! Pieces the keybinds page and the cheat sheet draw alike.

use haiiro_iced::iced;
use haiiro_iced::iced::{Element, Point, Rectangle, Size};
use haiiro_iced::tokens::CH;
use haiiro_iced::{Ink, Role, deco, draw, text};
use iced::widget::{Row, Space};

/// Where the words of `query` are in `text`: byte ranges in order, none overlapping.
pub fn found(text: &str, query: &str) -> Vec<(usize, usize)> {
    let low = text.to_lowercase();
    // another length than before (İ): the places wouldn't fit the text
    if low.len() != text.len() {
        return Vec::new();
    }
    let mut out: Vec<(usize, usize)> = query
        .to_lowercase()
        .split_whitespace()
        .filter_map(|w| low.find(w).map(|i| (i, i + w.len())))
        .collect();
    out.sort_unstable();
    out.dedup_by(|b, a| b.0 < a.1);
    out
}

/// A line of text with what was typed knocked out of a gold block.
pub fn marked<'a, M: 'a>(words: &str, query: &str, ink: Ink) -> Element<'a, M> {
    let hits = found(words, query);
    if hits.is_empty() {
        return text(Role::Body, words.to_owned()).ink(ink).into();
    }
    let mut row = Row::new();
    let mut from = 0;
    for (a, b) in hits {
        if a > from {
            row = row.push(text(Role::Body, words[from..a].to_owned()).ink(ink));
        }
        let hit = text(Role::Body, words[a..b].to_owned()).ink(Ink::Base);
        row = row.push(deco(hit).under(|r, b| draw::rect(r, b, Ink::Gold)));
        from = b;
    }
    if from < words.len() {
        row = row.push(text(Role::Body, words[from..].to_owned()).ink(ink));
    }
    row.into()
}

/// Keys as boxes with a plus between them.
pub fn caps<'a, M: 'a>(keys: &str) -> Element<'a, M> {
    let mut row = Row::new().spacing(CH).align_y(iced::Alignment::Center);
    for (i, key) in super::binds::pretty(keys).split('+').enumerate() {
        if i > 0 {
            row = row.push(text(Role::Body, "+").ink(Ink::Subtle));
        }
        let cap = deco(text(Role::Body, key.to_owned()).ink(Ink::Gold))
            .padding([1., 4.])
            .under(|r, b| draw::outline(r, b, 1., Ink::Gold));
        row = row.push(cap);
    }
    row.into()
}

/// A padlock, 12 by 12: this one always keeps a set of keys.
pub fn padlock<'a, M: 'a>() -> Element<'a, M> {
    deco(Space::new().width(12.).height(12.))
        .under(|r, b| {
            let at = |x: f32, y: f32, w: f32, h: f32| {
                Rectangle::new(Point::new(b.x + x, b.y + y), Size::new(w, h))
            };
            draw::outline(r, at(3., 0., 6., 6.), 1., Ink::Subtle);
            draw::rect(r, at(0., 5., 12., 7.), Ink::Surface);
            draw::outline(r, at(0., 5., 12., 7.), 1., Ink::Subtle);
            draw::rect(r, at(5., 7., 2., 3.), Ink::Subtle);
        })
        .into()
}
