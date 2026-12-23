//! The speaker test: a short tone on one speaker of an output at a time, at the volume the
//! output has. It ends by itself after the last speaker.

use std::ffi::OsString;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const RATE: usize = 48_000;
/// How long each speaker plays.
const LENGTH: Duration = Duration::from_millis(700);
/// Between two speakers.
const GAP: Duration = Duration::from_millis(150);
/// A player that hangs (a device that went away) is given up on.
const LIMIT: Duration = Duration::from_secs(5);

/// Which output is being tested, and which of its [`channels`](super::Node::channels) sounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    pub sink: String,
    pub channel: usize,
}

/// 16 bit samples for `channels` speakers with the tone on `on`, faded at both ends so it
/// doesn't click.
fn samples(channels: &[String], on: usize) -> Vec<u8> {
    // a subwoofer can't play an A
    let pitch = if channels.get(on).is_some_and(|c| c == "lfe") {
        60.
    } else {
        440.
    };
    let frames = RATE * LENGTH.as_millis() as usize / 1000;
    let fade = RATE / 50;
    let mut out = Vec::with_capacity(frames * channels.len() * 2);
    for i in 0..frames {
        let edge = i.min(frames - 1 - i).min(fade) as f32 / fade as f32;
        let t = i as f32 / RATE as f32;
        let v = (std::f32::consts::TAU * pitch * t).sin() * 0.25 * edge;
        for c in 0..channels.len() {
            let s = if c == on { (v * i16::MAX as f32) as i16 } else { 0 };
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    out
}

/// Play on every speaker of `sink` in turn; `at` hears which one is next.
pub async fn run(sink: String, channels: Vec<String>, at: impl FnMut(usize)) -> Result<(), String> {
    run_with("pacat".into(), sink, channels, at).await
}

pub(super) async fn run_with(
    program: OsString,
    sink: String,
    channels: Vec<String>,
    mut at: impl FnMut(usize),
) -> Result<(), String> {
    for on in 0..channels.len() {
        if on > 0 {
            tokio::time::sleep(GAP).await;
        }
        at(on);
        let mut child = Command::new(&program)
            .args(["--playback", "--raw", "--format=s16le"])
            .arg(format!("--rate={RATE}"))
            .arg(format!("--channels={}", channels.len()))
            .arg(format!("--channel-map={}", channels.join(",")))
            // full: the server would bring back the volume of the last test
            .arg("--volume=65536")
            .arg("--client-name=hecate-shell")
            .arg("--stream-name=speaker test")
            .arg(format!("--property={}=1", super::MARK))
            .arg(format!("--device={sink}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("pacat: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("pacat: no stdin")?;
        let bytes = samples(&channels, on);
        let play = async {
            // it may have refused the device already; its exit status says so
            let _ = stdin.write_all(&bytes).await;
            drop(stdin);
            child.wait().await
        };
        match tokio::time::timeout(LIMIT, play).await {
            Ok(Ok(s)) if s.success() => {}
            Ok(Ok(s)) => return Err(format!("pacat: {s}")),
            Ok(Err(e)) => return Err(format!("pacat: {e}")),
            Err(_) => return Err("pacat: no end".into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(bytes: &[u8], channels: usize, channel: usize) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .skip(channel)
            .step_by(channels)
            .collect()
    }

    #[test]
    fn only_one_speaker_sounds() {
        let map = ["front-left".to_owned(), "front-right".to_owned()];
        let s = samples(&map, 1);
        assert_eq!(s.len(), RATE * 7 / 10 * 4);
        assert!(at(&s, 2, 0).iter().all(|v| *v == 0));
        let right = at(&s, 2, 1);
        let top = right.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((8000..=8200).contains(&top), "{top}");
        // no click at either end
        assert!(right[0].unsigned_abs() < 20 && right[right.len() - 1].unsigned_abs() < 200);
    }

    #[tokio::test]
    async fn one_after_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let script = dir.path().join("pacat");
        crate::services::testing::write_script(
            &script,
            &format!("#!/bin/sh\ncat > /dev/null\necho \"$@\" >> {}\n", log.display()),
        );
        let mut heard = Vec::new();
        let map = vec!["front-left".to_owned(), "front-right".to_owned()];
        run_with(script.into(), "modi".into(), map, |c| heard.push(c))
            .await
            .unwrap();
        assert_eq!(heard, [0, 1]);
        let log = std::fs::read_to_string(log).unwrap();
        assert_eq!(log.lines().count(), 2);
        assert!(log.lines().all(|l| l.contains("--device=modi")
            && l.contains("--channels=2")
            && l.contains("--channel-map=front-left,front-right")));
    }

    #[tokio::test]
    async fn a_refused_device_ends_it() {
        let mut heard = 0;
        let r = run_with(
            "false".into(),
            "gone".into(),
            vec!["a".into(), "b".into()],
            |_| heard += 1,
        )
        .await;
        assert!(r.is_err());
        assert_eq!(heard, 1);
    }
}
