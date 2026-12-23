//! Who holds the pad: the one place that answers "is a game using it?" (plan part 2, with
//! G0's results from David's PC).
//!
//! - Any process holding a pad node ([`super::nodes`]), other than the shell and Steam's client
//!   (which keeps every pad open all the time), counts, if it belongs to the focused window:
//!   it is the window's process or below it (gamescope runs the game as its child; Proton's
//!   holder is `winedevice.exe`, below the same gamescope), or it carries the same Steam app id.
//! - What has a window of its own isn't the focused window's, even below it: a game started from
//!   a terminal belongs to its own window, and so does Steam with every game it started. When
//!   several windows share one process (`foot --server`), what runs below it is nobody's: which
//!   window it plays in can't be told. (Every X11 window has xwayland-satellite's pid, so an X11
//!   game started from a terminal has no window of its own here.)
//! - Programs in `gamepad.ignore` never count by holding (browsers by default: one that ran a
//!   Gamepad API page keeps the pad open until restarted); `gamepad.games` always count while
//!   focused.
//! - A focused window whose processes carry a Steam app id is a game even with no pad held
//!   (a mouse-only game keeps the desktop out of gamepad mode, David 2026-12-07).
//! - Big Picture has no holder of its own (the client is excluded): it is the Steam client
//!   with `-tenfoot` or `-gamepadui` on its command line, in the focused window's tree.
//! - Fallback: a fullscreen focused window that can't be looked into (no pid, another user's,
//!   a Flatpak or snap sandbox) or that is a gamescope window with nothing matched counts as a
//!   game. A fullscreen video player or browser we *can* look into is not one (R0 #10).

use std::collections::BTreeSet;

use super::procs::Table;

/// The answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Owner {
    /// No game is using the pads: the desktop (and gamepad mode) may have them.
    #[default]
    Free,
    /// A game (or Big Picture) in the focused window. `pid` is the process holding the pad,
    /// or the game's process when it holds none; `app_id` is its Steam app id when it has one.
    Game {
        pid: i32,
        app_id: Option<String>,
        window: Option<u64>,
    },
    /// The fallback: a focused fullscreen window we couldn't look into.
    Fullscreen { window: u64 },
}

impl Owner {
    pub fn is_free(&self) -> bool {
        matches!(self, Owner::Free)
    }
}

/// The focused window, as hecate's window list has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Focus {
    pub id: u64,
    pub pid: Option<i32>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub fullscreen: bool,
    /// The processes of the other open windows (not this window's own).
    pub others: BTreeSet<i32>,
    /// Another window belongs to this window's process too.
    pub shared: bool,
}

impl Focus {
    /// The window `w` among all the open ones.
    pub fn from_window(w: &hecate_ipc::Window, windows: &[hecate_ipc::Window]) -> Focus {
        let others = || windows.iter().filter(|o| o.id != w.id).filter_map(|o| o.pid);
        Focus {
            others: others().filter(|p| Some(*p) != w.pid).collect(),
            shared: others().any(|p| Some(p) == w.pid),
            id: w.id,
            pid: w.pid,
            app_id: w.app_id.clone(),
            title: w.title.clone(),
            fullscreen: w.is_fullscreen,
        }
    }
}

/// The config's say, and who we are.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// `gamepad.games`: always a game while focused (process or window app id).
    pub games: Vec<String>,
    /// `gamepad.ignore`: never counts by holding a pad.
    pub ignore: Vec<String>,
    /// The shell's own pid.
    pub self_pid: i32,
}

/// `gamepad.ignore`'s default: browsers, and input remappers that keep every pad open.
pub fn default_ignore() -> Vec<String> {
    [
        "firefox",
        "zen",
        "zen-bin",
        "zen-beta",
        "librewolf",
        "floorp",
        "waterfox",
        "chromium",
        "chrome",
        "google-chrome",
        "brave",
        "vivaldi",
        "opera",
        "epiphany",
        "antimicrox",
        "input-remapper",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Whether a name matches a list entry: case-insensitive, `.exe` and `-bin` ignored.
fn matches(list: &[String], name: &str) -> bool {
    let norm = |s: &str| {
        let s = s.to_ascii_lowercase();
        let s = s.strip_suffix(".exe").map(str::to_owned).unwrap_or(s);
        s.strip_suffix("-bin").map(str::to_owned).unwrap_or(s)
    };
    let name = norm(name);
    !name.is_empty() && list.iter().any(|e| norm(e) == name)
}

fn is_steam_client(table: &Table, pid: i32) -> bool {
    let comm = table.get(pid).map(|p| p.comm.as_str()).unwrap_or("");
    comm == "steam" || table.exe_name(pid) == "steam"
}

fn listed(table: &Table, list: &[String], pid: i32) -> bool {
    let comm = table.get(pid).map(|p| p.comm.as_str()).unwrap_or("");
    matches(list, comm) || matches(list, &table.exe_name(pid))
}

/// The processes that are the focused window's: its own and those below it, without the ones that
/// belong to another window.
fn window_tree(f: &Focus, pid: i32, table: &Table) -> BTreeSet<i32> {
    // The Steam client's own window doesn't take in the games Steam started (they are its
    // children, but not this window's).
    if is_steam_client(table, pid) {
        return BTreeSet::from([pid]);
    }
    // gamescope's window is all there is of what runs in it, Steam's client included.
    if f.app_id.as_deref() == Some("gamescope") {
        return table.subtree(pid);
    }
    if f.shared {
        return BTreeSet::from([pid]);
    }
    let mut tree = table.subtree_without(pid, |p| f.others.contains(&p) || is_steam_client(table, p));
    // A game's helpers can sit beside it rather than below it (Proton's winedevice): they carry
    // its app id.
    let own = table.steam_app_id(pid);
    let elsewhere: BTreeSet<String> = f
        .others
        .iter()
        .filter_map(|p| table.steam_app_id(*p))
        .filter(|id| own.as_ref() != Some(id))
        .collect();
    if !elsewhere.is_empty() {
        tree.retain(|p| table.steam_app_id(*p).is_none_or(|id| !elsewhere.contains(&id)));
    }
    tree
}

/// Decide. `focus` is the focused window, if any.
pub fn decide(focus: Option<&Focus>, table: &Table, rules: &Rules) -> Owner {
    let Some(f) = focus else {
        return Owner::Free;
    };
    let window = Some(f.id);
    let game = |pid: i32, app_id: Option<String>| Owner::Game { pid, app_id, window };

    // Listed as a game by its window's app id.
    if let Some(app) = &f.app_id
        && matches(&rules.games, app)
    {
        let pid = f.pid.unwrap_or(0);
        return game(pid, f.pid.and_then(|p| table.steam_app_id(p)));
    }

    let Some(pid) = f.pid.filter(|p| table.inspectable(*p)) else {
        return if f.fullscreen {
            Owner::Fullscreen { window: f.id }
        } else {
            Owner::Free
        };
    };

    let tree = window_tree(f, pid, table);
    let tree_ids: BTreeSet<String> = tree.iter().filter_map(|p| table.steam_app_id(*p)).collect();

    // Holders of a pad node: in the window's tree, or carrying its app id.
    let mut candidates: BTreeSet<i32> = tree.clone();
    if !tree_ids.is_empty() {
        candidates.extend(
            table
                .procs
                .keys()
                .filter(|p| !tree.contains(p))
                .filter(|p| table.steam_app_id(**p).is_some_and(|a| tree_ids.contains(&a))),
        );
    }
    for &p in &candidates {
        if p == rules.self_pid || is_steam_client(table, p) || table.holds(p).is_empty() {
            continue;
        }
        let in_games = listed(table, &rules.games, p);
        if !in_games && listed(table, &rules.ignore, p) {
            continue;
        }
        let app_id = table.steam_app_id(p).or_else(|| tree_ids.iter().next().cloned());
        return game(p, app_id);
    }

    // Big Picture: the Steam client in big-screen mode, in this window's tree.
    for p in &tree {
        if is_steam_client(table, *p)
            && table
                .cmdline(*p)
                .iter()
                .any(|a| a == "-tenfoot" || a == "-gamepadui")
        {
            return game(*p, None);
        }
    }

    // A game that holds no pad (mouse-only), or a listed one.
    for p in &tree {
        if is_steam_client(table, *p) {
            continue;
        }
        if let Some(app_id) = table.steam_app_id(*p) {
            return game(*p, Some(app_id));
        }
        if listed(table, &rules.games, *p) {
            return game(*p, None);
        }
    }

    if f.fullscreen && f.app_id.as_deref() == Some("gamescope") {
        return Owner::Fullscreen { window: f.id };
    }
    Owner::Free
}
