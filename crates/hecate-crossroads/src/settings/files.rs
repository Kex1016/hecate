//! Waiting for a file to change, appear or go, without a timer.

use std::path::{Path, PathBuf};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

/// Says when something happened to one path. Its directory is watched, so a file replaced by a
/// rename is seen; while there is no such directory, the nearest one above it is.
pub struct FileWatch {
    path: PathBuf,
    watcher: RecommendedWatcher,
    watched: Option<PathBuf>,
    events: mpsc::UnboundedReceiver<()>,
}

impl FileWatch {
    /// Watch `path` from now on: what happens to it after this returns is seen.
    pub fn new(path: &Path) -> notify::Result<FileWatch> {
        let (tx, events) = mpsc::unbounded_channel();
        let target = path.to_owned();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| concerns(&e, &target)) {
                let _ = tx.send(());
            }
        })?;
        let mut watch = FileWatch {
            path: path.to_owned(),
            watcher,
            watched: None,
            events,
        };
        watch.arm();
        Ok(watch)
    }

    /// Move the watch to the directory nearest to the path. Whether it moved.
    fn arm(&mut self) -> bool {
        let nearest = self.path.ancestors().skip(1).find(|d| d.is_dir());
        if nearest == self.watched.as_deref() {
            return false;
        }
        if let Some(old) = self.watched.take() {
            let _ = self.watcher.unwatch(&old);
        }
        let Some(dir) = nearest else {
            return false;
        };
        match self.watcher.watch(dir, RecursiveMode::NonRecursive) {
            Ok(()) => {
                self.watched = Some(dir.to_owned());
                true
            }
            Err(e) => {
                tracing::warn!("watching {}: {e}", dir.display());
                false
            }
        }
    }

    /// Wait until something happened to the path (one answer for a burst of changes). Read the
    /// path after this returns, not before.
    pub async fn changed(&mut self) {
        if self.events.recv().await.is_none() {
            return std::future::pending().await;
        }
        while self.events.try_recv().is_ok() {}
        // A directory made on the way to the path may have the next one in it already.
        while self.arm() {}
    }
}

/// Whether `event` is about `target` or a directory on the way to it. Being read doesn't count,
/// or reading the file would wake its own reader.
fn concerns(event: &notify::Event, target: &Path) -> bool {
    event.need_rescan() || (!event.kind.is_access() && event.paths.iter().any(|p| target.starts_with(p)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    async fn hears(watch: &mut FileWatch) -> bool {
        tokio::time::timeout(Duration::from_secs(5), watch.changed())
            .await
            .is_ok()
    }

    /// Nothing for `ms`: a wake that comes late is one too many.
    async fn quiet(watch: &mut FileWatch, ms: u64) -> bool {
        tokio::time::timeout(Duration::from_millis(ms), watch.changed())
            .await
            .is_err()
    }

    #[tokio::test]
    async fn a_file_is_followed_from_before_its_directory_exists() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("a/b/config.json");
        let mut watch = FileWatch::new(&file).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        assert!(hears(&mut watch).await, "the directories");
        assert_eq!(watch.watched.as_deref(), file.parent());
        // as the shell writes it: a new file renamed over the old one
        for text in ["1", "2"] {
            let new = file.with_extension("new");
            std::fs::write(&new, text).unwrap();
            std::fs::rename(&new, &file).unwrap();
            assert!(hears(&mut watch).await, "write {text}");
        }
        std::fs::remove_file(&file).unwrap();
        assert!(hears(&mut watch).await, "removed");
    }

    #[tokio::test]
    async fn neighbours_and_readers_wake_nobody() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("config.json");
        std::fs::write(&file, "1").unwrap();
        let mut watch = FileWatch::new(&file).unwrap();
        std::fs::write(root.path().join("other.json"), "1").unwrap();
        std::fs::read(&file).unwrap();
        assert!(quiet(&mut watch, 300).await);
        std::fs::write(&file, "2").unwrap();
        assert!(hears(&mut watch).await);
    }
}
