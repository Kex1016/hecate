//! The bars and graphs, drawn with the thresholds the shell's meters use.

use haiiro_iced::iced::widget::Space;
use haiiro_iced::iced::{Element, Length, Rectangle};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{deco, draw, slider};

use crate::fmt::tone;

/// A 10px track filled to `fraction`: text, gold from 70%, love from 90%.
pub fn bar<'a, M: 'a>(fraction: f32) -> Element<'a, M> {
    let ink = tone(fraction);
    deco(Space::new())
        .width(Length::Fill)
        .height(slider::TRACK)
        .under(move |r, b| slider::paint_track(r, b, fraction, ink, ink))
        .into()
}

/// A bar in one fixed ink, for a series the thresholds don't apply to (cache, zram).
pub fn bar_in<'a, M: 'a>(fraction: f32, ink: Ink) -> Element<'a, M> {
    deco(Space::new())
        .width(Length::Fill)
        .height(slider::TRACK)
        .under(move |r, b| slider::paint_track(r, b, fraction, Ink::Text, ink))
        .into()
}

/// Columns: 6px wide, 2px apart.
pub const COLUMN: f32 = 6.;
pub const PITCH: f32 = 8.;

/// How many columns fit in `width`.
pub fn columns_in(width: f32) -> usize {
    ((width + (PITCH - COLUMN)) / PITCH).floor().max(0.) as usize
}

/// A graph filling the width it is given: one column per value, the newest on the right, the
/// older ones cut off the left. `values` are 0..1. `tone_of` picks each column's ink.
pub fn graph<'a, M: 'a>(
    values: Vec<f32>,
    height: f32,
    tone_of: impl Fn(f32) -> Ink + 'a,
) -> Element<'a, M> {
    deco(Space::new())
        .width(Length::Fill)
        .height(height)
        .under(move |r, b: Rectangle| {
            let n = columns_in(b.width);
            let shown = &values[values.len().saturating_sub(n)..];
            let x0 = (b.x + b.width - (shown.len() as f32 * PITCH - (PITCH - COLUMN))).round();
            for (i, v) in shown.iter().enumerate() {
                let h = (v.clamp(0., 1.) * height).round().max(1.);
                let rect = Rectangle {
                    x: x0 + i as f32 * PITCH,
                    y: (b.y + height - h).round(),
                    width: COLUMN,
                    height: h,
                };
                draw::rect(r, rect, tone_of(*v));
            }
        })
        .into()
}

/// A graph in one ink.
pub fn graph_in<'a, M: 'a>(values: Vec<f32>, height: f32, ink: Ink) -> Element<'a, M> {
    graph(values, height, move |_| ink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_their_pitch() {
        assert_eq!(columns_in(6.), 1);
        assert_eq!(columns_in(14.), 2);
        assert_eq!(columns_in(13.), 1);
        assert_eq!(columns_in(0.), 0);
    }
}
