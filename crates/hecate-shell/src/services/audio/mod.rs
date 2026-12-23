//! Audio, through PipeWire's PulseAudio server and `pactl` (the plan's "wireplumber's CLI to
//! start with"), replacing Quickshell's `Pipewire` and `services/Audio.qml`: outputs, inputs,
//! app streams, the defaults, volume and mute, the volume protection, and waking a Bluetooth
//! output whose card profile went off.
//!
//! One `pactl subscribe` runs for the service's life; each event re-reads only the list it is
//! about (`pactl -f json list sinks`, ...), coalesced over 30 ms. Nothing polls. Volumes are
//! 0..1 (1 = 100 %), up to [`HARD_MAX`].

pub mod model;

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as Process;

pub use model::{Card, Node, Stream};

use super::hub::{Backoff, Io, Service, Status};

/// "People keep joking about setting volume to 5172% so..." (Audio.qml).
pub const HARD_MAX: f64 = 2.0;

/// The property on every stream the shell itself makes, which tells them from an app's.
pub const MARK: &str = "hecate.shell";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// Output devices.
    pub sinks: Vec<Node>,
    /// Input devices (monitors left out).
    pub sources: Vec<Node>,
    /// Apps playing.
    pub sink_inputs: Vec<Stream>,
    /// Apps recording.
    pub source_outputs: Vec<Stream>,
    pub cards: Vec<Card>,
    pub default_sink: String,
    pub default_source: String,
    /// A Bluetooth address whose sink becomes the default when it appears (after a wake).
    pub pending_default: Option<String>,
    /// The protection put the volume back; the reason, for an OSD or toast. Counts up so
    /// the same reason twice is still a change.
    pub protection: Option<(u64, String)>,
}

impl State {
    pub fn sink(&self) -> Option<&Node> {
        self.sinks.iter().find(|n| n.name == self.default_sink)
    }

    pub fn source(&self) -> Option<&Node> {
        self.sources.iter().find(|n| n.name == self.default_source)
    }

    /// The default output's volume (`Audio.value`).
    pub fn value(&self) -> f64 {
        self.sink().map(|n| n.volume).unwrap_or(0.0)
    }

    /// Whether some sink belongs to this Bluetooth address (`Audio.hasSink`).
    pub fn has_sink_for(&self, address: &str) -> bool {
        self.sinks
            .iter()
            .any(|n| n.bluez_address.eq_ignore_ascii_case(address))
    }
}

/// What a volume command acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    DefaultSink,
    DefaultSource,
    Sink(String),
    Source(String),
    SinkInput(u32),
    SourceOutput(u32),
}

#[derive(Debug, Clone)]
pub enum Command {
    SetVolume(Target, f64),
    /// `None` toggles.
    SetMute(Target, Option<bool>),
    /// The volume keys: 1 % steps under 10 %, 2 % above, capped at 100 %.
    Increment,
    Decrement,
    SetDefaultSink(String),
    SetDefaultSource(String),
    /// Move an app's stream to another output.
    MoveSinkInput(u32, String),
    /// Turn a Bluetooth card's A2DP profile back on and make its sink the default once it
    /// shows up (`Audio.wakeOutput`).
    WakeOutput {
        address: String,
    },
    /// Put a card on one of its profiles (Ley's A2DP / HFP pick for a Bluetooth headset).
    SetCardProfile {
        card: String,
        profile: String,
    },
}

pub struct Audio;

impl Service for Audio {
    const NAME: &'static str = "audio";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = follow(&mut io).await {
                tracing::warn!("audio: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e));
            }
            backoff.wait().await;
        }
    }
}

/// `pactl`, from `$PATH`.
fn pactl() -> Process {
    let mut p = Process::new("pactl");
    p.env("LC_ALL", "C").stdin(Stdio::null()).kill_on_drop(true);
    p
}

async fn output(args: &[&str]) -> Result<String, String> {
    let out = pactl()
        .args(args)
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("pactl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn run(args: &[&str]) -> Result<(), String> {
    output(args).await.map(|_| ())
}

/// Which lists an event touches.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Dirty {
    pub sinks: bool,
    pub sources: bool,
    pub sink_inputs: bool,
    pub source_outputs: bool,
    pub cards: bool,
    pub server: bool,
}

impl Dirty {
    pub fn all() -> Dirty {
        Dirty {
            sinks: true,
            sources: true,
            sink_inputs: true,
            source_outputs: true,
            cards: true,
            server: true,
        }
    }

    pub fn any(&self) -> bool {
        *self != Dirty::default()
    }

    /// One `pactl subscribe` line (`Event 'change' on sink #53`).
    pub fn add(&mut self, line: &str) {
        let Some(on) = line.split(" on ").nth(1) else {
            return;
        };
        let kind = on.split(" #").next().unwrap_or(on).trim();
        match kind {
            "sink" => self.sinks = true,
            "source" => self.sources = true,
            "sink-input" => self.sink_inputs = true,
            "source-output" => self.source_outputs = true,
            "card" => self.cards = true,
            // The default sink or source changed.
            "server" => self.server = true,
            _ => {}
        }
    }
}

async fn refresh(io: &Io<Audio>, dirty: Dirty) -> Result<(), String> {
    let list = |what: &'static str| async move { output(&["-f", "json", "list", what]).await };
    let mut next = (*io.state.get()).clone();
    if dirty.sinks {
        next.sinks = model::nodes(&list("sinks").await?, false);
    }
    if dirty.sources {
        next.sources = model::nodes(&list("sources").await?, true);
    }
    if dirty.sink_inputs {
        next.sink_inputs = model::streams(&list("sink-inputs").await?, "sink");
    }
    if dirty.source_outputs {
        next.source_outputs = model::streams(&list("source-outputs").await?, "source");
    }
    if dirty.cards {
        next.cards = model::cards(&list("cards").await?);
    }
    if dirty.server {
        let (sink, source) = model::defaults(&output(&["-f", "json", "info"]).await?);
        next.default_sink = sink;
        next.default_source = source;
    }
    next.status = Status::Ready;
    io.state.set(next);
    Ok(())
}

async fn follow(io: &mut Io<Audio>) -> Result<(), String> {
    let mut sub = pactl()
        .arg("subscribe")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pactl: {e}"))?;
    let stdout = sub.stdout.take().ok_or("pactl: no stdout")?;
    let mut lines = BufReader::new(stdout).lines();
    refresh(io, Dirty::all()).await?;
    let mut guard = model::Protection::default();
    guard.seen(io.state.get().sink().map(|n| n.volume));
    let mut serial = 0u64;

    loop {
        let mut dirty = Dirty::default();
        tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(l)) => dirty.add(&l),
                    Ok(None) => return Err("pactl subscribe ended (no audio server?)".into()),
                    Err(e) => return Err(e.to_string()),
                }
                // Coalesce the burst one change makes.
                while let Ok(Ok(Some(l))) = tokio::time::timeout(Duration::from_millis(30), lines.next_line()).await {
                    dirty.add(&l);
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                if let Err(e) = command_(io, command).await {
                    tracing::debug!("audio: {e}");
                }
                continue;
            }
        }
        if !dirty.any() {
            continue;
        }
        refresh(io, dirty).await?;
        let state = io.state.get();

        // The protection (Audio.qml's sudden-volume guard).
        let protection = io.config.borrow().audio.protection.clone();
        let sink = state.sink().cloned();
        if dirty.server {
            // A new default sink: start over from its volume.
            guard = model::Protection::default();
        }
        if let Some(sink) = &sink
            && let Some((volume, reason)) = guard.check(sink.volume, &protection)
        {
            serial += 1;
            io.state
                .modify(|s| s.protection = Some((serial, reason.to_owned())));
            let pct = format!("{}%", (volume * 100.0).round() as i64);
            if let Err(e) = run(&["set-sink-volume", &sink.name, &pct]).await {
                tracing::debug!("audio: protection: {e}");
            }
        }

        // A woken Bluetooth output becomes the default as soon as it shows up.
        if let Some(address) = state.pending_default.clone()
            && let Some(node) = state
                .sinks
                .iter()
                .find(|n| n.bluez_address.eq_ignore_ascii_case(&address))
        {
            let name = node.name.clone();
            io.state.modify(|s| s.pending_default = None);
            if let Err(e) = run(&["set-default-sink", &name]).await {
                tracing::debug!("audio: {e}");
            }
        }
    }
}

fn percent(v: f64) -> String {
    format!("{}%", (v.clamp(0.0, HARD_MAX) * 100.0).round() as i64)
}

async fn command_(io: &Io<Audio>, command: Command) -> Result<(), String> {
    let state = io.state.get();
    let target = |t: &Target| -> Option<(&'static str, String)> {
        Some(match t {
            Target::DefaultSink => ("sink", state.sink()?.name.clone()),
            Target::DefaultSource => ("source", state.source()?.name.clone()),
            Target::Sink(n) => ("sink", n.clone()),
            Target::Source(n) => ("source", n.clone()),
            Target::SinkInput(i) => ("sink-input", i.to_string()),
            Target::SourceOutput(i) => ("source-output", i.to_string()),
        })
    };
    match command {
        Command::SetVolume(t, v) => {
            if let Some((kind, id)) = target(&t) {
                run(&[&format!("set-{kind}-volume"), &id, &percent(v)]).await?;
            }
        }
        Command::SetMute(t, on) => {
            if let Some((kind, id)) = target(&t) {
                let v = match on {
                    Some(true) => "1",
                    Some(false) => "0",
                    None => "toggle",
                };
                run(&[&format!("set-{kind}-mute"), &id, v]).await?;
            }
        }
        Command::Increment | Command::Decrement => {
            if let Some(sink) = state.sink() {
                let up = matches!(command, Command::Increment);
                let v = model::step(sink.volume, up);
                run(&["set-sink-volume", &sink.name, &percent(v)]).await?;
            }
        }
        Command::SetDefaultSink(n) => run(&["set-default-sink", &n]).await?,
        Command::SetDefaultSource(n) => run(&["set-default-source", &n]).await?,
        Command::MoveSinkInput(i, sink) => run(&["move-sink-input", &i.to_string(), &sink]).await?,
        Command::SetCardProfile { card, profile } => run(&["set-card-profile", &card, &profile]).await?,
        Command::WakeOutput { address } => {
            let card = format!("bluez_card.{}", address.to_uppercase().replace(':', "_"));
            io.state
                .modify(|s| s.pending_default = Some(address.to_uppercase()));
            let mut last = Err(String::new());
            for profile in ["a2dp-sink", "a2dp-sink-aac", "a2dp-sink-sbc_xq", "a2dp-sink-sbc"] {
                last = run(&["set-card-profile", &card, profile]).await;
                if last.is_ok() {
                    break;
                }
            }
            if let Err(e) = last {
                io.state.modify(|s| s.pending_default = None);
                let _ = super::notify::send(
                    "Shell",
                    &format!("Could not turn on {address}"),
                    &format!("pactl set-card-profile {card} a2dp-sink failed: {e}"),
                    false,
                    true,
                )
                .await;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
