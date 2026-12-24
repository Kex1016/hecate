//! The marks for what senses you (board BarSenses): who hears you, who sees you and who sees the
//! screen, one entry a program with its marks side by side. The bar draws them left of the
//! keyboard layout; with the bar out of sight they sit in the screen's corner, and the lock
//! screen has them too.
//!
//! No setting turns them off: a mark that can be switched off proves nothing when it is missing.

use std::time::Instant;

use haiiro_iced::{Ink, Role, pixel, text};
use iced::widget::{Row, Space, container, row};
use iced::{Element, Length};

use super::captures::{self, Mark};
use super::fmt::{self, Now};
use crate::services::casts;
use crate::services::privacy::{self, End, Process, Sense, Use, names};
use crate::services::recorder;

#[rustfmt::skip]
const MIC: [&str; 16] = [
    "................",
    "......####......",
    ".....#....#.....",
    ".....#....#.....",
    ".....#....#.....",
    ".....#....#.....",
    ".....#....#.....",
    "...#.#....#.#...",
    "...#.#....#.#...",
    "...#..####..#...",
    "....#......#....",
    ".....######.....",
    ".......##.......",
    ".......##.......",
    ".....######.....",
    "................",
];
#[rustfmt::skip]
const MIC_ON: [&str; 16] = [
    "................",
    "......####......",
    ".....######.....",
    ".....######.....",
    ".....######.....",
    ".....######.....",
    ".....######.....",
    "...#.######.#...",
    "...#.######.#...",
    "...#..####..#...",
    "....#......#....",
    ".....######.....",
    ".......##.......",
    ".......##.......",
    ".....######.....",
    "................",
];
#[rustfmt::skip]
const CAMERA_ON: [&str; 16] = [
    "................",
    "................",
    "................",
    ".##########.....",
    ".##########..##.",
    ".##########.###.",
    ".##############.",
    ".##############.",
    ".##############.",
    ".##############.",
    ".##########.###.",
    ".##########..##.",
    ".##########.....",
    "................",
    "................",
    "................",
];
/// More programs than this are counted instead of named.
const NAMED: usize = 2;
/// A name in the bar is cut after this many characters.
const NAME: usize = 16;

/// What an entry's square dot says about the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dot {
    /// It sees the screen.
    Sees,
    /// It acts with your hands: remote control.
    Controls,
    /// Your own recording, paused.
    Paused,
}

/// One program and everything it senses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Entry {
    pub name: String,
    pub screen: Option<Dot>,
    pub camera: bool,
    /// It listens, and whether it hears anything.
    pub microphone: Option<bool>,
    /// Your own recording: its clock, and the clock's ink.
    pub clock: Option<(String, Ink)>,
}

impl Entry {
    /// It listens on a muted microphone and does nothing else.
    pub fn idle(&self) -> bool {
        self.microphone == Some(false) && !self.camera && self.screen.is_none()
    }

    /// Something other than your own recording senses you now: worth a corner of the screen
    /// while the bar is out of sight.
    fn alone(&self) -> bool {
        !self.idle() && (self.clock.is_none() || self.camera || self.microphone == Some(true))
    }
}

/// The app id Crossroads knows a cast by.
fn app_id<'a>(m: &Mark, casts: &'a casts::State) -> &'a str {
    let captures::Stop::Portal(session) = &m.stop else {
        return "";
    };
    casts
        .casts
        .iter()
        .find(|c| c.session == *session)
        .map_or("", |c| c.app_id.as_str())
}

/// Everything that senses you, the longest running first and your own recording last.
pub fn entries(
    uses: &[Use],
    marks: &[Mark],
    casts: &casts::State,
    recorder: &recorder::State,
    now: Instant,
) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for u in uses {
        let at = out.iter().position(|e| e.name == u.app).unwrap_or_else(|| {
            out.push(Entry {
                name: u.app.clone(),
                ..Default::default()
            });
            out.len() - 1
        });
        match u.sense {
            Sense::Camera => out[at].camera = true,
            Sense::Microphone => {
                out[at].microphone = Some(out[at].microphone == Some(true) || !u.muted);
            }
        }
    }
    for m in marks {
        // the portal may write a program's name another way than its sound does
        let name = names::clean(&m.name);
        let id = fmt::app_name(app_id(m, casts));
        let dot = if m.control { Dot::Controls } else { Dot::Sees };
        match out.iter_mut().find(|e| e.name == name || e.name == id) {
            Some(e) if e.screen == Some(Dot::Controls) => {}
            Some(e) => e.screen = Some(dot),
            None => out.push(Entry {
                name,
                screen: Some(dot),
                ..Default::default()
            }),
        }
    }
    if recorder.recording.is_some()
        && let Some((dot, words, ink)) = super::memento_mark(recorder, now)
    {
        let mut e = match out.iter().position(|e| e.name == MEMENTO) {
            Some(i) => out.remove(i),
            None => Entry {
                name: MEMENTO.into(),
                ..Default::default()
            },
        };
        e.screen = Some(if dot == "■" { Dot::Sees } else { Dot::Paused });
        e.clock = Some((words, ink));
        out.push(e);
    }
    out
}

const MEMENTO: &str = "memento";

/// The entries for the corner of a screen whose bar is out of sight.
pub fn corner(entries: Vec<Entry>) -> Vec<Entry> {
    if entries.iter().any(Entry::alone) {
        entries
    } else {
        Vec::new()
    }
}

/// How large marks are drawn: the bar's size, or the pad's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    text: f32,
    cell: f32,
}

impl Scale {
    pub const BAR: Scale = Scale { text: 16., cell: 1. };
    pub const PAD: Scale = Scale { text: 24., cell: 2. };

    fn gap(self) -> f32 {
        6. * self.cell
    }
}

/// The dot's side; the board's is 9px.
const DOT: f32 = 9.;

/// One mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Screen(Dot),
    Camera,
    Microphone(bool),
}

impl Icon {
    fn width(self, s: Scale) -> f32 {
        match self {
            Icon::Screen(_) => DOT * s.cell,
            _ => 16. * s.cell,
        }
    }

    fn view<'a, M: 'a>(self, s: Scale) -> Element<'a, M> {
        let art = |rows: &[&str], ink: char| {
            pixel::pixel_art(rows.iter().map(|r| {
                r.chars()
                    .map(|c| if c == '#' { ink } else { ' ' })
                    .collect::<String>()
            }))
            .cell(s.cell)
            .shadow(false)
            .into()
        };
        match self {
            Icon::Microphone(true) => art(&MIC_ON, 'L'),
            Icon::Microphone(false) => art(&MIC, '+'),
            Icon::Camera => art(&CAMERA_ON, 'L'),
            Icon::Screen(dot) => {
                let side = DOT * s.cell;
                let (fill, line) = match dot {
                    Dot::Sees => (Some(Ink::Love), Ink::Love),
                    Dot::Controls => (Some(Ink::Gold), Ink::Gold),
                    Dot::Paused => (None, Ink::Muted),
                };
                container(Space::new().width(side).height(side))
                    .style(move |_| container::Style {
                        background: fill.map(|i| i.color().into()),
                        border: iced::Border {
                            color: line.color(),
                            width: s.cell,
                            radius: 0.into(),
                        },
                        ..Default::default()
                    })
                    .into()
            }
        }
    }
}

/// Marks and words, as they stand side by side.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    icons: Vec<Icon>,
    words: Vec<(String, Ink)>,
}

impl Piece {
    pub fn of(e: &Entry) -> Piece {
        let icons = e
            .screen
            .map(Icon::Screen)
            .into_iter()
            .chain(e.camera.then_some(Icon::Camera))
            .chain(e.microphone.map(Icon::Microphone))
            .collect();
        let mut name: String = e.name.chars().take(NAME).collect();
        if name.len() < e.name.len() {
            name.pop();
            name.push('…');
        }
        let ink = if e.idle() { Ink::Subtle } else { Ink::Text };
        let mut words = vec![(name, ink)];
        words.extend(e.clock.clone());
        Piece { icons, words }
    }

    fn count(icon: Icon, n: usize, ink: Ink) -> Option<Piece> {
        (n > 0).then(|| Piece {
            icons: vec![icon],
            words: vec![(n.to_string(), ink)],
        })
    }

    fn width(&self, s: Scale) -> f32 {
        let icons: f32 = self.icons.iter().map(|i| i.width(s)).sum();
        let words: f32 = self
            .words
            .iter()
            .map(|(w, _)| text::cells(w) as f32 * s.text / 2.)
            .sum();
        icons + words + (self.icons.len() + self.words.len()).saturating_sub(1) as f32 * s.gap()
    }

    pub fn view<'a, M: 'a>(self, s: Scale) -> Element<'a, M> {
        Row::with_children(self.icons.into_iter().map(|i| i.view(s)))
            .extend(
                self.words
                    .into_iter()
                    .map(|(w, ink)| haiiro_iced::body(w).size(s.text).ink(ink).into()),
            )
            .spacing(s.gap())
            .align_y(iced::Alignment::Center)
            .into()
    }
}

/// How many programs use each sense, once there are too many to name.
pub fn counts(entries: &[Entry]) -> Option<Vec<Piece>> {
    if entries.len() <= NAMED {
        return None;
    }
    let n = |f: fn(&Entry) -> bool| entries.iter().filter(|e| f(e)).count();
    let hears = n(|e| e.microphone == Some(true)) > 0;
    let dot = if n(|e| e.screen == Some(Dot::Controls)) > 0 {
        Dot::Controls
    } else if n(|e| e.screen == Some(Dot::Sees)) > 0 {
        Dot::Sees
    } else {
        Dot::Paused
    };
    Some(
        [
            Piece::count(
                Icon::Microphone(hears),
                n(|e| e.microphone.is_some()),
                if hears { Ink::Text } else { Ink::Subtle },
            ),
            Piece::count(Icon::Camera, n(|e| e.camera), Ink::Text),
            Piece::count(Icon::Screen(dot), n(|e| e.screen.is_some()), Ink::Text),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
}

/// The entries by name, or counted.
pub fn pieces(entries: &[Entry]) -> Vec<Piece> {
    counts(entries).unwrap_or_else(|| entries.iter().map(Piece::of).collect())
}

/// Pieces in a row, for a place that isn't the bar.
pub fn strip<'a, M: 'a>(entries: &[Entry], s: Scale) -> Row<'a, M> {
    Row::with_children(pieces(entries).into_iter().map(|p| p.view(s)))
        .spacing(2. * s.gap())
        .align_y(iced::Alignment::Center)
}

/// The corner tag's border on its left and under it, and its padding.
const EDGE: f32 = 3.;
const PAD: (f32, f32) = (4., 10.);

/// What the corner tag needs for `entries`.
pub fn tag_size(entries: &[Entry], s: Scale) -> (u32, u32) {
    let pieces = pieces(entries);
    let gaps = pieces.len().saturating_sub(1) as f32 * 2. * s.gap();
    let w: f32 = pieces.iter().map(|p| p.width(s)).sum::<f32>() + gaps;
    (
        (w + EDGE + 2. * PAD.1).ceil() as u32,
        (s.text + 4. + 2. * PAD.0 + EDGE).ceil() as u32,
    )
}

/// The tag that sits in a screen's top right corner (`.corner`): `content` on surface, love down
/// its left side.
pub fn tag<'a, M: 'a>(content: impl Into<Element<'a, M>>, s: Scale) -> Element<'a, M> {
    let fill = |ink: Ink| {
        move |_: &iced::Theme| container::Style {
            background: Some(ink.color().into()),
            ..Default::default()
        }
    };
    let h = s.text + 4. + 2. * PAD.0;
    row![
        container(Space::new())
            .width(EDGE)
            .height(h + EDGE)
            .style(fill(Ink::Love)),
        container(
            container(content)
                .height(h)
                .padding([0., PAD.1])
                .align_y(iced::Alignment::Center)
                .style(fill(Ink::Surface)),
        )
        .padding(iced::Padding::ZERO.bottom(EDGE))
        .style(fill(Ink::Overlay)),
    ]
    .into()
}

/// What a row's button does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Act {
    Privacy(End),
    Unmute(Vec<String>),
    Capture(captures::Stop),
    StopRecording,
}

impl Act {
    /// It ends a program, so it asks twice.
    pub fn quits(&self) -> Option<&[Process]> {
        match self {
            Act::Privacy(End::Quit(p)) => Some(p),
            _ => None,
        }
    }

    fn word(&self) -> &'static str {
        match self {
            Act::Privacy(End::Mute(_)) => "mute",
            Act::Privacy(End::Stop(_)) | Act::Capture(_) | Act::StopRecording => "stop",
            Act::Privacy(End::Quit(_)) => "quit",
            Act::Unmute(_) => "unmute",
        }
    }
}

/// One line of the hover window: who, with what, since when, and the button that ends it.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    icon: Icon,
    pub name: String,
    pub what: String,
    pub when: String,
    pub act: Option<Act>,
}

/// "since 21:02", with the day once it was another one.
pub fn since(started: u64, now: u64, format: &str) -> String {
    if started == 0 {
        return String::new();
    }
    let (at, today) = (Now::at(started as i64), Now::at(now as i64));
    let time = fmt::qt_format(&at, &fmt::clock_format(format, false)).to_lowercase();
    if (at.year, at.month, at.day) == (today.year, today.month, today.day) {
        format!("since {time}")
    } else {
        format!("{} {time}", fmt::qt_format(&at, "ddd").to_lowercase())
    }
}

pub fn lines(
    uses: &[Use],
    marks: &[Mark],
    recorder: &recorder::State,
    now: Instant,
    unix: u64,
    format: &str,
) -> Vec<Line> {
    let mut out: Vec<Line> = uses
        .iter()
        .map(|u| Line {
            icon: match u.sense {
                Sense::Camera => Icon::Camera,
                Sense::Microphone => Icon::Microphone(!u.muted),
            },
            name: u.app.clone(),
            what: u.device.clone(),
            when: since(u.since, unix, format),
            act: u
                .end()
                .map(Act::Privacy)
                .or_else(|| (!u.silenced.is_empty()).then(|| Act::Unmute(u.silenced.clone()))),
        })
        .collect();
    out.extend(marks.iter().map(|m| Line {
        icon: Icon::Screen(if m.control { Dot::Controls } else { Dot::Sees }),
        name: names::clean(&m.name),
        what: m.what.clone(),
        when: since(m.since, unix, format),
        act: Some(Act::Capture(m.stop.clone())),
    }));
    if let Some(r) = &recorder.recording {
        out.push(Line {
            icon: Icon::Screen(if r.paused() { Dot::Paused } else { Dot::Sees }),
            name: MEMENTO.into(),
            what: format!(
                "{}, {}",
                r.request.label,
                if r.paused() { "paused" } else { "recording" }
            ),
            when: hecate_memento_model::clock(r.elapsed(now).as_secs()),
            act: Some(Act::StopRecording),
        });
    }
    out
}

/// The hover window's width, a line's height, and the lines it has room for.
pub const WIDTH: f32 = 500.;
pub const LINE: f32 = 28.;
pub const LINES: usize = 8;

impl Line {
    /// What tells it from the others in a [`haiiro_iced::by_id`]: the button is part of it, so a
    /// "mute" that is held down never becomes an "unmute".
    pub fn id(&self) -> (String, Option<Act>) {
        (self.name.clone(), self.act.clone())
    }

    /// `sure`: its "quit" was pressed once.
    pub fn view<'a, M: haiiro_iced::Message + 'a>(
        self,
        sure: bool,
        press: impl Fn(Act) -> M,
    ) -> Element<'a, M> {
        let cell = |t: text::Line| t.truncate();
        let button: Element<'a, M> = match self.act {
            Some(act) => {
                let word = if sure { "sure?" } else { act.word() };
                let b = haiiro_iced::InkButton::new(word)
                    .show_focus(false)
                    .on_press(press(act));
                if sure { b.love() } else { b.muted() }.into()
            }
            None => Space::new().into(),
        };
        row![
            container(self.icon.view(Scale::BAR)).width(20.),
            cell(haiiro_iced::body(self.name)).width(112.),
            cell(haiiro_iced::body(self.what).ink(Ink::Subtle)).width(Length::Fill),
            cell(haiiro_iced::caption(self.when)).width(84.),
            container(button).width(64.),
        ]
        .spacing(8.)
        .height(LINE)
        .align_y(iced::Alignment::Center)
        .into()
    }
}

/// How tall the window's inside is: the lines, how many more there are, a line on remote control,
/// and the way to Settings under its rule.
pub fn window_height(lines: &[Line]) -> f32 {
    let small = |yes: bool| if yes { Role::Caption.line_box() } else { 0. };
    lines.len().clamp(1, LINES) as f32 * LINE
        + small(lines.len() > LINES)
        + small(controls(lines))
        + 13.
        + Role::Body.line_box()
}

/// Something controls this PC.
pub fn controls(lines: &[Line]) -> bool {
    lines.iter().any(|l| l.icon == Icon::Screen(Dot::Controls))
}

/// The command behind a button that the privacy service answers.
pub fn command(act: Act) -> Option<privacy::Command> {
    match act {
        Act::Privacy(end) => Some(privacy::Command::End(end)),
        Act::Unmute(sources) => Some(privacy::Command::Unmute(sources)),
        Act::Capture(_) | Act::StopRecording => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::casts::{Cast, State as Casts};

    fn uses(app: &str, sense: Sense) -> Use {
        Use {
            sense,
            app: app.into(),
            device: "Shure MV7".into(),
            muted: false,
            since: 0,
            sources: if sense == Sense::Microphone {
                vec!["mv7".into()]
            } else {
                vec![]
            },
            silenced: vec![],
            streams: vec![4],
            holders: vec![],
        }
    }

    fn sees(name: &str, control: bool) -> Mark {
        Mark {
            name: name.into(),
            what: "DP-1".into(),
            stop: captures::Stop::Portal(format!("/s/{name}")),
            control,
            since: 0,
        }
    }

    fn all(uses: &[Use], marks: &[Mark]) -> Vec<Entry> {
        entries(
            uses,
            marks,
            &Casts::default(),
            &Default::default(),
            Instant::now(),
        )
    }

    fn recording(paused: bool) -> recorder::State {
        let started = Instant::now() - std::time::Duration::from_secs(134);
        let r: recorder::Recording = recorder::Recording {
            request: recorder::Request::output("DP-1"),
            phase: recorder::Phase::Running,
            path: None,
            started: Some(started),
            paused_at: paused.then(Instant::now),
            paused_for: Default::default(),
            encoder: String::new(),
            codec: None,
            fallback: None,
            size: None,
            system_audio: true,
            microphone: true,
        };
        recorder::State {
            recording: Some(r),
            ..Default::default()
        }
    }

    #[test]
    fn one_program_is_one_entry_whatever_it_senses() {
        let u = [uses("zen", Sense::Camera), uses("zen", Sense::Microphone)];
        let e = all(&u, &[sees("Zen", false), sees("obs", false)]);
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].camera, e[0].microphone), (true, Some(true)));
        assert_eq!(e[0].screen, Some(Dot::Sees));
        assert_eq!(
            Piece::of(&e[0]).icons,
            [Icon::Screen(Dot::Sees), Icon::Camera, Icon::Microphone(true)]
        );
        assert_eq!((e[1].name.as_str(), e[1].camera), ("obs", false));
    }

    #[test]
    fn a_cast_joins_its_program_by_the_app_id() {
        let casts = Casts {
            casts: vec![Cast {
                session: "/s/OBS Studio".into(),
                app_id: "com.obsproject.obs".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let u = [uses("obs", Sense::Microphone)];
        let e = entries(
            &u,
            &[sees("OBS Studio", false)],
            &casts,
            &Default::default(),
            Instant::now(),
        );
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].name, "obs");
    }

    #[test]
    fn remote_control_stays_gold() {
        let e = all(&[], &[sees("rustdesk", true), sees("rustdesk", false)]);
        assert_eq!(e[0].screen, Some(Dot::Controls));
    }

    #[test]
    fn muted_is_an_outline_and_needs_no_corner() {
        let mut m = uses("discord", Sense::Microphone);
        m.muted = true;
        let e = all(&[m.clone()], &[]);
        assert!(e[0].idle());
        assert_eq!(Piece::of(&e[0]).icons, [Icon::Microphone(false)]);
        assert_eq!(Piece::of(&e[0]).words, [("discord".to_owned(), Ink::Subtle)]);
        assert!(corner(e).is_empty());
        // it still sees the screen
        let e = all(&[m.clone()], &[sees("discord", false)]);
        assert!(!e[0].idle());
        assert_eq!(corner(e).len(), 1);
        assert_eq!(corner(all(&[uses("discord", Sense::Microphone)], &[])).len(), 1);
    }

    #[test]
    fn more_than_two_programs_are_counted() {
        let two = all(&[uses("a", Sense::Microphone), uses("b", Sense::Microphone)], &[]);
        assert!(counts(&two).is_none());
        let mut quiet = uses("c", Sense::Microphone);
        quiet.muted = true;
        let e = all(
            &[
                uses("a", Sense::Microphone),
                uses("a", Sense::Camera),
                uses("b", Sense::Microphone),
                quiet,
            ],
            &[sees("d", true)],
        );
        let c = counts(&e).unwrap();
        let got: Vec<(Icon, &str)> = c.iter().map(|p| (p.icons[0], p.words[0].0.as_str())).collect();
        assert_eq!(
            got,
            [
                (Icon::Microphone(true), "3"),
                (Icon::Camera, "1"),
                (Icon::Screen(Dot::Controls), "1")
            ]
        );
    }

    #[test]
    fn your_recording_is_last_with_its_clock_and_alone_makes_no_corner() {
        let r = recording(false);
        let e = entries(
            &[uses("memento", Sense::Microphone), uses("zen", Sense::Camera)],
            &[],
            &Casts::default(),
            &r,
            Instant::now(),
        );
        let names: Vec<&str> = e.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zen", "memento"]);
        assert_eq!(e[1].clock, Some(("02:14".into(), Ink::Love)));
        assert_eq!(e[1].microphone, Some(true));

        let own = |r: &recorder::State| entries(&[], &[], &Casts::default(), r, Instant::now());
        assert!(corner(own(&r)).is_empty());
        assert_eq!(own(&recording(true))[0].screen, Some(Dot::Paused));
        let l = lines(&[], &[], &r, Instant::now(), 0, "hh:mm");
        assert_eq!(
            (l[0].what.as_str(), l[0].when.as_str()),
            ("DP-1, recording", "02:14")
        );
        assert_eq!(l[0].act, Some(Act::StopRecording));
    }

    #[test]
    fn every_line_has_the_button_that_ends_it() {
        let mut muted = uses("discord", Sense::Microphone);
        muted.muted = true;
        muted.silenced = vec!["mv7".into()];
        let mut held = uses("arecord", Sense::Microphone);
        held.sources.clear();
        held.holders = vec![Process { pid: 7, started: 1 }];
        let mut elsewhere = muted.clone();
        elsewhere.silenced.clear();
        let u = [
            uses("discord", Sense::Microphone),
            uses("zen", Sense::Camera),
            held,
            muted,
            elsewhere,
        ];
        let l = lines(
            &u,
            &[sees("obs", false)],
            &Default::default(),
            Instant::now(),
            0,
            "hh:mm",
        );
        let words: Vec<Option<&str>> = l.iter().map(|l| l.act.as_ref().map(Act::word)).collect();
        assert_eq!(
            words,
            [
                Some("mute"),
                Some("stop"),
                Some("quit"),
                Some("unmute"),
                None,
                Some("stop")
            ]
        );
        assert!(l[2].act.as_ref().unwrap().quits().is_some());
        assert!(l[1].act.as_ref().unwrap().quits().is_none());
    }

    #[test]
    fn since_names_the_day_once_it_is_another() {
        let now = 1_800_000_000;
        assert_eq!(since(0, now, "hh:mm"), "");
        assert!(since(now, now, "hh:mm").starts_with("since "));
        let old = since(now - 3 * 86400, now, "hh:mm");
        assert!(!old.starts_with("since"), "{old}");
        assert_eq!(old.len(), "tue 21:02".len());
    }

    #[test]
    fn a_long_name_is_cut_and_the_tag_fits_wide_letters() {
        let e = all(&[uses("a-program-with-a-long-name", Sense::Microphone)], &[]);
        assert_eq!(Piece::of(&e[0]).words[0].0, "a-program-with-…");
        let w = |name: &str, s| tag_size(&all(&[uses(name, Sense::Microphone)], &[]), s).0;
        // edge 3, padding 20, the microphone 16, a gap of 6, then 8 a cell
        assert_eq!(w("zen", Scale::BAR), 45 + 24);
        assert_eq!(w("日本", Scale::BAR), 45 + 32);
        assert!(w("zen", Scale::PAD) > w("zen", Scale::BAR));
    }
}
