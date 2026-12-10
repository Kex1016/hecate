//! The launch flow (plan part 6, *Launch*): A on a tile starts the game and the tile says
//! "starting…" until the game shows up, either holding the pad (the owner check, G1) or with a
//! new window: any window that maps during the launch counts, since `hecate-steam` starts
//! gamescope through systemd-run (outside our process tree) and a game's own window can't
//! always be told apart; after 60 s it says "didn't start". A game that is already running
//! says "resume", and A focuses its window instead.
//!
//! Steam games and shortcuts always go through Steam in gamescope (`hecate-steam --run`, part
//! 13); desktop-entry games start as the launcher starts apps.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use hecate_ipc::Window;

use crate::services::games::{Game, GameId, Launch};

/// How long a launch may take before the tile says "didn't start".
pub const TIMEOUT: Duration = Duration::from_secs(60);
/// How long "didn't start" stays on the tile.
pub const FAILED_FOR: Duration = Duration::from_secs(8);

/// Who holds the pads, as the owner check (G1) answers it.
pub use crate::services::gamepad::Owner;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Starting {
        since: Instant,
        /// The windows there were when it started: only a new one counts.
        before: BTreeSet<u64>,
        /// The process we started (desktop entries): its descendants' windows count.
        pid: Option<i32>,
    },
    Failed {
        at: Instant,
    },
}

/// What a tile says about its game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileState {
    Idle,
    Starting,
    Failed,
    /// Running, with the window A focuses.
    Running(u64),
}

impl TileState {
    /// The A hint and the button word under the hero.
    pub fn action(self) -> &'static str {
        match self {
            TileState::Idle | TileState::Failed => "play",
            TileState::Starting => "starting…",
            TileState::Running(_) => "resume",
        }
    }
}

/// Every launch in flight, and the windows games turned out to run in.
#[derive(Debug, Default)]
pub struct Launches {
    phases: BTreeMap<GameId, Phase>,
    /// The window a game was last seen running in, for games whose own window can't be told
    /// apart (a gamescope window holds whatever Steam runs in it).
    seen: BTreeMap<GameId, u64>,
}

/// A process's parent, for matching a game's windows by process tree. Swapped in tests.
pub type ParentOf<'a> = &'a dyn Fn(i32) -> Option<i32>;

/// `/proc/<pid>/stat`'s parent pid.
pub fn proc_parent(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid ...`; comm may hold spaces and parentheses
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `pid` is `ancestor` or one of its descendants.
pub fn descends(pid: i32, ancestor: i32, parent: ParentOf) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if p == ancestor {
            return true;
        }
        match parent(p) {
            Some(next) if next > 1 && next != p => p = next,
            _ => return false,
        }
    }
    false
}

fn normalize(id: &str) -> String {
    id.trim_end_matches(".desktop").to_lowercase()
}

/// Whether `window` is `game`'s own window: Steam's `steam_app_<appid>` class (a game running
/// in desktop Steam, or under Proton outside gamescope), or for a desktop entry its app id or a
/// window of the process we started.
pub fn is_games_window(game: &Game, window: &Window, pid: Option<i32>, parent: ParentOf) -> bool {
    let app_id = window.app_id.as_deref().unwrap_or("");
    match &game.launch {
        Launch::Steam { appid } | Launch::SteamShortcut { appid, .. } => {
            app_id == format!("steam_app_{appid}")
        }
        Launch::Desktop { id, .. } => {
            let want = normalize(id);
            let have = normalize(app_id);
            let last = want.rsplit('.').next().unwrap_or(&want);
            (!have.is_empty() && (have == want || have == last))
                || matches!((pid, window.pid), (Some(a), Some(w)) if descends(w, a, parent))
        }
    }
}

/// Whether the owner check's answer is this game holding the pad.
pub fn owner_is(game: &Game, owner: &Owner, pid: Option<i32>, parent: ParentOf) -> bool {
    let Owner::Game {
        pid: holder, app_id, ..
    } = owner
    else {
        return false;
    };
    match &game.launch {
        Launch::Steam { appid } | Launch::SteamShortcut { appid, .. } => {
            app_id.as_deref().and_then(|a| a.trim().parse::<u32>().ok()) == Some(*appid)
        }
        Launch::Desktop { .. } => pid.is_some_and(|p| descends(*holder, p, parent)),
    }
}

/// The command that starts a game (the games service's).
pub fn argv(game: &Game) -> Vec<String> {
    game.launch.argv()
}

impl Launches {
    pub fn phase(&self, id: &GameId) -> Option<&Phase> {
        self.phases.get(id)
    }

    pub fn any_starting(&self) -> bool {
        self.phases.values().any(|p| matches!(p, Phase::Starting { .. }))
    }

    pub fn any(&self) -> bool {
        !self.phases.is_empty()
    }

    /// A launch began: `pid` is the process started for it (desktop entries).
    pub fn start(&mut self, game: &Game, windows: &[Window], pid: Option<i32>, now: Instant) {
        self.phases.insert(
            game.id.clone(),
            Phase::Starting {
                since: now,
                before: windows.iter().map(|w| w.id).collect(),
                pid,
            },
        );
    }

    /// What the tile says now.
    pub fn state(&self, game: &Game, windows: &[Window], parent: ParentOf) -> TileState {
        match self.phases.get(&game.id) {
            Some(Phase::Starting { .. }) => return TileState::Starting,
            Some(Phase::Failed { .. }) => return TileState::Failed,
            None => {}
        }
        if let Some(w) = windows.iter().find(|w| is_games_window(game, w, None, parent)) {
            return TileState::Running(w.id);
        }
        match self.seen.get(&game.id) {
            Some(&id) if windows.iter().any(|w| w.id == id) => TileState::Running(id),
            _ => TileState::Idle,
        }
    }

    /// Fold in the windows, the owner check and the time. Returns the games that just showed
    /// up (the shell steps out of pad mode for them by itself, through the owner check).
    pub fn settle(
        &mut self,
        games: &[Game],
        windows: &[Window],
        owner: &Owner,
        focused: Option<u64>,
        now: Instant,
        parent: ParentOf,
    ) -> Vec<GameId> {
        let mut started = Vec::new();
        let mut seen = Vec::new();
        self.phases.retain(|id, phase| match phase {
            Phase::Starting { since, before, pid } => {
                let Some(game) = games.iter().find(|g| &g.id == id) else {
                    return now.duration_since(*since) < TIMEOUT;
                };
                let mut new = windows.iter().filter(|w| !before.contains(&w.id));
                // its own window first, else any new window (gamescope, a launcher, Steam's
                // dialogs): the home has the keyboard exclusively, so it must step aside for
                // whatever the launch put up
                let own = new.clone().find(|w| is_games_window(game, w, *pid, parent));
                if let Some(w) = own.or_else(|| new.next()) {
                    // Steam's own window isn't the game's: resume must not land there
                    if !is_steam_client(w) {
                        seen.push((id.clone(), w.id));
                    }
                    started.push(id.clone());
                    return false;
                }
                if owner_is(game, owner, *pid, parent) {
                    // it holds the pad while its window is focused: that's the window
                    if let Some(f) = owner_window(owner).or(focused) {
                        seen.push((id.clone(), f));
                    }
                    started.push(id.clone());
                    return false;
                }
                if now.duration_since(*since) >= TIMEOUT {
                    *phase = Phase::Failed { at: now };
                }
                true
            }
            Phase::Failed { at } => now.duration_since(*at) < FAILED_FOR,
        });
        // a game that holds the pad now remembers its window, launched from here or not
        if let (Owner::Game { .. }, Some(f)) = (owner, owner_window(owner).or(focused)) {
            for g in games {
                if owner_is(g, owner, None, parent) {
                    seen.push((g.id.clone(), f));
                }
            }
        }
        self.seen.extend(seen);
        self.seen.retain(|_, w| windows.iter().any(|x| x.id == *w));
        started
    }
}

/// Steam's client window (`steam`), which a launch may bring up before the game.
fn is_steam_client(window: &Window) -> bool {
    window
        .app_id
        .as_deref()
        .is_some_and(|a| a.eq_ignore_ascii_case("steam"))
}

fn owner_window(owner: &Owner) -> Option<u64> {
    match owner {
        Owner::Game { window, .. } => *window,
        Owner::Fullscreen { window } => Some(*window),
        Owner::Free => None,
    }
}

/// `argv` in a transient scope of the user's systemd (`systemd-run --user --scope`), so a game
/// lives in its own cgroup and outlives the shell: started straight from the shell it sits in
/// the shell unit's cgroup, which systemd kills when the shell dies or restarts. `--scope`
/// execs the command itself, so the pid we get is still the game's. `None` when there is no
/// user manager to ask (the headless harness): the game is then started as it is.
pub fn scoped(argv: &[String], name: &str, runtime_dir: Option<&std::path::Path>) -> Option<Vec<String>> {
    let bus = runtime_dir?.join("systemd/private");
    if !bus.exists() {
        return None;
    }
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut scoped = vec![
        "systemd-run".to_owned(),
        "--user".into(),
        "--scope".into(),
        "--collect".into(),
        "--quiet".into(),
        format!("--unit=app-hecate_shell-{name}-{stamp:x}"),
        "--".into(),
    ];
    scoped.extend(argv.iter().cloned());
    Some(scoped)
}

/// Starts `argv` detached, in its own scope where there is a user manager ([`scoped`]), and
/// returns its pid.
pub fn spawn(argv: &[String], name: &str) -> Option<i32> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    match scoped(argv, name, runtime.as_deref()) {
        Some(scoped) => spawn_plain(&scoped),
        None => spawn_plain(argv),
    }
}

fn spawn_plain(argv: &[String]) -> Option<i32> {
    use std::process::{Command, Stdio};
    let (program, args) = argv.split_first()?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(home) = std::env::var_os("HOME") {
        cmd.current_dir(home);
    }
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    match cmd.spawn() {
        Ok(mut child) => {
            let pid = child.id() as i32;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Some(pid)
        }
        Err(e) => {
            tracing::warn!("padHome: {program}: {e}");
            None
        }
    }
}
