//! The bell's sound (`bell = "sound"`): the sound theme's, on the default output.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// A bell is playing. A program can ring as often as it likes, but only one is heard at a time.
static RINGS: AtomicBool = AtomicBool::new(false);

/// `bell.oga` of the freedesktop sound theme: the package's, or what is installed.
fn file() -> Option<PathBuf> {
    let data = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty());
    let data = data.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let installed = std::env::split_paths(&data).map(|d| d.join("sounds/freedesktop/stereo"));
    let own = option_env!("HECATE_SEANCE_SOUNDS").map(PathBuf::from);
    let mut files = own.into_iter().chain(installed).map(|d| d.join("bell.oga"));
    files.find(|f| f.is_file())
}

pub fn ring() {
    if RINGS.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        match file() {
            Some(file) => play(file),
            None => tracing::warn!("the bell has no sound: there is no sound theme"),
        }
        RINGS.store(false, Ordering::Relaxed);
    });
}

fn play(file: PathBuf) {
    let mut player = Command::new("paplay");
    // half as loud as what else plays, and with the mark of the shell's own sounds, which its list of
    // what plays leaves out
    player.args(["--volume=32768", "--client-name=hecate-seance"]);
    player.args(["--property=hecate.shell=1", "--"]);
    player.arg(file).stdin(Stdio::null());
    match player.stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(status) if status.success() => {}
        Ok(status) => tracing::warn!("the bell didn't sound: paplay: {status}"),
        Err(e) => tracing::warn!("the bell didn't sound: paplay: {e}"),
    }
}
