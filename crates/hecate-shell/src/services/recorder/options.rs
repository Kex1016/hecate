//! Settings › recording as Memento's options, and the record key's rule. Pure, so the tests
//! need no recorder.

use std::path::PathBuf;

use hecate_memento_model::{
    self as model, Codec, Container, Mode, Options, Quality, REPLAY_MAX, REPLAY_MIN, Target,
};

use crate::config::schema::ScreenRecord;

/// What to record and the sound choices that differ from Settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub target: Target,
    /// What the bar and Lens call it ("DP-1", "a region of DP-1", "kitty").
    pub label: String,
    pub system_audio: Option<bool>,
    pub microphone: Option<bool>,
}

impl Request {
    pub fn output(name: &str) -> Request {
        Request {
            target: Target::Output(name.to_owned()),
            label: name.to_owned(),
            system_audio: None,
            microphone: None,
        }
    }
}

/// The replay buffer's length, clamped to 5 s .. 10 min.
pub fn replay_seconds(cfg: &ScreenRecord) -> u32 {
    cfg.replay.seconds.clamp(REPLAY_MIN as i64, REPLAY_MAX as i64) as u32
}

pub fn recordings_dir(cfg: &ScreenRecord) -> PathBuf {
    model::folder(&cfg.save_path, model::default_recordings_dir)
}

pub fn clips_dir(cfg: &ScreenRecord) -> PathBuf {
    model::folder(&cfg.clips_path, model::default_clips_dir)
}

/// Memento's options for a recording or the replay buffer, from Settings.
pub fn options(cfg: &ScreenRecord, mode: Mode, request: &Request) -> Options {
    let dir = match mode {
        Mode::Record => recordings_dir(cfg),
        Mode::Replay { .. } => clips_dir(cfg),
    };
    let mut o = Options::new(mode, request.target.clone(), dir);
    o.codec = Codec::from_id(&cfg.codec).unwrap_or_default();
    o.container = Container::from_id(&cfg.container).unwrap_or_default();
    o.quality = Quality::from_id(&cfg.quality).unwrap_or_default();
    o.fps = cfg.frame_rate.clamp(1, 240) as u32;
    o.cursor = cfg.pointer;
    o.system_audio = request.system_audio.unwrap_or(cfg.system_audio);
    o.microphone = request.microphone.unwrap_or(cfg.microphone);
    o
}

/// What the record key (the region tool's bind, the pad chord View+Menu+LB, the pad menu's
/// "record a clip") does now (boards CaptureMarks and Lens).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A recording runs: stop it.
    Stop,
    /// The replay buffer is armed: save the last moments as a clip.
    SaveClip,
    /// Nothing runs: start one.
    Start,
}

pub fn record_key(recording: bool, replay_armed: bool) -> Key {
    if recording {
        Key::Stop
    } else if replay_armed {
        Key::SaveClip
    } else {
        Key::Start
    }
}

/// The memory the replay buffer will take at Settings' length, codec and quality, for a
/// `width`×`height` screen (Settings shows it before the buffer is turned on).
pub fn replay_estimate(cfg: &ScreenRecord, width: u32, height: u32) -> u64 {
    let o = options(cfg, Mode::Replay { seconds: 0 }, &Request::output(""));
    model::replay_bytes(
        o.codec,
        o.quality,
        o.container,
        width,
        height,
        o.fps,
        o.audio_tracks(),
        replay_seconds(cfg),
    )
}
