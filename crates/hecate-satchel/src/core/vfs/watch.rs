//! Watching the folders on screen.
//!
//! Local folders go through inotify (`notify`), debounced: a burst of changes in one folder is
//! one event, sent [`DEBOUNCE`] after the burst starts, so a change elsewhere shows well inside
//! the plan's 200 ms. `Access` events are dropped: reading a file for its preview would
//! otherwise reload the folder, which reads the preview again (F0: a loop at 93% CPU).
//!
//! FUSE and network mounts are polled instead (inotify is blind to what the server changes):
//! every [`POLL_EVERY`] the folder is listed on a worker and its names, sizes and times are
//! compared with the last round. A round that doesn't answer is skipped, never stacked.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher as _};

use super::{Cancel, WatchMode, list_local};

pub const DEBOUNCE: Duration = Duration::from_millis(50);
pub const POLL_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// These names in the folder changed (created, removed, renamed, written).
    Names(Vec<OsString>),
    /// Something changed; list the folder again.
    Rescan,
    /// The folder itself was removed or moved away.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub dir: PathBuf,
    pub change: Change,
}

type Callback = Arc<dyn Fn(WatchEvent) + Send + Sync>;

enum Raw {
    Name(PathBuf, OsString),
    Dir(PathBuf, Change),
    Stop,
}

/// What is watched. The inotify thread takes this lock for every event, and the library waits
/// for that thread in `watch` and `unwatch`: never call either with the lock held.
struct Shared {
    inotify: HashSet<PathBuf>,
    polled: HashMap<PathBuf, Option<u64>>,
}

/// Watches a set of folders and reports changes through a callback, from its own threads.
pub struct Watcher {
    inner: Option<notify::RecommendedWatcher>,
    shared: Arc<Mutex<Shared>>,
    raw: mpsc::Sender<Raw>,
    stop: Cancel,
}

impl Watcher {
    pub fn new(on_event: impl Fn(WatchEvent) + Send + Sync + 'static) -> Self {
        let callback: Callback = Arc::new(on_event);
        let shared = Arc::new(Mutex::new(Shared {
            inotify: HashSet::new(),
            polled: HashMap::new(),
        }));
        let (raw_tx, raw_rx) = mpsc::channel::<Raw>();
        let stop = Cancel::new();

        let tx = raw_tx.clone();
        let watched = shared.clone();
        let inner = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else {
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let watched = watched.lock().unwrap();
            for path in &event.paths {
                if watched.inotify.contains(path) {
                    // The watched folder itself: removed, moved, or its own metadata changed.
                    let change = match event.kind {
                        EventKind::Remove(_) => Change::Gone,
                        _ => Change::Rescan,
                    };
                    let _ = tx.send(Raw::Dir(path.to_path_buf(), change));
                }
                if let (Some(dir), Some(name)) = (path.parent(), path.file_name())
                    && watched.inotify.contains(dir)
                {
                    let _ = tx.send(Raw::Name(dir.to_path_buf(), name.to_os_string()));
                }
            }
            if event.need_rescan() {
                for dir in &watched.inotify {
                    let _ = tx.send(Raw::Dir(dir.clone(), Change::Rescan));
                }
            }
        })
        .map_err(|e| tracing::warn!("satchel: inotify unavailable, folders won't update: {e}"))
        .ok();

        {
            let callback = callback.clone();
            thread::Builder::new()
                .name("satchel-watch".into())
                .spawn(move || debounce(raw_rx, callback))
                .expect("spawn watch debouncer");
        }
        {
            let shared = shared.clone();
            let stop = stop.clone();
            let tx = raw_tx.clone();
            thread::Builder::new()
                .name("satchel-poll".into())
                .spawn(move || poll(shared, tx, stop))
                .expect("spawn watch poller");
        }

        Self {
            inner,
            shared,
            raw: raw_tx,
            stop,
        }
    }

    /// Starts watching `dir` the way `mode` says (from [`super::Caps::watch`]).
    pub fn watch(&mut self, dir: &Path, mode: WatchMode) {
        match mode {
            WatchMode::Notify => {
                let new = self.shared.lock().unwrap().inotify.insert(dir.to_path_buf());
                if new
                    && let Some(w) = self.inner.as_mut()
                    && let Err(e) = w.watch(dir, RecursiveMode::NonRecursive)
                {
                    tracing::debug!("satchel: can't watch {}: {e}", dir.display());
                }
            }
            WatchMode::Poll => {
                let mut shared = self.shared.lock().unwrap();
                shared.polled.entry(dir.to_path_buf()).or_insert(None);
            }
            WatchMode::None => {}
        }
    }

    pub fn unwatch(&mut self, dir: &Path) {
        let watched = {
            let mut shared = self.shared.lock().unwrap();
            shared.polled.remove(dir);
            shared.inotify.remove(dir)
        };
        if watched && let Some(w) = self.inner.as_mut() {
            let _ = w.unwatch(dir);
        }
    }

    /// Watches exactly these folders (the ones on screen), dropping the rest.
    pub fn set(&mut self, dirs: &[(PathBuf, WatchMode)]) {
        let keep: HashSet<&PathBuf> = dirs.iter().map(|(d, _)| d).collect();
        let current: Vec<PathBuf> = {
            let s = self.shared.lock().unwrap();
            s.inotify.iter().chain(s.polled.keys()).cloned().collect()
        };
        for dir in current {
            if !keep.contains(&dir) {
                self.unwatch(&dir);
            }
        }
        for (dir, mode) in dirs {
            self.watch(dir, *mode);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = self.raw.send(Raw::Stop);
    }
}

fn debounce(rx: mpsc::Receiver<Raw>, callback: Callback) {
    let mut pending: HashMap<PathBuf, (Instant, Option<Vec<OsString>>, bool)> = HashMap::new();
    loop {
        let timeout = pending
            .values()
            .map(|(t, _, _)| (*t + DEBOUNCE).saturating_duration_since(Instant::now()))
            .min()
            .unwrap_or(Duration::from_secs(3600));
        match rx.recv_timeout(timeout) {
            Ok(Raw::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Raw::Name(dir, name)) => {
                let slot = pending
                    .entry(dir)
                    .or_insert_with(|| (Instant::now(), Some(Vec::new()), false));
                if let Some(names) = &mut slot.1
                    && !names.contains(&name)
                {
                    names.push(name);
                }
            }
            Ok(Raw::Dir(dir, change)) => {
                let slot = pending
                    .entry(dir)
                    .or_insert_with(|| (Instant::now(), None, false));
                slot.1 = None;
                slot.2 |= change == Change::Gone;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = Instant::now();
        let due: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, (t, _, _))| now >= *t + DEBOUNCE)
            .map(|(d, _)| d.clone())
            .collect();
        for dir in due {
            let (_, names, gone) = pending.remove(&dir).unwrap();
            let change = if gone {
                Change::Gone
            } else {
                match names {
                    Some(n) => Change::Names(n),
                    None => Change::Rescan,
                }
            };
            callback(WatchEvent { dir, change });
        }
    }
}

/// A fingerprint of a folder's names, sizes and times.
fn fingerprint(dir: &Path) -> Option<u64> {
    let mut rows = Vec::new();
    list_local(dir, 4096, &Cancel::new(), &mut |batch| {
        rows.extend(batch.into_iter().map(|e| (e.name, e.size, e.mtime, e.kind as u8)));
        true
    })
    .ok()?;
    rows.sort();
    let mut h = DefaultHasher::new();
    rows.hash(&mut h);
    Some(h.finish())
}

fn poll(shared: Arc<Mutex<Shared>>, tx: mpsc::Sender<Raw>, stop: Cancel) {
    let busy: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
    while !stop.is_cancelled() {
        thread::sleep(Duration::from_millis(250));
        let due: Vec<PathBuf> = shared.lock().unwrap().polled.keys().cloned().collect();
        for dir in due {
            if !busy.lock().unwrap().insert(dir.clone()) {
                continue; // last round for this folder hasn't come back: don't stack
            }
            let (shared, tx, busy) = (shared.clone(), tx.clone(), busy.clone());
            thread::spawn(move || {
                let print = fingerprint(&dir);
                let changed = {
                    let mut s = shared.lock().unwrap();
                    match s.polled.get_mut(&dir) {
                        Some(last) => {
                            let changed = last.is_some() && *last != print;
                            *last = print;
                            changed.then(|| {
                                if print.is_none() {
                                    Change::Gone
                                } else {
                                    Change::Rescan
                                }
                            })
                        }
                        None => None,
                    }
                };
                if let Some(change) = changed {
                    let _ = tx.send(Raw::Dir(dir.clone(), change));
                }
                thread::sleep(POLL_EVERY);
                busy.lock().unwrap().remove(&dir);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The library waits for its own thread in `unwatch`, and that thread may be handing on an
    /// event: it must not need a lock the caller of `unwatch` holds.
    #[test]
    fn a_change_while_a_folder_is_unwatched_does_not_hang() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let busy = Cancel::new();
        let writer = {
            let (path, busy) = (path.clone(), busy.clone());
            thread::spawn(move || {
                while !busy.is_cancelled() {
                    let _ = std::fs::write(path.join("a"), b"x");
                }
            })
        };
        let (done, ended) = mpsc::channel();
        thread::spawn(move || {
            let mut w = Watcher::new(|_| {});
            for _ in 0..300 {
                w.watch(&path, WatchMode::Notify);
                w.unwatch(&path);
            }
            let _ = done.send(());
        });
        let ended = ended.recv_timeout(Duration::from_secs(20));
        busy.cancel();
        writer.join().unwrap();
        ended.expect("watching and unwatching hung");
    }

    #[test]
    fn sees_a_new_file_quickly_and_ignores_reads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old"), b"x").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let mut w = Watcher::new(move |ev| {
            let _ = tx.lock().unwrap().send((Instant::now(), ev));
        });
        w.watch(dir.path(), WatchMode::Notify);
        thread::sleep(Duration::from_millis(50));
        // reading a file is not a change
        let _ = std::fs::read(dir.path().join("old")).unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a read was reported"
        );
        let t0 = Instant::now();
        std::fs::write(dir.path().join("new"), b"y").unwrap();
        let (t, ev) = rx.recv_timeout(Duration::from_secs(2)).expect("no event");
        assert_eq!(ev.dir, dir.path());
        match ev.change {
            Change::Names(n) => assert!(n.contains(&OsString::from("new"))),
            other => panic!("{other:?}"),
        }
        assert!(t - t0 < Duration::from_millis(200), "took {:?}", t - t0);
    }

    #[test]
    fn polling_sees_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let mut w = Watcher::new(move |ev| {
            let _ = tx.lock().unwrap().send(ev);
        });
        w.watch(dir.path(), WatchMode::Poll);
        // let the first round take its fingerprint
        thread::sleep(Duration::from_millis(600));
        std::fs::write(dir.path().join("server-side"), b"z").unwrap();
        let ev = rx
            .recv_timeout(POLL_EVERY * 2 + Duration::from_secs(1))
            .expect("poll missed it");
        assert_eq!(ev.change, Change::Rescan);
    }
}
