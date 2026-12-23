//! Reloading the config when the file changes.
//!
//! The directory is watched rather than the file, so a file that is created later, replaced
//! by a rename (an editor's save) or rewritten in place (Quickshell) is all seen. Changes are
//! gathered for 50 ms, Config.qml's `readWriteDelay`, then the file is read once.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::Duration;

use futures::{SinkExt, Stream};
use notify::{RecursiveMode, Watcher};

use super::Store;

/// What the watch reports.
#[derive(Debug, Clone)]
pub enum Update {
    /// The file as it now is (also sent once at the start).
    Loaded(Box<Store>),
    /// The file couldn't be read or isn't JSON; the last good config stays.
    Failed(String),
}

const SETTLE: Duration = Duration::from_millis(50);

/// Whether `event` may have changed the file called `name`. Being read doesn't count: whoever reads
/// the file on an event would wake itself, over and over.
pub(crate) fn touches(event: &notify::Event, name: Option<&OsStr>) -> bool {
    !event.kind.is_access() && (event.paths.is_empty() || event.paths.iter().any(|p| p.file_name() == name))
}

/// Load `path` now and again every time it changes.
pub fn watch(path: PathBuf) -> impl Stream<Item = Update> {
    iced::stream::channel(8, async move |mut out: futures::channel::mpsc::Sender<Update>| {
        let _ = out.send(load(&path)).await;
        let Some(dir) = path.parent().map(PathBuf::from) else {
            return;
        };
        let name = path.file_name().map(|n| n.to_owned());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res
                && touches(&event, name.as_deref())
            {
                let _ = tx.send(());
            }
        }) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("config: can't watch {}: {e}", dir.display());
                return std::future::pending().await;
            }
        };
        // The directory may not exist yet (first start): wait for it.
        while let Err(e) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
            tracing::debug!("config: waiting for {}: {e}", dir.display());
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let mut last = std::fs::read(&path).ok();
        while rx.recv().await.is_some() {
            tokio::time::sleep(SETTLE).await;
            while rx.try_recv().is_ok() {}
            // Our own write, or a touch: nothing to do.
            let now = std::fs::read(&path).ok();
            if now == last {
                continue;
            }
            last = now;
            if out.send(load(&path)).await.is_err() {
                return;
            }
        }
    })
}

fn load(path: &std::path::Path) -> Update {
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

    /// Reads a file each time something happened to it, and counts.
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
        // Opened, and closed again: seen, and neither is a change.
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(false));
        }
        std::fs::write(&path, r#"{"a":1}"#).unwrap();
        assert!(rx.iter().take(4).any(|changed| changed));
    }
}
