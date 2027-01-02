//! Who is using the microphone or the camera now, for the marks in the bar, on the lock screen
//! and in Settings › privacy.
//!
//! Two sources, because either alone misses programs: PipeWire's graph ([`graph`], followed by
//! [`pipewire`]), and the programs that open a device past PipeWire ([`devices`]). Both sleep
//! until something changes. Everything found is listed; what is left out is named in
//! [`graph`] and [`devices`], with the reason.
//!
//! The shell can't switch this off: a mark that can be turned off proves nothing.

pub mod devices;
pub mod graph;
pub mod names;
pub mod pipewire;

use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use iced::{Element, Task};
use tokio::sync::mpsc;

use crate::config::schema::section;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::services::audio::{self, Audio};
use crate::services::hub::{Backoff, Handle, Io, Service, Status};
use devices::Holder;
use graph::Stream;
pub use names::Process;

section! {
    /// The microphone and camera marks (`captureDots`). Nothing to set: they can't be hidden.
    pub struct Config {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sense {
    Camera,
    Microphone,
}

/// One program using one sense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub sense: Sense,
    /// Never blank.
    pub app: String,
    /// "Shure MV7", or several with commas.
    pub device: String,
    /// It listens and hears nothing. Always false for a camera.
    pub muted: bool,
    /// Since when, Unix seconds.
    pub since: u64,
    /// The microphones to mute, by PipeWire's name for them.
    pub sources: Vec<String>,
    /// Those of them that are muted now.
    pub silenced: Vec<String>,
    /// Its streams in PipeWire, by serial.
    pub streams: Vec<u32>,
    /// Its processes that hold the device themselves. Only the program can let go of it.
    pub holders: Vec<Process>,
}

/// The one button a use has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum End {
    /// Silence these microphones, for every program.
    Mute(Vec<String>),
    /// End these streams.
    Stop(Vec<u32>),
    /// Ask the program to quit: nothing less ends it.
    Quit(Vec<Process>),
}

impl Use {
    pub fn end(&self) -> Option<End> {
        if !self.holders.is_empty() {
            return Some(End::Quit(self.holders.clone()));
        }
        match self.sense {
            Sense::Microphone => {
                (!self.muted && !self.sources.is_empty()).then(|| End::Mute(self.sources.clone()))
            }
            Sense::Camera => (!self.streams.is_empty()).then(|| End::Stop(self.streams.clone())),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// PipeWire's side. Devices held past it are listed either way.
    pub status: Status,
    /// The longest running first.
    pub uses: Vec<Use>,
}

impl State {
    /// The microphones a program hears now, for one "mute" that covers them all.
    pub fn live_sources(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .uses
            .iter()
            .filter(|u| u.sense == Sense::Microphone && !u.muted)
            .flat_map(|u| u.sources.clone())
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    End(End),
    /// Let these microphones hear again.
    Unmute(Vec<String>),
}

pub struct Privacy;

impl Service for Privacy {
    const NAME: &'static str = "privacy";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let (holders_tx, mut holders_rx) = mpsc::unbounded_channel();
        let watching = async {
            let mut backoff = Backoff::default();
            loop {
                backoff.started();
                // inotify can run out for a while (128 per user)
                if let Err(e) = devices::follow(devices::Roots::default(), holders_tx.clone()).await {
                    tracing::warn!("privacy: devices opened directly are not seen: {e}");
                }
                backoff.wait().await;
            }
        };
        tokio::pin!(watching);
        // Muted or not, as the sound settings say it.
        let sound = Handle::<Audio>::get();
        let mut sounds = Box::pin(sound.changes());

        let mut found = Found::default();
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            let mut follower = match pipewire::Follower::start() {
                Ok(f) => Some(f),
                Err(e) => {
                    tracing::warn!("privacy: {e}");
                    None
                }
            };
            // connected until the thread ends
            while let Some(f) = &mut follower {
                tokio::select! {
                    streams = f.streams.recv() => match streams {
                        Some(s) => {
                            found.streams = s;
                            io.state.modify(|s| s.status = Status::Ready);
                        }
                        None => follower = None,
                    },
                    Some(h) = holders_rx.recv() => found.holders = h,
                    Some(_) = sounds.next() => {}
                    Some(c) = io.commands.recv() => act(c, &sound, Some(&*f)),
                    _ = &mut watching => {}
                }
                found.publish(&io, &sound.state());
            }
            found.streams.clear();
            io.state
                .modify(|s| s.status = Status::Unavailable("PipeWire is not running".into()));
            found.publish(&io, &sound.state());
            let pause = backoff.wait();
            tokio::pin!(pause);
            loop {
                tokio::select! {
                    _ = &mut pause => break,
                    Some(h) = holders_rx.recv() => found.holders = h,
                    Some(c) = io.commands.recv() => act(c, &sound, None),
                    _ = &mut watching => {}
                }
                found.publish(&io, &sound.state());
            }
        }
    }
}

fn act(command: Command, sound: &Handle<Audio>, follower: Option<&pipewire::Follower>) {
    let mute = |sources: Vec<String>, on: bool| {
        for s in sources {
            sound.send(audio::Command::SetMute(audio::Target::Source(s), Some(on)));
        }
    };
    match command {
        Command::End(End::Mute(sources)) => mute(sources, true),
        Command::Unmute(sources) => mute(sources, false),
        Command::End(End::Stop(streams)) => {
            for s in streams {
                if let Some(f) = follower {
                    f.end_stream(s);
                }
            }
        }
        Command::End(End::Quit(processes)) => {
            for p in processes {
                if let Err(e) = quit(p) {
                    tracing::warn!("privacy: ending process {}: {e}", p.pid);
                }
            }
        }
    }
}

/// Ask a process to quit, if it is still the one that was listed.
fn quit(p: Process) -> std::io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: a plain system call; the result is checked before it is used as a descriptor.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, p.pid, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a new descriptor nobody else has.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    // The descriptor holds on to one process, so the check stays true for the signal.
    if names::Proc::default().process(p.pid) != Some(p) {
        return Ok(());
    }
    // SAFETY: a valid pidfd, no siginfo.
    let r = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGTERM,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// What one entry of [`Found`] is, for remembering since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Entry {
    Stream(u32, u32),
    Holder(Sense, Process),
}

#[derive(Default)]
struct Found {
    streams: Vec<Stream>,
    holders: Vec<Holder>,
    since: HashMap<Entry, u64>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

impl Found {
    fn publish(&mut self, io: &Io<Privacy>, sound: &audio::State) {
        let uses = self.uses(sound, now());
        io.state.modify(|s| s.uses = uses);
    }

    fn uses(&mut self, sound: &audio::State, now: u64) -> Vec<Use> {
        let mut since = HashMap::new();
        let mut out: Vec<Use> = Vec::new();
        let mut one = |entry: Entry, mut u: Use| {
            u.since = self.since.get(&entry).copied().unwrap_or(now);
            since.insert(entry, u.since);
            // a program is one row a sense, however many streams it opens
            let Some(same) = out.iter_mut().find(|o| o.sense == u.sense && o.app == u.app) else {
                out.push(u);
                return;
            };
            if !same.device.split(", ").any(|d| d == u.device) {
                same.device = format!("{}, {}", same.device, u.device);
            }
            same.muted &= u.muted;
            same.since = same.since.min(u.since);
            for (have, more) in [(&mut same.sources, u.sources), (&mut same.silenced, u.silenced)] {
                for s in more {
                    if !have.contains(&s) {
                        have.push(s);
                    }
                }
            }
            same.streams.extend(u.streams);
            same.holders.extend(u.holders);
        };
        for s in &self.streams {
            let mut sources = s.behind.clone();
            if sources.is_empty() {
                sources.push(s.source.clone());
            }
            one(
                Entry::Stream(s.node, s.serial),
                Use {
                    sense: s.sense,
                    app: s.app.clone(),
                    device: s.device.clone(),
                    muted: s.sense == Sense::Microphone && muted(s, sound),
                    since: 0,
                    silenced: if s.sense == Sense::Microphone {
                        silenced(s, sound)
                    } else {
                        vec![]
                    },
                    sources: if s.sense == Sense::Microphone {
                        sources
                    } else {
                        vec![]
                    },
                    streams: vec![s.serial],
                    holders: vec![],
                },
            );
        }
        for h in &self.holders {
            one(
                Entry::Holder(h.sense, h.process),
                Use {
                    sense: h.sense,
                    app: h.app.clone(),
                    device: h.device.clone(),
                    muted: false,
                    since: 0,
                    sources: vec![],
                    silenced: vec![],
                    streams: vec![],
                    holders: vec![h.process],
                },
            );
        }
        self.since = since;
        out.sort_by(|a, b| (a.since, &a.app, a.sense).cmp(&(b.since, &b.app, b.sense)));
        out
    }
}

/// Whether a stream hears nothing: it is muted, or what it listens to is, or every microphone
/// behind that. Not known is not muted.
fn muted(s: &Stream, sound: &audio::State) -> bool {
    sound.source_outputs.iter().any(|o| o.index == s.serial && o.mute)
        || is_muted(&s.source, sound)
        || (!s.behind.is_empty() && s.behind.iter().all(|b| is_muted(b, sound)))
}

fn is_muted(source: &str, sound: &audio::State) -> bool {
    sound.sources.iter().any(|n| n.name == source && n.mute)
}

/// The muted ones among what a stream listens to and the microphones behind that.
fn silenced(s: &Stream, sound: &audio::State) -> Vec<String> {
    let behind = s.behind.iter().filter(|b| **b != s.source);
    std::iter::once(&s.source)
        .chain(behind)
        .filter(|n| is_muted(n, sound))
        .cloned()
        .collect()
}

/// Holds the service while switched on, so it runs whether or not anything shows it.
#[derive(Default)]
pub struct Target(Option<Handle<Privacy>>);

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "privacy"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.0 = on.then(Handle::get);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
