//! How loud a device is right now, for the Sound page's level meters.
//!
//! A meter costs nothing when nobody looks: `parec` reads a device only while a subscription
//! from [`levels`] lives, and dropping that kills it. The audio server does the maths
//! (`resample.peaks`): it hands out 240 peaks a second, not the sound itself, and a level that
//! draws the same cells as the last one isn't sent, so silence redraws nothing. The streams
//! are marked ([`super::MARK`]), so the shell never counts itself as an app that listens, and
//! as `stream.monitor`, so a Bluetooth headset isn't switched to its call profile for them.

use std::ffi::OsString;
use std::process::Stdio;
use std::time::{Duration, Instant};

use haiiro_iced::iced::{self, Subscription};
use iced::futures::SinkExt;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::mpsc;

/// The quietest level shown, below full scale.
const FLOOR_DB: f32 = 48.;
/// The highest level lately stays marked this long.
const HOLD: Duration = Duration::from_millis(1500);
/// How far the level falls per reading (about 45 ms), so it can be read.
const FALL: u8 = 2;

/// Decibels above [`FLOOR_DB`]: 0 is silence, 48 is full scale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Level {
    pub now: u8,
    /// The highest of the last while.
    pub peak: u8,
}

/// How many of `of` cells `level` lights.
pub fn cells(level: u8, of: usize) -> usize {
    (level as usize * of).div_ceil(FLOOR_DB as usize).min(of)
}

impl Level {
    /// The cells the page draws (a device's meter has 16, an app's 12).
    fn drawn(self) -> [usize; 4] {
        [
            cells(self.now, 16),
            cells(self.peak, 16),
            cells(self.now, 12),
            cells(self.peak, 12),
        ]
    }
}

/// A sample's height (1 = full scale) on the meter.
pub fn scale(sample: f32) -> u8 {
    if !sample.is_finite() || sample <= 0. {
        return 0;
    }
    (20. * sample.log10() + FLOOR_DB).clamp(0., FLOOR_DB).round() as u8
}

/// The level over time: up at once, down slowly, with the peak held.
#[derive(Debug, Default)]
struct Needle {
    level: Level,
    held: Option<Instant>,
}

impl Needle {
    fn feed(&mut self, sample: f32, at: Instant) -> Level {
        let l = &mut self.level;
        l.now = scale(sample).max(l.now.saturating_sub(FALL));
        if l.now >= l.peak || self.held.is_none_or(|h| at.duration_since(h) >= HOLD) {
            l.peak = l.now;
            self.held = Some(at);
        }
        *l
    }
}

/// The loudest sample in `bytes` (32 bit floats).
fn loudest(bytes: &[u8]) -> f32 {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b).abs())
        .filter(|v| v.is_finite())
        .fold(0., f32::max)
}

/// `source`'s level for as long as the subscription lives; a sink's is that of
/// `<sink>.monitor`.
pub fn levels(source: String) -> Subscription<(String, Level)> {
    Subscription::run_with(source, |source| {
        let source = source.clone();
        iced::stream::channel(4, async move |mut out| {
            let (tx, mut rx) = mpsc::channel::<Level>(4);
            crate::services::hub::runtime().spawn(run_with("parec".into(), source.clone(), tx));
            while let Some(l) = rx.recv().await {
                if out.send((source.clone(), l)).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// Keep reading `source` until `tx` closes. A reader that ends is started again after a while,
/// never in a tight loop.
pub(super) async fn run_with(program: OsString, source: String, tx: mpsc::Sender<Level>) {
    let mut wait = Duration::from_secs(2);
    while !tx.is_closed() {
        let started = Instant::now();
        match Command::new(&program)
            .args([
                "--raw",
                "--format=float32le",
                "--rate=240",
                "--channels=1",
                "--latency-msec=50",
                "--client-name=hecate-shell",
                "--stream-name=level",
                "--property=resample.peaks=true",
                "--property=stream.monitor=true",
            ])
            .arg(format!("--property={}=1", super::MARK))
            .arg(format!("--device={source}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    pass_on(stdout, &tx).await;
                }
                // dropping it kills parec when the reason was the closed channel
                drop(child);
            }
            Err(e) => tracing::warn!("audio: can't start parec: {e}"),
        }
        if started.elapsed() > Duration::from_secs(30) {
            wait = Duration::from_secs(2);
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = tx.closed() => break,
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// Send the levels in `from` until it ends or `tx` closes.
async fn pass_on(mut from: impl AsyncRead + Unpin, tx: &mpsc::Sender<Level>) {
    let mut needle = Needle::default();
    let mut sent = Level::default();
    let mut buf = [0u8; 4096];
    // a read may end inside a sample
    let mut len = 0;
    loop {
        let sample = tokio::select! {
            r = tokio::time::timeout(Duration::from_millis(500), from.read(&mut buf[len..])) => match r {
                Ok(Ok(0)) | Ok(Err(_)) => break,
                Ok(Ok(n)) => {
                    len += n;
                    let whole = len - len % 4;
                    let v = loudest(&buf[..whole]);
                    buf.copy_within(whole..len, 0);
                    len -= whole;
                    v
                }
                // the device sleeps
                Err(_) => 0.,
            },
            _ = tx.closed() => break,
        };
        let level = needle.feed(sample, Instant::now());
        if level.drawn() != sent.drawn() {
            sent = level;
            if tx.send(level).await.is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_on_the_scale() {
        assert_eq!(scale(0.), 0);
        assert_eq!(scale(f32::NAN), 0);
        assert_eq!(scale(1.), 48);
        assert_eq!(scale(4.), 48);
        assert_eq!(scale(0.5), 42);
        assert_eq!(scale(0.001), 0);
        assert_eq!((cells(0, 16), cells(1, 16), cells(48, 16)), (0, 1, 16));
        assert_eq!(cells(42, 12), 11);
    }

    #[test]
    fn falls_slowly_and_holds_the_peak() {
        let t = Instant::now();
        let mut n = Needle::default();
        assert_eq!(n.feed(1., t), Level { now: 48, peak: 48 });
        let l = n.feed(0., t + Duration::from_millis(50));
        assert_eq!(l, Level { now: 46, peak: 48 });
        // held for its time, then it drops to where the level is
        for i in 0..40 {
            n.feed(0., t + Duration::from_millis(60 + i));
        }
        assert_eq!(n.level, Level { now: 0, peak: 48 });
        assert_eq!(n.feed(0., t + HOLD), Level::default());
    }

    #[test]
    fn the_loudest_of_a_chunk() {
        let bytes: Vec<u8> = [0.1f32, -0.7, 0.2].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(loudest(&bytes), 0.7);
        assert_eq!(loudest(&bytes[..3]), 0.);
    }

    #[tokio::test]
    async fn passes_on_only_what_changes_the_picture() {
        let (mut w, r) = tokio::io::duplex(1024);
        let (tx, mut rx) = mpsc::channel(64);
        let task = tokio::spawn(async move { pass_on(r, &tx).await });
        use tokio::io::AsyncWriteExt;
        // silence says nothing; a loud sample cut in two reads arrives whole
        w.write_all(&[0; 64]).await.unwrap();
        let half = 0.5f32.to_le_bytes();
        w.write_all(&half[..1]).await.unwrap();
        w.flush().await.unwrap();
        tokio::task::yield_now().await;
        w.write_all(&half[1..]).await.unwrap();
        assert_eq!(rx.recv().await, Some(Level { now: 42, peak: 42 }));
        drop(w);
        task.await.unwrap();
        assert_eq!(rx.recv().await, None);
    }

    /// Closing the page ends the reader, also one that never says anything.
    #[tokio::test]
    async fn a_closed_page_ends_the_reader() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let script = dir.path().join("parec");
        crate::services::testing::write_script(
            &script,
            &format!("#!/bin/sh\necho $$ > {}\nexec sleep 60\n", pid.display()),
        );
        let (tx, rx) = mpsc::channel(4);
        let task = tokio::spawn(run_with(script.into(), "mic".into(), tx));
        let id = loop {
            match std::fs::read_to_string(&pid) {
                Ok(t) if t.ends_with('\n') => break t.trim().to_owned(),
                _ => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        };
        drop(rx);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        // killed; its entry goes once the runtime has reaped it
        for _ in 0..200 {
            let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
            if stat.is_empty() || stat.contains(") Z") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the reader still runs");
    }
}
