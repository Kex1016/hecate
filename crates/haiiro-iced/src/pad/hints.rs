//! The hint strip at the foot of every pad overlay, built from the actions a panel declares, never
//! written by hand.

use iced::Element;
use iced::widget::{Row, row};

use super::glyph::{Glyph, Scale, glyph_ink};
use super::input::Kind;
use crate::text::body;
use crate::tokens::Ink;

/// Gap between two hints.
const HINT_GAP: f32 = 40.;
/// Gap between a hint's glyph and its words.
const GLYPH_GAP: f32 = 10.;
/// Gap between two glyphs of one hint (LB RB).
const PAIR_GAP: f32 = 4.;

/// What a panel does with the pad, in words for its hint strip. Unset actions get no hint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    moves: Option<String>,
    a: Option<String>,
    b: Option<String>,
    x: Option<String>,
    y: Option<String>,
    tabs: Option<String>,
    triggers: Option<String>,
    menu: Option<String>,
    shell: Option<String>,
}

impl Actions {
    /// No actions.
    pub fn new() -> Self {
        Self::default()
    }
    /// Stick and D-pad (only worth a hint where moving isn't obvious: the square menu).
    pub fn moves(mut self, does: impl Into<String>) -> Self {
        self.moves = Some(does.into());
        self
    }
    /// A.
    pub fn a(mut self, does: impl Into<String>) -> Self {
        self.a = Some(does.into());
        self
    }
    /// B.
    pub fn b(mut self, does: impl Into<String>) -> Self {
        self.b = Some(does.into());
        self
    }
    /// X.
    pub fn x(mut self, does: impl Into<String>) -> Self {
        self.x = Some(does.into());
        self
    }
    /// Y.
    pub fn y(mut self, does: impl Into<String>) -> Self {
        self.y = Some(does.into());
        self
    }
    /// LB / RB.
    pub fn tabs(mut self, does: impl Into<String>) -> Self {
        self.tabs = Some(does.into());
        self
    }
    /// LT / RT.
    pub fn triggers(mut self, does: impl Into<String>) -> Self {
        self.triggers = Some(does.into());
        self
    }
    /// Menu (Start on a 360).
    pub fn menu(mut self, does: impl Into<String>) -> Self {
        self.menu = Some(does.into());
        self
    }
    /// The shell button (View + Menu, Back + Start on a 360).
    pub fn shell(mut self, does: impl Into<String>) -> Self {
        self.shell = Some(does.into());
        self
    }

    /// The hints in strip order: move, A, B, X, Y, LB/RB, LT/RT, Menu, shell button.
    pub fn list(&self, kind: Kind) -> Vec<(Vec<Glyph>, &str)> {
        [
            (vec![Glyph::StickL, Glyph::Dpad], &self.moves),
            (vec![Glyph::A], &self.a),
            (vec![Glyph::B], &self.b),
            (vec![Glyph::X], &self.x),
            (vec![Glyph::Y], &self.y),
            (vec![Glyph::Lb, Glyph::Rb], &self.tabs),
            (vec![Glyph::Lt, Glyph::Rt], &self.triggers),
            (vec![Glyph::menu(kind)], &self.menu),
            (vec![Glyph::shell(kind)], &self.shell),
        ]
        .into_iter()
        .filter_map(|(g, does)| does.as_deref().map(|d| (g, d)))
        .collect()
    }
}

/// The hint strip for `actions`, with the glyphs of the pad in use: 24px glyphs, 16px words in
/// the subtle ink, 40px between hints.
pub fn hints<'a, M: 'a>(actions: &Actions, kind: Kind) -> Element<'a, M> {
    let ink = Ink::Subtle.color();
    let items = actions.list(kind).into_iter().map(|(glyphs, does)| {
        let marks =
            Row::with_children(glyphs.into_iter().map(|g| glyph_ink(g, Scale::X1, ink))).spacing(PAIR_GAP);
        row![marks, body(does.to_string()).ink(Ink::Subtle)]
            .spacing(GLYPH_GAP)
            .align_y(iced::Alignment::Center)
            .into()
    });
    Row::with_children(items)
        .spacing(HINT_GAP)
        .align_y(iced::Alignment::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_order_and_pad_kind() {
        let a = Actions::new()
            .b("back")
            .a("select")
            .menu("options")
            .tabs("pages")
            .shell("hold");
        let one: Vec<_> = a
            .list(Kind::One)
            .into_iter()
            .map(|(g, d)| (g, d.to_string()))
            .collect();
        assert_eq!(
            one,
            vec![
                (vec![Glyph::A], "select".into()),
                (vec![Glyph::B], "back".into()),
                (vec![Glyph::Lb, Glyph::Rb], "pages".into()),
                (vec![Glyph::Menu], "options".into()),
                (vec![Glyph::Shell], "hold".into()),
            ]
        );
        let x360 = a.list(Kind::X360);
        assert_eq!(x360[3].0, vec![Glyph::Start]);
        assert_eq!(x360[4].0, vec![Glyph::Shell360]);
        assert!(Actions::new().list(Kind::One).is_empty());
    }
}
