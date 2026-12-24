//! The shell's parts: the bar and its segments, the OSD, Transport, the calendar, setting rows,
//! headings and narrator lines, code blocks, stat panels, preview and session cards.

use iced::widget::{Column, Row, Space, container, row};
use iced::{Element, Length, Padding};

use crate::deco::deco;
use crate::dither::{Dith, dith};
use crate::draw;
use crate::frame::Frame;
use crate::pixel::{Glyph, paint_glyph};
use crate::press::Message;
use crate::press::{Ring, Status, press};
use crate::slider::level;
use crate::text::{Seg, display, rich, rich_role, seg, text};
use crate::tokens::{BAR_HEIGHT, CH, Ink, OSD_WIDTH, Role, SHADOW_TITLE};

/// The bar: 40px of surface with the 3px overlay seam under it, 16px in, three groups (left
/// and right share the room, the centre keeps its width), 24px between groups.
pub fn bar<'a, M: 'a>(
    left: impl IntoIterator<Item = Element<'a, M>>,
    center: impl IntoIterator<Item = Element<'a, M>>,
    right: impl IntoIterator<Item = Element<'a, M>>,
) -> Element<'a, M> {
    let grp = |items: Vec<Element<'a, M>>| {
        Row::with_children(items)
            .spacing(16)
            .align_y(iced::Alignment::Center)
    };
    let left = container(grp(left.into_iter().collect()).width(Length::Fill))
        .width(Length::FillPortion(1))
        .clip(true);
    let center = grp(center.into_iter().collect());
    // the right group shrinks to its segments so the container can push it to the right
    // edge: a Fill row would lay them out from the left of its half, just after the clock
    let right = container(grp(right.into_iter().collect()).width(Length::Shrink))
        .width(Length::FillPortion(1))
        .align_x(iced::alignment::Horizontal::Right)
        .clip(true);
    deco(
        row![left, center, right]
            .spacing(24)
            .align_y(iced::Alignment::Center)
            .height(BAR_HEIGHT - 3.),
    )
    .width(Length::Fill)
    .height(BAR_HEIGHT)
    .padding(Padding {
        top: 0.,
        right: 16.,
        bottom: 3.,
        left: 16.,
    })
    .fg(Ink::Text)
    .under(|r, b| {
        draw::rect(r, b, Ink::Surface);
        draw::rect(
            r,
            iced::Rectangle {
                y: b.y + b.height - 3.,
                height: 3.,
                ..b
            },
            Ink::Overlay,
        );
    })
    .into()
}

/// The pine ☼ mark at the bar's left end.
pub fn bar_mark<'a, M: 'a>() -> Element<'a, M> {
    text(Role::Body, "☼").ink(Ink::Pine).into()
}

/// A workspace in the bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ws {
    /// Has windows (subtle).
    #[default]
    Busy,
    /// The current one (pine band).
    On,
    /// Wants attention (love).
    Urgent,
    /// Empty (muted).
    Empty,
}

/// The workspaces: each number 1ch in from either side, no gaps; a click sends its index.
pub fn workspaces<'a, M: Message + 'a>(
    spaces: impl IntoIterator<Item = (String, Ws)>,
    on_press: impl Fn(usize) -> M + 'a,
) -> Element<'a, M> {
    Row::with_children(spaces.into_iter().enumerate().map(|(i, (name, ws))| {
        let fg = match ws {
            Ws::Busy => Ink::Subtle,
            Ws::On => Ink::Text,
            Ws::Urgent => Ink::Love,
            Ws::Empty => Ink::Muted,
        };
        press(text(Role::Body, name))
            .padding([0., CH])
            .on_press(on_press(i))
            .ring(Ring::Inside)
            .fg(move |s: Status| {
                if s.hovered && ws != Ws::On {
                    Ink::Text.color()
                } else {
                    fg.color()
                }
            })
            .paint(move |r, b, s| {
                if ws == Ws::On {
                    draw::rect(r, b, Ink::Pine);
                } else if s.hovered {
                    draw::rect(r, b, Ink::HighlightMed);
                }
            })
            .into()
    }))
    .height(18)
    .into()
}

/// The focused window's title after a muted `»`, in subtle, cut with `…`.
pub fn bar_title<'a, M: 'a>(title: impl Into<String>) -> Element<'a, M> {
    row![
        text(Role::Body, "»").ink(Ink::Muted),
        text(Role::Body, title)
            .ink(Ink::Subtle)
            .truncate()
            .width(Length::Fill),
    ]
    .spacing(CH)
    .width(Length::Fill)
    .into()
}

/// The clock and the date (muted) for the bar's centre.
pub fn bar_clock<'a, M: 'a>(time: impl Into<String>, date: impl Into<String>) -> Vec<Element<'a, M>> {
    vec![
        text(Role::Body, time).into(),
        text(Role::Body, date).ink(Ink::Muted).into(),
    ]
}

/// A bar value: a name and its value in foam (`vol 64`, `bat 87%`).
pub fn bar_value<'a, M: 'a>(name: impl Into<String>, value: impl Into<String>) -> Element<'a, M> {
    row![text(Role::Body, name), text(Role::Body, value).ink(Ink::Foam)]
        .spacing(CH)
        .into()
}

/// Now playing in iris, cut with `…` at 260px or less.
pub fn bar_playing<'a, M: 'a>(words: impl Into<String>) -> Element<'a, M> {
    // its own width up to 260px (Fill would take the bar's spare room and push the right
    // group apart)
    container(text(Role::Body, words).ink(Ink::Iris).truncate())
        .max_width(260)
        .into()
}

/// A tray slot: a 16px icon, or a dithered square when the app has no haiiro icon.
pub fn tray_icon<'a, M: 'a>(icon: Option<Element<'a, M>>, kind: Dith) -> Element<'a, M> {
    match icon {
        Some(i) => container(i).width(16).height(16).into(),
        None => dith(kind).size(16., 16.).into(),
    }
}

/// The tray: its icons 8px apart.
pub fn tray<'a, M: 'a>(icons: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    Row::with_children(icons)
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .into()
}

/// What the OSD shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Osd {
    /// A level 0..100: the track without the thumb and the number in 3ch.
    Level(String, f32),
    /// A state word, centred; `alarm` puts it in a love frame (mic muted).
    State(String, String, bool),
    /// A layout switch: `us » jp`.
    Layout(String, String),
}

/// The OSD: a 360px window, one at a time at the bottom centre, gone after 1.5s (the caller
/// times it out).
pub fn osd<'a, M: 'a>(what: Osd) -> Element<'a, M> {
    let f = Frame::new().width(OSD_WIDTH);
    match what {
        Osd::Level(name, v) => f
            .label(name)
            .push(
                row![
                    level(v / 100.),
                    text(Role::Body, format!("{:.0}", v)).right().width(3. * CH),
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            )
            .into(),
        Osd::State(name, word, alarm) => {
            let f = if alarm { f.love() } else { f };
            f.label(name)
                .push(
                    text(Role::Body, word)
                        .ink(if alarm { Ink::Love } else { Ink::Text })
                        .center()
                        .width(Length::Fill),
                )
                .into()
        }
        Osd::Layout(from, to) => f
            .label("keyboard")
            .push(
                container(rich([
                    seg(from, Ink::Muted),
                    seg(" » ", Ink::Rose),
                    seg(to, Ink::Foam),
                ]))
                .center_x(Length::Fill),
            )
            .into(),
    }
}

/// Transport: previous, play/pause (pine, wider), next, as one hairline strip of square cells.
/// `small` is the 36x28 strip of the bar hover, dashboard tile and lock screen. A side with no
/// message is disabled.
pub fn transport<'a, M: Message + 'a>(
    playing: bool,
    prev: Option<M>,
    toggle: Option<M>,
    next: Option<M>,
    small: bool,
) -> Element<'a, M> {
    let (w, h, main_w) = if small { (36., 28., 48.) } else { (48., 40., 64.) };
    let cell = |g: Glyph, m: Option<M>, main: bool, last: bool| -> Element<'a, M> {
        let width = if main { main_w } else { w };
        let off = m.is_none();
        press(Space::new().width(width).height(h))
            .on_press_maybe(m)
            .disabled(off)
            .paint(move |r, b, s: Status| {
                let (bg, fg) = if s.pressed {
                    (Some(Ink::Text), Ink::Surface)
                } else if main && s.hovered {
                    (Some(Ink::Foam), Ink::Surface)
                } else if main {
                    (Some(Ink::Pine), Ink::Text)
                } else if s.hovered {
                    (Some(Ink::HighlightMed), Ink::Text)
                } else {
                    (None, Ink::Text)
                };
                if let Some(bg) = bg {
                    draw::rect(r, b, draw::dim(bg.color(), s.disabled));
                }
                let side = 16.;
                paint_glyph(
                    r,
                    g,
                    2.,
                    (b.x + (b.width - side) / 2.).round(),
                    (b.y + (b.height - side) / 2.).round(),
                    draw::dim(fg.color(), s.disabled),
                );
                if !last {
                    draw::rect(
                        r,
                        iced::Rectangle {
                            x: b.x + b.width - crate::access::px(1.),
                            width: crate::access::px(1.),
                            ..b
                        },
                        Ink::InkHairline,
                    );
                }
            })
            .into()
    };
    let strip = row![
        cell(Glyph::Prev, prev, false, false),
        cell(
            if playing { Glyph::Pause } else { Glyph::Play },
            toggle,
            true,
            false
        ),
        cell(Glyph::Next, next, false, true),
    ];
    deco(strip)
        .padding(1.)
        .over(|r, b| draw::outline(r, b, 1., Ink::InkHairline))
        .into()
}

/// The month grid: 12px weekday heads in ink-muted, days of other months muted, today on a
/// pine band, days with events in gold. `days` are `(label, kind)` in order, Monday first.
pub fn calendar<'a, M: 'a>(heads: [&str; 7], days: Vec<(String, Day)>) -> Element<'a, M> {
    let mut rows: Vec<Element<'a, M>> = vec![
        Row::with_children(heads.iter().map(|h| {
            container(text(Role::Label, *h).ink(Ink::InkMuted))
                .center_x(Length::FillPortion(1))
                .padding([3., 0.])
                .into()
        }))
        .into(),
    ];
    for week in days.chunks(7) {
        rows.push(
            Row::with_children(week.iter().map(|(d, kind)| {
                let ink = match kind {
                    Day::Other => Ink::Muted,
                    Day::Today => Ink::Text,
                    Day::Event => Ink::Gold,
                    Day::Plain => Ink::Text,
                };
                let today = *kind == Day::Today;
                container(
                    deco(text(Role::Body, d.clone()).ink(ink).center().width(Length::Fill))
                        .width(Length::Fill)
                        .padding([3., 0.])
                        .under(move |r, b| {
                            if today {
                                draw::rect(r, b, Ink::Pine)
                            }
                        }),
                )
                .width(Length::FillPortion(1))
                .into()
            }))
            .into(),
        );
    }
    Column::with_children(rows).spacing(2).width(Length::Fill).into()
}

/// A day in [`calendar`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    /// A day of this month.
    Plain,
    /// A day of the month before or after (muted).
    Other,
    /// Today (pine band).
    Today,
    /// A day with events (gold).
    Event,
}

/// A setting row: the name, the control on the right, a 12px subtle description under the
/// name; 8px all round, a hairline on top, 24px between the columns.
///
/// ```ignore
/// SettingRow::new("automatic updates")
///     .description("Checks at 04:00 and restarts the cache if it has to.")
///     .control(Toggle::new(self.auto).on_toggle(Message::Auto))
/// ```
pub struct SettingRow<'a, M> {
    name: String,
    description: Option<String>,
    control: Option<Element<'a, M>>,
    disabled: bool,
    first: bool,
}

impl<'a, M: 'a> SettingRow<'a, M> {
    /// A row for the setting called `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            control: None,
            disabled: false,
            first: false,
        }
    }
    /// A subtle line under the name.
    pub fn description(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }
    /// The control on the right.
    pub fn control(mut self, c: impl Into<Element<'a, M>>) -> Self {
        self.control = Some(c.into());
        self
    }
    /// Does not apply right now: the words at 55% (disable the control too).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// No hairline above (a row right under a heading).
    pub fn first(mut self) -> Self {
        self.first = true;
        self
    }
}

impl<'a, M: 'a> From<SettingRow<'a, M>> for Element<'a, M> {
    fn from(s: SettingRow<'a, M>) -> Self {
        let dim = |i: Ink| draw::dim(i.color(), s.disabled);
        let mut left = Column::new().spacing(2).width(Length::Fill);
        left = left.push(
            iced::widget::text(s.name.clone())
                .color(dim(Ink::Text))
                .line_height(iced::widget::text::LineHeight::Absolute(18.into())),
        );
        if let Some(d) = s.description {
            left = left.push(
                iced::widget::text(d)
                    .size(Role::Caption.size())
                    .line_height(iced::widget::text::LineHeight::Absolute(
                        Role::Caption.line_box().into(),
                    ))
                    .color(dim(Ink::Subtle))
                    .width(Length::Fill),
            );
        }
        let mut r = Row::new().spacing(24).align_y(iced::Alignment::Center).push(left);
        if let Some(c) = s.control {
            r = r.push(c);
        }
        let first = s.first;
        deco(r)
            .width(Length::Fill)
            .padding(8.)
            .under(move |r, b| {
                if !first {
                    draw::hline(r, b.x, b.y, b.width, Ink::InkHairline)
                }
            })
            .into()
    }
}

/// KeyValueSheet: uppercase muted labels and plain values in two columns, 16px apart, rows 6px
/// apart; the label column as wide as the widest label.
pub fn kv_sheet<'a, M: 'a>(rows: Vec<(String, Element<'a, M>)>) -> Element<'a, M> {
    let widest = rows.iter().map(|(k, _)| crate::text::cells(k)).max().unwrap_or(0);
    let col = crate::text::width(Role::Label, widest);
    Column::with_children(rows.into_iter().map(|(k, v)| {
        row![
            container(text(Role::Label, k).ink(Ink::InkMuted))
                .width(col)
                .padding(Padding {
                    top: 3.,
                    ..Padding::ZERO
                }),
            container(v).width(Length::Fill),
        ]
        .spacing(16)
        .into()
    }))
    .spacing(6)
    .into()
}

/// StatTile: one number in a hairline box: a label, a big Jacquard value with a small mono
/// unit, and a note. `off` (nothing yet) draws it dashed and muted.
pub fn stat_tile<'a, M: 'a>(
    label: impl Into<String>,
    value: impl Into<String>,
    unit: Option<String>,
    note: Option<String>,
    off: bool,
) -> Element<'a, M> {
    let value_ink = if off { Ink::InkMuted } else { Ink::Text };
    let mut figure = Row::new()
        .spacing(6)
        .align_y(iced::Alignment::End)
        .push(display(value, 44.).ink(value_ink));
    if let Some(u) = unit {
        figure = figure.push(
            container(text(Role::Body, u).ink(if off { Ink::InkMuted } else { Ink::Subtle })).padding(
                Padding {
                    bottom: 4.,
                    ..Padding::ZERO
                },
            ),
        );
    }
    let mut col = Column::new()
        .spacing(6)
        .push(text(Role::Label, label).ink(Ink::InkMuted))
        .push(figure);
    if let Some(n) = note {
        col = col.push(text(Role::Caption, n).ink(Ink::Subtle).wrap().width(Length::Fill));
    }
    deco(col)
        .width(Length::Fill)
        .padding(16.)
        .over(move |r, b| {
            if off {
                draw::dashed(r, b, 1., 2., Ink::InkMuted.color())
            } else {
                draw::outline(r, b, 1., Ink::Text)
            }
        })
        .into()
}

/// A heading inside a window (`.hd`): foam, 14px above (4px for the first), 8px in, 6px under.
pub fn heading<'a, M: 'a>(words: impl Into<String>, first: bool) -> Element<'a, M> {
    container(text(Role::Body, words).ink(Ink::Foam))
        .padding(Padding {
            top: if first { 4. } else { 14. },
            right: 8.,
            bottom: 6.,
            left: 8.,
        })
        .into()
}

/// A narrator line (`.nar`): rose, second person, for empty and loading; love when it failed.
pub fn narration<'a, M: 'a>(words: impl Into<String>, failed: bool) -> Element<'a, M> {
    text(Role::Body, words)
        .ink(if failed { Ink::Love } else { Ink::Rose })
        .wrap()
        .width(Length::Fill)
        .into()
}

/// The loading marker frames, stepped by the caller (no animation of its own): `[ ▀▄ ]`.
pub const LOADING: [&str; 3] = ["[ ▀▄ ]", "[ ▄▀ ]", "[ ▀▀ ]"];

/// A loading narrator line with the bracket marker at `frame` (static under reduced motion).
pub fn loading<'a, M: 'a>(words: impl Into<String>, frame: usize) -> Element<'a, M> {
    rich([
        seg(format!("{} ", words.into()), Ink::Rose),
        seg(LOADING[frame % LOADING.len()], Ink::Muted),
    ])
}

/// `saved.` in foam, beside the button that saved.
pub fn saved<'a, M: 'a>(words: impl Into<String>) -> Element<'a, M> {
    text(Role::Body, words).ink(Ink::Foam).into()
}

/// A code block: lines of segments on base, 14px, 6px by 10px, 2px between lines. Commands
/// take PromptLine's colours; a diff takes love and foam.
pub fn code_block<'a, M: 'a>(lines: Vec<Vec<Seg>>) -> Element<'a, M> {
    deco(Column::with_children(lines.into_iter().map(|l| rich_role(Role::Code, l))).spacing(2))
        .width(Length::Fill)
        .padding([6., 10.])
        .fg(Ink::Text)
        .under(|r, b| draw::rect(r, b, Ink::Base))
        .into()
}

/// A key and its value stacked (`.kv`): the label over the value.
pub fn kv<'a, M: 'a>(key: impl Into<String>, value: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Column::with_children([text(Role::Label, key).ink(Ink::InkMuted).into(), value.into()])
        .spacing(4)
        .into()
}

/// A stat panel: cells in a grid of 1px text lines, 16px in each, `per_row` across.
pub fn stat_panel<'a, M: 'a>(per_row: usize, tiles: Vec<Element<'a, M>>) -> Element<'a, M> {
    let mut rows = Vec::new();
    let mut it = tiles.into_iter().peekable();
    while it.peek().is_some() {
        let chunk: Vec<Element<'a, M>> = it.by_ref().take(per_row.max(1)).collect();
        rows.push(
            Row::with_children(chunk.into_iter().map(|t| {
                deco(t)
                    .width(Length::FillPortion(1))
                    .padding(16.)
                    .over(|r, b| draw::outline(r, b, 1., Ink::Text))
                    .into()
            }))
            .into(),
        );
    }
    Column::with_children(rows).width(Length::Fill).into()
}

/// A preview card (`.pcard`, window and workspace previews): 220px, the picture 130px high in a
/// 2px highlight-high line, the title in 12px under it. The current one sits on overlay with
/// the pine double line.
pub fn preview_card<'a, M: Message + 'a>(
    picture: impl Into<Element<'a, M>>,
    title: impl Into<String>,
    on: bool,
    on_press: M,
) -> Element<'a, M> {
    let border = if on { 5. } else { 2. };
    let pic = deco(
        container(picture)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
    )
    .width(Length::Fill)
    .height(130)
    .padding(border)
    .over(move |r, b| {
        if on {
            draw::double_frame(r, b, Ink::Pine.color(), iced::Color::TRANSPARENT);
        } else {
            draw::outline(r, b, 2., Ink::HighlightHigh);
        }
    });
    press(
        Column::with_children([
            pic.into(),
            text(Role::Caption, title).truncate().width(Length::Fill).into(),
        ])
        .spacing(8)
        .width(Length::Fill),
    )
    .width(220)
    .padding(8.)
    .on_press(on_press)
    .paint(move |r, b, s: Status| {
        if on {
            draw::rect(r, b, Ink::Overlay)
        } else if s.hovered {
            draw::rect(r, b, Ink::HighlightLow)
        }
    })
    .into()
}

/// A Claude session card (`.sess`): a hairline box, gold while it waits on you, 8px by 10px,
/// lines 6px apart.
pub fn session_card<'a, M: 'a>(
    lines: impl IntoIterator<Item = Element<'a, M>>,
    waiting: bool,
) -> Element<'a, M> {
    deco(Column::with_children(lines).spacing(6).width(Length::Fill))
        .width(Length::Fill)
        .padding([8., 10.])
        .over(move |r, b| {
            draw::outline(
                r,
                b,
                1.,
                if waiting {
                    Ink::Gold.color()
                } else {
                    Ink::InkHairline.color()
                },
            )
        })
        .into()
}

/// The display title: Jacquard 24 at `size` with the 8px base shadow (`.title.shadowed`).
pub fn display_title<'a, M: 'a>(words: impl Into<String>, size: f32) -> Element<'a, M> {
    display(words, size).shadow(SHADOW_TITLE).into()
}

/// A prompt-line label (`.cmd`): 12px subtle with a rose `» `. A free widget's first line.
pub fn cmd<'a, M: 'a>(command: impl Into<String>) -> Element<'a, M> {
    rich_role(Role::Caption, [seg("» ", Ink::Rose), seg(command, Ink::Subtle)])
}

/// The ruled note: lines over dashed hairlines, 22px each (`.ruled`).
pub fn ruled<'a, M: 'a>(lines: impl IntoIterator<Item = String>) -> Element<'a, M> {
    Column::with_children(lines.into_iter().map(|l| {
        deco(text(Role::Body, l))
            .width(Length::Fill)
            .height(22)
            .padding(Padding {
                top: 4.,
                bottom: 2.,
                ..Padding::ZERO
            })
            .under(|r, b| {
                crate::dither::dashed_line(r, b.x, b.y + b.height - 1., b.width, Ink::InkHairline.color())
            })
            .into()
    }))
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Size;
    use iced::advanced::layout::{self, Layout};
    use iced::advanced::widget::Tree;

    use crate::draw::Renderer;

    fn block<'a>(w: f32) -> Element<'a, ()> {
        Space::new().width(w).height(10).into()
    }

    /// The bar laid out 1920px wide: each group's children, left to right, as (x, width).
    fn groups(mut bar: Element<'_, ()>) -> Vec<Vec<(f32, f32)>> {
        let renderer = Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::default(),
            iced::Pixels(16.),
        ));
        let mut tree = Tree::new(&bar);
        let node = bar.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(1920., 40.)),
        );
        // deco > row > [container > row, row, container > row]
        let row = Layout::new(&node).children().next().unwrap();
        row.children()
            .enumerate()
            .map(|(i, group)| {
                let group = if i == 1 {
                    group
                } else {
                    group.children().next().unwrap()
                };
                group
                    .children()
                    .map(|c| (c.bounds().x, c.bounds().width))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_right_group_ends_at_the_right_edge() {
        let g = groups(bar([block(10.)], [block(100.)], [block(30.), block(40.)]));
        let (x, w) = *g[2].last().unwrap();
        assert_eq!(x + w, 1920. - 16., "the last segment ends 16px in: {g:?}");
        let (x, _) = g[2][0];
        assert_eq!(x, 1920. - 16. - 40. - 16. - 30., "{g:?}");
        // now playing takes its own width, not the room between the clock and the tray
        let g = groups(bar(
            [block(10.)],
            [block(100.)],
            [bar_playing("♪ track"), block(40.)],
        ));
        let (x, w) = g[2][0];
        assert!(w < 260., "now playing shrinks to its words: {w}");
        assert_eq!(x + w + 16. + 40., 1920. - 16., "{g:?}");
    }
}
