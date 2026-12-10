//! Desktop entries in the `Game` category, the catch-all source: whatever the launcher can
//! start that says it is a game (and is not hidden, which `apps::load` already drops).
//!
//! Steam's own entries are left out: `steam.desktop` itself, and the `steam steam://rungameid/N`
//! launchers Steam writes for a game, which the Steam source lists already.

use std::path::PathBuf;

use super::{ArtFiles, Game, GameId, GameSource, Launch, Source};
use crate::panels::launcher::apps::{self, App};

pub struct DesktopSource {
    /// The XDG data dirs, each searched in `applications/`.
    pub dirs: Vec<PathBuf>,
}

impl DesktopSource {
    /// The machine's XDG data dirs.
    pub fn discover() -> DesktopSource {
        DesktopSource {
            dirs: apps::data_dirs(),
        }
    }
}

impl GameSource for DesktopSource {
    fn name(&self) -> &'static str {
        "desktop"
    }

    fn games(&self) -> Vec<Game> {
        apps::load(&self.dirs).iter().filter_map(game).collect()
    }

    fn watch_dirs(&self) -> Vec<PathBuf> {
        self.dirs.iter().map(|d| d.join("applications")).collect()
    }
}

/// Whether an entry is Steam's own (the client, or a launcher for one of its games).
pub fn is_steam_entry(app: &App) -> bool {
    app.id == "steam.desktop" || app.exec.contains("steam://rungameid")
}

fn game(app: &App) -> Option<Game> {
    if !app.categories.iter().any(|c| c == "Game") || is_steam_entry(app) {
        return None;
    }
    let argv = app.argv();
    if argv.is_empty() {
        return None;
    }
    Some(Game {
        id: GameId {
            source: Source::Desktop,
            id: app.id.clone(),
        },
        title: app.name.clone(),
        last_played: None,
        playtime: None,
        installed: true,
        size_bytes: None,
        launch: Launch::Desktop {
            id: app.id.clone(),
            argv,
        },
        art: ArtFiles {
            icon: (!app.icon.is_empty()).then(|| app.icon.clone()),
            ..ArtFiles::default()
        },
    })
}
