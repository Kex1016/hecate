//! Sees when an open file is written anew. Its folder is watched rather than the file: most
//! programs put a new file in the old one's place.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use haiiro_iced::iced::Subscription;
use haiiro_iced::iced::futures::channel::mpsc;
use haiiro_iced::iced::futures::{Stream, StreamExt, stream};
use notify::{EventKind, RecursiveMode, Watcher};

/// What tells one state of a file from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    file: (u64, u64),
    size: u64,
    changed: (i64, i64),
}

pub fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let m = std::fs::metadata(path)?;
    Ok(Stamp {
        file: (m.dev(), m.ino()),
        size: m.len(),
        changed: (m.mtime(), m.mtime_nsec()),
    })
}

/// The path of an open file each time something happens to it.
pub fn subscription(mut files: Vec<PathBuf>) -> Subscription<PathBuf> {
    files.sort();
    Subscription::run_with(files, |files| watch(files.clone()))
}

fn watch(files: Vec<PathBuf>) -> impl Stream<Item = PathBuf> {
    let (tx, rx) = mpsc::unbounded();
    let folders: BTreeSet<PathBuf> = files
        .iter()
        .filter_map(|f| Some(f.parent()?.to_owned()))
        .collect();
    let names: Vec<(Option<OsString>, PathBuf)> = files
        .into_iter()
        .map(|f| (f.file_name().map(ToOwned::to_owned), f))
        .collect();
    let seen = move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        for path in &event.paths {
            for (name, file) in &names {
                if path.file_name() == name.as_deref() && path.parent() == file.parent() {
                    let _ = tx.unbounded_send(file.clone());
                }
            }
        }
    };
    let watcher = notify::recommended_watcher(seen)
        .inspect_err(|e| tracing::warn!("files that change are not seen: {e}"))
        .ok()
        .map(|mut watcher| {
            for folder in &folders {
                if let Err(e) = watcher.watch(folder, RecursiveMode::NonRecursive) {
                    tracing::warn!("{}: {e}", folder.display());
                }
            }
            watcher
        });
    // the watcher lives as long as someone listens
    stream::unfold((rx, watcher), |(mut rx, watcher)| async move {
        rx.next().await.map(|path| (path, (rx, watcher)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_put_in_place_of_another_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, "one").unwrap();
        let before = stamp(&file).unwrap();
        let mut stream = Box::pin(watch(vec![file.clone()]));
        std::fs::write(dir.path().join("other"), "x").unwrap();
        let new = dir.path().join("a.tmp");
        std::fs::write(&new, "two").unwrap();
        std::fs::rename(&new, &file).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let seen = runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), stream.next()).await
        });
        assert_eq!(seen.unwrap(), Some(file.clone()));
        assert_ne!(stamp(&file).unwrap(), before);
    }
}
