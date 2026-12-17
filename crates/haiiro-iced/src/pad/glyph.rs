//! Controller glyphs, pad icons and the held-A ring, as pixel art (see `art.rs`, generated).

use std::sync::OnceLock;

use iced::{Color, Element, Point, Rectangle, Size};

use super::art;
use super::input::Kind;
use crate::draw::{self, Renderer};
use crate::pixel::shape;
use crate::tokens::Ink;

/// The three sizes pad art is shown at: whole multiples of its 24px grid only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scale {
    /// 24px: rows, the bar, hint strips.
    #[default]
    X1,
    /// 48px: tiles.
    X2,
    /// 72px: the square menu.
    X3,
}

impl Scale {
    /// Logical pixels per art pixel.
    pub fn cell(self) -> f32 {
        match self {
            Scale::X1 => 1.,
            Scale::X2 => 2.,
            Scale::X3 => 3.,
        }
    }
    /// The side of a 24-pixel picture at this scale.
    pub fn px(self) -> f32 {
        24. * self.cell()
    }
}

/// A controller glyph, in the order of `art::GLYPHS`. Face buttons are discs in their haiiro ink
/// with the letter cut out; the rest take the ink they are drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Dpad,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    /// The D-pad with up and down lit.
    DpadUd,
    /// The D-pad with left and right lit.
    DpadLr,
    StickL,
    StickR,
    /// Ring and diamond, ours: shown only with `gamepad.button = "guide"`.
    Guide,
    /// View (One).
    View,
    /// Menu (One).
    Menu,
    /// Back (360).
    Back,
    /// Start (360).
    Start,
    /// View + Menu pressed together, 48x24: the shell button.
    Shell,
    /// Back + Start, 48x24: the shell button on a 360.
    Shell360,
}

impl Glyph {
    /// Every glyph, in table order.
    pub const ALL: [Glyph; 24] = [
        Glyph::A,
        Glyph::B,
        Glyph::X,
        Glyph::Y,
        Glyph::Lb,
        Glyph::Rb,
        Glyph::Lt,
        Glyph::Rt,
        Glyph::Dpad,
        Glyph::DpadUp,
        Glyph::DpadDown,
        Glyph::DpadLeft,
        Glyph::DpadRight,
        Glyph::DpadUd,
        Glyph::DpadLr,
        Glyph::StickL,
        Glyph::StickR,
        Glyph::Guide,
        Glyph::View,
        Glyph::Menu,
        Glyph::Back,
        Glyph::Start,
        Glyph::Shell,
        Glyph::Shell360,
    ];

    /// View, or Back on a 360.
    pub fn view(kind: Kind) -> Glyph {
        match kind {
            Kind::One => Glyph::View,
            Kind::X360 => Glyph::Back,
        }
    }
    /// Menu, or Start on a 360.
    pub fn menu(kind: Kind) -> Glyph {
        match kind {
            Kind::One => Glyph::Menu,
            Kind::X360 => Glyph::Start,
        }
    }
    /// The shell button's pair glyph for the pad in use.
    pub fn shell(kind: Kind) -> Glyph {
        match kind {
            Kind::One => Glyph::Shell,
            Kind::X360 => Glyph::Shell360,
        }
    }

    fn entry(self) -> &'static (&'static str, Option<&'static str>, &'static [&'static str]) {
        &art::GLYPHS[self as usize]
    }
    /// Its rows, `#` for ink.
    pub fn rows(self) -> &'static [&'static str] {
        self.entry().2
    }
    /// Its own ink (the face buttons, Guide), if it has one.
    pub fn ink(self) -> Option<Ink> {
        self.entry().1.map(token)
    }
    /// Its width in art pixels (24, or 48 for the pairs).
    pub fn width(self) -> usize {
        self.rows()[0].len()
    }
    /// What a screen reader should say for it.
    pub fn name(self, kind: Kind) -> &'static str {
        match self {
            Glyph::A => "A",
            Glyph::B => "B",
            Glyph::X => "X",
            Glyph::Y => "Y",
            Glyph::Lb => "LB",
            Glyph::Rb => "RB",
            Glyph::Lt => "LT",
            Glyph::Rt => "RT",
            Glyph::Dpad | Glyph::DpadUp | Glyph::DpadDown | Glyph::DpadLeft | Glyph::DpadRight => "D-pad",
            Glyph::DpadUd => "D-pad up and down",
            Glyph::DpadLr => "D-pad left and right",
            Glyph::StickL => "left stick",
            Glyph::StickR => "right stick",
            Glyph::Guide => "Guide",
            Glyph::View => "View",
            Glyph::Menu => "Menu",
            Glyph::Back => "Back",
            Glyph::Start => "Start",
            Glyph::Shell | Glyph::Shell360 => match kind {
                Kind::One => "View and Menu",
                Kind::X360 => "Back and Start",
            },
        }
    }
}

/// A pad icon (v2, 24x24), in the order of `art::ICONS`. Outlines from pixelarticons (MIT,
/// Gerrit Halfmann) except bluetooth and record; the dithered shade is haiiro's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Home,
    Search,
    Quick,
    Bell,
    Media,
    Windows,
    Screenshot,
    Record,
    Power,
    Sleep,
    Reboot,
    Logout,
    Games,
    Apps,
    Settings,
    Pad,
    Gamemode,
    Volume,
    Wifi,
    Bluetooth,
    Mic,
    Back,
    Check,
}

impl Icon {
    /// Every icon, in table order.
    pub const ALL: [Icon; 23] = [
        Icon::Home,
        Icon::Search,
        Icon::Quick,
        Icon::Bell,
        Icon::Media,
        Icon::Windows,
        Icon::Screenshot,
        Icon::Record,
        Icon::Power,
        Icon::Sleep,
        Icon::Reboot,
        Icon::Logout,
        Icon::Games,
        Icon::Apps,
        Icon::Settings,
        Icon::Pad,
        Icon::Gamemode,
        Icon::Volume,
        Icon::Wifi,
        Icon::Bluetooth,
        Icon::Mic,
        Icon::Back,
        Icon::Check,
    ];

    fn entry(self) -> &'static (&'static str, Option<&'static str>, &'static [&'static str]) {
        &art::ICONS[self as usize]
    }
    /// Its rows: `#` outline, `o` dithered shade, `@` solid shade.
    pub fn rows(self) -> &'static [&'static str] {
        self.entry().2
    }
    /// The shade's ink, if it has a shade.
    pub fn shade(self) -> Option<Ink> {
        self.entry().1.map(token)
    }
    /// Its name in the icon set (`home`, `gamemode`...).
    pub fn name(self) -> &'static str {
        self.entry().0
    }
}

fn token(name: &str) -> Ink {
    match name {
        "foam" => Ink::Foam,
        "love" => Ink::Love,
        "pine" => Ink::Pine,
        "gold" => Ink::Gold,
        "iris" => Ink::Iris,
        "rose" => Ink::Rose,
        "subtle" => Ink::Subtle,
        _ => Ink::Text,
    }
}

/// Paints `rows` at `origin`, `cell` pixels per art pixel; `ink` picks each character's colour.
pub fn paint_rows(
    renderer: &mut Renderer,
    rows: &[&str],
    origin: Point,
    cell: f32,
    ink: impl Fn(u8) -> Option<Color>,
) {
    for (y, row) in rows.iter().enumerate() {
        let bytes = row.as_bytes();
        let mut x = 0;
        while x < bytes.len() {
            let Some(color) = ink(bytes[x]) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < bytes.len() && bytes[x] == bytes[start] {
                x += 1;
            }
            draw::rect(
                renderer,
                Rectangle::new(
                    Point::new(origin.x + start as f32 * cell, origin.y + y as f32 * cell),
                    Size::new((x - start) as f32 * cell, cell),
                ),
                color,
            );
        }
    }
}

/// Paints glyph `g` at `origin`; glyphs without an ink of their own take `ink`.
pub fn paint_glyph(renderer: &mut Renderer, g: Glyph, scale: Scale, origin: Point, ink: Color) {
    let color = g.ink().map_or(ink, Ink::color);
    paint_rows(renderer, g.rows(), origin, scale.cell(), |c| {
        (c == b'#').then_some(color)
    });
}

/// Paints icon `i` at `origin`: the outline in `ink`, the shade in its accent.
pub fn paint_icon(renderer: &mut Renderer, i: Icon, scale: Scale, origin: Point, ink: Color, shade: bool) {
    let accent = i.shade().map(Ink::color);
    paint_rows(renderer, i.rows(), origin, scale.cell(), |c| match c {
        b'#' => Some(ink),
        b'o' | b'@' if shade => accent,
        _ => None,
    });
}

/// A controller glyph in the text ink (face buttons and Guide in their own).
pub fn glyph<'a, M: 'a>(g: Glyph, scale: Scale) -> Element<'a, M> {
    glyph_ink(g, scale, Ink::Text.color())
}

/// A controller glyph; parts without an ink of their own take `ink`.
pub fn glyph_ink<'a, M: 'a>(g: Glyph, scale: Scale, ink: Color) -> Element<'a, M> {
    let w = g.width() as f32 * scale.cell();
    shape(w, scale.px(), move |r, b| {
        paint_glyph(r, g, scale, b.position(), ink)
    })
}

/// A pad icon: the outline in the text ink, the shade in its accent.
pub fn icon<'a, M: 'a>(i: Icon, scale: Scale) -> Element<'a, M> {
    icon_ink(i, scale, Ink::Text.color())
}

/// A pad icon with its outline in `ink` (the shade keeps its accent).
pub fn icon_ink<'a, M: 'a>(i: Icon, scale: Scale, ink: Color) -> Element<'a, M> {
    shape(scale.px(), scale.px(), move |r, b| {
        paint_icon(r, i, scale, b.position(), ink, true)
    })
}

/// The ring's ink: the action's (love for quit and shut down, gold for reboot).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RingInk {
    #[default]
    Danger,
    Reboot,
    Plain,
}

impl RingInk {
    /// The ink.
    pub fn ink(self) -> Ink {
        match self {
            RingInk::Danger => Ink::Love,
            RingInk::Reboot => Ink::Gold,
            RingInk::Plain => Ink::Foam,
        }
    }
}

/// The held-A ring's side at 1x.
pub const RING: usize = 40;

/// Which part of the ring each of its 40x40 pixels is: 0 nothing, 1 A, 2 rumble tick, or
/// 3 + the ring step (0..24) it belongs to.
fn ring_map() -> &'static [[u8; RING]; RING] {
    static MAP: OnceLock<[[u8; RING]; RING]> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = [[0u8; RING]; RING];
        let c = 20.;
        for (y, row) in map.iter_mut().enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                let dx = x as f32 + 0.5 - c;
                let dy = y as f32 + 0.5 - c;
                let d = (dx * dx + dy * dy).sqrt();
                if d > 14.5 && d <= 18. {
                    let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.);
                    *v = 3 + ((turn * 24.).floor() as u8).min(23);
                }
            }
        }
        for (y, row) in Glyph::A.rows().iter().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    map[y + 8][x + 8] = 1;
                }
            }
        }
        for (x0, y0, x1, y1) in [(0, 17, 2, 23), (38, 17, 40, 23), (17, 0, 23, 2), (17, 38, 23, 40)] {
            for row in map.iter_mut().take(y1).skip(y0) {
                for v in row.iter_mut().take(x1).skip(x0) {
                    *v = 2;
                }
            }
        }
        map
    })
}

/// Paints the held-A ring at `origin`: `progress` 0..1 (shown in whole 1/24 steps), the track
/// in highlight-high, the fill in the action's ink, A in foam, and when `done` the four rumble
/// ticks.
pub fn paint_ring(
    renderer: &mut Renderer,
    progress: f32,
    ink: RingInk,
    done: bool,
    scale: Scale,
    origin: Point,
) {
    let filled = (progress.clamp(0., 1.) * 24.).round() as u8;
    let track = Ink::HighlightHigh.color();
    let fill = ink.ink().color();
    let face = Ink::Foam.color();
    let map = ring_map();
    let rows: Vec<String> = map
        .iter()
        .map(|row| {
            row.iter()
                .map(|&v| match v {
                    0 => '.',
                    1 => 'a',
                    2 if done => 'f',
                    2 => '.',
                    s if s - 3 < filled => 'f',
                    _ => 't',
                })
                .collect()
        })
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    paint_rows(renderer, &rows, origin, scale.cell(), |c| match c {
        b'a' => Some(face),
        b'f' => Some(fill),
        b't' => Some(track),
        _ => None,
    });
}

/// The held-A ring, 40x40 at 1x (see [`paint_ring`]).
pub fn hold_ring<'a, M: 'a>(progress: f32, ink: RingInk, done: bool) -> Element<'a, M> {
    hold_ring_at(progress, ink, done, Scale::X1)
}

/// [`hold_ring`] at a scale.
pub fn hold_ring_at<'a, M: 'a>(progress: f32, ink: RingInk, done: bool, scale: Scale) -> Element<'a, M> {
    let side = RING as f32 * scale.cell();
    shape(side, side, move |r, b| {
        paint_ring(r, progress, ink, done, scale, b.position())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camel(e: impl std::fmt::Debug) -> String {
        format!("{e:?}")
    }

    #[test]
    fn tables_match_the_enums() {
        assert_eq!(art::GLYPHS.len(), Glyph::ALL.len());
        for (i, g) in Glyph::ALL.iter().enumerate() {
            assert_eq!(*g as usize, i);
            assert_eq!(art::GLYPHS[i].0, camel(g));
            assert_eq!(g.rows().len(), 24);
            assert!(g.rows().iter().all(|r| r.len() == g.width()));
        }
        assert_eq!(Glyph::Shell.width(), 48);
        assert_eq!(art::ICONS.len(), Icon::ALL.len());
        for (i, ic) in Icon::ALL.iter().enumerate() {
            assert_eq!(*ic as usize, i);
            assert_eq!(art::ICONS[i].0, camel(ic));
            assert_eq!(ic.rows().len(), 24);
            assert!(ic.rows().iter().all(|r| r.len() == 24));
        }
    }

    #[test]
    fn face_buttons_have_their_inks() {
        assert_eq!(Glyph::A.ink(), Some(Ink::Foam));
        assert_eq!(Glyph::B.ink(), Some(Ink::Love));
        assert_eq!(Glyph::X.ink(), Some(Ink::Pine));
        assert_eq!(Glyph::Y.ink(), Some(Ink::Gold));
        assert_eq!(Glyph::Guide.ink(), Some(Ink::Iris));
        assert_eq!(Glyph::Lb.ink(), None);
    }

    #[test]
    fn pad_kind_picks_the_glyphs() {
        assert_eq!(Glyph::view(Kind::X360), Glyph::Back);
        assert_eq!(Glyph::menu(Kind::One), Glyph::Menu);
        assert_eq!(Glyph::shell(Kind::X360), Glyph::Shell360);
    }

    #[test]
    fn ring_has_24_steps() {
        let map = ring_map();
        let mut seen = [0usize; 24];
        for row in map {
            for &v in row {
                if v >= 3 {
                    seen[(v - 3) as usize] += 1;
                }
            }
        }
        assert!(seen.iter().all(|n| *n > 0), "every step has pixels: {seen:?}");
    }
}
