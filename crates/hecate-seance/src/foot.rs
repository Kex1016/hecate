//! What Seance says for itself, at the foot of the window: a mode's status line, and a question. It lies
//! over the last rows and never changes the size of the grid, so the program inside isn't disturbed, and
//! none of it is ever text in the grid, where it could pass for the program's.
//!
//! Both are written down as data ([`Status`], [`Question`]), so a question is the same one at the foot
//! ([`Question::view`]) and by gamepad in a gold window of its own ([`Question::by_pad`]).
//!
//! Text of a program that stands here goes through [`crate::widget::plain`] first.

use haiiro_iced::iced::widget::{Column, Row, column, container, opaque, responsive, row, space};
use haiiro_iced::iced::{self, Alignment, Background, Color, Element, Length, alignment, padding};
use haiiro_iced::pad::{Actions, Kind, RingInk, hints, hold_ring};
use haiiro_iced::text::{cells, width};
use haiiro_iced::tokens::{alpha, hex, palette};
use haiiro_iced::{Frame, Ink, Role, Seg, deco, draw, keycap, press, rich, seg, text};

/// How tall a status line is, with the line above it.
pub const STATUS: f32 = 30.;
/// Room at the left and right.
const SIDE: f32 = 10.;
/// The cell of the face.
const CELL: f32 = 8.;
/// How wide a question's window is by pad.
const WINDOW: f32 = 800.;

fn tint(ink: Ink) -> container::Style {
    container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    }
}

fn line<'a, M: 'a>(ink: Ink, thick: f32) -> Element<'a, M> {
    container(space().width(Length::Fill).height(thick))
        .style(move |_| tint(ink))
        .into()
}

/// Lays `parts` over the bottom of what it is stacked on, from the top down. The pointer doesn't reach
/// what is under it.
pub fn foot<'a, M: 'a>(parts: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    let box_ = container(Column::with_children(parts))
        .width(Length::Fill)
        .style(|_| tint(Ink::Surface));
    container(opaque(box_))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(alignment::Vertical::Bottom)
        .into()
}

/// The word that says which mode the window is in.
pub fn mode<'a, M: 'a>(word: impl Into<String>, ink: Ink) -> Element<'a, M> {
    container(text(Role::Body, word).ink(ink.on()))
        .padding([0., CELL])
        .style(move |_| tint(ink))
        .into()
}

/// A status line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    word: String,
    ink: Ink,
    left: Vec<Seg>,
    keys: Vec<(String, String)>,
    note: Option<(String, Ink)>,
    right: String,
}

impl Status {
    /// The mode in a word (`SCRL`), on pine.
    pub fn new(word: impl Into<String>) -> Self {
        Status {
            word: word.into(),
            ink: Ink::Pine,
            ..Status::default()
        }
    }

    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// Beside the mode, two blanks from what is there already.
    pub fn left(mut self, words: impl Into<String>, ink: Ink) -> Self {
        if !self.left.is_empty() {
            self.left.push(seg("  ", ink));
        }
        self.left.push(seg(words, ink));
        self
    }

    /// Beside the mode like `left`, in pieces of their own ink with nothing between them.
    pub fn all(mut self, words: impl IntoIterator<Item = Seg>) -> Self {
        if !self.left.is_empty() {
            self.left.push(seg("  ", Ink::Text));
        }
        self.left.extend(words);
        self
    }

    /// Keys, at the right (`"j k"`) and what they do. Those that
    /// don't fit are left out from the end.
    pub fn key(mut self, keys: impl Into<String>, does: impl Into<String>) -> Self {
        self.keys.push((keys.into(), does.into()));
        self
    }

    /// Words in the place of the keys.
    pub fn note(mut self, words: impl Into<String>, ink: Ink) -> Self {
        self.note = Some((words.into(), ink));
        self
    }

    /// Where you are, at the right end.
    pub fn right(mut self, words: impl Into<String>) -> Self {
        self.right = words.into();
        self
    }

    pub fn view<'a, M: 'a>(self) -> Element<'a, M> {
        let Status {
            word,
            ink,
            left,
            keys,
            note,
            right,
        } = self;
        let line_ = responsive(move |room| {
            let used = left.iter().map(|s| cells(&s.text)).sum::<usize>() + cells(&word) + cells(&right);
            let free = room.width - used as f32 * CELL - 7. * CELL;
            let middle: Element<'_, M> = match &note {
                Some((words, ink)) => text(Role::Body, words.clone())
                    .ink(*ink)
                    .truncate()
                    .right()
                    .width(Length::Fill)
                    .into(),
                None => key_hints(&keys, free),
            };
            row![
                mode(word.clone(), ink),
                container(rich(left.clone())).height(20).clip(true),
                container(middle).align_right(Length::Fill).height(20).clip(true),
                text(Role::Body, right.clone()),
            ]
            .spacing(2. * CELL)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .into()
        });
        column![
            line(Ink::InkHairline, 1.),
            container(line_).padding([0., SIDE]).height(STATUS - 1.),
        ]
        .into()
    }
}

/// Keys and what they do, with dots between, as many as fit in `room`.
pub fn key_hints<'a, M: 'a>(keys: &[(String, String)], room: f32) -> Element<'a, M> {
    let mut out = Row::new().spacing(CELL).align_y(Alignment::Center);
    let mut used = 0.;
    for (i, (keys, does)) in keys.iter().enumerate() {
        used += width(Role::Caption, cells(keys)) + 12. + CELL + width(Role::Body, cells(does));
        used += if i > 0 { 3. * CELL } else { 0. };
        if used > room {
            break;
        }
        if i > 0 {
            out = out.push(text(Role::Body, "·").ink(Ink::Muted));
        }
        if !keys.is_empty() {
            out = out.push(keycap(keys.clone()));
        }
        out = out.push(text(Role::Body, does.clone()).ink(Ink::Subtle));
    }
    out.into()
}

/// What an answer is, which says how the gamepad gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kinds {
    /// Nothing happens: `B`.
    Safe,
    /// It does what was asked: `A`, held down where it has to wake up first.
    Yes,
    /// Something else: `X`, then `Y`.
    Other,
}

/// One answer to a [`Question`].
#[derive(Clone, Debug, PartialEq)]
pub struct Answer<M> {
    kind: Kinds,
    words: String,
    key: String,
    pad: Option<String>,
    ink: Ink,
    say: M,
    awake: Option<f32>,
}

impl<M> Answer<M> {
    fn new(kind: Kinds, ink: Ink, words: impl Into<String>, key: impl Into<String>, say: M) -> Self {
        Answer {
            kind,
            words: words.into(),
            key: key.into(),
            pad: None,
            ink,
            say,
            awake: None,
        }
    }

    /// The answer that changes nothing.
    pub fn safe(words: impl Into<String>, key: impl Into<String>, say: M) -> Self {
        Self::new(Kinds::Safe, Ink::Foam, words, key, say)
    }

    /// The answer that acts, in gold.
    pub fn yes(words: impl Into<String>, key: impl Into<String>, say: M) -> Self {
        Self::new(Kinds::Yes, Ink::Gold, words, key, say)
    }

    /// Another way out.
    pub fn other(words: impl Into<String>, key: impl Into<String>, say: M) -> Self {
        Self::new(Kinds::Other, Ink::Muted, words, key, say)
    }

    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// How far it is with waking up, 0 to 1: until then it can't be pressed, and a line under it fills.
    /// By pad this is how long `A` was held.
    pub fn awake(mut self, part: f32) -> Self {
        self.awake = Some(part.clamp(0., 1.));
        self
    }

    /// The words by pad, where they are others (`hold to paste`).
    pub fn pad(mut self, words: impl Into<String>) -> Self {
        self.pad = Some(words.into());
        self
    }
}

/// Something Seance asks. It never takes the place of the grid, and it only stands in the tab it is about.
pub struct Question<'a, M> {
    ink: Ink,
    about: String,
    words: Vec<Seg>,
    note: String,
    body: Option<Element<'a, M>>,
    more: Option<Element<'a, M>>,
    answers: Vec<Answer<M>>,
    aside: String,
}

impl<'a, M: haiiro_iced::Message + 'a> Question<'a, M> {
    /// `about` is the word it opens with (`paste`), `words` are the question itself.
    pub fn new(about: impl Into<String>, words: impl IntoIterator<Item = Seg>) -> Self {
        Question {
            ink: Ink::Gold,
            about: about.into(),
            words: words.into_iter().collect(),
            note: String::new(),
            body: None,
            more: None,
            answers: Vec::new(),
            aside: String::new(),
        }
    }

    /// Something ends or is lost.
    pub fn love(mut self) -> Self {
        self.ink = Ink::Love;
        self
    }

    /// Why it asks, after the words.
    pub fn note(mut self, words: impl Into<String>) -> Self {
        self.note = words.into();
        self
    }

    /// What it is about, over the whole width: see [`sunken`].
    pub fn body(mut self, body: impl Into<Element<'a, M>>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// A line under the body, in line with the words.
    pub fn more(mut self, more: impl Into<Element<'a, M>>) -> Self {
        self.more = Some(more.into());
        self
    }

    pub fn answer(mut self, answer: Answer<M>) -> Self {
        self.answers.push(answer);
        self
    }

    /// Words after the answers.
    pub fn aside(mut self, words: impl Into<String>) -> Self {
        self.aside = words.into();
        self
    }

    /// At the foot: give it to [`foot`], with a [`Status`] after it if it has one.
    pub fn view(self) -> Element<'a, M> {
        // what isn't the first word starts under the words, unless that is all there is
        let bare = self.body.is_none() && self.more.is_none() && self.note.is_empty();
        let from = (cells(&self.about) + 1) as f32 * CELL;
        let under = if bare { 0. } else { from };
        let mut words = vec![seg(format!("{} ", self.about), self.ink)];
        words.extend(self.words);
        if !self.note.is_empty() {
            words.push(seg(format!("  {}", self.note), Ink::Subtle));
        }
        let mut all = Column::new().spacing(6).push(rich(words));
        if let Some(body) = self.body {
            all = all.push(body);
        }
        if let Some(more) = self.more {
            all = all.push(container(more).padding(padding::left(from)));
        }
        let mut answers: Vec<Element<'a, M>> = self.answers.into_iter().map(button).collect();
        if !self.aside.is_empty() {
            answers.push(text(Role::Body, self.aside).ink(Ink::Subtle).into());
        }
        let answers = Row::with_children(answers)
            .spacing(CELL)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(8);
        all = all.push(container(answers).padding(padding::left(under)));
        column![
            line(self.ink, 3.),
            container(all).padding(iced::Padding {
                top: 8.,
                right: SIDE,
                bottom: 8.,
                left: SIDE,
            }),
        ]
        .into()
    }

    /// In a window over the grid, for the couch.
    pub fn by_pad(self, kind: Kind) -> Element<'a, M> {
        let mut words = vec![seg(self.about, self.ink), seg(" ", self.ink)];
        words.extend(self.words);
        let words = words.into_iter().map(|s| {
            let words = text(Role::Body, s.text).size(24.);
            words.ink(s.ink.unwrap_or_default()).into()
        });
        let words = Row::with_children(words).wrap();
        let mut all = Column::new().spacing(18).width(Length::Fill).push(words);
        if !self.note.is_empty() {
            all = all.push(text(Role::Body, self.note).ink(Ink::Subtle).wrap());
        }
        for part in [self.body, self.more].into_iter().flatten() {
            all = all.push(part);
        }
        let (mut actions, mut others, mut held) = (Actions::new(), 0, None);
        for answer in self.answers {
            let words = answer.pad.unwrap_or(answer.words);
            actions = match (answer.kind, others) {
                // the ring has the A in it
                (Kinds::Yes, _) if answer.awake.is_some() => {
                    held = answer.awake.map(|part| (part, words));
                    actions
                }
                (Kinds::Safe, _) => actions.b(words),
                (Kinds::Yes, _) => actions.a(words),
                (Kinds::Other, 0) => actions.x(words),
                (Kinds::Other, _) => actions.y(words),
            };
            others += usize::from(answer.kind == Kinds::Other);
        }
        let mut answers = Row::new().spacing(40).align_y(Alignment::Center);
        if let Some((part, words)) = held {
            let ink = if self.ink == Ink::Love {
                RingInk::Danger
            } else {
                RingInk::Reboot
            };
            let words = text(Role::Body, words).ink(Ink::Subtle);
            let ring = row![hold_ring(part, ink, part >= 1.), words].spacing(8);
            answers = answers.push(ring.align_y(Alignment::Center));
        }
        all = all.push(answers.push(hints(&actions, kind)));
        let window = Frame::new()
            .label("seance asks")
            .tone(self.ink)
            .padding(iced::Padding {
                top: 24.,
                right: 28.,
                bottom: 20.,
                left: 28.,
            })
            .width(Length::Fill)
            .max_width(WINDOW)
            .push(all);
        container(opaque(window))
            .center(Length::Fill)
            .padding(24)
            .style(|_| container::Style {
                background: Some(Background::Color(alpha(hex(palette::BASE), 0.66))),
                ..container::Style::default()
            })
            .into()
    }
}

fn button<'a, M: haiiro_iced::Message + 'a>(answer: Answer<M>) -> Element<'a, M> {
    let Answer {
        words,
        key,
        ink,
        say,
        awake,
        ..
    } = answer;
    let asleep = awake.is_some_and(|part| part < 1.);
    let on = ink.on().color();
    let mut label = Row::new().push(text(Role::Body, words)).spacing(CELL);
    if !key.is_empty() {
        let quiet = Color { a: 0.7 * on.a, ..on };
        label = label.push(deco(text(Role::Body, key)).fg(quiet));
    }
    press(label)
        .padding([0., CELL])
        .on_press_maybe((!asleep).then_some(say))
        .disabled(asleep)
        .fg(move |_| on)
        .paint(move |r, at, s| {
            draw::rect(r, at, draw::dim(ink.color(), s.disabled));
            if let Some(part) = awake.filter(|_| asleep) {
                let line = iced::Rectangle {
                    y: at.y + at.height + 2.,
                    width: (at.width * part).round(),
                    height: 2.,
                    ..at
                };
                draw::rect(r, line, Ink::Gold);
            }
        })
        .into()
}

/// The sunken box a question shows what it is about in: what a paste would send, what still runs.
pub fn sunken<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    deco(content)
        .width(Length::Fill)
        .padding([4., 10.])
        .under(|r, at| {
            draw::rect(r, at, Ink::Base);
            draw::outline(r, at, 1., Ink::InkHairline);
        })
        .into()
}
