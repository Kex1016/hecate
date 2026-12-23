//! The shell's own sounds (an alarm, a notification), at the volume Settings › sound gives them
//! (`sound.own`), on the default output.
//!
//! The files are the freedesktop sound theme's: `$HECATE_SHELL_SOUNDS` (the package sets it), or
//! the first `sounds/freedesktop/stereo` in the data directories. A sound goes by its file's
//! name there: `bell`, `message`, `message-new-instant`, `complete`, `alarm-clock-elapsed`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;

use crate::config::Config;

/// Where the sound called `name` (`alarm-clock-elapsed`, `message-new-instant`) is. A name may come
/// from an app, so one that is a path finds nothing.
pub fn find(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return None;
    }
    let own = std::env::var_os("HECATE_SHELL_SOUNDS").map(PathBuf::from);
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs = data
        .split(':')
        .map(|d| PathBuf::from(d).join("sounds/freedesktop/stereo"))
        .collect::<Vec<_>>();
    own.into_iter()
        .chain(dirs)
        .flat_map(|d| ["oga", "ogg", "wav"].map(|e| d.join(format!("{name}.{e}"))))
        .find(|p| p.is_file())
}

/// `paplay`'s arguments for `file` at `percent`.
fn args(file: PathBuf, percent: i64) -> Vec<OsString> {
    let volume = percent.clamp(0, 100) * 65536 / 100;
    vec![
        format!("--volume={volume}").into(),
        "--client-name=hecate-shell".into(),
        format!("--property={}=1", super::audio::MARK).into(),
        "--".into(),
        file.into(),
    ]
}

/// Play `name` once, to its end, as loud as the page says. Does nothing at 0.
pub fn play(name: &str, config: &Config) {
    play_at(name, config.sound.own);
}

/// [`play`] at `percent` of the output's volume.
pub fn play_at(name: &str, percent: i64) {
    if let Some(p) = start_at(name, percent) {
        p.to_the_end();
    }
}

/// Play `name` once and stop when the answer is dropped; `None` when there is nothing to hear.
/// Several may play at once.
#[must_use = "dropping it stops the sound"]
pub fn start(name: &str, config: &Config) -> Option<Playing> {
    start_at(name, config.sound.own)
}

/// A sound that plays, until it ends or this is dropped.
#[derive(Debug)]
pub struct Playing(Option<tokio::task::AbortHandle>);

impl Playing {
    /// Let it play on by itself.
    pub fn to_the_end(mut self) {
        self.0 = None;
    }

    pub fn ended(&self) -> bool {
        self.0.as_ref().is_none_or(|t| t.is_finished())
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.abort();
        }
    }
}

fn start_at(name: &str, percent: i64) -> Option<Playing> {
    if percent <= 0 {
        return None;
    }
    let Some(file) = find(name) else {
        tracing::warn!("sounds: no {name} in any sound theme");
        return None;
    };
    Some(run("paplay".into(), args(file, percent)))
}

fn run(program: OsString, args: Vec<OsString>) -> Playing {
    let task = super::hub::runtime().spawn(async move {
        let done = tokio::process::Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // a stopped sound stops at once
            .kill_on_drop(true)
            .status()
            .await;
        match done {
            Ok(s) if s.success() => {}
            Ok(s) => tracing::warn!("sounds: paplay: {s}"),
            Err(e) => tracing::warn!("sounds: paplay: {e}"),
        }
    });
    Playing(Some(task.abort_handle()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_is_the_pages() {
        let a = args("/x/alarm.oga".into(), 50);
        assert_eq!(a[0], "--volume=32768");
        assert_eq!(&a[a.len() - 2..], ["--", "/x/alarm.oga"]);
        assert_eq!(args("/x".into(), 900)[0], "--volume=65536");
    }

    #[test]
    fn a_path_is_not_a_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mine.oga"), "").unwrap();
        assert_eq!(find(&dir.path().join("mine").to_string_lossy()), None);
    }

    /// Dropping the answer kills the player; letting go of it doesn't.
    #[test]
    fn stops_when_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let player = |name: &str| {
            let (script, out) = (dir.path().join(name), dir.path().join(format!("{name}.out")));
            crate::services::testing::write_script(
                &script,
                &format!("#!/bin/sh\ntouch {0}.on\nsleep 0.4\ntouch {0}\n", out.display()),
            );
            (script, out)
        };
        let until = |what: &dyn Fn() -> bool| {
            for _ in 0..500 {
                if what() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        let (cut, cut_out) = player("cut");
        let (whole, whole_out) = player("whole");
        let a = run(cut.into(), vec![]);
        let b = run(whole.into(), vec![]);
        assert!(!a.ended());
        assert!(until(&|| cut_out.with_extension("out.on").exists()), "it started");
        drop(a);
        b.to_the_end();
        assert!(until(&|| whole_out.exists()));
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!cut_out.exists());
    }
}
