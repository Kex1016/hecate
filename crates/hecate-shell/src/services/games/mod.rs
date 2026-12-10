//! The games library for the controller home (plan part 6): every game the machine knows,
//! from sources found at runtime behind one [`GameSource`] trait (Steam's library folders and
//! non-Steam shortcuts, desktop entries in the `Game` category), plus their art ([`art`]).
//!
//! [`Games`] is the service: it loads the library on a blocking task, publishes it, and loads
//! it again on [`Command::Refresh`] and when Steam's files (app manifests, library folders,
//! `localconfig.vdf`, `shortcuts.vdf`, custom grid art) or the `applications` directories
//! change (inotify through `notify`, non-recursive, debounced by a second).

pub mod art;
pub mod desktop;
pub mod steam;
pub mod vdf;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::services::hub::{Io, Service};

/// Where a game comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// An installed Steam app (`appmanifest_<appid>.acf`).
    Steam,
    /// A non-Steam game added to Steam (`shortcuts.vdf`).
    SteamShortcut,
    /// A desktop entry in the `Game` category.
    Desktop,
}

/// A game's stable identity: source plus the source's own id (Steam appid, shortcut appid,
/// desktop-file id).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GameId {
    pub source: Source,
    pub id: String,
}

/// How to start a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// `hecate-steam --run <appid>` (Steam in gamescope, plan part 13).
    Steam { appid: u32 },
    /// A shortcut: `hecate-steam --run <gameid>`, the 64-bit id Steam's `rungameid` takes.
    SteamShortcut { appid: u32, gameid: u64 },
    /// A desktop entry, started as the launcher starts apps.
    Desktop { id: String, argv: Vec<String> },
}

impl Launch {
    /// The command line that starts it.
    pub fn argv(&self) -> Vec<String> {
        match self {
            Launch::Steam { appid } => vec!["hecate-steam".into(), "--run".into(), appid.to_string()],
            Launch::SteamShortcut { gameid, .. } => {
                vec!["hecate-steam".into(), "--run".into(), gameid.to_string()]
            }
            Launch::Desktop { argv, .. } => argv.clone(),
        }
    }
}

/// Start a game, detached from the shell (as the launcher starts apps).
pub fn launch(game: &Game) {
    crate::panels::launcher::apps::spawn(&game.launch.argv());
}

/// The art files a game has on disk (whatever was found; [`art`] picks and falls back).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtFiles {
    /// Portrait 600x900 (Steam's library capsule, or custom grid `<id>p`).
    pub cover: Option<PathBuf>,
    /// The wide hero (`library_hero`, or custom grid `<id>_hero`).
    pub hero: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    /// The 460x215 header, the cover's first fallback.
    pub header: Option<PathBuf>,
    /// A desktop entry's icon name or path, the last fallback before a generated tile.
    pub icon: Option<String>,
}

/// One game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub id: GameId,
    pub title: String,
    /// Last played, unix seconds.
    pub last_played: Option<u64>,
    /// Play time in minutes.
    pub playtime: Option<u64>,
    pub installed: bool,
    pub size_bytes: Option<u64>,
    pub launch: Launch,
    pub art: ArtFiles,
}

/// A place games come from.
pub trait GameSource: Send + Sync {
    fn name(&self) -> &'static str;
    /// Every game this source has now; empty when it isn't on this machine.
    fn games(&self) -> Vec<Game>;
    /// Directories whose changes mean [`games`](Self::games) may differ (watched
    /// non-recursively; ones that don't exist are skipped).
    fn watch_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

/// The sources this machine has, from `$HOME` and the XDG dirs. Steam is left out when no
/// Steam is installed; the desktop source is always there.
pub fn sources() -> Vec<Box<dyn GameSource>> {
    let mut out: Vec<Box<dyn GameSource>> = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let steam = steam::SteamSource::discover(&home);
        if !steam.roots.is_empty() {
            out.push(Box::new(steam));
        }
    }
    out.push(Box::new(desktop::DesktopSource::discover()));
    out
}

/// The whole library: every source's games, most recently played first (never played last),
/// then by title. A game two sources both list (same id) is listed once.
pub fn library(sources: &[Box<dyn GameSource>]) -> Vec<Game> {
    let mut seen = HashSet::new();
    let mut games: Vec<Game> = sources
        .iter()
        .flat_map(|s| s.games())
        .filter(|g| seen.insert(g.id.clone()))
        .collect();
    games.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    games
}

/// The library as a service: `State.games`, refreshed when Steam's files or the desktop
/// entries change.
pub struct Games;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub loaded: bool,
    pub games: Vec<Game>,
}

#[derive(Debug)]
pub enum Command {
    Refresh,
}

impl Service for Games {
    const NAME: &'static str = "games";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res
                && !event.kind.is_access()
                && event.paths.iter().any(|p| relevant(p))
            {
                let _ = tx.send(());
            }
        }) {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!("games: can't watch files, refresh by hand: {e}");
                None
            }
        };
        let mut watched: HashSet<PathBuf> = HashSet::new();
        loop {
            let loaded = tokio::task::spawn_blocking(|| {
                let sources = current_sources();
                let games = library(&sources);
                let dirs: Vec<PathBuf> = sources.iter().flat_map(|s| s.watch_dirs()).collect();
                (games, dirs)
            })
            .await;
            match loaded {
                Ok((games, dirs)) => {
                    // watch before publishing, so a change right after the state shows up
                    let added = watcher
                        .as_mut()
                        .is_some_and(|w| watch_more(w, &mut watched, dirs));
                    io.state.set(State { loaded: true, games });
                    if added {
                        // what changed before the watches were in place went unseen: look again
                        continue;
                    }
                }
                Err(e) => {
                    tracing::warn!("games: loading the library failed: {e}");
                    io.state.modify(|s| s.loaded = true);
                }
            }
            tokio::select! {
                c = io.commands.recv() => match c {
                    None => return,
                    Some(Command::Refresh) => {}
                },
                ev = rx.recv() => {
                    if ev.is_none() { return }
                    // a download or a launch touches several files in a burst: wait it out
                    tokio::time::sleep(DEBOUNCE).await;
                    while rx.try_recv().is_ok() {}
                }
            }
        }
    }
}

#[cfg(not(test))]
fn current_sources() -> Vec<Box<dyn GameSource>> {
    sources()
}

/// The service test points the service at a fixture tree instead of `$HOME`.
#[cfg(test)]
pub(crate) static TEST_SOURCES: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn current_sources() -> Vec<Box<dyn GameSource>> {
    match TEST_SOURCES.lock().unwrap().clone() {
        // (a Steam root, an XDG data dir)
        Some((steam, xdg)) => vec![
            Box::new(steam::SteamSource::with_roots(vec![steam])),
            Box::new(desktop::DesktopSource { dirs: vec![xdg] }),
        ],
        None => sources(),
    }
}

const DEBOUNCE: Duration = Duration::from_secs(1);

/// Whether a changed path can change the library.
fn relevant(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with("appmanifest_")
        || name.ends_with(".desktop")
        || matches!(name, "libraryfolders.vdf" | "localconfig.vdf" | "shortcuts.vdf")
        || path
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == "grid")
}

/// Start watching the directories not yet watched (only ones that exist now; the next load
/// tries the rest again). Whether any was added.
fn watch_more(
    w: &mut notify::RecommendedWatcher,
    watched: &mut HashSet<PathBuf>,
    dirs: Vec<PathBuf>,
) -> bool {
    use notify::{RecursiveMode, Watcher};
    let mut added = false;
    for d in dirs {
        if watched.contains(&d) || !d.is_dir() {
            continue;
        }
        match w.watch(&d, RecursiveMode::NonRecursive) {
            Ok(()) => {
                watched.insert(d);
                added = true;
            }
            Err(e) => tracing::debug!("games: can't watch {}: {e}", d.display()),
        }
    }
    added
}
