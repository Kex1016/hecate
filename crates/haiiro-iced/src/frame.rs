//! The window frame: everything in haiiro sits in one.

use iced::widget::{Column, Row, Space, column, row};
use iced::{Element, Length, Padding, Point, Rectangle, Size};

use crate::chip::keycap;
use crate::deco::deco;
use crate::draw;
use crate::prompt::PromptLine;
use crate::text::{Seg, cells, draw_segs, seg, text};
use crate::tokens::{CH, Ink, LINE, Role};

/// The design system's Window: a surface with the 5px double frame, a label that sits on the
/// frame's top edge, the content, and an optional footer of key hints.
///
/// ```ignore
/// Frame::new()
///     .label("setup: storage")
///     .width(640)
///     .push(heading("where the cache lives").first())
///     .push(prompt_field(&self.bucket, Message::Bucket).label("bucket"))
///     .foot(hint("tab", "next"))
///     .foot(hint("enter", "continue"))
/// ```
///
/// The frame colour carries meaning: pine by default, [`Frame::love`] for something destructive
/// or failed, [`Frame::gold`] when the user is needed, [`Frame::foam`] for something finished.
/// The label hangs 4px above the frame's box, as on the site; leave room for it.
pub struct Frame<'a, M> {
    tone: Ink,
    label: Vec<Seg>,
    children: Vec<Element<'a, M>>,
    foot: Vec<Element<'a, M>>,
    foot_right: Vec<Element<'a, M>>,
    pad: Padding,
    gap: f32,
    width: Length,
    height: Length,
    max_width: f32,
}

impl<'a, M: 'a> Default for Frame<'a, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, M: 'a> Frame<'a, M> {
    /// A pine frame with no label.
    pub fn new() -> Self {
        Self {
            tone: Ink::Pine,
            label: Vec::new(),
            children: Vec::new(),
            foot: Vec::new(),
            foot_right: Vec::new(),
            pad: Padding::new(10.),
            gap: 0.,
            width: Length::Shrink,
            height: Length::Shrink,
            max_width: f32::INFINITY,
        }
    }

    /// The label on the top edge, in text colour: `setup: disk`, `notify: discord`.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = vec![seg(label, Ink::Text)];
        self
    }

    /// A label in several inks: `notify: ` then the app in foam.
    pub fn label_segs(mut self, segs: impl IntoIterator<Item = impl Into<Seg>>) -> Self {
        self.label = segs.into_iter().map(Into::into).collect();
        self
    }

    /// A prompt as the label: `@ ~/attic » status`.
    pub fn prompt(mut self, line: PromptLine) -> Self {
        self.label = line.segments();
        self
    }

    /// The frame colour.
    pub fn tone(mut self, tone: Ink) -> Self {
        self.tone = tone;
        self
    }

    /// A love frame: destructive, critical, failed.
    pub fn love(self) -> Self {
        self.tone(Ink::Love)
    }

    /// A gold frame: the user is needed.
    pub fn gold(self) -> Self {
        self.tone(Ink::Gold)
    }

    /// A foam frame: finished.
    pub fn foam(self) -> Self {
        self.tone(Ink::Foam)
    }

    /// Space between the content's children (0 by default; parts carry their own padding).
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// The `.widget` layout: 8px between the content's children.
    pub fn widget(self) -> Self {
        self.gap(8.)
    }

    /// Padding of the content (10px by default).
    pub fn padding(mut self, pad: impl Into<Padding>) -> Self {
        self.pad = pad.into();
        self
    }

    /// The frame's width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// The frame's height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// The widest the frame may be.
    pub fn max_width(mut self, max: f32) -> Self {
        self.max_width = max;
        self
    }

    /// Adds a child to the content column.
    pub fn push(mut self, child: impl Into<Element<'a, M>>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Adds children to the content column.
    pub fn extend(mut self, children: impl IntoIterator<Item = Element<'a, M>>) -> Self {
        self.children.extend(children);
        self
    }

    /// Adds something to the footer, usually a [`hint`].
    pub fn foot(mut self, child: impl Into<Element<'a, M>>) -> Self {
        self.foot.push(child.into());
        self
    }

    /// Adds something to the right end of the footer (what the window saves to or sends).
    pub fn foot_right(mut self, child: impl Into<Element<'a, M>>) -> Self {
        self.foot_right.push(child.into());
        self
    }
}

impl<'a, M: 'a> From<Frame<'a, M>> for Element<'a, M> {
    fn from(f: Frame<'a, M>) -> Self {
        let fill = f.height == Length::Fill || matches!(f.height, Length::FillPortion(_));
        let content = Column::with_children(f.children)
            .spacing(f.gap)
            .padding(f.pad)
            .width(Length::Fill)
            .height(if fill { Length::Fill } else { Length::Shrink });
        let mut inner = column![content].width(Length::Fill);
        if !f.foot.is_empty() || !f.foot_right.is_empty() {
            let mut foot = Row::with_children(f.foot)
                .spacing(16.)
                .align_y(iced::Alignment::Center);
            if !f.foot_right.is_empty() {
                foot = foot.push(Space::new().width(Length::Fill)).extend(f.foot_right);
            }
            inner = inner.push(
                deco(foot.width(Length::Fill))
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 6.,
                        right: 10.,
                        bottom: 2.,
                        left: 10.,
                    })
                    .fg(Ink::InkMuted)
                    .under(|r, b| draw::hline(r, b.x, b.y, b.width, Ink::InkHairline)),
            );
        }
        let tone = f.tone.color();
        let label = f.label;
        deco(inner.height(if fill { Length::Fill } else { Length::Shrink }))
            .width(f.width)
            .height(f.height)
            .max_width(f.max_width)
            .padding(10.)
            .under(move |r, b| draw::double_frame(r, b, tone, Ink::Surface.color()))
            .over(move |r, b| {
                if label.is_empty() {
                    return;
                }
                let n: usize = label.iter().map(|s| cells(&s.text)).sum();
                // the notch: 15px into the padding box, 1ch of surface either side, centred on
                // the frame's top edge
                let notch = Rectangle::new(
                    Point::new(b.x + 20., b.y - 4.),
                    Size::new(n as f32 * CH + 2. * CH, LINE),
                );
                draw::rect(r, notch, Ink::Surface);
                draw_segs(
                    r,
                    &label,
                    Point::new(notch.x + CH, notch.y),
                    Role::Body,
                    Ink::Text.color(),
                    Rectangle::INFINITE,
                );
            })
            .into()
    }
}

/// A frame with a label, for the shortest calls: `frame("notify: discord")`.
pub fn frame<'a, M: 'a>(label: impl Into<String>) -> Frame<'a, M> {
    Frame::new().label(label)
}

/// A key hint for a frame's footer: a key cap and what the key does.
pub fn hint<'a, M: 'a>(key: impl Into<String>, does: impl Into<String>) -> Element<'a, M> {
    row![keycap(key), text(Role::Caption, does)]
        .spacing(6.)
        .align_y(iced::Alignment::Center)
        .into()
}
