//! What Scry draws around mpv (the ScryVideo and ScryAudio boards): the seek bar with the
//! buffer, chapter cuts, the a-b loop and a thumbnail where the pointer is; the transport line;
//! the video's side pane (chapters, sound, subtitles, picture) and the audio playlist.

use std::path::Path;

use haiiro_iced::iced::widget::canvas::{self, Canvas};
use haiiro_iced::iced::widget::{Column, Row, container, image, responsive, space};
use haiiro_iced::iced::{
    Alignment, Background, Border, Element, Length, Padding, Point, Rectangle, Renderer, Size, Theme, mouse,
};
use haiiro_iced::pointer::{self, Act, By};
use haiiro_iced::{Ink, Role, Slider, card, hr, keycap, rich, scroll, seg, text};
use hecate_scry::{Playback, info::clock};

use super::{Media, TrackKind};
use crate::app::Message;

/// The seek bar's height, the gold a-b line included.
pub const BAR_H: f32 = 16.;
/// The side pane's width.
pub const PANE_W: f32 = 320.;
/// The hover thumbnail's width.
pub const PREVIEW_W: u32 = 192;

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

/// The seek bar's facts, in seconds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bar {
    pub position: f64,
    pub duration: f64,
    pub cached_until: Option<f64>,
    pub cuts: Vec<f64>,
    pub ab: (Option<f64>, Option<f64>),
    pub hover: Option<f32>,
}

impl Bar {
    pub fn of(p: &Playback, m: &Media) -> Bar {
        Bar {
            position: p.position.unwrap_or(0.),
            duration: p.duration.unwrap_or(0.),
            cached_until: m.cached_until,
            cuts: m.chapters.iter().map(|c| c.time).filter(|t| *t > 0.).collect(),
            ab: m.ab,
            hover: m.hover,
        }
    }

    /// Where `t` sits along `width`.
    pub fn x(&self, t: f64, width: f32) -> f32 {
        if self.duration <= 0. {
            return 0.;
        }
        ((t / self.duration).clamp(0., 1.) as f32 * width).round()
    }
}

/// Seek bar pointer state: whether the mouse is over the bar, and the finger that is on it.
#[derive(Default)]
pub struct Over(bool, Option<By>);

impl canvas::Program<Message> for Bar {
    type State = Over;

    fn update(
        &self,
        st: &mut Over,
        ev: &canvas::Event,
        b: Rectangle,
        c: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let at = |p: Point| (p.x / b.width.max(1.)).clamp(0., 1.);
        // A finger looks along the bar and seeks where it is lifted: seeking at each step of
        // it would stutter.
        let along = |p: Point| at(Point::new(p.x - b.x, 0.));
        match pointer::act(ev) {
            Some(Act::Down(by @ By::Finger(_))) if st.1.is_none_or(|held| held == by) => {
                let held = st.1.take();
                if let Some(p) = c.position_in(b) {
                    st.1 = Some(by);
                    return Some(canvas::Action::publish(Message::SeekHover(Some(at(p)))).and_capture());
                }
                return held.map(|_| canvas::Action::publish(Message::SeekHover(None)));
            }
            Some(Act::Moved(by, p)) if st.1 == Some(by) => {
                return Some(canvas::Action::publish(Message::SeekHover(Some(along(p)))).and_capture());
            }
            Some(Act::Up(by)) if st.1 == Some(by) => {
                st.1 = None;
                let x = c.position().map_or(0., along);
                return Some(canvas::Action::publish(Message::SeekDrop(x)).and_capture());
            }
            Some(Act::Lost(by)) if st.1 == Some(by) => {
                st.1 = None;
                return Some(canvas::Action::publish(Message::SeekHover(None)));
            }
            _ => {}
        }
        match ev {
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => match c.position_in(b) {
                Some(p) => {
                    st.0 = true;
                    Some(canvas::Action::publish(Message::SeekHover(Some(at(p)))))
                }
                None if st.0 => {
                    st.0 = false;
                    Some(canvas::Action::publish(Message::SeekHover(None)))
                }
                None => None,
            },
            canvas::Event::Mouse(mouse::Event::CursorLeft) if st.0 => {
                st.0 = false;
                Some(canvas::Action::publish(Message::SeekHover(None)))
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => c
                .position_in(b)
                .map(|p| canvas::Action::publish(Message::SeekTo(at(p))).and_capture()),
            _ => None,
        }
    }

    fn draw(
        &self,
        _st: &Over,
        renderer: &Renderer,
        _theme: &Theme,
        b: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<canvas::Geometry<Renderer>> {
        let mut f = canvas::Frame::new(renderer, b.size());
        let w = b.width;
        let (top, h) = (5., 7.);
        // The track: hairline box on surface.
        f.fill_rectangle(Point::new(0., top), Size::new(w, h), Ink::Overlay.color());
        if let Some(c) = self.cached_until {
            let x = self.x(c, w);
            f.fill_rectangle(Point::new(0., top), Size::new(x, h), Ink::Muted.color());
        }
        let played = self.x(self.position, w);
        f.fill_rectangle(Point::new(0., top), Size::new(played, h), Ink::Text.color());
        // Chapter cuts: a base-coloured gap.
        for t in &self.cuts {
            let x = self.x(*t, w);
            f.fill_rectangle(Point::new(x - 1., top), Size::new(2., h), Ink::Base.color());
        }
        // The a-b loop: gold above the bar (from A to the end while B isn't set yet).
        if let Some(a) = self.ab.0 {
            let xa = self.x(a, w);
            let xb = self.ab.1.map_or(w, |b| self.x(b, w));
            f.fill_rectangle(
                Point::new(xa, 0.),
                Size::new((xb - xa).max(2.), 2.),
                Ink::Gold.color(),
            );
        }
        // The knob.
        if self.duration > 0. {
            let x = (played - 2.).clamp(0., w - 4.);
            f.fill_rectangle(
                Point::new(x - 1., 2.),
                Size::new(6., BAR_H - 2.),
                Ink::Base.color(),
            );
            f.fill_rectangle(Point::new(x, 3.), Size::new(4., BAR_H - 4.), Ink::Text.color());
        }
        // Where the pointer is.
        if let Some(hx) = self.hover {
            let x = (hx * w).round();
            f.fill_rectangle(Point::new(x, top - 2.), Size::new(1., h + 4.), Ink::Rose.color());
        }
        vec![f.into_geometry()]
    }

    fn mouse_interaction(&self, _st: &Over, b: Rectangle, c: mouse::Cursor) -> mouse::Interaction {
        if c.is_over(b) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

/// The seek bar, as wide as it is given.
pub fn seek_bar<'a>(bar: Bar) -> Element<'a, Message> {
    Canvas::new(bar).width(Length::Fill).height(BAR_H).into()
}

/// The words for the a-b loop: "a–b loop 1:28 — 2:06", "a–b loop from 1:28".
pub fn ab_words(ab: (Option<f64>, Option<f64>)) -> Option<String> {
    match ab {
        (Some(a), Some(b)) => Some(format!("a–b loop {} — {}", clock(a), clock(b))),
        (Some(a), None) => Some(format!("a–b loop from {}", clock(a))),
        _ => None,
    }
}

/// The speed as the board writes it: "1×", "1.5×".
pub fn speed_words(s: f64) -> String {
    let t = format!("{s:.2}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    format!("{t}×")
}

/// The line under the bar: play state, time, chapter or title, a-b loop; speed and volume.
pub fn transport<'a>(p: &Playback, m: &Media, what: Option<String>) -> Element<'a, Message> {
    let mut left = vec![
        seg(if p.paused { "▶ " } else { "⏸ " }, Ink::Text),
        seg(clock(p.position.unwrap_or(0.)), Ink::Text),
        seg(" / ", Ink::Muted),
        seg(
            p.duration.map(clock).unwrap_or_else(|| "–:––".into()),
            Ink::Subtle,
        ),
    ];
    if let Some(w) = what {
        left.push(seg(format!("   {w}"), Ink::Foam));
    }
    if let Some(ab) = ab_words(m.ab) {
        left.push(seg(format!("   {ab}"), Ink::Gold));
    }
    let vol = m.volume.clamp(0., 100.) as f32;
    let right = Row::new()
        .push(text(Role::Body, "speed").ink(Ink::Subtle))
        .push(text(Role::Body, speed_words(m.speed)).ink(Ink::Text))
        .push(space::horizontal().width(12))
        .push(text(Role::Body, "vol").ink(Ink::Subtle))
        .push(Slider::new(0.0..=100.0, vol, |v| Message::Volume(v as f64)).width(120))
        .push(
            text(
                Role::Body,
                if m.mute {
                    "muted".to_string()
                } else {
                    format!("{}", vol.round())
                },
            )
            .ink(if m.mute { Ink::Love } else { Ink::Text }),
        )
        .spacing(10)
        .align_y(Alignment::Center);
    Row::new()
        .push(container(rich::<Message>(left)).width(Length::Fill).clip(true))
        .push(right)
        .align_y(Alignment::Center)
        .height(24)
        .into()
}

/// The thumbnail over the bar where the pointer is, with its time and chapter. `stage_w` is
/// the bar's width; the result fills the stage and sits at its bottom.
pub fn hover_preview<'a>(m: &Media, duration: f64, playing: &Path) -> Option<Element<'a, Message>> {
    let f = m.hover?;
    if duration <= 0. {
        return None;
    }
    let t = f as f64 * duration;
    let shot = m
        .previews
        .get(&(playing.to_path_buf(), super::bucket(f)))
        .cloned()
        .flatten();
    let mut words = vec![seg(clock(t), Ink::Text)];
    if let Some(c) = m.chapter_at(t) {
        words.push(seg(" · ", Ink::Muted));
        words.push(seg(c.title.clone(), Ink::Foam));
    }
    Some(
        responsive(move |size| {
            let x =
                (f * size.width - PREVIEW_W as f32 / 2.).clamp(0., (size.width - PREVIEW_W as f32).max(0.));
            let mut col = Column::new().spacing(4).align_x(Alignment::Center);
            if let Some(h) = shot.clone() {
                col = col.push(image(h).width(PREVIEW_W as f32 - 8.));
            }
            col = col.push(rich::<Message>(words.clone()));
            let card = container(col)
                .padding(4)
                .width(PREVIEW_W as f32)
                .style(|_| container::Style {
                    background: Some(Background::Color(Ink::Surface.color())),
                    border: Border {
                        color: Ink::Overlay.color(),
                        width: 1.,
                        radius: 0.into(),
                    },
                    ..container::Style::default()
                });
            container(card)
                .padding(Padding {
                    left: x,
                    bottom: 4.,
                    ..Padding::ZERO
                })
                .align_bottom(Length::Fill)
                .width(Length::Fill)
                .into()
        })
        .into(),
    )
}

/// Keycaps for the side pane's headings.
#[derive(Debug, Clone, Default)]
pub struct PaneKeys {
    pub chapter: Option<String>,
    pub audio: Option<String>,
    pub sub: Option<String>,
    pub screenshot: Option<String>,
}

fn heading<'a>(words: &'static str, key: Option<&String>) -> Element<'a, Message> {
    let mut r = Row::new()
        .push(text(Role::Label, words).ink(Ink::InkMuted))
        .spacing(8)
        .align_y(Alignment::Center);
    if let Some(k) = key {
        r = r.push(keycap(k.clone()));
    }
    r.into()
}

fn line<'a>(on: bool, left: String, right: String, msg: Message) -> Element<'a, Message> {
    let mark = if on { "» " } else { "" };
    card(
        left.clone(),
        Row::new()
            .push(
                container(text(Role::Body, format!("{mark}{left}")).ink(if on {
                    Ink::Foam
                } else {
                    Ink::Subtle
                }))
                .width(110),
            )
            .push(
                text(Role::Body, right)
                    .ink(if on { Ink::Foam } else { Ink::Text })
                    .truncate(),
            )
            .spacing(8),
    )
    .on_press(msg)
    .into()
}

/// The video's side pane: chapters, sound, subtitles, the picture rows, and the screenshot
/// line at the bottom.
pub fn side_pane<'a>(
    m: &Media,
    picture: Vec<(&'static str, String)>,
    keys: &PaneKeys,
    shots: String,
) -> Element<'a, Message> {
    let mut col = Column::new().spacing(6);
    if !m.chapters.is_empty() {
        col = col.push(heading("chapters", keys.chapter.as_ref()));
        for (i, c) in m.chapters.iter().enumerate() {
            col = col.push(line(
                m.chapter == Some(i),
                clock(c.time),
                c.title.clone(),
                Message::Chapter(i),
            ));
        }
        col = col.push(hr());
    }
    let audio: Vec<_> = m.tracks_of(TrackKind::Audio).collect();
    if !audio.is_empty() {
        col = col.push(heading("sound", keys.audio.as_ref()));
        for t in audio {
            col = col.push(line(
                t.selected,
                t.id.to_string(),
                t.words(),
                Message::Track(TrackKind::Audio, Some(t.id)),
            ));
        }
        col = col.push(hr());
    }
    let subs: Vec<_> = m.tracks_of(TrackKind::Sub).collect();
    if !subs.is_empty() {
        col = col.push(heading("subtitles", keys.sub.as_ref()));
        let none = !subs.iter().any(|t| t.selected);
        col = col.push(line(
            none,
            "off".into(),
            String::new(),
            Message::Track(TrackKind::Sub, None),
        ));
        for t in subs {
            col = col.push(line(
                t.selected,
                t.id.to_string(),
                t.words(),
                Message::Track(TrackKind::Sub, Some(t.id)),
            ));
        }
        col = col.push(hr());
    }
    if !picture.is_empty() {
        col = col.push(heading("picture", None));
        for (label, value) in picture {
            col = col.push(
                Row::new()
                    .push(container(text(Role::Body, label).ink(Ink::Muted)).width(110))
                    .push(text(Role::Body, value).ink(Ink::Text))
                    .spacing(8),
            );
        }
    }
    let mut foot = Row::new().spacing(8).align_y(Alignment::Center);
    if let Some(k) = &keys.screenshot {
        foot = foot.push(keycap(k.clone()));
    }
    foot = foot.push(
        text(Role::Caption, format!("saves this frame to {shots}."))
            .ink(Ink::Subtle)
            .wrap(),
    );
    Column::new()
        .push(scroll(container(col).padding(Padding::from([12., 16.]))).height(Length::Fill))
        .push(container(foot).padding(Padding::from([8., 16.])))
        .width(PANE_W)
        .height(Length::Fill)
        .into()
}

/// One row of the playlist.
#[derive(Debug, Clone)]
pub struct Entry {
    pub number: usize,
    pub title: String,
    pub duration: Option<f64>,
    pub on: bool,
    /// Index in the gallery, for a click.
    pub index: usize,
}

/// The audio playlist pane: "this folder, as a playlist", the one playing highlighted, then
/// how it repeats and whether it shuffles.
pub fn playlist<'a>(entries: Vec<Entry>, m: &Media) -> Element<'a, Message> {
    let mut col = Column::new().spacing(2);
    for e in entries {
        let on = e.on;
        let row = Row::new()
            .push(container(text(Role::Body, if on { "»" } else { "" }).ink(Ink::Love)).width(20))
            .push(
                container(text(Role::Body, e.number.to_string()).ink(Ink::Subtle).right())
                    .width(36)
                    .padding(Padding::from([0., 8.])),
            )
            .push(
                container(
                    text(Role::Body, e.title)
                        .ink(if on { Ink::Foam } else { Ink::Text })
                        .truncate(),
                )
                .width(Length::Fill),
            )
            .push(text(Role::Body, e.duration.map(clock).unwrap_or_default()).ink(Ink::Subtle))
            .spacing(4)
            .padding(Padding::from([4., 8.]))
            .align_y(Alignment::Center);
        let row = container(row)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: on.then(|| Background::Color(Ink::Overlay.color())),
                ..container::Style::default()
            });
        col = col.push(card(e.index, row).on_press(Message::PlaylistPick(e.index)));
    }
    let mut state = vec![seg(m.repeat.words(), Ink::Subtle)];
    if m.shuffle {
        state.push(seg("  ·  shuffled", Ink::Gold));
    }
    Column::new()
        .push(
            container(text(Role::Label, "this folder, as a playlist").ink(Ink::InkMuted))
                .padding(Padding::from([12., 16.])),
        )
        .push(scroll(col).height(Length::Fill))
        .push(container(rich::<Message>(state)).padding(Padding::from([8., 16.])))
        .width(PANE_W + 80.)
        .height(Length::Fill)
        .into()
}

/// A vertical hairline between the stage and a pane.
pub fn rule<'a>() -> Element<'a, Message> {
    fill(space::horizontal(), Ink::InkHairline)
        .width(1)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_read_like_the_board() {
        assert_eq!(
            ab_words((Some(88.), Some(126.))).as_deref(),
            Some("a–b loop 1:28 — 2:06")
        );
        assert_eq!(ab_words((None, None)), None);
        assert_eq!(speed_words(1.), "1×");
        assert_eq!(speed_words(1.5), "1.5×");
        assert_eq!(speed_words(0.25), "0.25×");
    }

    #[test]
    fn the_bar_places_time_along_its_width() {
        let b = Bar {
            duration: 200.,
            ..Default::default()
        };
        assert_eq!(b.x(50., 400.), 100.);
        assert_eq!(b.x(500., 400.), 400.);
        assert_eq!(Bar::default().x(5., 400.), 0.);
    }
    #[test]
    fn a_finger_looks_along_the_bar_and_seeks_when_lifted() {
        let bar = Bar {
            duration: 200.,
            ..Default::default()
        };
        let mut ui = haiiro_iced::testing::Ui::new(seek_bar(bar));
        let mut said = |steps: &[(char, f32, f32)]| format!("{:?}", ui.touches(0, steps));
        assert_eq!(
            said(&[('d', 100., 8.), ('u', 100., 8.)]),
            "[SeekHover(Some(0.25)), SeekDrop(0.25)]"
        );
        // it may leave the bar, which is thin
        assert_eq!(
            said(&[
                ('d', 100., 8.),
                ('m', 200., 90.),
                ('m', 500., 90.),
                ('u', 500., 90.)
            ]),
            "[SeekHover(Some(0.25)), SeekHover(Some(0.5)), SeekHover(Some(1.0)), SeekDrop(1.0)]"
        );
        assert_eq!(
            said(&[('d', 100., 8.), ('l', 100., 8.), ('m', 200., 8.), ('u', 200., 8.)]),
            "[SeekHover(Some(0.25)), SeekHover(None)]"
        );
        assert_eq!(said(&[('d', 100., 90.), ('m', 100., 8.), ('u', 100., 8.)]), "[]");
        assert_eq!(
            said(&[('d', 100., 8.), ('d', 100., 90.), ('u', 100., 90.)]),
            "[SeekHover(Some(0.25)), SeekHover(None)]"
        );
    }
}
