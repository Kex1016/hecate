//! What the "you" and "region and look" pages draw their rows with: the same row as every other
//! settings page, plus the source mark, the option that changes it, and a mouse target.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{Ink, caption, deco, draw, text};
use iced::widget::{Column, Space, container, row};
use iced::{Alignment, Element, Length, Padding, Task};

use super::super::PAGE_SCROLL;
use super::super::view::PAGE_CURSOR;

/// Scrolls the page so that the row with the keys, `depth` of the way down (0 to 1), is on the
/// screen. Larger text stacks the columns, where only measuring the row says where it is.
pub fn reveal<M: Send + 'static>(depth: f32) -> Task<M> {
    if haiiro_iced::access::scale() > 1. {
        return crate::panels::common::reveal(PAGE_SCROLL, PAGE_CURSOR);
    }
    snap(depth)
}

/// [`reveal`] for a row with a form opening under it.
pub fn reveal_form<M: Send + 'static>(depth: f32) -> Task<M> {
    if haiiro_iced::access::scale() > 1. {
        return crate::panels::common::reveal_top(PAGE_SCROLL, PAGE_CURSOR);
    }
    snap(depth)
}

fn snap<M: Send + 'static>(depth: f32) -> Task<M> {
    iced::widget::operation::snap_to(
        iced::widget::Id::new(PAGE_SCROLL),
        iced::widget::scrollable::RelativeOffset { x: 0., y: depth },
    )
}

/// One row.
pub struct Line<'a, M> {
    name: String,
    desc: String,
    option: Option<String>,
    under: Option<Element<'a, M>>,
    control: Element<'a, M>,
    selected: bool,
    first: bool,
    dim: bool,
    press: Option<M>,
}

impl<'a, M: haiiro_iced::Message + 'a> Line<'a, M> {
    pub fn new(name: impl Into<String>, control: impl Into<Element<'a, M>>) -> Self {
        Line {
            name: name.into(),
            desc: String::new(),
            option: None,
            under: None,
            control: control.into(),
            selected: false,
            first: false,
            dim: false,
            press: None,
        }
    }

    pub fn desc(mut self, words: impl Into<String>) -> Self {
        self.desc = words.into();
        self
    }

    /// The Nix option that changes it, in iris.
    pub fn option(mut self, option: Option<impl Into<String>>) -> Self {
        self.option = option.map(Into::into);
        self
    }

    /// A line of its own under the description.
    pub fn under(mut self, e: impl Into<Element<'a, M>>) -> Self {
        self.under = Some(e.into());
        self
    }

    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }

    /// Right after a heading: no hairline of its own.
    pub fn first(mut self) -> Self {
        self.first = true;
        self
    }

    /// It exists, but not on this machine.
    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    /// Clicking anywhere on it.
    pub fn on_press(mut self, m: M) -> Self {
        self.press = Some(m);
        self
    }
}

impl<'a, M: haiiro_iced::Message + 'a> From<Line<'a, M>> for Element<'a, M> {
    fn from(l: Line<'a, M>) -> Self {
        let id = l.name.clone();
        let mut left = Column::new()
            .spacing(2.)
            .width(Length::Fill)
            .push(text(Role::Body, l.name).ink(if l.dim { Ink::Subtle } else { Ink::Text }));
        if !l.desc.is_empty() {
            left = left.push(
                caption(l.desc)
                    .ink(if l.dim { Ink::Muted } else { Ink::Subtle })
                    .wrap()
                    .width(Length::Fill),
            );
        }
        if let Some(o) = l.option {
            left = left.push(caption(o).ink(Ink::Iris));
        }
        if let Some(e) = l.under {
            left = left.push(e);
        }
        let (selected, first) = (l.selected, l.first);
        let body = deco(row![left, l.control].spacing(24.).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding(8.)
            .under(move |r, b| {
                if selected {
                    draw::rect(r, b, Ink::Overlay);
                }
                if !first {
                    draw::hline(r, b.x, b.y, b.width, Ink::InkHairline);
                }
            });
        let marker = text(Role::Body, if selected { "»" } else { "" })
            .ink(Ink::Rose)
            .width(CH);
        let line = row![
            container(marker).padding(Padding {
                top: 8.,
                ..Padding::ZERO
            }),
            body
        ]
        .width(Length::Fill);
        let line: Element<'a, M> = if selected {
            container(line).id(PAGE_CURSOR).into()
        } else {
            line.into()
        };
        match l.press {
            Some(m) => haiiro_iced::card(id, line).on_press(m).into(),
            None => line,
        }
    }
}

/// A heading with a quiet word at its right end.
pub fn heading<'a, M: 'a>(words: &str, aside: &str, first: bool) -> Element<'a, M> {
    let h = row![
        text(Role::Body, words).ink(Ink::Foam),
        Space::new().width(Length::Fill),
        caption(aside).ink(Ink::InkMuted),
    ]
    .align_y(Alignment::Center);
    deco(h)
        .width(Length::Fill)
        .padding(Padding {
            top: if first { 4. } else { 22. },
            right: 8.,
            bottom: 6.,
            left: CH + 8.,
        })
        .under(|r, b| draw::hline(r, b.x + CH, b.y + b.height - 1., b.width - CH, Ink::InkHairline))
        .into()
}

/// A value at the right end of a row, with its mark.
pub fn value<'a, M: 'a>(
    words: impl Into<String>,
    ink: Ink,
    mark: Option<super::super::source::Mark>,
) -> Element<'a, M> {
    let words = text(Role::Body, words).ink(ink);
    match mark {
        Some(m) => row![words, super::super::source::badge(m)]
            .spacing(CH * 1.5)
            .align_y(Alignment::Center)
            .into(),
        None => words.into(),
    }
}
