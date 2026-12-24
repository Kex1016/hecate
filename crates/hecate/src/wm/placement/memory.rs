//! What hecate remembers about windows from one login to the next, kept in
//! `$XDG_STATE_HOME/hecate/windows.json`: where each app's windows were, what apps asked to have
//! kept (xdg-session-management), and which windows were open last.
//!
//! Window titles are only kept as a hash: they say what someone reads and writes.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};
use smithay::utils::{Logical, Rectangle, Size};

use crate::wm::Maximized;
use crate::wm::snap::layout::{UNIT, Zone};

const VERSION: u32 = 1;
/// The most that is kept; what was used longest ago goes first.
const APPS: usize = 256;
/// Windows of one app that opened beside another of its windows, by their title.
const TITLES: usize = 16;
const SESSIONS: usize = 256;
/// Sessions of one sandboxed app, which could otherwise push out everyone else's.
const SESSIONS_PER_SANDBOX: usize = 16;
const SESSION_WINDOWS: usize = 64;
/// Longer names are not kept.
const NAME: usize = 256;
const OPEN: usize = 128;
/// A larger file isn't hecate's.
const FILE: u64 = 32 << 20;
/// No window or screen is larger, and nothing is farther out.
const EXTENT: i32 = 1 << 16;

/// A window's place on a screen: its content, without the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The screen's size in logical pixels.
    pub screen: [i32; 2],
    /// Left, top, width and height, from the screen's top left corner.
    pub rect: [i32; 4],
}

impl Place {
    pub fn new(rect: Rectangle<i32, Logical>, screen: Rectangle<i32, Logical>) -> Place {
        let loc = rect.loc - screen.loc;
        Place {
            screen: [screen.size.w, screen.size.h],
            rect: [loc.x, loc.y, rect.size.w, rect.size.h],
        }
    }

    pub fn screen(&self) -> Rectangle<i32, Logical> {
        let [w, h] = self.screen;
        Rectangle::from_size((w, h).into())
    }

    pub fn size(&self) -> Size<i32, Logical> {
        let [_, _, w, h] = self.rect;
        (w, h).into()
    }

    pub fn rect(&self) -> Rectangle<i32, Logical> {
        let [x, y, ..] = self.rect;
        Rectangle::new((x, y).into(), self.size())
    }

    fn is_sane(&self) -> bool {
        let [x, y, w, h] = self.rect;
        let len = |v: i32| (1..=EXTENT).contains(&v);
        len(w)
            && len(h)
            && self.screen.into_iter().all(len)
            && [x, y].iter().all(|v| v.unsigned_abs() <= EXTENT as u32)
    }
}

/// A window as it was.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Its own place, also while it fills the screen or a part of it.
    pub place: Option<Place>,
    pub output: Option<String>,
    /// 1-based, on its output with a set of workspaces for each.
    pub workspace: Option<usize>,
    pub maximized: Maximized,
    pub minimized: bool,
    /// The part of the screen it is snapped to, as [`Zone`]'s left, top, right and bottom.
    pub snapped: Option<[i32; 4]>,
}

impl WindowState {
    pub fn zone(&self) -> Option<Zone> {
        self.snapped.map(|[x0, y0, x1, y1]| Zone { x0, y0, x1, y1 })
    }

    fn clean(&mut self) {
        self.place = self.place.filter(Place::is_sane);
        self.snapped = self.snapped.filter(|&[x0, y0, x1, y1]| {
            let share = 0..=UNIT;
            x0 < x1 && y0 < y1 && [x0, y0, x1, y1].iter().all(|v| share.contains(v))
        });
    }
}

/// One app's places.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct App {
    used: u64,
    /// Where a window was that opened with no other of the app's there.
    main: Option<Place>,
    /// By the hash of the title a window opened with, the last used one last.
    titled: Vec<(String, Place)>,
}

/// An xdg-session-management session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Session {
    used: u64,
    /// The sandboxed app it belongs to.
    owner: Option<String>,
    windows: BTreeMap<String, WindowState>,
}

/// A window that is open, or was when the session ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenWindow {
    pub app_id: String,
    /// The Flatpak app it belongs to.
    pub sandbox_app_id: Option<String>,
    /// The hash of the title it opened with.
    pub title: String,
    pub state: WindowState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Last {
    pub windows: Vec<OpenWindow>,
    /// The apps are being opened again. A session that ends without taking this back died of it.
    pub reopening: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    version: u32,
    /// Counts uses, to know what was used last.
    clock: u64,
    places: BTreeMap<String, App>,
    sessions: BTreeMap<String, Session>,
    pub last: Last,
}

/// A title as it is kept (FNV-1a, 64 bits).
pub fn title_hash(title: &str) -> String {
    let hash = title.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

impl Memory {
    /// The file's memory. A file that can't be read is as good as none.
    pub fn load(path: &Path) -> Memory {
        let read = || -> std::io::Result<Memory> {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)?;
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other("not a file"));
            }
            let mut body = Vec::new();
            file.take(FILE).read_to_end(&mut body)?;
            Ok(serde_json::from_slice(&body)?)
        };
        match read() {
            Ok(mut memory) if memory.version == VERSION => {
                memory.clean();
                memory
            }
            Ok(memory) => {
                tracing::warn!("{}: version {} is not known", path.display(), memory.version);
                Memory::default()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Memory::default(),
            Err(e) => {
                tracing::warn!("not remembering windows from {}: {e}", path.display());
                Memory::default()
            }
        }
    }

    /// Drop what hecate would not have written.
    fn clean(&mut self) {
        for app in self.places.values_mut() {
            app.main = app.main.filter(Place::is_sane);
            app.titled.retain(|(_, p)| p.is_sane());
        }
        for session in self.sessions.values_mut() {
            session.windows.values_mut().for_each(WindowState::clean);
        }
        self.last.windows.truncate(OPEN);
        for w in &mut self.last.windows {
            w.state.clean();
        }
    }

    pub fn body(&mut self) -> Vec<u8> {
        self.version = VERSION;
        serde_json::to_vec(self).unwrap_or_default()
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Where a window of `app` that opened with this title was. A title that isn't known stands
    /// for the app's first window, and for no other.
    pub fn place(&self, app: &str, title: &str, first: bool) -> Option<Place> {
        let app = self.places.get(app)?;
        let titled = app.titled.iter().find(|(t, _)| t == title).map(|(_, p)| *p);
        titled.or(app.main.filter(|_| first))
    }

    pub fn remember(&mut self, app: &str, title: &str, first: bool, place: Place) {
        if app.is_empty() || app.len() > NAME {
            return;
        }
        let used = self.tick();
        let entry = self.places.entry(app.to_owned()).or_default();
        entry.used = used;
        if first {
            entry.main = Some(place);
        }
        entry.titled.retain(|(t, _)| t != title);
        entry.titled.push((title.to_owned(), place));
        if entry.titled.len() > TITLES {
            entry.titled.remove(0);
        }
        if self.places.len() > APPS {
            let oldest = self.places.iter().min_by_key(|(_, a)| a.used);
            if let Some(oldest) = oldest.map(|(k, _)| k.clone()) {
                self.places.remove(&oldest);
            }
        }
    }

    /// Whether `owner` has a session with this id that something is kept for.
    pub fn has_session(&self, id: &str, owner: Option<&str>) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|s| s.owner.as_deref() == owner && !s.windows.is_empty())
    }

    pub fn session_window(&self, id: &str, name: &str) -> Option<&WindowState> {
        self.sessions.get(id)?.windows.get(name)
    }

    /// Keep a session's window. Returns whether that changed anything. `live` are the ids in use
    /// now, which aren't dropped to make room.
    pub fn keep_window(
        &mut self,
        id: &str,
        owner: Option<&str>,
        name: &str,
        state: WindowState,
        live: &[String],
    ) -> bool {
        if name.len() > NAME || self.session_window(id, name) == Some(&state) {
            return false;
        }
        if let Some(session) = self.sessions.get(id) {
            if session.windows.len() >= SESSION_WINDOWS && !session.windows.contains_key(name) {
                return false;
            }
        } else if !self.make_room(owner, live) {
            return false;
        }
        let used = self.tick();
        let session = self.sessions.entry(id.to_owned()).or_default();
        session.used = used;
        session.owner = owner.map(str::to_owned);
        session.windows.insert(name.to_owned(), state);
        true
    }

    /// Whether one more session of `owner` can be kept, dropping what was used longest ago. When
    /// all of them are in use the new one isn't kept: an app decides itself how many it uses, so
    /// that must not cost another app its own.
    fn make_room(&mut self, owner: Option<&str>, live: &[String]) -> bool {
        let of_owner = |s: &Session| s.owner.as_deref() == owner;
        if owner.is_some() && self.sessions.values().filter(|s| of_owner(s)).count() >= SESSIONS_PER_SANDBOX {
            return self.drop_oldest(live, of_owner);
        }
        self.sessions.len() < SESSIONS || self.drop_oldest(live, |_| true)
    }

    fn drop_oldest(&mut self, live: &[String], among: impl Fn(&Session) -> bool) -> bool {
        let idle = self
            .sessions
            .iter()
            .filter(|(id, s)| !live.contains(id) && among(s));
        let oldest = idle.min_by_key(|(_, s)| s.used).map(|(id, _)| id.clone());
        oldest.is_some_and(|id| self.sessions.remove(&id).is_some())
    }

    pub fn forget_session(&mut self, id: &str) -> bool {
        self.sessions.remove(id).is_some()
    }

    pub fn forget_window(&mut self, id: &str, name: &str) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        let gone = session.windows.remove(name).is_some();
        if session.windows.is_empty() {
            self.sessions.remove(id);
        }
        gone
    }

    pub fn rename_window(&mut self, id: &str, from: &str, to: &str) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        let Some(state) = session.windows.remove(from) else {
            return false;
        };
        if to.len() <= NAME {
            session.windows.insert(to.to_owned(), state);
        }
        true
    }

    pub fn set_last(&mut self, mut windows: Vec<OpenWindow>) -> bool {
        windows.truncate(OPEN);
        if self.last.windows == windows {
            return false;
        }
        self.last.windows = windows;
        true
    }
}

/// `$XDG_STATE_HOME/hecate/windows.json`.
pub fn default_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("hecate/windows.json"))
}

fn write(path: &Path, body: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(body)?;
        // the rename must not reach the disk before what it names
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Writes the file on a thread of its own: a slow disk must not hold up a frame.
#[derive(Debug)]
pub struct Writer {
    bodies: Option<mpsc::Sender<Vec<u8>>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn new(path: PathBuf) -> std::io::Result<Writer> {
        let (bodies, inbox) = mpsc::channel::<Vec<u8>>();
        let thread = std::thread::Builder::new()
            .name("window-memory".into())
            .spawn(move || {
                while let Ok(mut body) = inbox.recv() {
                    while let Ok(newer) = inbox.try_recv() {
                        body = newer;
                    }
                    if let Err(e) = write(&path, &body) {
                        tracing::warn!("not remembering windows in {}: {e}", path.display());
                    }
                }
            })?;
        Ok(Writer {
            bodies: Some(bodies),
            thread: Some(thread),
        })
    }

    pub fn send(&self, body: Vec<u8>) {
        if let Some(bodies) = &self.bodies {
            let _ = bodies.send(body);
        }
    }
}

impl Drop for Writer {
    /// Waits for what was sent to be written.
    fn drop(&mut self) {
        self.bodies = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: i32) -> Place {
        Place {
            screen: [1920, 1080],
            rect: [x, 0, 800, 600],
        }
    }

    fn state(x: i32) -> WindowState {
        WindowState {
            place: Some(place(x)),
            ..Default::default()
        }
    }

    #[test]
    fn a_second_kind_of_window_has_its_own_place() {
        let mut m = Memory::default();
        m.remember("browser", "main", true, place(1));
        m.remember("browser", "picture in picture", false, place(2));
        assert_eq!(m.place("browser", "main", true), Some(place(1)));
        assert_eq!(m.place("browser", "picture in picture", false), Some(place(2)));
        assert_eq!(
            m.place("browser", "a page", true),
            Some(place(1)),
            "the app's first"
        );
        assert_eq!(m.place("browser", "a page", false), None);
        assert_eq!(m.place("editor", "main", true), None);
    }

    #[test]
    fn what_was_used_longest_ago_goes_first() {
        let mut m = Memory::default();
        for i in 0..APPS {
            m.remember(&format!("app{i}"), "t", true, place(1));
        }
        m.remember("app0", "t", true, place(2));
        m.remember("new", "t", true, place(3));
        assert_eq!(m.places.len(), APPS);
        assert!(m.place("app0", "t", true).is_some());
        assert!(m.place("app1", "t", true).is_none());

        for i in 0..=TITLES {
            m.remember("new", &format!("t{i}"), false, place(4));
        }
        assert_eq!(m.places["new"].titled.len(), TITLES);
    }

    #[test]
    fn a_sandboxed_app_pushes_out_only_its_own_sessions() {
        let mut m = Memory::default();
        m.keep_window("mine", None, "w", state(1), &[]);
        let live = vec!["s0".to_owned()];
        for i in 0..500 {
            m.keep_window(&format!("s{i}"), Some("flatpak/x"), "w", state(1), &live);
        }
        assert!(m.has_session("mine", None));
        assert!(m.has_session("s0", Some("flatpak/x")), "in use");
        assert!(m.has_session("s499", Some("flatpak/x")));
        assert_eq!(m.sessions.len(), SESSIONS_PER_SANDBOX + 1);
        assert!(!m.has_session("mine", Some("flatpak/x")), "not its own");
    }

    /// What is in use isn't dropped, so an app that holds on to everything gets no more than its
    /// share either.
    #[test]
    fn sessions_in_use_count_too() {
        let mut m = Memory::default();
        m.keep_window("mine", None, "w", state(1), &[]);
        let mut live = Vec::new();
        for i in 0..SESSIONS + 50 {
            live.push(format!("s{i}"));
            m.keep_window(&live[i], Some("flatpak/x"), "w", state(1), &live);
        }
        assert!(m.has_session("mine", None));
        assert_eq!(m.sessions.len(), SESSIONS_PER_SANDBOX + 1);
        assert!(
            m.keep_window("s0", Some("flatpak/x"), "w", state(2), &live),
            "kept already"
        );

        for i in 0..SESSIONS + 50 {
            live.push(format!("t{i}"));
            m.keep_window(&format!("t{i}"), None, "w", state(1), &live);
        }
        assert_eq!(m.sessions.len(), SESSIONS);
    }

    #[test]
    fn a_session_holds_so_many_windows() {
        let mut m = Memory::default();
        for i in 0..SESSION_WINDOWS + 5 {
            m.keep_window("s", None, &format!("w{i}"), state(1), &[]);
        }
        assert_eq!(m.sessions["s"].windows.len(), SESSION_WINDOWS);
        assert!(!m.keep_window("s", None, &"n".repeat(NAME + 1), state(1), &[]));
        assert!(
            m.keep_window("s", None, "w0", state(2), &[]),
            "one it has still changes"
        );
        assert!(!m.keep_window("s", None, "w0", state(2), &[]), "the same again");
    }

    #[test]
    fn nonsense_in_the_file_is_left_out() {
        let dir = std::env::temp_dir().join(format!("hecate-window-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("windows.json");
        assert_eq!(Memory::load(&path), Memory::default(), "no file");

        let mut m = Memory::default();
        m.remember("app", "t", true, place(7));
        let mut huge = place(0);
        huge.rect[2] = i32::MAX;
        m.remember("app", "huge", false, huge);
        let mut far = place(0);
        far.rect[0] = i32::MIN;
        m.remember("app", "far", false, far);
        m.keep_window(
            "s",
            None,
            "w",
            WindowState {
                snapped: Some([5, 0, 1, UNIT]),
                place: Some(huge),
                ..Default::default()
            },
            &[],
        );
        write(&path, &m.body()).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "only for its user");
        let back = Memory::load(&path);
        assert_eq!(back.place("app", "t", true), Some(place(7)));
        assert_eq!(back.place("app", "huge", false), None);
        assert_eq!(back.session_window("s", "w"), Some(&WindowState::default()));

        for body in ["", "[]", "{\"version\":2}", "{\"version\":1,\"places\":3}"] {
            std::fs::write(&path, body).unwrap();
            assert_eq!(Memory::load(&path), Memory::default(), "{body:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
