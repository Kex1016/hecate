//! `pactl -f json` output, and the volume rules.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::config::schema::AudioProtection;

/// How a device is connected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    Usb,
    Bluetooth,
    /// A monitor's or TV's own sound, over HDMI or DisplayPort.
    Display,
    BuiltIn,
    /// Made by software: a null sink, an effect, a stream over the network.
    #[default]
    Virtual,
}

/// What a device is, for its icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Speaker,
    Screen,
    Headphones,
    Mic,
    Camera,
}

/// An output or input device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub index: u32,
    pub name: String,
    /// The node's nickname or description (`Audio.friendlyDeviceName`).
    pub description: String,
    /// 0..1, the channels' average.
    pub volume: f64,
    pub mute: bool,
    /// `api.bluez5.address`, for Bluetooth devices.
    pub bluez_address: String,
    pub icon: String,
    /// RUNNING, IDLE, SUSPENDED.
    pub state: String,
    pub bus: Bus,
    pub shape: Shape,
    /// Its speakers or microphones, in order (`front-left`, `front-right`).
    pub channels: Vec<String>,
    /// The PipeWire device it belongs to ([`Card::id`]) and that device's name; empty for one
    /// made by software.
    pub card_id: String,
    pub card_name: String,
}

/// An app's playback or recording stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stream {
    pub index: u32,
    /// `application.name`, else the media name (`Audio.appNodeDisplayName`).
    pub app_name: String,
    pub media_name: String,
    pub icon: String,
    pub binary: String,
    /// The sink or source it plays to / records from. A source output on a sink's monitor has
    /// the sink's index: PipeWire has one node for both.
    pub device: u32,
    pub volume: f64,
    pub mute: bool,
    /// Paused by the app.
    pub corked: bool,
    /// What its volume and output are remembered under (`module-stream-restore.id`): the app's,
    /// not this stream's.
    pub key: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    pub index: u32,
    pub name: String,
    pub active_profile: String,
    pub profiles: Vec<String>,
    pub bluez_address: String,
    /// The PipeWire object id its nodes name in `device.id`.
    pub id: String,
    pub description: String,
    pub bus: Bus,
    /// The profiles that can be picked, the best first, "off" last.
    pub offered: Vec<Profile>,
}

/// One way to use a card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub sinks: u32,
    pub sources: u32,
}

impl Card {
    /// Switched off by its profile: none of its devices exist.
    pub fn is_off(&self) -> bool {
        self.active_profile == "off"
    }

    pub fn has(&self, node: &Node) -> bool {
        (!self.id.is_empty() && self.id == node.card_id)
            || (!self.name.is_empty() && self.name == node.card_name)
            || (!self.bluez_address.is_empty() && self.bluez_address == node.bluez_address)
    }
}

fn arr(json: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Array(a)) => a,
        Ok(_) | Err(_) => {
            tracing::debug!("audio: unexpected pactl output");
            vec![]
        }
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn prop(v: &Value, k: &str) -> String {
    v.get("properties")
        .and_then(|p| p.get(k))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `ports[].type` of the active port (`HDMI`, `Headphones`, ...).
fn port_type(v: &Value) -> String {
    let active = s(v, "active_port");
    v.get("ports")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|p| s(p, "name") == active))
        .map(|p| s(p, "type").to_lowercase())
        .unwrap_or_default()
}

fn bus(v: &Value, name: &str, port: &str) -> Bus {
    if !prop(v, "api.bluez5.address").is_empty() {
        return Bus::Bluetooth;
    }
    if port == "hdmi" || name.contains("hdmi") {
        return Bus::Display;
    }
    match prop(v, "device.bus").as_str() {
        "usb" => Bus::Usb,
        "bluetooth" => Bus::Bluetooth,
        "" if name.contains(".usb-") => Bus::Usb,
        "" if name.contains(".pci-") || name.contains(".platform-") => Bus::BuiltIn,
        "" => Bus::Virtual,
        _ => Bus::BuiltIn,
    }
}

fn shape(v: &Value, source: bool, bus: Bus, port: &str, words: &str) -> Shape {
    let form = prop(v, "device.form_factor").to_lowercase();
    let words = words.to_lowercase();
    if source {
        return if form == "webcam" || words.contains("webcam") || words.contains("camera") {
            Shape::Camera
        } else {
            Shape::Mic
        };
    }
    match (bus, form.as_str(), port) {
        (Bus::Display, ..) => Shape::Screen,
        (_, "headphone" | "headset" | "hands-free" | "handset", _) | (_, _, "headphones" | "headset") => {
            Shape::Headphones
        }
        (Bus::Bluetooth, "", _) => Shape::Headphones,
        _ => Shape::Speaker,
    }
}

/// The channels' average, 65536 = 1.0.
pub fn volume(v: &Value) -> f64 {
    let Some(Value::Object(ch)) = v.get("volume") else {
        return 0.0;
    };
    let vals: Vec<f64> = ch
        .values()
        .filter_map(|c| c.get("value").and_then(Value::as_f64))
        .collect();
    if vals.is_empty() {
        return 0.0;
    }
    let avg = vals.iter().sum::<f64>() / vals.len() as f64 / 65536.0;
    (avg * 1000.0).round() / 1000.0
}

/// Sinks or sources (`sources = true` leaves the monitors out).
pub fn nodes(json: &str, sources: bool) -> Vec<Node> {
    arr(json)
        .iter()
        .filter(|v| !sources || prop(v, "device.class") != "monitor" && !s(v, "name").ends_with(".monitor"))
        .map(|v| {
            let nick = prop(v, "node.nick");
            let name = s(v, "name");
            let port = port_type(v);
            let bus = bus(v, &name, &port);
            let description = if !nick.is_empty() {
                nick
            } else {
                s(v, "description")
            };
            Node {
                index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
                shape: shape(v, sources, bus, &port, &format!("{description} {name}")),
                bus,
                channels: s(v, "channel_map")
                    .split(',')
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned)
                    .collect(),
                card_id: prop(v, "device.id"),
                card_name: prop(v, "device.name"),
                name,
                description,
                volume: volume(v),
                mute: v.get("mute").and_then(Value::as_bool).unwrap_or(false),
                bluez_address: prop(v, "api.bluez5.address"),
                icon: prop(v, "device.icon_name"),
                state: s(v, "state"),
            }
        })
        .collect()
}

/// The apps' streams, without the shell's own: sink inputs (`device_key = "sink"`) or source outputs (`"source"`).
pub fn streams(json: &str, device_key: &str) -> Vec<Stream> {
    arr(json)
        .iter()
        .filter(|v| prop(v, super::MARK).is_empty())
        .map(|v| {
            let app = prop(v, "application.name");
            let media = prop(v, "media.name");
            let mut key = prop(v, "module-stream-restore.id");
            if key.is_empty() {
                // an app that talks to PipeWire itself: named the way the server names others
                let kind = if device_key == "sink" {
                    "sink-input"
                } else {
                    "source-output"
                };
                key = match (app.is_empty(), media.is_empty()) {
                    (false, _) => format!("{kind}-by-application-name:{app}"),
                    (true, false) => format!("{kind}-by-media-name:{media}"),
                    _ => key,
                };
            }
            Stream {
                index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
                app_name: if !app.is_empty() { app } else { media.clone() },
                media_name: media,
                icon: prop(v, "application.icon_name"),
                binary: prop(v, "application.process.binary"),
                device: v.get(device_key).and_then(Value::as_u64).unwrap_or(0) as u32,
                volume: volume(v),
                mute: v.get("mute").and_then(Value::as_bool).unwrap_or(false),
                corked: v.get("corked").and_then(Value::as_bool).unwrap_or(false),
                key,
                pid: prop(v, "application.process.id").parse().unwrap_or(0),
            }
        })
        .collect()
}

/// What the page offers of a card's profiles: those that work with what is plugged in, the one
/// in use whatever it says, the best first and "off" last.
fn offered(v: &Value, active: &str) -> Vec<Profile> {
    let mut all: Vec<(i64, Profile)> = v
        .get("profiles")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, p)| {
            name.as_str() == active || p.get("available").and_then(Value::as_bool).unwrap_or(true)
        })
        .map(|(name, p)| {
            let n = |k: &str| p.get(k).and_then(Value::as_i64).unwrap_or(0);
            let rank = if name == "off" { i64::MIN } else { n("priority") };
            let description = match s(p, "description") {
                d if d.is_empty() => name.clone(),
                d => d,
            };
            (
                rank,
                Profile {
                    name: name.clone(),
                    description,
                    sinks: n("sinks") as u32,
                    sources: n("sources") as u32,
                },
            )
        })
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    all.into_iter().map(|(_, p)| p).collect()
}

pub fn cards(json: &str) -> Vec<Card> {
    arr(json)
        .iter()
        .map(|v| Card {
            index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
            id: prop(v, "object.id"),
            description: match prop(v, "device.description") {
                d if d.is_empty() => s(v, "name"),
                d => d,
            },
            bus: bus(v, &s(v, "name"), ""),
            offered: offered(v, &s(v, "active_profile")),
            name: s(v, "name"),
            active_profile: s(v, "active_profile"),
            profiles: v
                .get("profiles")
                .and_then(Value::as_object)
                .map(|p| p.keys().cloned().collect())
                .unwrap_or_default(),
            bluez_address: prop(v, "api.bluez5.address"),
        })
        .collect()
}

/// (default sink, default source) from `pactl -f json info`.
pub fn defaults(json: &str) -> (String, String) {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let clean = |k: &str| {
        let n = s(&v, k);
        // pipewire-pulse says `@DEFAULT_SOURCE@` when there is none.
        if n.starts_with('@') { String::new() } else { n }
    };
    (clean("default_sink_name"), clean("default_source_name"))
}

/// (default sink, default source) the user picked, from `pw-metadata -n default 0`. They stay
/// picked while the device is unplugged, when [`defaults`] names a stand-in.
pub fn configured(text: &str) -> (String, String) {
    let find = |key: &str| {
        text.lines()
            .find(|l| l.contains(&format!("key:'{key}'")))
            .and_then(|l| l.split_once("value:'"))
            .and_then(|(_, r)| r.rsplit_once("' type:"))
            .and_then(|(json, _)| serde_json::from_str::<Value>(json).ok())
            .map(|v| s(&v, "name"))
            .unwrap_or_default()
    };
    (
        find("default.configured.audio.sink"),
        find("default.configured.audio.source"),
    )
}

/// How loud a slider or a key goes: 100 %, or 150 % where the user wants more.
pub fn ceiling(louder: bool) -> f64 {
    if louder { 1.5 } else { 1.0 }
}

/// `current` moved by `by` percent, within 0 and `max`. What is above `max` already (set by
/// something else) isn't pulled down by asking for more.
pub fn nudge(current: f64, by: i64, max: f64) -> f64 {
    let v = current + by as f64 / 100.0;
    let v = if by > 0 {
        v.min(max.max(current))
    } else {
        v.max(0.0)
    };
    (v * 100.0).round() / 100.0
}

/// One notch of the wheel on the bar: 1 % steps under 10 %, 2 % from there, up to `max`.
pub fn step(current: f64, up: bool, max: f64) -> f64 {
    let by = if current < 0.1 { 1 } else { 2 };
    nudge(current, if up { by } else { -by }, max)
}

/// The volume the volume keys and the wheel last asked for. The server's answer to one press
/// comes after the next ones, so those count from here and none is lost.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    sink: String,
    volume: f64,
    until: Option<Instant>,
}

impl Asked {
    /// How long after the last press the server's word counts again.
    const FOR: Duration = Duration::from_secs(1);

    pub fn ask(&mut self, sink: &Node, volume: f64, now: Instant) {
        *self = Asked {
            sink: sink.name.clone(),
            volume,
            until: Some(now + Self::FOR),
        };
    }

    fn holds(&self, sink: &Node, now: Instant) -> bool {
        self.sink == sink.name && self.until.is_some_and(|t| now < t)
    }

    /// The volume the next press counts from.
    pub fn from(&self, sink: &Node, now: Instant) -> f64 {
        if self.holds(sink, now) {
            self.volume
        } else {
            sink.volume
        }
    }

    /// Whether `sink` is as loud as it is because of the keys: that is no sudden jump, however
    /// many presses the server took at once.
    pub fn covers(&self, sink: &Node, now: Instant) -> bool {
        self.holds(sink, now) && sink.volume <= self.volume + 1e-6
    }
}

/// `Audio.qml`'s guard against sudden volume jumps (an app or a remote setting 100 %).
#[derive(Debug, Clone, Default)]
pub struct Protection {
    last: Option<f64>,
}

impl Protection {
    /// A volume the guard takes as given (at start).
    pub fn seen(&mut self, v: Option<f64>) {
        self.last = v;
    }

    /// The default sink's volume is now `v`: what to put it back to, and why.
    pub fn check(&mut self, v: f64, c: &AudioProtection) -> Option<(f64, &'static str)> {
        let Some(last) = self.last else {
            self.last = Some(v);
            return None;
        };
        if !c.enable || (v - last).abs() < 1e-6 {
            self.last = Some(v);
            return None;
        }
        let max_increase = c.max_allowed_increase / 100.0;
        let max = c.max_allowed / 100.0;
        let out = if v - last > max_increase + 1e-6 {
            Some((last, "Illegal increment"))
        } else if v > max + 1e-6 || v > super::HARD_MAX {
            Some((last.min(max), "Exceeded max allowed"))
        } else {
            None
        };
        self.last = Some(out.map(|(v, _)| v).unwrap_or(v));
        out
    }
}
