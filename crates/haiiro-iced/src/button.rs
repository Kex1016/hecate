//! InkButton: InkLink as a real button. A block of ink with the word knocked out of it.

use iced::Element;
use iced::widget::row;

use crate::draw;
use crate::press::Message;
use crate::press::{Status, press};
use crate::text::{body, text};
use crate::tokens::{CH, Ink, Role};

/// An InkButton. Gold is the one action in a window that does something (allow, apply, run);
/// love refuses or deletes; muted is the quiet way out; flat is a word that lights on hover.
///
/// ```ignore
/// InkButton::new("apply").gold().on_press(Message::Apply)
/// ```
pub struct InkButton<'a, M> {
    label: String,
    ink: Ink,
    flat: bool,
    on: bool,
    disabled: bool,
    show_focus: bool,
    on_press: Option<M>,
    id: Option<iced::advanced::widget::Id>,
    _life: std::marker::PhantomData<&'a ()>,
}

impl<'a, M: Message + 'a> InkButton<'a, M> {
    /// A text-coloured button.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ink: Ink::Text,
            flat: false,
            on: false,
            disabled: false,
            show_focus: false,
            on_press: None,
            id: None,
            _life: std::marker::PhantomData,
        }
    }

    /// The block's ink (c1-c7, or text).
    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// c3: the one action.
    pub fn gold(self) -> Self {
        self.ink(Ink::Gold)
    }

    /// c2: refuses or deletes.
    pub fn love(self) -> Self {
        self.ink(Ink::Love)
    }

    /// c1: the quiet way out.
    pub fn muted(self) -> Self {
        self.ink(Ink::Muted)
    }

    /// c5.
    pub fn pine(self) -> Self {
        self.ink(Ink::Pine)
    }

    /// c6.
    pub fn foam(self) -> Self {
        self.ink(Ink::Foam)
    }

    /// No block: a subtle word that turns text on hover (and when [`InkButton::on`]).
    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    /// A flat button that is the current choice.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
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

    /// The message a click, Enter or Space sends.
    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// An id, to focus it with `iced::widget::operation::focus`.
    pub fn id(mut self, id: impl Into<iced::advanced::widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl<'a, M: Message + 'a> From<InkButton<'a, M>> for Element<'a, M> {
    fn from(b: InkButton<'a, M>) -> Self {
        let (ink, flat, on) = (b.ink, b.flat, b.on);
        let mut p = press(body(b.label))
            .padding([0., CH])
            .on_press_maybe(b.on_press)
            .disabled(b.disabled)
            .show_focus(b.show_focus)
            .fg(move |s: Status| {
                if flat {
                    if on || s.hovered {
                        Ink::Text.color()
                    } else {
                        Ink::Subtle.color()
                    }
                } else {
                    ink.on().color()
                }
            })
            .paint(move |r, bounds, s| {
                if !flat {
                    draw::rect(r, bounds, draw::dim(ink.color(), s.disabled));
                }
            });
        if let Some(id) = b.id {
            p = p.id(id);
        }
        p.into()
    }
}

/// A row of InkButtons: 8px apart, 10px above and 4px below, 8px in (`.btns`).
pub fn button_row<'a, M: 'a>(buttons: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    iced::widget::container(row(buttons).spacing(8.))
        .padding(iced::Padding {
            top: 10.,
            right: 8.,
            bottom: 4.,
            left: 8.,
        })
        .into()
}

/// An ink block with a word or number in it, not a button: the bar's unread count.
pub fn ink_block<'a, M: 'a>(words: impl Into<String>, ink: Ink) -> Element<'a, M> {
    crate::deco::deco(text(Role::Body, words).ink(ink.on()))
        .padding([0., CH])
        .under(move |r, b| draw::rect(r, b, ink))
        .into()
}
