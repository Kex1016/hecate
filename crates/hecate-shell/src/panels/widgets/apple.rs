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

#[cfg(test)]
mod tests;
