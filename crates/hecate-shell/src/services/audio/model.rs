//! `pactl -f json` output, and the volume rules.

use serde_json::Value;

use crate::config::schema::AudioProtection;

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
    /// The sink or source it plays to / records from.
    pub device: u32,
    pub volume: f64,
    pub mute: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    pub index: u32,
    pub name: String,
    pub active_profile: String,
    pub profiles: Vec<String>,
    pub bluez_address: String,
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
            Node {
                index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
                name: s(v, "name"),
                description: if !nick.is_empty() {
                    nick
                } else {
                    s(v, "description")
                },
                volume: volume(v),
                mute: v.get("mute").and_then(Value::as_bool).unwrap_or(false),
                bluez_address: prop(v, "api.bluez5.address"),
                icon: prop(v, "device.icon_name"),
                state: s(v, "state"),
            }
        })
        .collect()
}

/// Sink inputs (`device_key = "sink"`) or source outputs (`"source"`).
pub fn streams(json: &str, device_key: &str) -> Vec<Stream> {
    arr(json)
        .iter()
        .map(|v| {
            let app = prop(v, "application.name");
            let media = prop(v, "media.name");
            Stream {
                index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
                app_name: if !app.is_empty() { app } else { media.clone() },
                media_name: media,
                icon: prop(v, "application.icon_name"),
                binary: prop(v, "application.process.binary"),
                device: v.get(device_key).and_then(Value::as_u64).unwrap_or(0) as u32,
                volume: volume(v),
                mute: v.get("mute").and_then(Value::as_bool).unwrap_or(false),
            }
        })
        .collect()
}

pub fn cards(json: &str) -> Vec<Card> {
    arr(json)
        .iter()
        .map(|v| Card {
            index: v.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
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

/// One volume key press: 1 % steps under 10 %, 2 % from there, capped at 100 %.
pub fn step(current: f64, up: bool) -> f64 {
    let step = if current < 0.1 { 0.01 } else { 0.02 };
    let v = if up {
        (current + step).min(1.0)
    } else {
        (current - step).max(0.0)
    };
    (v * 100.0).round() / 100.0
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
