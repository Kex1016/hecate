//! Settings › sound: the outputs and inputs with their volume, profile and level, what plays and
//! listens right now, and the rules (how far a volume key goes, the hearing protection). It does
//! what the old mixer window did. The devices and apps are the audio service's; only the rules
//! are the shell's own settings.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use iced::advanced::widget::operation::focusable::unfocus;
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Subscription, Task};
use serde_json::json;

use super::model::{Body, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use super::{Settings, Zone, network};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::services::audio::meter::{self, Level};
use crate::services::audio::{self, Audio, Bus, Card, Command, Node, Shape, Stream, Target, model};
use crate::services::bluetooth;
use crate::services::hub::Handle;
use crate::services::sounds;

mod art;
mod view;

section! {
    /// The shell's own settings for this page (`sound`).
    pub struct Sound {
        /// How far a volume key goes, in %.
        step: i64 = 5,
        /// Whether the volume may go over 100 %, to 150.
        louder: bool = false,
        /// How loud the shell's own sounds are, in %.
        own: i64 = 50,
    }
}

pub const PAGE: Page = Page {
    id: "sound",
    group: Group::Shell,
    keywords: "audio output input volume microphone mixer speakers headphones pavucontrol",
    note: "the bar's volume opens this page",
    body: Body::Slot(SlotId::Sound),
    hidden: false,
};

/// How far ← and → move a volume, in %.
const NOTCH: i64 = 5;
/// A volume the service hasn't answered for this long isn't coming.
const WISH: Duration = Duration::from_secs(1);

/// A row, by what it is about, so it stays the same one while others come and go.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Row {
    /// An output or input, by its name.
    Sink(String),
    Source(String),
    /// A card that is switched off, by its name: it has no output or input to stand for it.
    Card(String),
    /// A Bluetooth headset that isn't connected, by its address.
    Headset(String),
    Step,
    Louder,
    Protection,
    Loudest,
    /// A stream, by its index.
    App(u32),
    Listener(u32),
    /// An app that stopped lately, by its key.
    Ended(String),
    Own,
}

/// How a device stands to the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Default,
    /// Stands in for the default while that is away.
    ForNow,
    Other,
}

/// An output or input as the page shows it.
#[derive(Debug, Clone, PartialEq)]
struct Device {
    row: Row,
    name: String,
    bus: Bus,
    shape: Shape,
    /// `None`: it isn't there.
    node: Option<Node>,
    place: Place,
}

/// A list open under a row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Picker {
    /// What a card is used as, by the card's name.
    Profile(String),
    /// Where an app plays (or what it hears, without `playing`), by its key.
    Route { playing: bool, key: String },
}

/// One line of a [`Picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pick {
    /// The profile or device; empty for the default.
    id: String,
    name: String,
    note: String,
    /// What is used now.
    now: bool,
    /// Can't be picked.
    away: bool,
}

#[derive(Default)]
pub struct State {
    audio: Arc<audio::State>,
    cursor: Option<Row>,
    picker: Option<(Picker, usize)>,
    /// Per source, the service's name for it.
    levels: HashMap<String, Level>,
    /// Volumes asked for that the service hasn't confirmed: a slider doesn't jump back.
    wishes: HashMap<Row, (f64, Instant)>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Audio(Arc<audio::State>),
    Level(String, Level),
    /// The mouse on a row.
    Point(Row),
    /// A slider, in %.
    Volume(Row, f32),
    /// The slider was let go.
    Settled(Row),
    Mute(Row),
    /// ← or → of a spin.
    Turn(Row, i32),
    /// The row's own button, as Enter.
    Act(Row),
    Test(Row),
    /// A line of the open list, by its [`Pick::id`]: devices come and go.
    Pick(String),
}

impl State {
    fn node(&self, row: &Row) -> Option<&Node> {
        match row {
            Row::Sink(n) => self.audio.sinks.iter().find(|s| s.name == *n),
            Row::Source(n) => self.audio.sources.iter().find(|s| s.name == *n),
            _ => None,
        }
    }

    fn stream(&self, row: &Row) -> Option<&Stream> {
        match row {
            Row::App(i) => self.audio.sink_inputs.iter().find(|s| s.index == *i),
            Row::Listener(i) => self.audio.source_outputs.iter().find(|s| s.index == *i),
            Row::Ended(key) => self
                .audio
                .recent
                .iter()
                .map(|e| &e.stream)
                .find(|s| s.key == *key),
            _ => None,
        }
    }

    /// The card a device belongs to, when it can be used in more than one way.
    fn card(&self, row: &Row) -> Option<&Card> {
        let card = match row {
            Row::Card(n) => self.audio.cards.iter().find(|c| c.name == *n)?,
            _ => {
                let node = self.node(row)?;
                self.audio.cards.iter().find(|c| c.has(node))?
            }
        };
        (card.offered.len() > 1).then_some(card)
    }

    /// The devices of one side in the page's order: by name, whatever is the default, then the
    /// cards that are off, then headsets that aren't connected.
    fn devices(&self, playing: bool, bt: &bluetooth::State) -> Vec<Device> {
        let a = &*self.audio;
        let (nodes, now, picked) = if playing {
            (&a.sinks, &a.default_sink, &a.configured_sink)
        } else {
            (&a.sources, &a.default_source, &a.configured_source)
        };
        let row = |n: &str| {
            if playing {
                Row::Sink(n.to_owned())
            } else {
                Row::Source(n.to_owned())
            }
        };
        let away = !picked.is_empty() && nodes.iter().all(|n| n.name != *picked);
        let mut out: Vec<Device> = nodes
            .iter()
            .map(|n| Device {
                row: row(&n.name),
                name: n.description.clone(),
                bus: n.bus,
                shape: n.shape,
                place: match n.name == *now {
                    true if away => Place::ForNow,
                    true => Place::Default,
                    false => Place::Other,
                },
                node: Some(n.clone()),
            })
            .collect();
        if away && let Some(k) = a.known(picked) {
            out.push(Device {
                row: row(picked),
                name: k.description,
                bus: k.bus,
                shape: k.shape,
                node: None,
                place: Place::Default,
            });
        }
        out.sort_by_cached_key(|d| (d.name.to_lowercase(), d.name.clone()));
        let off = a.cards.iter().filter(|c| {
            c.is_off() && c.offered.len() > 1 && c.offered.iter().any(|p| p.sinks > 0) == playing
        });
        out.extend(off.map(|c| Device {
            row: Row::Card(c.name.clone()),
            name: c.description.clone(),
            bus: c.bus,
            shape: match (playing, c.bus) {
                (false, _) => Shape::Mic,
                (true, Bus::Bluetooth) => Shape::Headphones,
                (true, _) => Shape::Speaker,
            },
            node: None,
            place: Place::Other,
        }));
        if playing {
            let shown = |address: &str| {
                away && address_in(picked, address)
                    || a.cards
                        .iter()
                        .any(|c| c.bluez_address.eq_ignore_ascii_case(address))
            };
            out.extend(
                bt.devices
                    .iter()
                    .filter(|d| d.paired && !d.connected && d.kind() == bluetooth::Kind::Audio)
                    .filter(|d| !shown(&d.address))
                    .map(|d| Device {
                        row: Row::Headset(d.address.clone()),
                        name: d.name.clone(),
                        bus: Bus::Bluetooth,
                        shape: Shape::Headphones,
                        node: None,
                        place: Place::Other,
                    }),
            );
        }
        out
    }

    /// Every row the cursor stops at, the left column first.
    fn rows(&self, settings: &Settings) -> Vec<Row> {
        let mut out: Vec<Row> = Vec::new();
        for playing in [true, false] {
            out.extend(self.devices(playing, &settings.ley.bt).into_iter().map(|d| d.row));
        }
        out.extend([Row::Step, Row::Louder, Row::Protection]);
        if protected(settings) {
            out.push(Row::Loudest);
        }
        out.extend(self.audio.sink_inputs.iter().map(|s| Row::App(s.index)));
        out.extend(self.audio.recent.iter().map(|e| Row::Ended(e.stream.key.clone())));
        out.extend(self.audio.source_outputs.iter().map(|s| Row::Listener(s.index)));
        out.push(Row::Own);
        out
    }

    /// The row the keys work on: the one picked, else the default output's.
    fn at(&self, settings: &Settings) -> Row {
        let rows = self.rows(settings);
        self.cursor
            .clone()
            .filter(|c| rows.contains(c))
            .or_else(|| {
                let now = Row::Sink(self.audio.default_sink.clone());
                rows.contains(&now).then_some(now)
            })
            .unwrap_or_else(|| rows[0].clone())
    }

    /// The volume a row shows, 1 = 100 %.
    fn volume(&self, row: &Row, settings: &Settings) -> Option<f64> {
        if let Some((v, _)) = self.wishes.get(row) {
            return Some(*v);
        }
        match row {
            Row::Own => Some(number(settings, "sound.own") as f64 / 100.),
            _ => self
                .node(row)
                .map(|n| n.volume)
                .or_else(|| self.stream(row).map(|s| s.volume)),
        }
    }

    fn muted(&self, row: &Row) -> bool {
        self.node(row).is_some_and(|n| n.mute) || self.stream(row).is_some_and(|s| s.mute)
    }

    fn target(&self, row: &Row) -> Option<Target> {
        match row {
            Row::Sink(n) => Some(Target::Sink(n.clone())),
            Row::Source(n) => Some(Target::Source(n.clone())),
            Row::App(i) => Some(Target::SinkInput(*i)),
            Row::Listener(i) => Some(Target::SourceOutput(*i)),
            _ => None,
        }
        // nothing to send to while the device is away
        .filter(|_| self.node(row).is_some() || self.stream(row).is_some())
    }

    fn set_volume(&mut self, row: &Row, v: f64, settings: &mut Settings, settled: bool) {
        if let Some(target) = self.target(row) {
            send(Command::SetVolume(target, v));
        } else if *row != Row::Own {
            return;
        }
        // confirmed or not, the slider stands where it was put; the page's own setting is
        // written once it stops there
        if *row == Row::Own && settled {
            self.wishes.remove(row);
            settings.write_cfg("sound.own", json!((v * 100.).round() as i64));
        } else {
            self.wishes.insert(row.clone(), (v, Instant::now()));
        }
    }

    /// ← and → on a row.
    fn turn(&mut self, row: &Row, by: i32, settings: &mut Settings) {
        let by = i64::from(by);
        match row {
            Row::Step => {
                let v = (number(settings, "sound.step") + by).clamp(1, 20);
                settings.write_cfg("sound.step", json!(v));
            }
            Row::Louder => settings.write_cfg("sound.louder", json!(by > 0)),
            Row::Protection => settings.write_cfg("audio.protection.enable", json!(by > 0)),
            Row::Loudest => {
                let v = (number(settings, "audio.protection.maxAllowed") / 5 * 5 + by * 5).clamp(10, 100);
                settings.write_cfg("audio.protection.maxAllowed", json!(v));
            }
            _ => {
                if let Some(v) = self.volume(row, settings) {
                    let max = if *row == Row::Own { 1. } else { ceiling(settings) };
                    self.set_volume(row, model::nudge(v, by * NOTCH, max), settings, true);
                }
            }
        }
    }

    fn mute(&self, row: &Row) {
        if let Some(target) = self.target(row) {
            send(Command::SetMute(target, None));
        }
    }

    /// Enter on a row, or its button.
    fn act(&mut self, row: &Row, settings: &mut Settings) {
        match row {
            Row::Sink(name) | Row::Source(name) => {
                let playing = matches!(row, Row::Sink(_));
                let picked = if playing {
                    &self.audio.configured_sink
                } else {
                    &self.audio.configured_source
                };
                if self.node(row).is_none() {
                    // the picked default, away: a headset can be called back
                    if let Some(d) = settings
                        .ley
                        .bt
                        .devices
                        .iter()
                        .find(|d| address_in(name, &d.address))
                    {
                        network::bt().send(bluetooth::Command::Connect(d.path.clone()));
                    }
                } else if name == picked {
                    // it is the default already: the next thing there is to choose
                    self.open_profiles(row);
                } else if playing {
                    send(Command::SetDefaultSink(name.clone()));
                } else {
                    send(Command::SetDefaultSource(name.clone()));
                }
            }
            Row::Card(_) => self.open_profiles(row),
            Row::Headset(address) => {
                if let Some(d) = settings.ley.bt.devices.iter().find(|d| d.address == *address) {
                    send(Command::DefaultWhenReady {
                        address: address.clone(),
                    });
                    network::bt().send(bluetooth::Command::Connect(d.path.clone()));
                }
            }
            Row::App(_) | Row::Ended(_) | Row::Listener(_) => self.open_routes(row),
            Row::Louder | Row::Protection => {
                let on = match row {
                    Row::Louder => louder(settings),
                    _ => protected(settings),
                };
                self.turn(row, if on { -1 } else { 1 }, settings);
            }
            Row::Own => self.test(row, settings),
            Row::Step | Row::Loudest => {}
        }
    }

    fn test(&self, row: &Row, settings: &Settings) {
        match row {
            Row::Own => sounds::play_at("message-new-instant", number(settings, "sound.own")),
            Row::Sink(name) if self.node(row).is_some() => {
                let runs = self.audio.test.as_ref().is_some_and(|t| t.sink == *name);
                send(Command::Test((!runs).then(|| name.clone())));
            }
            // t stops it from any row
            _ if self.audio.test.is_some() => send(Command::Test(None)),
            _ => {}
        }
    }

    fn open(&mut self, picker: Picker) {
        let at = self.picks(&picker).iter().position(|p| p.now).unwrap_or(0);
        self.picker = Some((picker, at));
    }

    fn open_profiles(&mut self, row: &Row) {
        if let Some(card) = self.card(row) {
            self.open(Picker::Profile(card.name.clone()));
        }
    }

    fn open_routes(&mut self, row: &Row) {
        let playing = !matches!(row, Row::Listener(_));
        // what records another output's sound has no microphone to pick
        if let Some(s) = self.stream(row)
            && !s.key.is_empty()
            && (playing || self.hears(s).is_none_or(|(_, monitor)| !monitor))
        {
            let key = s.key.clone();
            self.open(Picker::Route { playing, key });
        }
    }

    /// The device a recording app hears, and whether that is an output's own sound.
    fn hears(&self, s: &Stream) -> Option<(&Node, bool)> {
        let find = |nodes: &'_ [Node]| nodes.iter().position(|n| n.index == s.device);
        find(&self.audio.sources)
            .map(|i| (&self.audio.sources[i], false))
            .or_else(|| find(&self.audio.sinks).map(|i| (&self.audio.sinks[i], true)))
    }

    fn picks(&self, picker: &Picker) -> Vec<Pick> {
        match picker {
            Picker::Profile(name) => self
                .audio
                .cards
                .iter()
                .find(|c| c.name == *name)
                .into_iter()
                .flat_map(|c| {
                    c.offered.iter().map(|p| {
                        let (name, note) = profile_words(p);
                        let now = p.name == c.active_profile;
                        Pick {
                            id: p.name.clone(),
                            name,
                            note: if now { "in use".into() } else { note },
                            now,
                            away: false,
                        }
                    })
                })
                .collect(),
            Picker::Route { playing, key } => {
                let a = &*self.audio;
                let (nodes, default) = if *playing {
                    (&a.sinks, &a.default_sink)
                } else {
                    (&a.sources, &a.default_source)
                };
                let routed = a.memory.routes.get(key);
                // where it is without having been sent there: another program's doing
                let stray = (if *playing {
                    &a.sink_inputs
                } else {
                    &a.source_outputs
                })
                .iter()
                .find(|s| s.key == *key)
                .and_then(|s| nodes.iter().find(|n| n.index == s.device))
                .filter(|n| routed.is_none() && n.name != *default)
                .map(|n| &n.name);
                let mut out = vec![Pick {
                    id: String::new(),
                    name: "default".into(),
                    note: a.known(default).map(|k| k.description).unwrap_or_default(),
                    now: routed.or(stray).is_none(),
                    away: false,
                }];
                let mut nodes: Vec<&Node> = nodes.iter().collect();
                nodes.sort_by_cached_key(|n| (n.description.to_lowercase(), n.name.clone()));
                out.extend(nodes.iter().map(|n| Pick {
                    id: n.name.clone(),
                    name: n.description.clone(),
                    note: bus_words(n.bus).into(),
                    now: routed.or(stray) == Some(&n.name),
                    away: false,
                }));
                if let Some(r) = routed
                    && nodes.iter().all(|n| n.name != *r)
                {
                    out.push(Pick {
                        id: r.clone(),
                        name: a.known(r).map(|k| k.description).unwrap_or_else(|| r.clone()),
                        note: "not there, plays on the default".into(),
                        now: true,
                        away: true,
                    });
                }
                out
            }
        }
    }

    fn pick(&mut self, id: &str) {
        let Some((picker, _)) = self.picker.take() else {
            return;
        };
        let Some(p) = self
            .picks(&picker)
            .into_iter()
            .find(|p| p.id == id)
            // an app can be told to stay where it is
            .filter(|p| !p.away && !(p.now && matches!(picker, Picker::Profile(_))))
        else {
            return;
        };
        send(match picker {
            Picker::Profile(card) => Command::SetCardProfile { card, profile: p.id },
            Picker::Route { playing, key } => Command::Route {
                playing,
                key,
                to: (!p.id.is_empty()).then_some(p.id),
            },
        });
    }

    /// The spin on a row: the next profile, or the next place for an app.
    fn cycle(&mut self, row: &Row, by: i32) {
        match row {
            Row::Sink(_) | Row::Source(_) | Row::Card(_) => self.open_profiles(row),
            _ => self.open_routes(row),
        }
        let Some((picker, at)) = self.picker.clone() else {
            return;
        };
        let picks = self.picks(&picker);
        // "off" takes the row away under the mouse: it is only in the list
        let can: Vec<usize> = (0..picks.len())
            .filter(|i| !picks[*i].away && !(matches!(picker, Picker::Profile(_)) && picks[*i].id == "off"))
            .collect();
        let next = match can.iter().position(|i| *i == at) {
            Some(i) => can[(i as i32 + by).rem_euclid(can.len() as i32) as usize],
            None => can[0],
        };
        self.pick(&picks[next].id);
    }

    fn walk(&mut self, by: i32, settings: &Settings) {
        let rows = self.rows(settings);
        let now = self.at(settings);
        let at = rows.iter().position(|r| *r == now).unwrap_or(0) as i32;
        let to = (at + by).clamp(0, rows.len() as i32 - 1) as usize;
        self.cursor = Some(rows[to].clone());
    }

    /// What the meters read: every input, and the outputs an app records. Muted ones hear
    /// nothing, so they aren't read.
    fn metered(&self) -> Vec<String> {
        let a = &*self.audio;
        let inputs = a.sources.iter().filter(|n| !n.mute).map(|n| n.name.clone());
        let mut out: Vec<String> = inputs.collect();
        for s in a.source_outputs.iter().filter(|s| !s.mute) {
            if let Some((n, true)) = self.hears(s) {
                let name = format!("{}.monitor", n.name);
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        out
    }

    /// Takes in what the service says now.
    fn follow(&mut self, audio: Arc<audio::State>) {
        // a row that is gone hands the cursor to what is in its place
        self.audio = audio;
        let mut wishes = std::mem::take(&mut self.wishes);
        wishes.retain(|row, (v, at)| {
            let is = self
                .node(row)
                .map(|n| n.volume)
                .or_else(|| self.stream(row).map(|s| s.volume));
            at.elapsed() < WISH && is.is_none_or(|is| (is - *v).abs() > 0.004)
        });
        self.wishes = wishes;
        let metered = self.metered();
        self.levels.retain(|name, _| metered.contains(name));
        // its card or app is gone
        if let Some((picker, at)) = &mut self.picker.take() {
            let n = self.picks(picker).len();
            let there = match picker {
                Picker::Profile(_) => n > 0,
                Picker::Route { key, .. } => self
                    .audio
                    .sink_inputs
                    .iter()
                    .chain(&self.audio.source_outputs)
                    .chain(self.audio.recent.iter().map(|e| &e.stream))
                    .any(|s| s.key == *key),
            };
            if there {
                self.picker = Some((picker.clone(), (*at).min(n - 1)));
            }
        }
    }

    /// Whose list is open: a row shows it under itself.
    fn opened(&self, row: &Row) -> Option<(&Picker, usize)> {
        let (picker, at) = self.picker.as_ref()?;
        let mine = match picker {
            Picker::Profile(name) => self.card(row).is_some_and(|c| c.name == *name),
            Picker::Route { playing, key } => {
                *playing != matches!(row, Row::Listener(_)) && self.stream(row).is_some_and(|s| s.key == *key)
            }
        };
        mine.then_some((picker, *at))
    }

    /// Keys while a list is open.
    fn picker_key(&mut self, key: &Key) {
        let Some((picker, at)) = &self.picker else {
            return;
        };
        let (at, picks) = (*at, self.picks(picker));
        let by: i32 = match key.as_ref() {
            Key::Named(Named::ArrowDown) | Key::Character("j") => 1,
            Key::Named(Named::ArrowUp) | Key::Character("k") => -1,
            Key::Named(Named::Enter | Named::Space) => {
                if let Some(p) = picks.get(at) {
                    self.pick(&p.id);
                }
                return;
            }
            Key::Named(Named::Escape) | Key::Character("p" | "o" | "q") => {
                self.picker = None;
                return;
            }
            _ => return,
        };
        let mut to = at as i32 + by;
        while picks.get(to as usize).is_some_and(|p| p.away) {
            to += by;
        }
        if to >= 0
            && (to as usize) < picks.len()
            && let Some((_, at)) = &mut self.picker
        {
            *at = to as usize;
        }
    }
}

fn send(command: Command) {
    Handle::<Audio>::get().send(command);
}

/// Whether `name` (`bluez_output.AA_BB_CC_DD_EE_FF.1`) is of the device at `address`.
fn address_in(name: &str, address: &str) -> bool {
    !address.is_empty()
        && name
            .to_uppercase()
            .contains(&address.to_uppercase().replace(':', "_"))
}

fn number(settings: &Settings, key: &str) -> i64 {
    settings.get(key).as_f64().unwrap_or(0.).round() as i64
}

fn louder(settings: &Settings) -> bool {
    settings.get("sound.louder").as_bool().unwrap_or(false)
}

fn protected(settings: &Settings) -> bool {
    settings.get("audio.protection.enable").as_bool().unwrap_or(false)
}

fn ceiling(settings: &Settings) -> f64 {
    model::ceiling(louder(settings))
}

fn bus_words(bus: Bus) -> &'static str {
    match bus {
        Bus::Usb => "usb",
        Bus::Bluetooth => "bluetooth",
        Bus::Display => "in a screen",
        Bus::BuiltIn => "built in",
        Bus::Virtual => "made by a program",
    }
}

/// A profile's name and what it means.
fn profile_words(p: &audio::Profile) -> (String, String) {
    let codec = p
        .description
        .to_lowercase()
        .split_once("codec ")
        .map(|(_, c)| c.trim_end_matches(')').to_owned());
    if p.name == "off" {
        return ("off".into(), "the card goes away".into());
    }
    if p.name == "pro-audio" {
        return ("pro audio".into(), "every channel, raw".into());
    }
    let with = |word: &str| match &codec {
        Some(c) => format!("{word}, {c}"),
        None => word.to_owned(),
    };
    if p.name.starts_with("a2dp") {
        return (with("music"), "no microphone".into());
    }
    if p.name.starts_with("headset") || p.name.starts_with("handsfree") {
        return (with("a call"), "microphone, worse sound".into());
    }
    let mut name = p.description.to_lowercase();
    let mut note = "";
    if name.contains("(iec958)") {
        name = name.replace(" (iec958)", "");
        note = "optical out";
    } else if name.contains("(hdmi)") {
        name = name.replace(" (hdmi)", "");
    }
    (name.trim_end_matches(" output").trim().to_owned(), note.into())
}

/// `front-left` as `left`: the page has a word for each speaker.
fn speaker_word(channel: &str) -> String {
    match channel {
        "mono" => "the speaker".into(),
        "lfe" => "bass".into(),
        c => match (c.strip_prefix("front-"), c.strip_prefix("rear-")) {
            (Some(f), _) => f.replace('-', " "),
            (_, Some(r)) => format!("back {r}"),
            _ => c.replace('-', " "),
        },
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("output", "default output", "where apps play"),
        ("output", "speaker test", "a tone on each speaker"),
        ("output", "card profile", "what a card is used as"),
        ("input", "default input", "the microphone apps hear"),
        ("input", "microphone level", ""),
        ("rules", "volume keys change it by", ""),
        ("rules", "louder than 100 %", ""),
        ("rules", "hearing protection", "stops a sudden jump in volume"),
        ("playing now", "volume per app", "and which output it plays on"),
        (
            "listening now",
            "apps that listen",
            "to a microphone or to what plays",
        ),
        (
            "the shell's own sounds",
            "notifications and alarms",
            "how loud they are",
        ),
    ];

    fn meta(&self, _: &Settings) -> Option<String> {
        // never starts the service for a word in the rail
        if !Handle::<Audio>::is_running() {
            return None;
        }
        let audio = Handle::<Audio>::get().state();
        audio.sink().map(|n| n.description.to_lowercase())
    }

    fn draws(&self) -> bool {
        true
    }

    fn view<'a>(&'a self, settings: &'a Settings, _: &'a Ctx) -> Element<'a, Msg> {
        view::page(self, settings)
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.picker.is_some() {
            &[("j k", "move"), ("enter", "pick"), ("esc", "close")]
        } else {
            &[
                ("j k", "row"),
                ("h l", "volume"),
                ("m", "mute"),
                ("enter", "make default"),
                ("p", "profile"),
                ("o", "where an app plays"),
                ("t", "test"),
            ]
        }
    }

    fn from_pointer(msg: &Msg) -> bool {
        !matches!(msg, Msg::Audio(_) | Msg::Level(..))
    }

    fn shown(&mut self, _: &mut Settings, _: &Ctx) -> Task<Msg> {
        self.picker = None;
        self.wishes.clear();
        self.levels.clear();
        self.follow(Handle::<Audio>::get().state());
        Task::none()
    }

    fn hidden(&mut self, _: &mut Settings, _: &Ctx) {
        // the button that stops the test is gone with the page
        if self.audio.test.is_some() {
            send(Command::Test(None));
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        let mut subs = vec![crate::services::watch::<Audio>(ctx).map(Msg::Audio)];
        // no microphone is opened for a page nobody can see
        if !ctx.locking {
            subs.extend(
                self.metered()
                    .into_iter()
                    .map(|name| meter::levels(name).map(|(n, l)| Msg::Level(n, l))),
            );
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, settings: &mut Settings, msg: Msg, _: &Ctx) -> Task<Msg> {
        let pointer = Self::from_pointer(&msg);
        match msg {
            Msg::Audio(a) => self.follow(a),
            Msg::Level(name, level) => {
                self.levels.insert(name, level);
            }
            Msg::Point(row) => self.point(row),
            Msg::Volume(row, v) => {
                self.point(row.clone());
                self.set_volume(&row, f64::from(v) / 100., settings, false);
            }
            Msg::Settled(row) => {
                if row == Row::Own
                    && let Some((v, _)) = self.wishes.get(&row).copied()
                {
                    self.set_volume(&row, v, settings, true);
                    self.test(&row, settings);
                }
            }
            Msg::Mute(row) => {
                self.point(row.clone());
                self.mute(&row);
            }
            Msg::Turn(row, by) => {
                self.point(row.clone());
                match row {
                    Row::Step | Row::Louder | Row::Protection | Row::Loudest => self.turn(&row, by, settings),
                    _ => self.cycle(&row, by),
                }
            }
            Msg::Act(row) => {
                self.point(row.clone());
                self.act(&row, settings);
            }
            Msg::Test(row) => {
                self.point(row.clone());
                self.test(&row, settings);
            }
            Msg::Pick(id) => self.pick(&id),
        }
        if pointer {
            // a clicked control would keep the arrows for itself
            iced::advanced::widget::operate(unfocus::<()>()).discard()
        } else {
            Task::none()
        }
    }

    fn key(
        &mut self,
        settings: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        _: &Ctx,
    ) -> Keyed<Msg> {
        if mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        if matches!(key.as_ref(), Key::Named(Named::Tab) | Key::Character("/")) {
            return Keyed::Pass;
        }
        if captured && !matches!(key.as_ref(), Key::Named(Named::Escape)) {
            return Keyed::Done(Task::none());
        }
        if self.picker.is_some() {
            self.picker_key(key);
            return Keyed::Done(view::reveal());
        }
        let row = self.at(settings);
        match key.as_ref() {
            Key::Named(Named::Escape) => return Keyed::Back,
            Key::Named(Named::ArrowDown) | Key::Character("j") => self.walk(1, settings),
            Key::Named(Named::ArrowUp) | Key::Character("k") => self.walk(-1, settings),
            Key::Named(Named::ArrowLeft) | Key::Character("h") => self.turn(&row, -1, settings),
            Key::Named(Named::ArrowRight) | Key::Character("l") => self.turn(&row, 1, settings),
            Key::Named(Named::Enter | Named::Space) => self.act(&row, settings),
            Key::Character("m") => self.mute(&row),
            Key::Character("p") => self.open_profiles(&row),
            Key::Character("o") => self.open_routes(&row),
            Key::Character("t") => self.test(&row, settings),
            _ => return Keyed::Done(Task::none()),
        }
        Keyed::Done(view::reveal())
    }
}

impl State {
    /// The mouse took a row.
    fn point(&mut self, row: Row) {
        if self.opened(&row).is_none() {
            self.picker = None;
        }
        self.cursor = Some(row);
    }
}

/// Whether the page has the keys, so its cursor shows.
fn has_keys(settings: &Settings) -> bool {
    settings.zone == Zone::Page
}

#[cfg(test)]
mod tests;
