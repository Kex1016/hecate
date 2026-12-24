//! Chips, toggles, badges, status badges and key caps.

use iced::widget::row;
use iced::{Element, Padding};

use crate::deco::deco;
use crate::draw;
use crate::press::Message;
use crate::press::{Status as PressStatus, press};
use crate::text::text;
use crate::tokens::{Ink, Role};

fn chip_paint(r: &mut draw::Renderer, b: iced::Rectangle, on: bool, hover: bool) {
    if on || hover {
        draw::outline(r, b, 1., Ink::Text);
    } else {
        draw::dashed(r, b, 1., 2., Ink::InkMuted.color());
    }
}

fn chip_words(label: &str, on: bool) -> String {
    if on {
        format!("✓ {label}")
    } else {
        label.to_string()
    }
}

/// Padding of a chip, its 1px border included: 6px sideways, and the 12px line centred in a
/// 19px line box (`line-height: 1.6`).
const CHIP_PAD: Padding = Padding {
    top: 4.,
    right: 7.,
    bottom: 3.,
    left: 7.,
};

/// A chip: a dashed ink-muted word, or a solid one with a check when on. Context chips, filters.
pub fn chip<'a, M: 'a>(label: impl Into<String>, on: bool) -> Element<'a, M> {
    deco(text(Role::Caption, chip_words(&label.into(), on)))
        .padding(CHIP_PAD)
        .fg(if on { Ink::Text } else { Ink::InkMuted })
        .under(move |r, b| chip_paint(r, b, on, false))
        .into()
}

/// The design system's Toggle: a chip used as a switch, the state in words.
///
/// ```ignore
/// Toggle::new(self.wifi).on_toggle(Message::Wifi)
/// ```
pub struct Toggle<'a, M> {
    checked: bool,
    words: (String, String),
    on_toggle: Option<Box<dyn Fn(bool) -> M + 'a>>,
    disabled: bool,
    show_focus: bool,
}

impl<'a, M: Message + 'a> Toggle<'a, M> {
    /// A toggle showing `checked`, with the words on and off.
    pub fn new(checked: bool) -> Self {
        Self {
            checked,
            words: ("on".into(), "off".into()),
            on_toggle: None,
            disabled: false,
            show_focus: false,
        }
    }

    /// The words for each state (`"shown"`, `"hidden"`).
    pub fn words(mut self, on: impl Into<String>, off: impl Into<String>) -> Self {
        self.words = (on.into(), off.into());
        self
    }

    /// The message for the new state.
    pub fn on_toggle(mut self, f: impl Fn(bool) -> M + 'a) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }

    /// Takes no input and draws at 55%.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Draws the focus outline (galleries).
    pub fn show_focus(mut self, show: bool) -> Self {
        self.show_focus = show;
        self
    }
}

impl<'a, M: Message + 'a> From<Toggle<'a, M>> for Element<'a, M> {
    fn from(t: Toggle<'a, M>) -> Self {
        let checked = t.checked;
        let word = if checked { &t.words.0 } else { &t.words.1 };
        let message = t.on_toggle.as_ref().map(|f| f(!checked));
        press(text(Role::Caption, chip_words(word, checked)))
            .padding(CHIP_PAD)
            .on_press_maybe(message)
            .disabled(t.disabled)
            .show_focus(t.show_focus)
            .fg(move |s: PressStatus| {
                if checked || s.hovered {
                    Ink::Text.color()
                } else {
                    Ink::InkMuted.color()
                }
            })
            .paint(move |r, b, s| {
                let mut color_on = checked || s.hovered;
                if s.disabled {
                    color_on = checked;
                }
                if color_on {
                    draw::outline(r, b, 1., draw::dim(Ink::Text.color(), s.disabled));
                } else {
                    draw::dashed(r, b, 1., 2., draw::dim(Ink::InkMuted.color(), s.disabled));
                }
            })
            .into()
    }
}

/// A badge beside a heading: 11px capitals in a hairline box.
pub fn badge<'a, M: 'a>(label: impl Into<String>, ink: Ink) -> Element<'a, M> {
    deco(text(Role::Badge, label).ink(ink))
        .padding([1., 7.])
        .under(move |r, b| draw::outline(r, b, 1., ink))
        .into()
}

/// What a status badge says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    /// Fine: `✓` in foam.
    Ok,
    /// Working: `>` in text.
    Busy,
    /// Needs a look: `!` in gold.
    Warn,
    /// Failed: `×` in love.
    Bad,
    /// Not running: `·` in ink-muted, dashed.
    Off,
}

impl Status {
    /// The StageList glyph.
    pub fn glyph(self) -> &'static str {
        match self {
            Status::Ok => "✓",
            Status::Busy => ">",
            Status::Warn => "!",
            Status::Bad => "×",
            Status::Off => "·",
        }
    }

    /// Its ink.
    pub fn ink(self) -> Ink {
        match self {
            Status::Ok => Ink::Foam,
            Status::Busy => Ink::Text,
            Status::Warn => Ink::Gold,
            Status::Bad => Ink::Love,
            Status::Off => Ink::InkMuted,
        }
    }
}

/// A badge that says a state: the glyph, a word, the state's ink.
pub fn status_badge<'a, M: 'a>(status: Status, word: impl Into<String>) -> Element<'a, M> {
    let ink = status.ink();
    deco(row![text(Role::Badge, status.glyph()), text(Role::Badge, word)].spacing(6.))
        .padding([1., 7.])
        .fg(ink)
        .under(move |r, b| {
            if status == Status::Off {
                draw::dashed(r, b, 1., 2., ink.color());
            } else {
                draw::outline(r, b, 1., ink);
            }
        })
        .into()
}

/// A key cap: 12px in subtle, in an ink-muted hairline, 16px line.
pub fn keycap<'a, M: 'a>(key: impl Into<String>) -> Element<'a, M> {
    deco(text(Role::Caption, key).ink(Ink::Subtle))
        .padding([2., 5.])
        .under(|r, b| draw::outline(r, b, 1., Ink::InkMuted))
        .into()
}
