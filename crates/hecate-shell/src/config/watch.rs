//! Reloading the config when the file changes.
//!
//! The directory is watched rather than the file, so a file that is created later, replaced
//! by a rename (an editor's save) or rewritten in place (Quickshell) is all seen. So is the
//! directory's own, for one that is made later or replaced, and where the file is a link, the
//! same for its target. Changes are gathered for 50 ms, Config.qml's `readWriteDelay`, then the
//! file is read once.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{SinkExt, Stream};
use notify::{RecursiveMode, Watcher};
use tokio::sync::mpsc::UnboundedSender;

use super::Store;

/// What the watch reports.
#[derive(Debug, Clone)]
pub enum Update {
    /// The file as it now is (also sent once at the start).
    Loaded(Box<Store>),
    /// The file couldn't be read or isn't JSON; the last good config stays.
    Failed(String),
}

/// The kernel follows no more links than this either.
const LINKS: usize = 40;
const SETTLE: Duration = Duration::from_millis(50);
/// Without a watch of every folder (out of inotify watches, say) the file is looked at this often.
const RETRY: Duration = Duration::from_secs(5);

/// Whether `event` may have changed the file called `name`. Being read doesn't count: whoever reads
/// the file on an event would wake itself, over and over.
pub(crate) fn touches(event: &notify::Event, name: Option<&OsStr>) -> bool {
    !event.kind.is_access() && (event.paths.is_empty() || event.paths.iter().any(|p| p.file_name() == name))
}

/// The names that lead to the file (its own, and the target's where it is a link) and the folders
/// that say when one of them changes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Places {
    names: Vec<PathBuf>,
    dirs: BTreeSet<PathBuf>,
}

impl Places {
    fn of(path: &Path) -> Places {
        let mut names = vec![path.to_owned()];
        // each link of a chain, also to a file that isn't there yet
        while let Some(last) = names.last()
            && names.len() < LINKS
            && let Ok(to) = std::fs::read_link(last)
            && let Some(dir) = last.parent()
        {
            let to = dir.join(to);
            // without the `..`, which no event has
            let dir = to.parent().and_then(|d| std::fs::canonicalize(d).ok());
            let to = dir.zip(to.file_name()).map(|(d, n)| d.join(n)).unwrap_or(to);
            names.push(to);
        }
        let target = std::fs::canonicalize(path).ok();
        names.extend(target.filter(|t| !names.contains(t)));
        let mut dirs = BTreeSet::new();
        for name in &names {
            let mut up = name.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty());
            if let Some(dir) = up.find(|d| d.is_dir()) {
                dirs.insert(dir.to_owned());
                // where the folder itself is replaced
                dirs.extend(dir.parent().filter(|d| d.is_dir()).map(Path::to_owned));
            }
        }
        Places { names, dirs }
    }

    /// Whether `event` may have changed the file. Being read doesn't count ([`touches`]).
    /// `Some(true)` for a change of a folder on the way to it: what was watched may be gone.
    fn changed(&self, event: &notify::Event) -> Option<bool> {
        if event.kind.is_access() {
            return None;
        }
        if event.paths.is_empty() {
            return Some(true);
        }
        event
            .paths
            .iter()
            .filter(|p| self.names.iter().any(|n| n.starts_with(p)))
            .map(|p| !self.names.contains(p))
            .reduce(|a, b| a || b)
    }
}

type Following = (notify::RecommendedWatcher, Places, Option<notify::Error>);

/// Watches the folders of `path`; each change sends whether a folder changed. An error beside it is
/// of a folder that can't be watched: the others are.
fn follow(path: &Path, tx: &UnboundedSender<bool>) -> notify::Result<Following> {
    let mut places = Places::of(path);
    loop {
        let (names, tx) = (places.clone(), tx.clone());
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res
                && let Some(folder) = names.changed(&event)
            {
                let _ = tx.send(folder);
            }
        })?;
        let mut missed = None;
        for dir in &places.dirs {
            if let Err(e) = watcher.watch(dir, RecursiveMode::NonRecursive) {
                missed = Some(e);
            }
        }
        // one that was made or went meanwhile
        let now = Places::of(path);
        if now == places {
            return Ok((watcher, places, missed));
        }
        places = now;
    }
}

/// Load `path` now and again every time it changes.
pub fn watch(path: PathBuf) -> impl Stream<Item = Update> {
    iced::stream::channel(8, async move |mut out: futures::channel::mpsc::Sender<Update>| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let mut watching = None;
        let mut warned = false;
        let mut last = None;
        loop {
            // first the watch, then the file: a change between the two is heard of
            if watching.is_none() {
                let following = follow(&path, &tx);
                if let Err(e) | Ok((_, _, Some(e))) = &following
                    && !std::mem::replace(&mut warned, true)
                {
                    tracing::warn!("config: can't watch {}: {e}", path.display());
                }
                watching = following.ok();
            }
            let now = std::fs::read(&path).ok();
            // the same after our own write, or a touch
            if last.as_ref() != Some(&now) {
                last = Some(now);
                if out.send(load(&path)).await.is_err() {
                    return;
                }
            }
            let Some((_, places, missed)) = &watching else {
                tokio::time::sleep(RETRY).await;
                continue;
            };
            let change = rx.recv();
            let mut folder = if missed.is_some() {
                // what isn't watched is looked at
                tokio::time::timeout(RETRY, change).await.unwrap_or(Some(true))
            } else {
                change.await
            }
            .unwrap_or(true);
            tokio::time::sleep(SETTLE).await;
            while let Ok(f) = rx.try_recv() {
                folder |= f;
            }
            if folder || Places::of(&path) != *places {
                watching = None;
            }
        }
    })
}

fn load(path: &Path) -> Update {
    match Store::load(path) {
        Ok(store) => {
            for w in store.warnings() {
                tracing::warn!("config: {w}");
            }
            Update::Loaded(Box::new(store))
        }
        Err(e) => Update::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_the_file_is_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{}").unwrap();
        let name = path.file_name().map(OsStr::to_owned);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let _ = tx.send(touches(&res.unwrap(), name.as_deref()));
        })
        .unwrap();
        watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();

        std::fs::read(&path).unwrap();
        // The opening is seen, and is no change.
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(false));
        std::fs::write(&path, r#"{"a":1}"#).unwrap();
        let mut said = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(10)).ok());
        assert!(said.any(|changed| changed));
    }

    async fn next(
        updates: &mut (impl Stream<Item = Update> + Unpin),
        want: impl Fn(&Update) -> bool,
    ) -> Option<Update> {
        use futures::StreamExt;
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                match updates.next().await {
                    Some(u) if want(&u) => return u,
                    Some(_) => {}
                    None => std::future::pending().await,
                }
            }
        })
        .await
        .ok()
    }

    fn timeout_is(n: u64) -> impl Fn(&Update) -> bool {
        move |u| matches!(u, Update::Loaded(s) if s.config().osd.timeout as u64 == n)
    }

    fn set(path: &std::path::Path, n: u64) {
        std::fs::write(path, format!("{{\"osd\":{{\"timeout\":{n}}}}}")).unwrap();
    }

    /// The first change on a new machine makes the folder and the file in one go.
    #[tokio::test]
    async fn the_first_file_in_a_new_folder_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/config.json");
        let mut updates = Box::pin(watch(path.clone()));
        assert!(next(&mut updates, |_| true).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        set(&path, 1234);
        assert!(next(&mut updates, timeout_is(1234)).await.is_some());
    }

    /// The config can be a link into a folder of dotfiles, which is where it is edited.
    #[tokio::test]
    async fn a_change_behind_a_link_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let (path, real) = (
            dir.path().join("conf/config.json"),
            dir.path().join("dots/shell.json"),
        );
        for p in [&path, &real] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        set(&real, 1000);
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let mut updates = Box::pin(watch(path.clone()));
        assert!(next(&mut updates, timeout_is(1000)).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        set(&real, 1234);
        assert!(next(&mut updates, timeout_is(1234)).await.is_some(), "written");
        // an editor's save: a new file over the old one
        let new = real.with_extension("new");
        set(&new, 1235);
        std::fs::rename(&new, &real).unwrap();
        assert!(next(&mut updates, timeout_is(1235)).await.is_some(), "replaced");
    }

    #[tokio::test]
    async fn a_folder_that_is_replaced_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conf/config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        set(&path, 1000);
        let mut updates = Box::pin(watch(path.clone()));
        assert!(next(&mut updates, timeout_is(1000)).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::fs::rename(dir.path().join("conf"), dir.path().join("old")).unwrap();
        std::fs::create_dir(dir.path().join("conf")).unwrap();
        set(&path, 1234);
        assert!(next(&mut updates, timeout_is(1234)).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        set(&path, 1235);
        assert!(
            next(&mut updates, timeout_is(1235)).await.is_some(),
            "the new one"
        );
    }

    /// path -> mid -> real, each in a folder of its own.
    #[tokio::test]
    async fn a_link_in_the_middle_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        for d in ["conf/x", "mid/x", "dots/x"] {
            std::fs::create_dir_all(at(d)).unwrap();
        }
        set(&at("dots/x/a"), 1000);
        set(&at("dots/x/b"), 1234);
        std::os::unix::fs::symlink("../../dots/x/a", at("mid/x/link")).unwrap();
        std::os::unix::fs::symlink("../../mid/x/link", at("conf/x/config.json")).unwrap();
        let mut updates = Box::pin(watch(at("conf/x/config.json")));
        assert!(next(&mut updates, timeout_is(1000)).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::os::unix::fs::symlink("../../dots/x/b", at("mid/x/new")).unwrap();
        std::fs::rename(at("mid/x/new"), at("mid/x/link")).unwrap();
        assert!(next(&mut updates, timeout_is(1234)).await.is_some());
    }

    /// Root may read any folder, and then there is nothing to test.
    #[tokio::test]
    async fn a_folder_above_that_cannot_be_watched_slows_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let up = dir.path().join("up");
        let path = up.join("conf/config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        set(&path, 1000);
        std::fs::set_permissions(&up, std::fs::Permissions::from_mode(0o300)).unwrap();
        let mut updates = Box::pin(watch(path.clone()));
        assert!(next(&mut updates, timeout_is(1000)).await.is_some());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let began = std::time::Instant::now();
        set(&path, 1234);
        assert!(next(&mut updates, timeout_is(1234)).await.is_some());
        assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
        std::fs::set_permissions(&up, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
