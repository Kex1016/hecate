//! The audio visualiser's bars, from `cava` (the QML `cavaProc` in `MediaControls.qml` with
//! `scripts/cava/raw_output_config.txt`): cava listens to the default output's monitor and
//! prints one line of bar heights per frame, which [`frames`] turns into 0..1 values.
//!
//! It costs nothing when nobody looks: cava only runs while a subscription from [`frames`]
//! lives (the media panel or the bar's media hover is open and the player is playing), and
//! dropping the subscription kills it. While it runs, cava's own sleep timer stops its output
//! after a second of silence, and a frame equal to the last one isn't sent, so a quiet track
//! redraws nothing.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced::{self, Subscription};
use iced::futures::SinkExt;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

/// cava's `ascii_max_range`: a full bar.
const MAX: f32 = 1000.;
/// Frames a second: half the QML config's 60, which is plenty for 8 px pixel bars and halves
/// the redraws while music plays.
const FRAMERATE: u32 = 30;

/// One frame: a value per bar, 0..1, lowest frequencies first.
pub type Frame = Arc<Vec<f32>>;

/// The config cava reads for `bars` bars: the QML file's, with the bar count, a 0..1000 range
/// and a sleep timer (no output after a second of silence).
pub fn config(bars: usize) -> String {
    format!(
        "[general]
mode = waves
framerate = {FRAMERATE}
autosens = 1
bars = {bars}
sleep_timer = 1

[output]
method = raw
raw_target = /dev/stdout
data_format = ascii
ascii_max_range = {MAX}
bar_delimiter = 59
frame_delimiter = 10
channels = mono
mono_option = average

[smoothing]
noise_reduction = 20
"
    )
}

/// One line of cava's output (`12;0;980;`) as 0..1 values; `None` when it isn't `bars` numbers.
pub fn parse(line: &str, bars: usize) -> Option<Vec<f32>> {
    let values: Vec<f32> = line
        .trim()
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse::<f32>().ok().map(|v| (v / MAX).clamp(0., 1.)))
        .collect::<Option<_>>()?;
    (values.len() == bars).then_some(values)
}

/// `$HECATE_SHELL_CAVA` (tests), else `cava` from `$PATH`.
fn program() -> std::ffi::OsString {
    std::env::var_os("HECATE_SHELL_CAVA").unwrap_or_else(|| "cava".into())
}

/// Where the config for `bars` goes: `$XDG_RUNTIME_DIR/hecate-shell/cava-<bars>.conf`.
/// `None` without that folder: anybody can write in the temporary one.
fn config_path(run: Option<std::ffi::OsString>, bars: usize) -> Option<PathBuf> {
    let run = PathBuf::from(run.filter(|r| !r.is_empty())?);
    Some(run.join("hecate-shell").join(format!("cava-{bars}.conf")))
}

/// The bars, `bars` of them, for as long as the subscription lives. Nothing is sent while
/// they don't move.
pub fn frames(bars: usize) -> Subscription<Frame> {
    Subscription::run_with(bars, |bars| {
        let bars = *bars;
        iced::stream::channel(4, async move |mut out| {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<Frame>(4);
            // the process lives on the services' runtime; it ends (and cava with it) once
            // this stream is dropped and `tx` sees the channel closed
            super::hub::runtime().spawn(run(bars, tx));
            while let Some(f) = rx.recv().await {
                if out.send(f).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// Keep cava running and pass its frames on until `tx` closes. A cava that is missing or
/// exits is tried again after a while, but never in a tight loop.
pub async fn run(bars: usize, tx: tokio::sync::mpsc::Sender<Frame>) {
    let Some(config) = config_path(std::env::var_os("XDG_RUNTIME_DIR"), bars) else {
        tracing::warn!("cava: no XDG_RUNTIME_DIR to put its config in");
        return;
    };
    run_with(program(), config, bars, tx).await
}

/// [`run`] with the program and the config's path given (tests).
pub async fn run_with(
    program: std::ffi::OsString,
    path: PathBuf,
    bars: usize,
    tx: tokio::sync::mpsc::Sender<Frame>,
) {
    if let Some(dir) = path.parent() {
        let _ = tokio::fs::create_dir_all(dir).await;
    }
    if let Err(e) = tokio::fs::write(&path, config(bars)).await {
        tracing::warn!("cava: can't write {}: {e}", path.display());
        return;
    }
    let mut wait = Duration::from_secs(2);
    while !tx.is_closed() {
        let started = std::time::Instant::now();
        match Command::new(&program)
            .arg("-p")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    pass_on(bars, stdout, &tx).await;
                }
                // dropping it kills cava when the reason was the closed channel
                drop(child);
            }
            Err(e) => tracing::warn!("cava: can't start it: {e}"),
        }
        if tx.is_closed() {
            break;
        }
        if started.elapsed() > Duration::from_secs(30) {
            wait = Duration::from_secs(2);
        }
        tracing::debug!("cava: stopped, again in {wait:?}");
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = tx.closed() => break,
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// Read frames from cava's stdout and send the ones that differ from the last, until cava
/// ends or nobody listens.
async fn pass_on(bars: usize, stdout: tokio::process::ChildStdout, tx: &tokio::sync::mpsc::Sender<Frame>) {
    let mut lines = BufReader::new(stdout).lines();
    let mut last: Option<Vec<f32>> = None;
    loop {
        let line = tokio::select! {
            l = lines.next_line() => l,
            _ = tx.closed() => return,
        };
        let Ok(Some(line)) = line else { return };
        let Some(values) = parse(&line, bars) else {
            continue;
        };
        if last.as_ref() == Some(&values) {
            continue;
        }
        last = Some(values.clone());
        // a full channel means the shell is behind: drop the frame rather than queue it
        match tx.try_send(Arc::new(values)) {
            Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
        }
    }
}

/// A flat row of `bars` (the strip while nothing plays).
pub fn silent(bars: usize) -> Frame {
    Arc::new(vec![0.; bars])
}

#[cfg(test)]
mod tests;
