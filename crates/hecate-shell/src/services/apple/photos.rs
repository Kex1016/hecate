//! An iCloud Photos album as the wallpaper (`Photos.qml`): `background.source = "icloudAlbum"`
//! and `background.album`, in wallpaper mode only (with the blobs there is no picture).
//!
//! icloudpd fetches the album into `<pictures>/iCloud/<album>` (originals, no videos, no live
//! photo movies, one flat folder); HEIC photos get a JPEG copy in `.converted/` beside them.
//! Then a picture from the folder is the wallpaper, a new one every `apple.photos.rotate`
//! minutes, and the album is fetched again every `apple.photos.syncHours` hours. The desktop
//! dithers it like any other wallpaper.
//!
//! Signing in is icloudpd's, in a terminal (`settings::about::sign_in_photos`): it keeps the
//! password in the keyring and asks for the two-factor code, then writes `.signed-in` in the
//! cookie directory, which this service watches for and syncs after. Every sync after that is
//! unattended; one that would need the code stops and says so (`status` "signIn") and the
//! timer stops trying until you sign in again (each try would send another code).
//!
//! The Apple ID is `apple.appleId`, else the user of the first iCloud calendar account
//! (`calendars.toml`). Shared albums are not something icloudpd can fetch.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::process::Command as Process;

use crate::config::Config;
use crate::services::hub::{Io, Service};

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub installed: bool,
    pub apple_id: String,
    pub album: String,
    /// The source is offered: wallpaper mode.
    pub offered: bool,
    /// `background.source` is the album.
    pub selected: bool,
    /// Offered, selected, an album named and an Apple ID known.
    pub active: bool,
    /// `idle`, `syncing`, `ok`, `signIn`, `missing` or `error`.
    pub status: String,
    pub message: String,
    /// When the last good sync ended, ms since the epoch.
    pub synced: i64,
    /// Every picture in the album folder, newest first.
    pub photos: Vec<String>,
    pub albums: Vec<String>,
    pub listing: bool,
    pub syncing: bool,
    pub rotate_minutes: i64,
    pub sign_in_pending: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            installed: false,
            apple_id: String::new(),
            album: String::new(),
            offered: false,
            selected: false,
            active: false,
            status: "idle".into(),
            message: String::new(),
            synced: 0,
            photos: vec![],
            albums: vec![],
            listing: false,
            syncing: false,
            rotate_minutes: 60,
            sign_in_pending: false,
        }
    }
}

impl State {
    pub fn count(&self) -> usize {
        self.photos.len()
    }
}

#[derive(Debug)]
pub enum Command {
    Sync,
    Next,
    ListAlbums,
    SignIn,
}

pub struct Photos;

/// `~/.local/state/quickshell/user/icloudpd`, where the sign-in keeps its cookies.
pub fn cookie_dir() -> PathBuf {
    crate::panels::settings::calendars::state_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
        .join("icloudpd")
}

/// Where an album's pictures go.
pub fn album_dir(album: &str) -> PathBuf {
    let safe: String = album
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .collect();
    crate::services::wallpapers::pictures_dir()
        .join("iCloud")
        .join(safe)
}

/// The user of the first `[[account]]` with `kind = "icloud"`.
pub fn icloud_user(toml: &str) -> String {
    crate::panels::settings::calendars::parse(toml)
        .into_iter()
        .find(|a| a.kind == "icloud" && !a.user.is_empty())
        .map(|a| a.user)
        .unwrap_or_default()
}

fn calendar_apple_id() -> String {
    std::fs::read_to_string(crate::panels::settings::calendars::toml_path())
        .map(|t| icloud_user(&t))
        .unwrap_or_default()
}

/// Settings and the Apple ID into the state; whether the album or `active` changed.
fn configure(s: &mut State, config: &Config, calendar_id: &str) -> bool {
    let bg = &config.background;
    let before = (s.album.clone(), s.active);
    s.apple_id = if config.apple.apple_id.is_empty() {
        calendar_id.to_owned()
    } else {
        config.apple.apple_id.clone()
    };
    s.offered = bg.mode == "wallpaper";
    s.selected = bg.source == "icloudAlbum";
    s.album = bg.album.clone();
    s.active = s.offered && s.selected && !s.album.is_empty() && !s.apple_id.is_empty();
    s.rotate_minutes = config.apple.photos.rotate;
    if s.album != before.0 {
        s.photos.clear();
    }
    s.album != before.0 || s.active != before.1
}

/// `noteFailure`: what a failed icloudpd run says.
pub fn failure(log: &str, album: &str) -> (String, String) {
    let l = log.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if any(&[
        "two-factor",
        "two-step",
        "password",
        "authenticat",
        "invalid email",
        "eof when reading",
        "no password",
    ]) {
        ("signIn".into(), "sign in to iCloud again".into())
    } else if any(&["not found", "no album", "keyerror"]) && !album.is_empty() {
        ("error".into(), format!("no album called {album}"))
    } else {
        let last = log
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with("::"))
            .unwrap_or_default();
        ("error".into(), last.chars().take(160).collect())
    }
}

/// The albums after `Albums:` in `icloudpd --list-albums`, or `None` when it said something else.
pub fn albums(out: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    let start = lines.iter().position(|l| *l == "Albums:")?;
    Some(
        lines[start + 1..]
            .iter()
            .filter(|l| !l.is_empty())
            .map(|l| (*l).to_owned())
            .collect(),
    )
}

/// A sync's output: whether icloudpd succeeded, the log before `::photos`, and the pictures.
pub fn read_sync(out: &str) -> (bool, String, Option<Vec<String>>) {
    let all: Vec<&str> = out.lines().collect();
    let marker = all.iter().position(|l| *l == "::photos");
    let log = &all[..marker.unwrap_or(all.len())];
    let ok = log.iter().any(|l| l.trim() == "::status 0");
    let photos = marker.map(|m| {
        all[m + 1..]
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    });
    (ok, log.join("\n"), photos)
}

/// A picture from the album, never the one showing when there is another.
pub fn pick_next<'a>(photos: &'a [String], current: &str, seed: u64) -> Option<&'a String> {
    let others: Vec<&String> = photos.iter().filter(|p| *p != current).collect();
    let pool: Vec<&String> = if others.is_empty() {
        photos.iter().collect()
    } else {
        others
    };
    (!pool.is_empty()).then(|| pool[(seed % pool.len() as u64) as usize])
}

/// $1 Apple ID, $2 cookies, $3 album, $4 folder. Fetch, convert HEIC, then list what can be
/// shown, newest first, after a "::photos" line. Somebody else can put a picture in a shared
/// album, so one that wants all the memory, or never ends, is left out.
const SYNC: &str = r#"set -u
mkdir -p "$2" "$4" "$4/.converted" || exit 1
timeout 7200 icloudpd --no-progress-bar --log-level info --password-provider keyring --mfa-provider console \
    -u "$1" --cookie-directory "$2" -d "$4" -a "$3" --size original --skip-videos --skip-live-photos \
    --folder-structure none </dev/null 2>&1
status=$?
for f in "$4"/*.[hH][eE][iI][cC] "$4"/*.[hH][eE][iI][fF]; do
    [ -e "$f" ] || continue
    out="$4/.converted/$(basename "$f").jpg"
    [ -s "$out" ] || timeout 120 magick -limit memory 2GiB -limit map 2GiB -limit disk 0 "$f[0]" -auto-orient -quality 92 "$out" 2>/dev/null || rm -f "$out"
done
echo "::status $status"
echo "::photos"
ls -1t "$4"/*.[jJ][pP][gG] "$4"/*.[jJ][pP][eE][gG] "$4"/*.[pP][nN][gG] "$4"/*.[wW][eE][bB][pP] "$4"/.converted/*.jpg 2>/dev/null"#;

const LIST: &str = r#"mkdir -p "$2" && exec timeout 300 icloudpd --no-progress-bar --log-level error --password-provider keyring --mfa-provider console -u "$1" --cookie-directory "$2" --list-albums </dev/null 2>&1"#;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn marker_time() -> Option<std::time::SystemTime> {
    std::fs::metadata(cookie_dir().join(".signed-in"))
        .and_then(|m| m.modified())
        .ok()
}

impl Service for Photos {
    const NAME: &'static str = "photos";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        {
            let installed = Process::new("sh")
                .args(["-c", "command -v icloudpd >/dev/null"])
                .status()
                .await
                .is_ok_and(|s| s.success());
            let mut config: Arc<Config> = io.config.borrow().clone();
            let mut calendar_id = calendar_apple_id();
            io.state.modify(|s| {
                s.installed = installed;
                configure(s, &config, &calendar_id);
            });
            if io.state.get().active {
                sync(&io).await;
            }
            let mut rotate_at = tokio::time::Instant::now() + rotate_every(&config);
            let mut sync_at = tokio::time::Instant::now() + sync_every(&config);
            let mut marker = marker_time();
            let mut poll = tokio::time::interval(Duration::from_secs(5));
            poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let watching = polls(&io.state.get());
                tokio::select! {
                    changed = io.config.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        config = io.config.borrow_and_update().clone();
                        calendar_id = calendar_apple_id();
                        let moved = io.state.modify(|s| configure(s, &config, &calendar_id));
                        rotate_at = tokio::time::Instant::now() + rotate_every(&config);
                        if moved && io.state.get().active {
                            sync(&io).await;
                        }
                    }
                    command = io.commands.recv() => match command {
                        None => return,
                        Some(Command::Sync) => sync(&io).await,
                        Some(Command::Next) => next(&io, &config),
                        Some(Command::ListAlbums) => list_albums(&io).await,
                        Some(Command::SignIn) => {
                            let s = io.state.get();
                            if !s.apple_id.is_empty() {
                                crate::panels::settings::about::sign_in_photos(&s.apple_id, &config.apps.terminal);
                                io.state.modify(|s| s.sign_in_pending = true);
                            }
                        }
                    },
                    () = tokio::time::sleep_until(rotate_at) => {
                        rotate_at = tokio::time::Instant::now() + rotate_every(&config);
                        let s = io.state.get();
                        if s.active && config.apple.photos.rotate > 0 && s.photos.len() > 1 {
                            next(&io, &config);
                        }
                    }
                    () = tokio::time::sleep_until(sync_at) => {
                        sync_at = tokio::time::Instant::now() + sync_every(&config);
                        let s = io.state.get();
                        if s.active && config.apple.photos.sync_hours > 0 && s.status != "signIn" {
                            sync(&io).await;
                        }
                    }
                    _ = poll.tick(), if watching => {
                        // the sign-in terminal is done; the calendars may name an Apple ID now
                        let now = marker_time();
                        if now != marker {
                            marker = now;
                            if io.state.get().sign_in_pending {
                                io.state.modify(|s| s.sign_in_pending = false);
                                sync(&io).await;
                            }
                        }
                        let id = calendar_apple_id();
                        if id != calendar_id {
                            calendar_id = id;
                            let moved = io.state.modify(|s| configure(s, &config, &calendar_id));
                            if moved && io.state.get().active {
                                sync(&io).await;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether there is something to look for every few seconds: a sign-in that ends, or the Apple ID
/// of a calendar account where an album can be the wallpaper. Without either the service sleeps.
fn polls(s: &State) -> bool {
    s.sign_in_pending || s.offered
}

fn rotate_every(config: &Config) -> Duration {
    Duration::from_secs(config.apple.photos.rotate.max(1) as u64 * 60)
}

fn sync_every(config: &Config) -> Duration {
    Duration::from_secs(config.apple.photos.sync_hours.max(1) as u64 * 3600)
}

fn next(io: &Io<Photos>, config: &Config) {
    let s = io.state.get();
    if !s.active {
        return;
    }
    if let Some(p) = pick_next(
        &s.photos,
        &config.background.wallpaper_path,
        crate::services::wallpapers::seed(),
    ) {
        crate::services::wallpapers::apply(p);
    }
}

async fn sync(io: &Io<Photos>) {
    let s = io.state.get();
    if !s.active || s.syncing {
        return;
    }
    if !s.installed {
        io.state.modify(|s| s.status = "missing".into());
        return;
    }
    io.state.modify(|s| {
        s.status = "syncing".into();
        s.message.clear();
        s.syncing = true;
    });
    let dir = album_dir(&s.album);
    let out = Process::new("sh")
        .arg("-c")
        .arg(SYNC)
        .arg("photos")
        .arg(&s.apple_id)
        .arg(cookie_dir())
        .arg(&s.album)
        .arg(&dir)
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let (ok, log, photos) = read_sync(&text);
    io.state.modify(|st| {
        st.syncing = false;
        if let Some(p) = photos {
            st.photos = p;
        }
        if ok {
            st.status = "ok".into();
            st.message.clear();
            st.synced = now_ms();
        } else {
            (st.status, st.message) = failure(&log, &st.album);
        }
    });
    let s = io.state.get();
    let current = io.config.borrow().background.wallpaper_path.clone();
    if s.active && !s.photos.is_empty() && !s.photos.contains(&current) {
        next(io, &io.config.borrow().clone());
    }
}

async fn list_albums(io: &Io<Photos>) {
    let s = io.state.get();
    if !s.installed || s.apple_id.is_empty() || s.listing {
        return;
    }
    io.state.modify(|s| s.listing = true);
    let out = Process::new("sh")
        .arg("-c")
        .arg(LIST)
        .arg("icloudpd")
        .arg(&s.apple_id)
        .arg(cookie_dir())
        .output()
        .await;
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    io.state.modify(|st| {
        st.listing = false;
        match albums(&text) {
            Some(a) => st.albums = a,
            None => (st.status, st.message) = failure(&text, &st.album),
        }
    });
}

#[cfg(test)]
mod tests;
