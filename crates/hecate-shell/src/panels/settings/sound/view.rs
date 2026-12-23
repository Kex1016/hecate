//! Drawing Settings › sound: devices and rules on the left, apps and the shell's own sounds on
//! the right. A list opens under the row it belongs to.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{
    Ink, InkButton, ListRow, Slider, caption, deco, draw, ink_block, press, scroll, spin, text,
};
use iced::advanced::widget::Id;
use iced::advanced::widget::operation::{Operation, Outcome, Scrollable, scrollable::AbsoluteOffset};
use iced::widget::{Column, Row as Line, Space, column, container, mouse_area, row};
use iced::{Alignment, Element, Length, Padding, Rectangle, Vector};

use super::art::{self, Art};
use super::*;
use crate::services::hub::Status;

const SCROLL: &str = "settings-sound";
const CURSOR: &str = "settings-sound-cursor";

type El<'a> = Element<'a, Msg>;

pub fn page<'a>(s: &'a State, settings: &'a Settings) -> El<'a> {
    match &s.audio.status {
        Status::Unavailable(e) => {
            return haiiro_iced::shell::narration(format!("The audio server can't be reached: {e}"), true);
        }
        Status::Starting => {
            return haiiro_iced::shell::narration("Asking the audio server what is there.", false);
        }
        Status::Ready => {}
    }
    let left = column![
        head(
            "output",
            Some("apps play on the default unless you say otherwise".into()),
            true
        ),
        gone(s, true),
        devices(s, settings, true),
        head("input", None, false),
        gone(s, false),
        devices(s, settings, false),
        head("rules", None, false),
        rules(s, settings),
    ];
    let right = column![
        playing(s, settings),
        listening(s, settings),
        head("the shell's own sounds", None, false),
        own(s, settings),
    ];
    let cols = row![
        left.width(Length::FillPortion(1)),
        right.width(Length::FillPortion(1))
    ]
    .spacing(32.);
    scroll(container(cols).padding(Padding {
        right: 10.,
        ..Padding::ZERO
    }))
    .id(SCROLL)
    .height(Length::Fill)
    .into()
}

fn head<'a>(words: &str, note: Option<String>, first: bool) -> El<'a> {
    row![
        haiiro_iced::shell::heading(words, first),
        // on the heading's line, whose text ends 6 px over the bottom
        container(
            caption(note.unwrap_or_default())
                .ink(Ink::InkMuted)
                .truncate()
                .right()
                .width(Length::Fill)
        )
        .padding(Padding::ZERO.bottom(8.)),
    ]
    .align_y(Alignment::End)
    .into()
}

/// `n` apps, `nothing` for none.
fn apps(n: usize) -> String {
    match n {
        0 => "nothing".into(),
        1 => "1 app".into(),
        n => format!("{n} apps"),
    }
}

/// A row: the hairline over it, the band and the rose `»` while the keys are on it, and the
/// list that is open under it.
fn line<'a>(s: &'a State, settings: &'a Settings, r: &Row, inside: impl Into<El<'a>>) -> El<'a> {
    let here = s.at(settings) == *r;
    let lit = here && has_keys(settings);
    let marker = text(Role::Body, if lit { "»" } else { "" })
        .ink(Ink::Rose)
        .width(CH);
    let mut all = Column::new().width(Length::Fill).push(
        deco(row![marker, inside.into()].spacing(10.))
            .width(Length::Fill)
            .padding(8.)
            .under(move |rd, b| {
                if lit {
                    draw::rect(rd, b, Ink::Overlay);
                }
                draw::hline(rd, b.x, b.y, b.width, Ink::InkHairline);
            }),
    );
    // two streams of one app share its list: only the one under the cursor shows it
    if here && let Some((picker, at)) = s.opened(r) {
        all = all.push(list(s, r, picker, at));
    }
    let mut boxed = container(mouse_area(all).on_press(Msg::Point(r.clone())));
    if here {
        boxed = boxed.id(CURSOR);
    }
    boxed.into()
}

/// The open list: a heading that says what is being picked, then the choices.
fn list<'a>(s: &State, r: &Row, picker: &Picker, at: usize) -> El<'a> {
    let (who, what) = match picker {
        Picker::Profile(name) => (
            s.audio
                .cards
                .iter()
                .find(|c| c.name == *name)
                .map(|c| c.description.clone())
                .unwrap_or_default(),
            "profile",
        ),
        Picker::Route { playing, .. } => (
            s.stream(r).map(|a| a.app_name.to_lowercase()).unwrap_or_default(),
            if *playing { "plays on" } else { "listens to" },
        ),
    };
    let title = haiiro_iced::rich([
        haiiro_iced::seg(cut(&who, 36), Ink::Foam),
        haiiro_iced::seg(format!(" {what}"), Ink::Subtle),
    ]);
    let mut col = Column::new()
        .width(Length::Fill)
        .push(container(title).padding([4., 8.]));
    for (i, p) in s.picks(picker).into_iter().enumerate() {
        let mut r = ListRow::new(p.name)
            .selected(i == at)
            .disabled(p.away)
            .tab_stop(false)
            .on_press(Msg::Pick(i));
        if !p.note.is_empty() {
            r = r.meta(p.note);
        }
        col = col.push(r);
    }
    container(col)
        .padding(Padding {
            left: CH * 2.,
            bottom: 8.,
            ..Padding::ZERO
        })
        .into()
}

fn icon<'a>(art: &'static Art, ink: Ink) -> El<'a> {
    haiiro_iced::pixel::shape(16., 16., move |r, b| {
        for (y, cells) in art.iter().enumerate() {
            for (x, len) in runs(cells) {
                draw::rect(
                    r,
                    Rectangle {
                        x: b.x.round() + x as f32,
                        y: b.y.round() + y as f32,
                        width: len as f32,
                        height: 1.,
                    },
                    ink,
                );
            }
        }
    })
}

/// The inked runs of one row of art: where each starts, and how long it is.
fn runs(cells: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (x, _) in cells.bytes().enumerate().filter(|(_, c)| *c != b'.') {
        match out.last_mut() {
            Some((at, len)) if *at + *len == x => *len += 1,
            _ => out.push((x, 1)),
        }
    }
    out
}

/// A level meter of `of` cells: foam, gold where it gets too loud, the held peak in text. Only
/// outlines for one that hears nothing.
fn meter_cells<'a>(level: Option<Level>, of: usize, hot: usize) -> El<'a> {
    let now = level.map_or(0, |l| meter::cells(l.now, of));
    let peak = level.map_or(0, |l| meter::cells(l.peak, of));
    haiiro_iced::pixel::shape(of as f32 * 8. - 2., 12., move |r, b| {
        for i in 0..of {
            let cell = Rectangle {
                x: b.x.round() + i as f32 * 8.,
                y: b.y.round(),
                width: 6.,
                height: 12.,
            };
            if level.is_none() {
                draw::outline(r, cell, 1., Ink::HighlightMed);
                continue;
            }
            let ink = match i {
                _ if i < now && i >= hot => Ink::Gold,
                _ if i < now => Ink::Foam,
                _ if i + 1 == peak => Ink::Text,
                _ => Ink::HighlightMed,
            };
            draw::rect(r, cell, ink);
        }
    })
}

/// The slider of a row and its number.
fn volume<'a>(s: &State, settings: &Settings, r: &Row, width: f32) -> El<'a> {
    let v = (s.volume(r, settings).unwrap_or(0.) * 100.).round() as f32;
    let top = if *r == Row::Own {
        100.
    } else {
        (ceiling(settings) * 100.) as f32
    };
    let muted = s.muted(r);
    let at = r.clone();
    let slider = Slider::new(0.0..=top.max(v), v, move |v| Msg::Volume(at.clone(), v))
        .step(1.)
        .width(width)
        .disabled(muted)
        .on_release(Msg::Settled(r.clone()));
    row![
        slider,
        text(Role::Body, format!("{v}"))
            .ink(if muted { Ink::Subtle } else { Ink::Text })
            .right()
            .width(CH * 3.),
    ]
    .spacing(10.)
    .align_y(Alignment::Center)
    .into()
}

fn flat<'a>(words: &str, msg: Msg) -> El<'a> {
    InkButton::new(words).flat().on_press(msg).into()
}

fn sub<'a>(words: &str) -> El<'a> {
    text(Role::Body, words).ink(Ink::Subtle).into()
}

fn fill<'a>() -> El<'a> {
    Space::new().width(Length::Fill).into()
}

/// `words` in at most `n` cells.
fn cut(words: &str, n: usize) -> String {
    if haiiro_iced::text::cells(words) <= n {
        return words.to_owned();
    }
    let mut out = String::new();
    for c in words.chars() {
        if haiiro_iced::text::cells(&out) + 2 > n {
            break;
        }
        out.push(c);
    }
    format!("{}…", out.trim_end())
}

/// `Schiit Modi is gone · playing on LG UltraGear`.
fn gone<'a>(s: &State, playing: bool) -> El<'a> {
    let a = &s.audio;
    let (picked, now, nodes) = if playing {
        (&a.configured_sink, a.sink(), &a.sinks)
    } else {
        (&a.configured_source, a.source(), &a.sources)
    };
    let there = picked.is_empty() || nodes.iter().any(|n| n.name == *picked);
    let Some(known) = a.known(picked).filter(|_| !there) else {
        return Space::new().into();
    };
    let words = match (now, playing) {
        (Some(_), true) => "playing on ",
        (Some(_), false) => "listening on ",
        (None, true) => "nothing else to play on",
        (None, false) => "nothing else to listen on",
    };
    let on = now.map(|n| cut(&n.description, 24)).unwrap_or_default();
    deco(haiiro_iced::rich([
        haiiro_iced::seg(
            format!("{} is gone · {words}", cut(&known.description, 24)),
            Ink::Text,
        ),
        haiiro_iced::seg(on, Ink::Gold),
    ]))
    .width(Length::Fill)
    .padding([4., 13.])
    .under(|r, b| {
        draw::rect(r, b, Ink::Overlay);
        draw::rect(r, Rectangle { width: 3., ..b }, Ink::Gold);
    })
    .into()
}

fn devices<'a>(s: &'a State, settings: &'a Settings, playing: bool) -> El<'a> {
    let devices = s.devices(playing, &settings.ley.bt);
    if devices.is_empty() {
        return empty(if playing {
            "No outputs. Plug in or connect something that plays."
        } else {
            "No microphones."
        });
    }
    Column::with_children(devices.into_iter().map(|d| device(s, settings, d, playing)))
        .width(Length::Fill)
        .into()
}

fn device<'a>(s: &'a State, settings: &'a Settings, d: Device, playing: bool) -> El<'a> {
    let here = s.at(settings) == d.row && has_keys(settings);
    let there = d.node.is_some();
    let muted = s.muted(&d.row);
    let mut kind = bus_words(d.bus).to_owned();
    if d.shape == Shape::Camera {
        kind.push_str(", its microphone");
    }
    match (&d.row, there) {
        (Row::Card(_), _) => kind.push_str(" · off"),
        (_, false) if d.bus == Bus::Bluetooth => kind.push_str(" · not connected"),
        (_, false) => kind.push_str(" · unplugged"),
        _ => {}
    }
    let ink = match (there, muted) {
        (false, _) => Ink::InkMuted,
        (_, true) => Ink::Muted,
        _ => Ink::Text,
    };
    let pic = icon(art::of(d.shape), ink);
    // the icon mutes, as m does
    let pic: El<'a> = if there {
        press(pic)
            .on_press(Msg::Mute(d.row.clone()))
            .focusable(false)
            .into()
    } else {
        pic
    };
    let testing = s
        .audio
        .test
        .as_ref()
        .filter(|t| d.row == Row::Sink(t.sink.clone()));
    let mut top = Line::new()
        .spacing(10.)
        .align_y(Alignment::Center)
        .push(pic)
        .push(text(Role::Body, cut(&d.name, 30)).ink(ink_of(there)))
        .push(caption(kind).ink(Ink::InkMuted).truncate().width(Length::Fill));
    if here && there && playing {
        let word = if testing.is_some() { "stop" } else { "test" };
        top = top.push(flat(word, Msg::Test(d.row.clone())));
    }
    let act = match (&d.row, there, d.place) {
        (_, true, Place::ForNow | Place::Other) => Some("make default"),
        (Row::Card(_), ..) => Some("turn on"),
        (Row::Headset(_), ..) => Some("connect"),
        (_, false, _) if d.bus == Bus::Bluetooth => Some("connect"),
        _ => None,
    };
    if here && let Some(act) = act {
        top = top.push(flat(act, Msg::Act(d.row.clone())));
    }
    top = match d.place {
        Place::Default => top.push(ink_block("default", Ink::Pine)),
        Place::ForNow => top.push(ink_block("for now", Ink::Gold)),
        Place::Other => top,
    };
    let mut col = Column::new().spacing(6.).width(Length::Fill).push(top);
    if there {
        let mut low = Line::new().spacing(10.).align_y(Alignment::Center).push(volume(
            s,
            settings,
            &d.row,
            if playing { 150. } else { 110. },
        ));
        if playing {
            low = low.push(fill());
            if muted {
                low = low.push(text(Role::Body, "muted").ink(Ink::Love));
            }
            low = low.push(profile(s, &d.row));
        } else {
            let name = d.node.as_ref().map(|n| n.name.as_str()).unwrap_or_default();
            let level = (!muted).then(|| s.levels.get(name).copied().unwrap_or_default());
            low = low
                .push(sub("hears"))
                .push(meter_cells(level, 16, 13))
                .push(fill());
            if muted {
                low = low.push(text(Role::Body, "muted").ink(Ink::Love));
            }
        }
        col = col.push(low);
    }
    if let (Some(t), Some(n)) = (testing, &d.node) {
        col = col.push(speakers(&n.channels, t.channel));
    }
    line(s, settings, &d.row, col)
}

fn ink_of(there: bool) -> Ink {
    if there { Ink::Text } else { Ink::InkMuted }
}

/// `profile ‹ analog stereo ›`, for a card that can be used in more than one way.
fn profile<'a>(s: &State, r: &Row) -> El<'a> {
    let Some(card) = s
        .card(r)
        .filter(|c| c.offered.iter().filter(|p| p.name != "off").count() > 1)
    else {
        return Space::new().into();
    };
    let now = card
        .offered
        .iter()
        .find(|p| p.name == card.active_profile)
        .map(|p| profile_words(p).0)
        .unwrap_or_default();
    let r = r.clone();
    row![
        sub("profile"),
        spin(cut(&now, 20), 0, move |by| Msg::Turn(r.clone(), by))
    ]
    .spacing(10.)
    .align_y(Alignment::Center)
    .into()
}

/// The speakers of the output being tested, the one that sounds lit.
fn speakers<'a>(channels: &[String], on: usize) -> El<'a> {
    let boxes = channels.iter().enumerate().map(|(i, c)| {
        let lit = i == on;
        let word = speaker_word(c);
        let ink = if lit { Ink::Foam } else { Ink::Subtle };
        deco(text(Role::Body, if lit { format!("♪ {word}") } else { word }).ink(ink))
            .padding([6., CH * 2.])
            .under(move |r, b| draw::outline(r, b, 1., if lit { Ink::Foam } else { Ink::InkHairline }))
            .into()
    });
    column![
        Line::with_children(boxes).spacing(8.).wrap().vertical_spacing(8.),
        haiiro_iced::hint("t", "stop"),
    ]
    .spacing(8.)
    .into()
}

fn empty<'a>(words: &str) -> El<'a> {
    container(
        text(Role::Body, words)
            .ink(Ink::Subtle)
            .wrap()
            .width(Length::Fill),
    )
    .padding([6., 8.])
    .into()
}

/// A box with a tick in it, and what it is for.
fn tick<'a>(on: bool, words: &str, msg: Msg) -> El<'a> {
    let square = deco(
        text(Role::Body, if on { "✓" } else { " " })
            .ink(Ink::Base)
            .center()
            .width(16.),
    )
    .width(16.)
    .height(16.)
    .under(move |r, b| {
        if on {
            draw::rect(r, b, Ink::Gold);
        } else {
            draw::outline(r, b, 1., Ink::Subtle);
        }
    });
    press(
        row![square, caption(words).ink(Ink::InkMuted)]
            .spacing(10.)
            .align_y(Alignment::Center),
    )
    .on_press(msg)
    .focusable(false)
    .into()
}

/// What a stream plays, where that says more than the app's name.
fn what(st: &Stream) -> String {
    let same = st.media_name.eq_ignore_ascii_case(&st.app_name);
    let dull = ["", "playback", "record", "audiostream", "audio stream"]
        .contains(&st.media_name.to_lowercase().as_str());
    if same || dull {
        String::new()
    } else {
        st.media_name.clone()
    }
}

/// Where a stream plays or listens, for its spin.
fn place(s: &State, st: &Stream, nodes: &[Node], default: &str) -> String {
    let there = |n: &str| nodes.iter().find(|x| x.name == n);
    match s.audio.route(st).and_then(there) {
        Some(n) => n.description.clone(),
        // put there by another program, or by the server from before
        None => match nodes.iter().find(|n| n.index == st.device) {
            Some(n) if n.name != default => n.description.clone(),
            _ => "default".into(),
        },
    }
}

fn on<'a>(r: &Row, place: &str) -> El<'a> {
    let r = r.clone();
    row![
        sub("on"),
        spin(cut(place, 18), 0, move |by| Msg::Turn(r.clone(), by))
    ]
    .spacing(10.)
    .align_y(Alignment::Center)
    .into()
}

fn playing<'a>(s: &'a State, settings: &'a Settings) -> El<'a> {
    let a = &*s.audio;
    let mut keys: Vec<&str> = a.sink_inputs.iter().map(|i| i.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut col = Column::new()
        .width(Length::Fill)
        .push(head("playing now", Some(apps(keys.len())), true));
    if a.sink_inputs.is_empty() && a.recent.is_empty() {
        col = col.push(empty(
            "No app makes a sound. Apps show up here while they play, and stay for a minute after.",
        ));
    }
    for st in &a.sink_inputs {
        let r = Row::App(st.index);
        let mut about = what(st);
        if st.corked {
            about = if about.is_empty() {
                "paused".into()
            } else {
                format!("{about} · paused")
            };
        }
        let top = row![
            text(Role::Body, cut(&st.app_name.to_lowercase(), 24)),
            caption(about).ink(Ink::InkMuted).truncate().width(Length::Fill),
            tick(st.mute, "mute", Msg::Mute(r.clone())),
        ]
        .spacing(10.)
        .align_y(Alignment::Center);
        let low = row![
            volume(s, settings, &r, 150.),
            fill(),
            on(&r, &place(s, st, &a.sinks, &a.default_sink)),
        ]
        .spacing(10.)
        .align_y(Alignment::Center);
        col = col.push(line(s, settings, &r, column![top, low].spacing(6.)));
    }
    for e in &a.recent {
        let st = &e.stream;
        let r = Row::Ended(st.key.clone());
        let top = row![
            text(Role::Body, cut(&st.app_name.to_lowercase(), 24)).ink(Ink::InkMuted),
            caption("stopped").ink(Ink::InkMuted).width(Length::Fill),
            on(&r, &routed(s, st)),
        ]
        .spacing(10.)
        .align_y(Alignment::Center);
        col = col.push(line(s, settings, &r, top));
    }
    col.into()
}

/// Where an app that stopped will play next time.
fn routed(s: &State, st: &Stream) -> String {
    s.audio
        .route(st)
        .and_then(|n| s.audio.known(n))
        .map_or_else(|| "default".into(), |k| k.description)
}

fn listening<'a>(s: &'a State, settings: &'a Settings) -> El<'a> {
    let a = &*s.audio;
    let mut keys: Vec<&str> = a.source_outputs.iter().map(|i| i.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut col =
        Column::new()
            .width(Length::Fill)
            .push(head("listening now", Some(apps(keys.len())), false));
    if a.source_outputs.is_empty() {
        col = col.push(empty("No app listens to a microphone."));
    }
    for st in &a.source_outputs {
        let r = Row::Listener(st.index);
        let hears = s.hears(st);
        let deaf = st.mute || hears.is_some_and(|(n, monitor)| n.mute && !monitor);
        let source = match hears {
            _ if deaf => "hears nothing".into(),
            Some((n, true)) => format!("what plays on {}", n.description),
            Some((n, false)) => n.description.clone(),
            None => String::new(),
        };
        let level = (!deaf).then(|| {
            hears
                .and_then(|(n, monitor)| {
                    if monitor {
                        s.levels.get(&format!("{}.monitor", n.name))
                    } else {
                        s.levels.get(&n.name)
                    }
                })
                .copied()
                .unwrap_or_default()
        });
        let top = row![
            icon(&art::MIC_ON, Ink::Love),
            text(Role::Body, cut(&st.app_name.to_lowercase(), 24)),
            caption(source).ink(Ink::InkMuted).truncate().width(Length::Fill),
            meter_cells(level, 12, 10),
        ]
        .spacing(10.)
        .align_y(Alignment::Center);
        let mut inside = Column::new().spacing(6.).push(top);
        // its volume matters rarely: only while the keys are on it
        if s.at(settings) == r && has_keys(settings) {
            let mut low = Line::new()
                .spacing(10.)
                .align_y(Alignment::Center)
                .push(volume(s, settings, &r, 110.))
                .push(tick(st.mute, "mute", Msg::Mute(r.clone())))
                .push(fill());
            if hears.is_none_or(|(_, monitor)| !monitor) {
                low = low.push(on(&r, &place(s, st, &a.sources, &a.default_source)));
            }
            inside = inside.push(low);
        }
        col = col.push(line(s, settings, &r, inside));
    }
    col.into()
}

/// A setting's row: its name and what it does, then the control.
fn rule<'a>(
    s: &'a State,
    settings: &'a Settings,
    r: Row,
    name: &str,
    does: Option<String>,
    control: El<'a>,
) -> El<'a> {
    let mut words = Column::new()
        .spacing(2.)
        .width(Length::Fill)
        .push(text(Role::Body, name));
    if let Some(does) = does {
        words = words.push(caption(does).ink(Ink::InkMuted).wrap().width(Length::Fill));
    }
    let inside = row![words, control].spacing(24.).align_y(Alignment::Center);
    line(s, settings, &r, inside)
}

fn onoff<'a>(r: Row, now: bool) -> El<'a> {
    haiiro_iced::segmented(["off", "on"], usize::from(now), move |i| {
        Msg::Turn(r.clone(), if i == 1 { 1 } else { -1 })
    })
}

fn rules<'a>(s: &'a State, settings: &'a Settings) -> El<'a> {
    let safe = protected(settings);
    let jump = number(settings, "audio.protection.maxAllowedIncrease");
    let mut col = column![
        rule(
            s,
            settings,
            Row::Step,
            "volume keys change it by",
            None,
            spin(format!("{} %", number(settings, "sound.step")), 4, |by| {
                Msg::Turn(Row::Step, by)
            }),
        ),
        rule(
            s,
            settings,
            Row::Louder,
            "louder than 100 %",
            None,
            onoff(Row::Louder, louder(settings)),
        ),
        rule(
            s,
            settings,
            Row::Protection,
            "hearing protection",
            Some(format!("stops a sudden jump of more than {jump} at once")),
            onoff(Row::Protection, safe),
        ),
    ];
    if safe {
        let most = number(settings, "audio.protection.maxAllowed");
        col = col.push(rule(
            s,
            settings,
            Row::Loudest,
            "loudest it may get",
            None,
            spin(format!("{most} %"), 5, |by| Msg::Turn(Row::Loudest, by)),
        ));
    }
    col.into()
}

fn own<'a>(s: &'a State, settings: &'a Settings) -> El<'a> {
    rule(
        s,
        settings,
        Row::Own,
        "notifications and alarms",
        None,
        volume(s, settings, &Row::Own, 150.),
    )
}

/// Scrolls the page until the row with the keys, and the list open under it, is in view.
pub fn reveal() -> Task<Msg> {
    iced::advanced::widget::operate(Reveal::default()).discard()
}

#[derive(Default)]
struct Reveal {
    /// The page's window and how far it is scrolled.
    window: Option<(Rectangle, Vector)>,
    row: Option<Rectangle>,
    /// Second pass: where to scroll to.
    to: Option<f32>,
}

/// The offset that shows `row` in `window`, scrolled by `now`; `None` when it shows already.
/// `row` is where it would be unscrolled.
fn offset(window: Rectangle, row: Rectangle, now: f32) -> Option<f32> {
    let top = row.y - window.y;
    let bottom = top + row.height;
    if top < now || row.height > window.height {
        Some(top.max(0.)).filter(|t| (t - now).abs() > 0.5)
    } else if bottom > now + window.height {
        Some(bottom - window.height)
    } else {
        None
    }
}

impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(CURSOR)) {
            self.row = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        by: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&Id::new(SCROLL)) {
            return;
        }
        self.window = Some((bounds, by));
        if let Some(y) = self.to {
            state.scroll_to(AbsoluteOffset { x: None, y: Some(y) });
        }
    }

    fn finish(&self) -> Outcome<()> {
        match (self.to, self.window, self.row) {
            (None, Some((window, by)), Some(row)) => match offset(window, row, by.y) {
                Some(y) => Outcome::Chain(Box::new(Reveal {
                    to: Some(y),
                    ..Reveal::default()
                })),
                None => Outcome::None,
            },
            _ => Outcome::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_only_as_far_as_needed() {
        let at = |y: f32, height: f32| Rectangle {
            x: 0.,
            y,
            width: 10.,
            height,
        };
        let window = at(100., 200.);
        assert_eq!(offset(window, at(120., 50.), 0.), None);
        assert_eq!(offset(window, at(280., 50.), 0.), Some(30.));
        assert_eq!(offset(window, at(100., 50.), 30.), Some(0.));
        // taller than the page: its top
        assert_eq!(offset(window, at(150., 500.), 0.), Some(50.));
        assert_eq!(offset(window, at(150., 500.), 50.), None);
    }

    #[test]
    fn a_long_name_is_cut() {
        assert_eq!(cut("Schiit Modi", 30), "Schiit Modi");
        assert_eq!(cut("Schiit Modi", 7), "Schiit…");
    }

    #[test]
    fn runs_of_ink() {
        assert_eq!(runs(".##.#a.."), [(1, 2), (4, 2)]);
        assert_eq!(runs("...."), []);
    }
}
