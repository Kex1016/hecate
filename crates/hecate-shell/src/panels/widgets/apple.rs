//! The Apple desktop widgets: AirPods, iCloud Drive, lyrics and up next
//! (`widgets/free/Apple*Free.qml`, `widgets/Apple*Widget.qml`). What they run on is
//! `services/apple`. Not ported: the Claude-proposed queue the launcher's cards fill in
//! (`appleCards` is QML) and `ApplePhotosWidget` (photos are QML).

use std::sync::Arc;

use iced::Task;

use super::time::Ms;
use crate::services::Handle;
use crate::services::apple::{AirPods, Cider, Drive, airpods, cider, drive};

/// A song with no lyrics hides its widget after this long.
pub const GONE_MS: Ms = 8_000;

#[derive(Default)]
pub struct State {
    pub airpods: Option<Arc<airpods::State>>,
    pub drive: Option<Arc<drive::State>>,
    pub cider: Option<Arc<cider::State>>,
    /// Which of the three syncing cells is lit, then which of the instrumental's.
    pub step: usize,
    /// The lyrics widget hid itself (no lyrics for this song).
    pub gone: bool,
    /// Since when the lyrics have been missing, 0 for not.
    pub none_since: Ms,
    track: String,
}

#[derive(Debug, Clone)]
pub enum Msg {
    AirPods(Arc<airpods::State>),
    Drive(Arc<drive::State>),
    Cider(Arc<cider::State>),
    Noise(String),
    OpenPods,
    TakeOver,
    DriveSignIn,
    DriveMount,
    DriveOpen,
    ToggleShuffle,
    AddToLibrary,
    Step,
    Tick,
}

impl State {
    pub fn update(&mut self, msg: Msg, now: Ms) -> Task<Msg> {
        match msg {
            Msg::AirPods(s) => self.airpods = Some(s),
            Msg::Drive(s) => self.drive = Some(s),
            Msg::Cider(s) => {
                let id = s.track.as_ref().map(|t| t.id.clone()).unwrap_or_default();
                let problem = !s.open || s.status == "off" || s.status == "token";
                if id != self.track || problem {
                    self.gone = false;
                    self.none_since = 0;
                    self.track = id;
                }
                self.cider = Some(s);
            }
            Msg::Noise(id) => Handle::<AirPods>::get().send(airpods::Command::SetNoise(id)),
            Msg::OpenPods => Handle::<AirPods>::get().send(airpods::Command::OpenApp),
            Msg::TakeOver => Handle::<AirPods>::get().send(airpods::Command::TakeOver),
            Msg::DriveSignIn => Handle::<Drive>::get().send(drive::Command::SignIn),
            Msg::DriveMount => Handle::<Drive>::get().send(drive::Command::Mount),
            Msg::DriveOpen => Handle::<Drive>::get().send(drive::Command::Open),
            Msg::ToggleShuffle => Handle::<Cider>::get().send(cider::Command::ToggleShuffle),
            Msg::AddToLibrary => Handle::<Cider>::get().send(cider::Command::AddToLibrary),
            Msg::Step => self.step = (self.step + 1) % 3,
            Msg::Tick => {
                self.step = (self.step + 1) % 3;
                // lyrics: hide once a song has been without them for a while
                let none = self.lyrics_missing();
                if !none {
                    self.none_since = 0;
                } else if self.none_since == 0 {
                    self.none_since = now;
                } else if now - self.none_since >= GONE_MS {
                    self.gone = true;
                }
            }
        }
        Task::none()
    }

    /// Connected and answering, but no lyrics for what plays.
    pub fn lyrics_missing(&self) -> bool {
        let Some(c) = &self.cider else { return false };
        let problem = !c.open || c.status == "off" || c.status == "token";
        !problem && c.lyrics_status == "none"
    }
}

/// What the lyrics widget draws that moves with the song: the line, how many characters of it
/// are sung, and the whole second (the clock, the countdown). It changes when the picture does.
pub fn look(c: &cider::State, now_ms: i64) -> (i32, usize, i64) {
    let pos = c.current_position(now_ms);
    let idx = c.line_index(pos);
    let sung = usize::try_from(idx)
        .ok()
        .and_then(|i| c.lines.get(i).map(|l| (i, l)))
        .map_or(0, |(i, l)| {
            let end = c.lines.get(i + 1).map_or(f64::INFINITY, |n| n.time);
            let span = end - l.time;
            if span > 0. && span.is_finite() {
                let frac = ((pos - l.time) / span).clamp(0., 1.);
                (frac * l.text.chars().count() as f64).floor() as usize
            } else {
                0
            }
        });
    (idx, sung, pos.floor() as i64)
}

/// A song's timing, as the stream below is keyed on it: it starts over when any of it changes.
#[derive(Clone)]
pub struct Timing(pub Arc<cider::State>);

impl std::hash::Hash for Timing {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        let c = &self.0;
        c.track.as_ref().map(|t| &t.id).hash(h);
        c.position_at.hash(h);
        c.position.to_bits().hash(h);
        c.playing.hash(h);
        c.lyrics_status.hash(h);
        c.lines.len().hash(h);
    }
}

/// A tick whenever [`look`] changes, and nothing while it holds (paused, or between lines of a
/// long one): every message redraws the desk.
pub fn timing_ticks(t: &Timing) -> impl futures::Stream<Item = ()> + use<> {
    let c = t.0.clone();
    iced::stream::channel(1, async move |mut out: futures::channel::mpsc::Sender<()>| {
        use futures::SinkExt;
        let mut last = None;
        loop {
            let now = look(&c, super::time::now_ms());
            if last != Some(now) {
                last = Some(now);
                if out.send(()).await.is_err() {
                    return;
                }
            }
            let wait = if c.playing { 80 } else { 1000 };
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        }
    })
}

#[cfg(test)]
mod tests;
