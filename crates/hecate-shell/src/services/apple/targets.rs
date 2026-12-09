//! The Apple services' old IPC targets (`AirPods.qml`, `Drive.qml`, `Cider.qml`), as a panel
//! with no surfaces: `airpods status|noise`, `icloudDrive mount|unmount|status` and
//! `cider addToLibrary|status`. `status` answers the QML functions' JSON, key for key.
//!
//! It holds each service while that service is switched on in the config, so `status` reads
//! what the service knows now; with it off, `status` is the service's resting state. It also
//! keeps the calendar service (`calendars.rs`) running, as the QML shell always did.

use iced::{Element, Task};
use serde_json::{Value, json};

use super::{AirPods, Cider, Drive, airpods, cider, drive};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::Checked;
use crate::services::Handle;

#[derive(Debug, Clone)]
pub enum Message {}

#[derive(Default)]
pub struct AppleTargets {
    on: bool,
    airpods: Option<Handle<AirPods>>,
    drive: Option<Handle<Drive>>,
    cider: Option<Handle<Cider>>,
    /// Always on, as the QML shell started it: the countdown widget, the settings page, the
    /// launcher's contacts and the Claude cards read what it writes.
    calendars: Option<Handle<super::Calendars>>,
}

fn hold<S: crate::services::Service>(slot: &mut Option<Handle<S>>, want: bool)
where
    S::Command: Send,
{
    if !want {
        *slot = None;
    } else if slot.is_none() {
        *slot = Some(Handle::get());
    }
}

impl AppleTargets {
    fn hold(&mut self, ctx: &Ctx) {
        let a = &ctx.config.apple;
        hold(&mut self.airpods, self.on && a.airpods.enable);
        hold(&mut self.drive, self.on && a.drive.enable);
        hold(&mut self.cider, self.on && a.cider.enable);
        hold(&mut self.calendars, self.on);
    }
}

/// `AirPods.qml`'s `status()`.
pub fn airpods_status(s: &airpods::State) -> Value {
    json!({
        "connected": s.connected,
        "left": s.left,
        "right": s.right,
        "case": s.case_level,
        "headset": s.headset,
        "leftState": s.left_state,
        "rightState": s.right_state,
        "noise": s.noise_mode,
    })
}

/// `Drive.qml`'s `status()`.
pub fn drive_status(s: &drive::State) -> Value {
    json!({
        "status": s.status,
        "message": s.message,
        "mounted": s.mounted,
        "configured": s.configured,
        "uploading": s.uploading,
        "quota": s.quota.map(|(used, total)| json!({ "used": used, "total": total })),
    })
}

/// `Cider.qml`'s `status()`.
pub fn cider_status(s: &cider::State, now_ms: i64) -> Value {
    let line = s.line_at(s.line_index(s.current_position(now_ms)));
    json!({
        "open": s.open,
        "status": s.status,
        "track": s.track.as_ref().map(|t| json!({
            "id": t.id,
            "kind": t.kind,
            "name": t.name,
            "artist": t.artist,
            "album": t.album,
            "durationMs": t.duration_ms,
            "inLibrary": t.in_library,
            "inFavorites": t.in_favorites,
            "hasLyrics": t.has_lyrics,
            "synced": t.synced,
        })),
        "lyrics": s.lyrics_status,
        "line": line,
        "upNext": s.up_next.len(),
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn state<S: crate::services::Service>(h: &Option<Handle<S>>) -> std::sync::Arc<S::State>
where
    S::Command: Send,
{
    h.as_ref().map_or_else(Default::default, Handle::state)
}

impl Panel for AppleTargets {
    type Message = Message;

    fn name(&self) -> &'static str {
        "apple"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                self.on = *on;
                self.hold(ctx);
            }
            Event::Config => self.hold(ctx),
            _ => {}
        }
        Task::none()
    }

    fn targets(&self) -> &'static [&'static str] {
        &["airpods", "cider", "icloudDrive"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        match (call.target(), call.function()) {
            ("airpods", "status") => Answer::value(airpods_status(&state(&self.airpods))),
            ("airpods", "noise") => {
                if let Some(h) = &self.airpods {
                    h.send(airpods::Command::SetNoise(call.str_arg(0).to_owned()));
                }
                Answer::ok(Task::none())
            }
            ("icloudDrive", "status") => Answer::value(drive_status(&state(&self.drive))),
            ("icloudDrive", "mount") => {
                if let Some(h) = &self.drive {
                    h.send(drive::Command::Mount);
                }
                Answer::ok(Task::none())
            }
            ("icloudDrive", "unmount") => {
                if let Some(h) = &self.drive {
                    h.send(drive::Command::Unmount);
                }
                Answer::ok(Task::none())
            }
            ("cider", "status") => Answer::value(cider_status(&state(&self.cider), now_ms())),
            ("cider", "addToLibrary") => {
                if let Some(h) = &self.cider {
                    h.send(cider::Command::AddToLibrary);
                }
                Answer::ok(Task::none())
            }
            _ => Answer::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_have_the_qml_keys() {
        let keys = |v: &Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(&airpods_status(&airpods::State::default())),
            [
                "case",
                "connected",
                "headset",
                "left",
                "leftState",
                "noise",
                "right",
                "rightState"
            ]
        );
        let d = drive::State {
            quota: Some((1, 2)),
            ..drive::State::default()
        };
        let v = drive_status(&d);
        assert_eq!(
            keys(&v),
            ["configured", "message", "mounted", "quota", "status", "uploading"]
        );
        assert_eq!(v["quota"], json!({ "used": 1, "total": 2 }));
        assert_eq!(drive_status(&drive::State::default())["quota"], Value::Null);
        let c = cider::State {
            track: Some(cider::Track {
                id: "1".into(),
                name: "Song".into(),
                ..cider::Track::default()
            }),
            lyrics_status: "ok".into(),
            lines: vec![cider::Line {
                time: 0.,
                text: "la".into(),
            }],
            ..cider::State::default()
        };
        let v = cider_status(&c, 0);
        assert_eq!(keys(&v), ["line", "lyrics", "open", "status", "track", "upNext"]);
        assert_eq!(v["line"], "la");
        assert_eq!(v["track"]["name"], "Song");
        // the QML track's keys (R5 #12)
        assert_eq!(
            keys(&v["track"]),
            [
                "album",
                "artist",
                "durationMs",
                "hasLyrics",
                "id",
                "inFavorites",
                "inLibrary",
                "kind",
                "name",
                "synced"
            ]
        );
        assert_eq!(cider_status(&cider::State::default(), 0)["track"], Value::Null);
    }
}
