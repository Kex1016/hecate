//! ScreenCast restore tokens (plan part 1, "Permissions and restore").
//!
//! When the person turns "remember" on, Start hands the frontend `restore_data` =
//! `("hecate", 1, <token>)`. The token is an opaque random id; what it means is kept here:
//! the app it was given to, and what was shared, by identity rather than by connector or
//! window id, so a reboot or a renamed connector still restores:
//!
//! - an output by make, model and serial (by make, model and connector when it has no serial);
//! - a window by app id and title. When the title changed, what the app shows may have too (a
//!   terminal in another folder, a browser on another page), so it is never restored: the picker
//!   opens with the app's window selected, if it has only one ([`Missing::guess`]).
//!
//! Tokens for `persist_mode` 2 live in `$XDG_STATE_HOME/hecate-crossroads/restore.json`
//! (0600); `persist_mode` 1 ones only in memory, for as long as Crossroads runs. A token is
//! only good for the app it was given to: another app (another app id) replaying it gets the
//! picker. Anything that can't be found asks again.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use hecate_ipc::{Output, Window};
use hecate_lens::CursorMode;
use serde::{Deserialize, Serialize};

/// The vendor string in `restore_data`.
pub const VENDOR: &str = "hecate";
/// The version in `restore_data`.
pub const VERSION: u32 = 1;
/// At most this many tokens are kept per app; the least recently used go first.
pub const PER_APP: usize = 16;

/// One remembered source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Remembered {
    Output {
        make: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        serial: Option<String>,
        /// The connector when it was shared: only used when there is no serial.
        name: String,
    },
    Window {
        app_id: String,
        title: String,
    },
}

impl Remembered {
    pub fn of_output(o: &Output) -> Remembered {
        Remembered::Output {
            make: o.make.clone(),
            model: o.model.clone(),
            serial: o.serial.clone().filter(|s| !s.trim().is_empty()),
            name: o.name.clone(),
        }
    }

    pub fn of_window(w: &Window) -> Remembered {
        Remembered::Window {
            app_id: w.app_id.clone().unwrap_or_default(),
            title: w.title.clone().unwrap_or_default(),
        }
    }

    /// How the person knows it ("DP-1", "kitty: ~/src/hecate").
    pub fn label(&self) -> String {
        match self {
            Remembered::Output {
                make, model, name, ..
            } => {
                let what = format!("{make} {model}").trim().to_owned();
                if what.is_empty() {
                    name.clone()
                } else {
                    format!("{name} ({what})")
                }
            }
            Remembered::Window { app_id, title } => match (app_id.is_empty(), title.is_empty()) {
                (false, false) => format!("{app_id}: {title}"),
                (false, true) => app_id.clone(),
                _ => title.clone(),
            },
        }
    }
}

/// A source found again: what to capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Output(String),
    Window(u64),
}

/// What a remembered RemoteDesktop or InputCapture grant allows besides its sources. A
/// ScreenCast token has none, and only answers ScreenCast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Grant {
    Desktop {
        keyboard: bool,
        pointer: bool,
        touch: bool,
        clipboard: bool,
    },
    Capture {
        keyboard: bool,
        pointer: bool,
    },
}

/// What a token stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<Grant>,
    pub app_id: String,
    pub sources: Vec<Remembered>,
    pub cursor: CursorMode,
    /// Seconds since the epoch.
    pub created: u64,
    pub last_used: u64,
    /// `persist_mode` it was given under (1 or 2).
    pub persist_mode: u32,
}

/// A remembered choice that isn't all there any more, so the person is asked again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// The first source that is gone.
    pub gone: Remembered,
    /// What to preselect in the picker: the sources still there, and for a window whose title
    /// changed the only window its app has. Never shared without asking.
    pub guess: Vec<Found>,
}

/// Find every remembered source among what is there now, or say what is missing.
pub fn resolve(
    sources: &[Remembered],
    outputs: &BTreeMap<String, Output>,
    windows: &[Window],
) -> Result<Vec<Found>, Missing> {
    // Each thing once: two remembered windows with the same title need two windows.
    let mut taken: Vec<Found> = Vec::new();
    let mut take = |f: Option<Found>| {
        let f = f.filter(|f| !taken.contains(f))?;
        taken.push(f.clone());
        Some(f)
    };
    let mut free = windows.to_vec();
    let found: Vec<Option<Found>> = sources
        .iter()
        .map(|r| {
            let f = take(find(r, outputs, &free));
            if let Some(Found::Window(id)) = &f {
                free.retain(|w| w.id != *id);
            }
            f
        })
        .collect();
    match found.iter().position(Option::is_none) {
        None => Ok(found.into_iter().flatten().collect()),
        Some(i) => Err(Missing {
            gone: sources[i].clone(),
            guess: sources
                .iter()
                .zip(found)
                .filter_map(|(r, f)| f.or_else(|| take(guess(r, windows))))
                .collect(),
        }),
    }
}

/// The only window of a remembered window's app.
fn guess(r: &Remembered, windows: &[Window]) -> Option<Found> {
    let Remembered::Window { app_id, .. } = r else {
        return None;
    };
    let mut of_app = windows
        .iter()
        .filter(|w| !app_id.is_empty() && w.app_id.as_deref() == Some(app_id));
    match (of_app.next(), of_app.next()) {
        (Some(only), None) => Some(Found::Window(only.id)),
        _ => None,
    }
}

fn find(r: &Remembered, outputs: &BTreeMap<String, Output>, windows: &[Window]) -> Option<Found> {
    match r {
        Remembered::Output {
            make,
            model,
            serial,
            name,
        } => {
            let same = |o: &&Output| &o.make == make && &o.model == model && o.logical.is_some();
            let found = match serial {
                Some(serial) => outputs
                    .values()
                    .filter(same)
                    .find(|o| o.serial.as_deref() == Some(serial.as_str())),
                // No serial: two identical monitors can only be told apart by connector.
                None => {
                    let candidates: Vec<&Output> = outputs.values().filter(same).collect();
                    match candidates.as_slice() {
                        [only] => Some(*only),
                        many => many.iter().copied().find(|o| &o.name == name),
                    }
                }
            };
            found.map(|o| Found::Output(o.name.clone()))
        }
        Remembered::Window { app_id, title } => windows
            .iter()
            .find(|w| {
                w.app_id.as_deref().unwrap_or_default() == app_id
                    && w.title.as_deref().unwrap_or_default() == title
            })
            .map(|w| Found::Window(w.id)),
    }
}

/// The tokens.
pub struct Store {
    path: Option<PathBuf>,
    persistent: HashMap<String, Entry>,
    transient: HashMap<String, Entry>,
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    version: u32,
    tokens: HashMap<String, Entry>,
}

/// `$XDG_STATE_HOME/hecate-crossroads/restore.json`.
pub fn default_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("hecate-crossroads").join("restore.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 128 random bits as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    // SAFETY: the buffer is valid for its length.
    let got = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if got != bytes.len() as isize {
        // getrandom(2) doesn't fail on Linux for 16 bytes; this is belt and braces.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes = (t ^ ((std::process::id() as u128) << 64)).to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Store {
    /// Load from `path` (`None`: memory only, for tests). A broken file starts empty.
    pub fn load(path: Option<PathBuf>) -> Store {
        let persistent = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| match serde_json::from_str::<File>(&t) {
                Ok(f) => Some(f.tokens),
                Err(e) => {
                    tracing::warn!("restore tokens: {e}; starting over");
                    None
                }
            })
            .unwrap_or_default();
        Store {
            path,
            persistent,
            transient: HashMap::new(),
        }
    }

    /// The entry `token` stands for, if it was given to `app_id`.
    pub fn lookup(&self, token: &str, app_id: &str) -> Option<&Entry> {
        let entry = self.persistent.get(token).or_else(|| self.transient.get(token))?;
        if entry.app_id != app_id {
            tracing::warn!(
                "restore token of {:?} replayed by {app_id:?}: asking instead",
                entry.app_id
            );
            return None;
        }
        Some(entry)
    }

    /// Remember `sources` for `app_id` under a new token (or `reuse`, the token it came back
    /// with, when it is the same app's). Returns the token.
    pub fn remember(
        &mut self,
        app_id: &str,
        sources: Vec<Remembered>,
        cursor: CursorMode,
        persist_mode: u32,
        reuse: Option<&str>,
    ) -> String {
        self.remember_grant(app_id, sources, cursor, persist_mode, reuse, None)
    }

    /// [`remember`](Store::remember) for a RemoteDesktop or InputCapture grant.
    pub fn remember_grant(
        &mut self,
        app_id: &str,
        sources: Vec<Remembered>,
        cursor: CursorMode,
        persist_mode: u32,
        reuse: Option<&str>,
        grant: Option<Grant>,
    ) -> String {
        let token = reuse
            .filter(|t| self.lookup(t, app_id).is_some())
            .map(str::to_owned)
            .unwrap_or_else(new_token);
        self.persistent.remove(&token);
        self.transient.remove(&token);
        let created = now();
        let entry = Entry {
            grant,
            app_id: app_id.to_owned(),
            sources,
            cursor,
            created,
            last_used: created,
            persist_mode,
        };
        if persist_mode >= 2 {
            self.persistent.insert(token.clone(), entry);
            prune(&mut self.persistent, app_id);
            self.save();
        } else {
            self.transient.insert(token.clone(), entry);
            prune(&mut self.transient, app_id);
        }
        token
    }

    /// Mark `token` used now.
    /// A remembered grant of `app_id` that `wanted` accepts (InputCapture asks once per app,
    /// whatever token the app brings).
    /// The latest grant `app_id` was given that `wanted` accepts. Never for app id `""`: every
    /// host app the frontend can't name shares it, so one "allow" would answer for all of them
    /// (X3 #4).
    pub fn grant_of(&self, app_id: &str, wanted: impl Fn(&Grant) -> bool) -> Option<(String, Entry)> {
        if app_id.is_empty() {
            return None;
        }
        self.persistent
            .iter()
            .chain(&self.transient)
            .filter(|(_, e)| e.app_id == app_id && e.grant.as_ref().is_some_and(&wanted))
            .max_by_key(|(_, e)| e.last_used)
            .map(|(t, e)| (t.clone(), e.clone()))
    }

    pub fn touch(&mut self, token: &str) {
        if let Some(e) = self.persistent.get_mut(token) {
            e.last_used = now();
            self.save();
        } else if let Some(e) = self.transient.get_mut(token) {
            e.last_used = now();
        }
    }

    /// Forget a token (Lens's "undo").
    pub fn forget(&mut self, token: &str) -> bool {
        let gone = self.transient.remove(token).is_some();
        if self.persistent.remove(token).is_some() {
            self.save();
            return true;
        }
        gone
    }

    /// Every token, for Lens.
    pub fn all(&self) -> Vec<(String, Entry)> {
        let mut v: Vec<(String, Entry)> = self
            .persistent
            .iter()
            .chain(&self.transient)
            .map(|(t, e)| (t.clone(), e.clone()))
            .collect();
        v.sort_by_key(|(_, e)| std::cmp::Reverse(e.last_used));
        v
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let file = File {
            version: VERSION,
            tokens: self.persistent.clone(),
        };
        if let Err(e) = write_private(path, &serde_json::to_vec_pretty(&file).unwrap_or_default()) {
            tracing::warn!("restore tokens: {}: {e}", path.display());
        }
    }
}

/// Keep the `PER_APP` most recently used tokens of `app_id`.
fn prune(map: &mut HashMap<String, Entry>, app_id: &str) {
    let mut mine: Vec<(String, u64)> = map
        .iter()
        .filter(|(_, e)| e.app_id == app_id)
        .map(|(t, e)| (t.clone(), e.last_used))
        .collect();
    if mine.len() <= PER_APP {
        return;
    }
    mine.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
    for (t, _) in mine.into_iter().skip(PER_APP) {
        map.remove(&t);
    }
}

/// Write `bytes` to `path` atomically, 0600, in a 0700 directory.
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // two writes at once each have their own
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{}.{}-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp"),
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, model: &str, serial: Option<&str>) -> Output {
        serde_json::from_value(serde_json::json!({
            "name": name, "make": "Dell", "model": model, "serial": serial,
            "physical_size": null, "modes": [], "current_mode": null,
            "vrr_supported": false, "vrr_enabled": false,
            "logical": { "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "normal" },
            "is_focused": false, "usable_area": null
        }))
        .unwrap()
    }

    fn window(id: u64, app: &str, title: &str) -> Window {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "app_id": app, "pid": null, "workspace_id": 1,
            "is_focused": false, "is_floating": false, "is_urgent": false,
            "layout": { "pos_in_scrolling_layout": null, "tile_size": [0.0, 0.0], "window_size": [0, 0],
                        "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0] },
            "output": null, "geometry": { "x": 0, "y": 0, "width": 10, "height": 10 },
            "stacking": 0, "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
            "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": false
        }))
        .unwrap()
    }

    fn outputs(list: Vec<Output>) -> BTreeMap<String, Output> {
        list.into_iter().map(|o| (o.name.clone(), o)).collect()
    }

    #[test]
    fn outputs_follow_their_serial_not_the_connector() {
        let before = output("DP-1", "U2720Q", Some("ABC"));
        let r = Remembered::of_output(&before);
        // Plugged into another port.
        let now = outputs(vec![
            output("DP-3", "U2720Q", Some("ABC")),
            output("DP-1", "U2720Q", Some("XYZ")),
        ]);
        assert_eq!(
            resolve(std::slice::from_ref(&r), &now, &[]),
            Ok(vec![Found::Output("DP-3".into())])
        );
        let gone = outputs(vec![output("DP-1", "U2720Q", Some("XYZ"))]);
        assert_eq!(
            resolve(std::slice::from_ref(&r), &gone, &[]),
            Err(Missing {
                gone: r,
                guess: vec![]
            })
        );
        // No serials: the connector tells identical monitors apart.
        let r = Remembered::of_output(&output("HDMI-A-1", "P2419", None));
        let twins = outputs(vec![
            output("HDMI-A-1", "P2419", None),
            output("HDMI-A-2", "P2419", None),
        ]);
        assert_eq!(
            resolve(&[r], &twins, &[]),
            Ok(vec![Found::Output("HDMI-A-1".into())])
        );
    }

    #[test]
    fn windows_by_app_and_title_never_a_guess() {
        let r = Remembered::of_window(&window(7, "kitty", "~/src/hecate"));
        let ws = [window(3, "kitty", "~/src/hecate"), window(4, "zen", "github")];
        assert_eq!(
            resolve(std::slice::from_ref(&r), &BTreeMap::new(), &ws),
            Ok(vec![Found::Window(3)])
        );
        // The title moved on: never without asking, but it is the only kitty, so the picker
        // may point at it.
        let ws = [window(5, "kitty", "~"), window(4, "zen", "github")];
        assert_eq!(
            resolve(std::slice::from_ref(&r), &BTreeMap::new(), &ws),
            Err(Missing {
                gone: r.clone(),
                guess: vec![Found::Window(5)]
            })
        );
        // Two kitties, neither with the title: no guess either.
        let ws = [window(5, "kitty", "~"), window(6, "kitty", "/tmp")];
        assert_eq!(
            resolve(std::slice::from_ref(&r), &BTreeMap::new(), &ws),
            Err(Missing {
                gone: r.clone(),
                guess: vec![]
            })
        );
        // Several sources, one gone: the others are preselected.
        let other = Remembered::of_window(&window(9, "zen", "github"));
        let ws = [window(4, "zen", "github")];
        assert_eq!(
            resolve(&[r.clone(), other], &BTreeMap::new(), &ws),
            Err(Missing {
                gone: r,
                guess: vec![Found::Window(4)]
            })
        );
        // Two of the same app: one window that is left is guessed once ...
        let kitty = |t: &str| Remembered::of_window(&window(0, "kitty", t));
        let (a, b) = (kitty("a"), kitty("b"));
        let ws = [window(7, "kitty", "c")];
        assert_eq!(
            resolve(&[a.clone(), b.clone()], &BTreeMap::new(), &ws)
                .unwrap_err()
                .guess,
            [Found::Window(7)]
        );
        // ... also when it is one of the two, whichever comes first ...
        let ws = [window(7, "kitty", "b")];
        let found = resolve(&[a.clone(), b], &BTreeMap::new(), &ws).unwrap_err();
        assert_eq!((found.gone, found.guess), (a.clone(), vec![Found::Window(7)]));
        // ... and two with one title need two windows.
        let twice = [a.clone(), a];
        let ws = [window(7, "kitty", "a")];
        assert!(resolve(&twice, &BTreeMap::new(), &ws).is_err());
        let ws = [window(7, "kitty", "a"), window(8, "kitty", "a")];
        assert_eq!(
            resolve(&twice, &BTreeMap::new(), &ws),
            Ok(vec![Found::Window(7), Found::Window(8)])
        );
    }

    #[test]
    fn tokens_belong_to_one_app_and_persist_only_for_mode_two() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x/restore.json");
        let mut store = Store::load(Some(path.clone()));
        let r = vec![Remembered::Window {
            app_id: "obs".into(),
            title: "t".into(),
        }];
        let t2 = store.remember("com.obsproject.Studio", r.clone(), CursorMode::Metadata, 2, None);
        let t1 = store.remember("zen", r.clone(), CursorMode::Embedded, 1, None);
        assert_eq!(t2.len(), 32);
        assert!(store.lookup(&t2, "com.obsproject.Studio").is_some());
        assert!(store.lookup(&t2, "zen").is_none(), "another app can't replay it");
        assert!(store.lookup(&t2, "").is_none());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let again = Store::load(Some(path.clone()));
        assert!(again.lookup(&t2, "com.obsproject.Studio").is_some());
        assert!(again.lookup(&t1, "zen").is_none(), "mode 1 lives in memory only");
        // Reusing a token keeps it; another app's token is not reused.
        let same = store.remember(
            "com.obsproject.Studio",
            r.clone(),
            CursorMode::Hidden,
            2,
            Some(&t2),
        );
        assert_eq!(same, t2);
        let other = store.remember("zen", r, CursorMode::Hidden, 2, Some(&t2));
        assert_ne!(other, t2);
        assert!(store.forget(&t2));
        assert!(
            Store::load(Some(path))
                .lookup(&t2, "com.obsproject.Studio")
                .is_none()
        );
    }

    #[test]
    fn an_unnamed_app_never_gets_a_grant_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(Some(dir.path().join("restore.json")));
        let capture = Grant::Capture {
            keyboard: true,
            pointer: true,
        };
        let any = |g: &Grant| matches!(g, Grant::Capture { .. });
        store.remember_grant(
            "org.deskflow.Deskflow",
            Vec::new(),
            CursorMode::Hidden,
            2,
            None,
            Some(capture),
        );
        store.remember_grant("", Vec::new(), CursorMode::Hidden, 1, None, Some(capture));
        assert!(store.grant_of("org.deskflow.Deskflow", any).is_some());
        assert!(
            store.grant_of("", any).is_none(),
            "app id \"\" is every unnamed host app: one allow mustn't answer for the rest"
        );
    }

    #[test]
    fn at_most_per_app_tokens() {
        let mut store = Store::load(None);
        for _ in 0..PER_APP + 5 {
            store.remember("a", vec![], CursorMode::Hidden, 1, None);
        }
        store.remember("b", vec![], CursorMode::Hidden, 1, None);
        assert_eq!(
            store.all().iter().filter(|(_, e)| e.app_id == "a").count(),
            PER_APP
        );
        assert_eq!(store.all().len(), PER_APP + 1);
    }
}
