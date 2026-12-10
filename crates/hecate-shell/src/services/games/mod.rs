//! The games library for the controller home (plan part 6): every game the machine knows,
//! from sources found at runtime behind one [`GameSource`] trait (Steam's library folders and
//! non-Steam shortcuts, desktop entries in the `Game` category), plus their art ([`art`]).
//!
//! STUB (G4 in progress): types and signatures are the contract for G5; bodies come next.

pub mod art;
pub mod desktop;
pub mod steam;
pub mod vdf;

use std::path::PathBuf;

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
}

/// The sources this machine has, from `$HOME` and the XDG dirs.
pub fn sources() -> Vec<Box<dyn GameSource>> {
    todo!()
}

/// The whole library: every source's games, most recently played first, then by title.
pub fn library(sources: &[Box<dyn GameSource>]) -> Vec<Game> {
    let _ = sources;
    todo!()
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
