//! haiiro's design tokens: the palette, the inks made of it, type, space, borders, the shell's
//! fixed sizes and the transition timings. Names follow the design system's `tokens.json`.

use iced::Color;

use crate::access::{self, TextSize};

/// The palette (Rosé Pine, main), one `0xrrggbb` per colour, by its name in `tokens.json`.
pub mod palette {
    /// `color-base`: the night sky everything sits on.
    pub const BASE: u32 = 0x191724;
    /// `color-surface`: window fill and the label notch.
    pub const SURFACE: u32 = 0x1f1d2e;
    /// `color-overlay`: raised layers, the selected row's band, the bar's seam.
    pub const OVERLAY: u32 = 0x26233a;
    /// `color-muted`: labels and quiet text. 3.4:1 on base.
    pub const MUTED: u32 = 0x6e6a86;
    /// `color-subtle`: secondary text that must stay readable at 16px.
    pub const SUBTLE: u32 = 0x908caa;
    /// `color-text`: body text and hairlines.
    pub const TEXT: u32 = 0xe0def4;
    /// `color-love`: critical, failed, the prompt's `@`.
    pub const LOVE: u32 = 0xeb6f92;
    /// `color-gold`: it needs you; commands.
    pub const GOLD: u32 = 0xf6c177;
    /// `color-rose`: narration and the `»` arrow.
    pub const ROSE: u32 = 0xebbcba;
    /// `color-pine`: the signature colour; frames and the current thing.
    pub const PINE: u32 = 0x31748f;
    /// `color-foam`: values, paths, headings inside windows, done.
    pub const FOAM: u32 = 0x9ccfd8;
    /// `color-iris`: files, arguments, media.
    pub const IRIS: u32 = 0xc4a7e7;
    /// `color-highlight-low`: the band under a focused field.
    pub const HIGHLIGHT_LOW: u32 = 0x21202e;
    /// `color-highlight-med`: hover bands, inactive cells.
    pub const HIGHLIGHT_MED: u32 = 0x403d52;
    /// `color-highlight-high`: the strongest highlight.
    pub const HIGHLIGHT_HIGH: u32 = 0x524f67;
    /// Pine under stronger contrast (the main palette's lighter pine).
    pub const PINE_STRONG: u32 = 0x3e8fb0;

    /// Every colour, by its token name.
    pub const ALL: [(&str, u32); 15] = [
        ("base", BASE),
        ("surface", SURFACE),
        ("overlay", OVERLAY),
        ("muted", MUTED),
        ("subtle", SUBTLE),
        ("text", TEXT),
        ("love", LOVE),
        ("gold", GOLD),
        ("rose", ROSE),
        ("pine", PINE),
        ("foam", FOAM),
        ("iris", IRIS),
        ("highlight-low", HIGHLIGHT_LOW),
        ("highlight-med", HIGHLIGHT_MED),
        ("highlight-high", HIGHLIGHT_HIGH),
    ];
}

/// A palette entry as an iced colour.
pub const fn hex(value: u32) -> Color {
    Color::from_rgb8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// A colour by what it is used for. `C1`..`C8` are the design system's ink classes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ink {
    /// Body text.
    #[default]
    Text,
    /// Secondary text that must stay readable at 16px.
    Subtle,
    /// c1: labels and quiet info. 3.4:1 on base, so labels only.
    Muted,
    /// c2: the `@` of a prompt, critical, refuses or deletes.
    Love,
    /// c3: commands, "it needs you", the one button that acts.
    Gold,
    /// c4: narration and the `»` arrow.
    Rose,
    /// c5: the window frame, the current thing. Borders and short words only.
    Pine,
    /// c6: paths, values, headings inside windows, done.
    Foam,
    /// c7: files, arguments, media.
    Iris,
    /// c8: the night sky; knocked-out text.
    Base,
    /// The window fill; text on the light inks.
    Surface,
    /// Raised layers and the selected row's band.
    Overlay,
    /// The band under a focused field.
    HighlightLow,
    /// Hover bands, inactive cells.
    HighlightMed,
    /// The strongest highlight.
    HighlightHigh,
    /// `ink-muted`: text at 55%: kv labels, counts, inactive chips.
    InkMuted,
    /// `ink-hairline`: text at 25%: hairlines between rows.
    InkHairline,
    /// `ink-track`: text at 14%: the empty part of a track.
    InkTrack,
}

impl Ink {
    /// c1, labels.
    pub const C1: Ink = Ink::Muted;
    /// c2, love.
    pub const C2: Ink = Ink::Love;
    /// c3, gold.
    pub const C3: Ink = Ink::Gold;
    /// c4, rose.
    pub const C4: Ink = Ink::Rose;
    /// c5, pine.
    pub const C5: Ink = Ink::Pine;
    /// c6, foam.
    pub const C6: Ink = Ink::Foam;
    /// c7, iris.
    pub const C7: Ink = Ink::Iris;
    /// c8, base.
    pub const C8: Ink = Ink::Base;

    /// The colour itself, stepped up when stronger contrast is on.
    pub fn color(self) -> Color {
        use palette::*;
        if access::strong() {
            match self {
                Ink::Muted => return hex(SUBTLE),
                Ink::Subtle => return hex(TEXT),
                Ink::Pine => return hex(PINE_STRONG),
                Ink::Overlay => return hex(HIGHLIGHT_MED),
                Ink::InkMuted => return alpha(hex(TEXT), 0.85),
                Ink::InkHairline => return alpha(hex(TEXT), 0.7),
                Ink::InkTrack => return alpha(hex(TEXT), 0.3),
                _ => {}
            }
        }
        match self {
            Ink::Text => hex(TEXT),
            Ink::Subtle => hex(SUBTLE),
            Ink::Muted => hex(MUTED),
            Ink::Love => hex(LOVE),
            Ink::Gold => hex(GOLD),
            Ink::Rose => hex(ROSE),
            Ink::Pine => hex(PINE),
            Ink::Foam => hex(FOAM),
            Ink::Iris => hex(IRIS),
            Ink::Base => hex(BASE),
            Ink::Surface => hex(SURFACE),
            Ink::Overlay => hex(OVERLAY),
            Ink::HighlightLow => hex(HIGHLIGHT_LOW),
            Ink::HighlightMed => hex(HIGHLIGHT_MED),
            Ink::HighlightHigh => hex(HIGHLIGHT_HIGH),
            Ink::InkMuted => alpha(hex(TEXT), 0.55),
            Ink::InkHairline => alpha(hex(TEXT), 0.25),
            Ink::InkTrack => alpha(hex(TEXT), 0.14),
        }
    }

    /// What is written on a block of this ink (an InkButton, a band): text on pine, muted and
    /// the dark inks, surface on the light ones. Under stronger contrast pine and muted are
    /// light enough that surface reads better on them.
    pub fn on(self) -> Ink {
        if access::strong() && matches!(self, Ink::Muted | Ink::Pine) {
            return Ink::Surface;
        }
        match self {
            Ink::Muted | Ink::Pine | Ink::Base | Ink::Surface | Ink::Overlay => Ink::Text,
            Ink::HighlightLow | Ink::HighlightMed | Ink::HighlightHigh => Ink::Text,
            _ => Ink::Surface,
        }
    }
}

impl From<Ink> for Color {
    fn from(ink: Ink) -> Color {
        ink.color()
    }
}

impl From<Ink> for iced::Background {
    fn from(ink: Ink) -> iced::Background {
        iced::Background::Color(ink.color())
    }
}

/// A colour at an opacity.
pub const fn alpha(color: Color, a: f32) -> Color {
    Color {
        a: color.a * a,
        ..color
    }
}

/// `veil-heavy`: base at 55%, under the dither veil of a full-screen panel.
pub const VEIL_HEAVY: Color = alpha(hex(palette::BASE), 0.55);
/// `clearing-fill`: base at 94%, the solid middle of a free widget's clearing.
pub const CLEARING_FILL: Color = alpha(hex(palette::BASE), 0.94);

/// A type style from the design system. Sizes are CSS pixels; the bitmap face is crisp at 16 and
/// 32 and softer in between, as on the site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    /// 16px, everything.
    #[default]
    Body,
    /// 32px: the mono face at 2x. Big readouts, names.
    Nav,
    /// 48px: the mono face at 3x. The one line a full-screen panel asks for.
    Ask,
    /// 20px: a key stat's value.
    ValueLg,
    /// 14px uppercase with tracking: stat block headings.
    HeadingSm,
    /// 14px: code blocks, progress heads, table cells, footers of dense widgets.
    Code,
    /// 13px: dense list rows.
    Small,
    /// 12px uppercase with tracking: kv labels, list group headings, table heads.
    Label,
    /// 12px: hints, descriptions, chips, key caps, footers.
    Caption,
    /// 11px uppercase with tracking: badges.
    Badge,
}

impl Role {
    /// Font size in pixels, before the program's scale factor.
    ///
    /// Under larger text a role below the body size grows less than the rest: at large it is 16
    /// pixels on screen, at larger 24 (a badge 16), so every role lands on a size the face is
    /// drawn well at and none outgrows the factor.
    pub fn size(self) -> f32 {
        let normal = self.normal_size();
        match access::current().text {
            TextSize::Large if normal < 16. => access::px(16.),
            TextSize::Large if self == Role::ValueLg => access::px(24.),
            TextSize::Larger if self == Role::Badge => access::px(16.),
            TextSize::Larger if normal < 16. => access::px(24.),
            _ => normal,
        }
    }

    /// The size the design system gives it.
    pub const fn normal_size(self) -> f32 {
        match self {
            Role::Body => 16.,
            Role::Nav => 32.,
            Role::Ask => 48.,
            Role::ValueLg => 20.,
            Role::HeadingSm | Role::Code => 14.,
            Role::Small => 13.,
            Role::Label | Role::Caption => 12.,
            Role::Badge => 11.,
        }
    }

    /// Whether the role is written in capitals.
    pub const fn caps(self) -> bool {
        matches!(self, Role::HeadingSm | Role::Label | Role::Badge)
    }

    /// Extra space after each glyph of a role in capitals, as a whole pixel: 0.08em. None for a
    /// badge: its glyphs are 5.5px wide and drawn on a 6px step, which already holds the half
    /// pixel its 0.06em adds (6.16px on the boards).
    pub fn tracking(self) -> f32 {
        match self {
            // one screen pixel at large, two at larger
            Role::HeadingSm | Role::Label => {
                access::snap(if access::scale() < 2. { access::px(1.) } else { 1. })
            }
            _ => 0.,
        }
    }

    /// The line box: 1.15 times the size, as a whole pixel so the bitmap face never lands
    /// between rows.
    pub fn line_box(self) -> f32 {
        line_box(self.size())
    }

    /// 1ch of the mono face at this size.
    pub fn ch(self) -> f32 {
        self.size() / 2.
    }
}

/// The line box of a font size: 1.15 times the size, rounded to a whole pixel.
pub fn line_box(size: f32) -> f32 {
    (size * LINE_HEIGHT).round()
}

/// Line height of every style.
pub const LINE_HEIGHT: f32 = 1.15;
/// 1ch at the body size: the mono face is 8 pixels wide.
pub const CH: f32 = 8.;
/// The body line box (16px at 1.15).
pub const LINE: f32 = 18.;

/// `space-1`: chip gaps, progress label gap.
pub const SPACE_1: f32 = 4.;
/// `space-2`: heading to content.
pub const SPACE_2: f32 = 8.;
/// `space-3`: card padding, list gaps.
pub const SPACE_3: f32 = 12.;
/// `space-4`: stat panel cell padding.
pub const SPACE_4: f32 = 16.;
/// `space-6`: between blocks.
pub const SPACE_6: f32 = 24.;
/// `space-8`: between nav links.
pub const SPACE_8: f32 = 32.;
/// `space-12`: content inset.
pub const SPACE_12: f32 = 50.;
/// `space-20`: a window's margin to the viewport.
pub const SPACE_20: f32 = 80.;

/// `border-hairline`: stat panels, tracks, chips.
pub const BORDER_HAIRLINE: f32 = 1.;
/// `border-divider`: a seam in overlay (the bar's bottom edge).
pub const BORDER_DIVIDER: f32 = 3.;
/// `border-window`: the double frame, drawn as 2px of ink, 1px of surface, 2px of ink.
pub const BORDER_WINDOW: f32 = 5.;

/// `bar-height`: the one bar.
pub const BAR_HEIGHT: f32 = 40.;
/// `toast-width`.
pub const TOAST_WIDTH: f32 = 420.;
/// Gap between stacked toasts, so the window labels clear each other.
pub const TOAST_GAP: f32 = 22.;
/// `osd-width`.
pub const OSD_WIDTH: f32 = 360.;
/// `panel-width`: summoned panels (launcher, clipboard, ask, sessions).
pub const PANEL_WIDTH: f32 = 640.;
/// `transport-cell`: a transport button (36 in the small strip); play/pause is 64 (48 small).
pub const TRANSPORT_CELL: f32 = 48.;
/// Width of a Modal.
pub const MODAL_WIDTH: f32 = 520.;
/// Width of a wide Modal.
pub const MODAL_WIDTH_WIDE: f32 = 896.;
/// `dither-tile`: the 2x2 checker of the veil repeats every 4px (8 for `.dith.big`).
pub const DITHER_TILE: f32 = 4.;
/// `free-clearing-x`: how far a free widget's clearing reaches past its content, sideways.
pub const FREE_CLEARING_X: f32 = 36.;
/// `free-clearing-y`: the same, above and below.
pub const FREE_CLEARING_Y: f32 = 28.;
/// `pixel-cell`: one square of a pixel shape (10 for large cells).
pub const PIXEL_CELL: f32 = 8.;
/// `pixel-gap`: the gap between pixel cells and spark columns.
pub const PIXEL_GAP: f32 = 2.;
/// `glyph-target`: hit target of a bare glyph button.
pub const GLYPH_TARGET: f32 = 44.;
/// `blob-cell`: one block of the background.
pub const BLOB_CELL: f32 = 6.;
/// `shadow-title`, `shadow-art`: the hard base offset under a display title or art.
pub const SHADOW_TITLE: f32 = 8.;
/// `shadow-free`: the hard base offset under every glyph of a free widget.
pub const SHADOW_FREE: f32 = 2.;
/// Opacity of anything disabled or not applicable right now.
pub const DISABLED: f32 = 0.55;
/// Width of the foam focus outline, and how far out it sits.
pub const FOCUS_RING: f32 = 2.;

/// `pixelate-duration`, in milliseconds.
pub const PIXELATE_MS: u64 = 500;
/// `pixelate-steps`: coarse frames before sharp.
pub const PIXELATE_STEPS: u32 = 4;
/// `pixelate-cell-start`: the coarsest cell, in pixels.
pub const PIXELATE_CELL_START: f32 = 16.;
/// `pixelate-stagger`: delay between items that pixelate in as a group, in milliseconds.
pub const PIXELATE_STAGGER_MS: u64 = 60;
/// How long the OSD stays, in milliseconds.
pub const OSD_MS: u64 = 1500;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_the_design_system() {
        assert_eq!(palette::BASE, 0x191724);
        assert_eq!(palette::SURFACE, 0x1f1d2e);
        assert_eq!(palette::PINE, 0x31748f);
        assert_eq!(palette::TEXT, 0xe0def4);
        assert_eq!(hex(palette::PINE), Color::from_rgb8(0x31, 0x74, 0x8f));
    }

    #[test]
    fn line_boxes_are_whole_pixels() {
        assert_eq!(Role::Body.line_box(), 18.);
        assert_eq!(Role::Nav.line_box(), 37.);
        assert_eq!(Role::Caption.line_box(), 14.);
        assert_eq!(Role::Code.line_box(), 16.);
        assert_eq!(Role::Badge.line_box(), 13.);
    }

    fn with(text: TextSize, strong: bool) {
        access::set(access::Access { text, strong });
    }

    #[test]
    fn larger_text_lands_on_whole_steps() {
        // what each role measures on screen at large and at larger
        for (role, large, larger) in [
            (Role::Body, 24., 32.),
            (Role::Nav, 48., 64.),
            (Role::ValueLg, 24., 40.),
            (Role::Code, 16., 24.),
            (Role::Small, 16., 24.),
            (Role::Caption, 16., 24.),
            (Role::Label, 16., 24.),
            (Role::Badge, 16., 16.),
        ] {
            with(TextSize::Large, false);
            assert!((role.size() * access::scale() - large).abs() < 0.01, "{role:?}");
            with(TextSize::Larger, false);
            assert!((role.size() * access::scale() - larger).abs() < 0.01, "{role:?}");
        }
    }

    #[test]
    fn stronger_contrast_raises_the_quiet_inks() {
        with(TextSize::Normal, true);
        assert_eq!(Ink::Muted.color(), hex(palette::SUBTLE));
        assert_eq!(Ink::Subtle.color(), hex(palette::TEXT));
        assert!(Ink::InkHairline.color().a > 0.5);
        for filled in [Ink::Muted, Ink::Pine] {
            assert_eq!(filled.on(), Ink::Surface);
        }
        // every block of ink still has writing that reads better on it than the other colour
        let luminance = |c: Color| {
            let l = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
        };
        let ratio = |a: Ink, b: Ink| {
            let (x, y) = (luminance(a.color()), luminance(b.color()));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        for filled in [Ink::Muted, Ink::Pine, Ink::Foam, Ink::Gold, Ink::Love] {
            assert!(ratio(filled, filled.on()) >= 4.5, "{filled:?}");
        }
    }

    #[test]
    fn light_inks_carry_surface() {
        assert_eq!(Ink::Gold.on(), Ink::Surface);
        assert_eq!(Ink::Pine.on(), Ink::Text);
        assert_eq!(Ink::Muted.on(), Ink::Text);
    }
}
