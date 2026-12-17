//! Watching the files the widgets share with the QML shell. Directories are watched rather
//! than files, so a file created later or replaced by a rename is seen; changes settle for
//! 100 ms (`Persistent.qml`'s reload delay) and a file whose bytes didn't change (our own
//! write) is not reported again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use futures::{SinkExt, Stream};
use notify::{RecursiveMode, Watcher};

/// A file and what it now holds (`None`: gone or unreadable).
#[derive(Debug, Clone)]
pub struct Changed {
    pub path: PathBuf,
    pub text: Option<String>,
}

const SETTLE: Duration = Duration::from_millis(100);

/// Every file in `paths` now and again every time one changes.
pub fn watch(paths: Vec<PathBuf>) -> impl Stream<Item = Changed> {
    iced::stream::channel(
        16,
        async move |mut out: futures::channel::mpsc::Sender<Changed>| {
            let mut last: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
            for p in &paths {
                let bytes = std::fs::read(p).ok();
                let text = bytes.as_ref().map(|b| String::from_utf8_lossy(b).into_owned());
                last.insert(p.clone(), bytes);
                let _ = out
                    .send(Changed {
                        path: p.clone(),
                        text,
                    })
                    .await;
            }
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
            let wanted = paths.clone();
            let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(event) = res {
                    for p in &wanted {
                        if event.paths.is_empty()
                            || event.paths.iter().any(|e| e.file_name() == p.file_name())
                        {
                            let _ = tx.send(p.clone());
                        }
                    }
                }
            }) {
                Ok(w) => w,
                Err(e) => {
                    tracing::warn!("widgets: can't watch files: {e}");
                    return std::future::pending().await;
                }
            };
            let mut dirs: Vec<PathBuf> = paths
                .iter()
                .filter_map(|p| p.parent().map(PathBuf::from))
                .collect();
            dirs.sort();
            dirs.dedup();
            let mut missing = dirs.clone();
            loop {
                missing.retain(|d| watcher.watch(d, RecursiveMode::NonRecursive).is_err());
                // a directory that doesn't exist yet is tried again every 5 s; once it is there,
                // every file is read again in case one appeared in between
                let mut touched: Vec<PathBuf> = if missing.is_empty() {
                    match rx.recv().await {
                        Some(p) => vec![p],
                        None => return,
                    }
                } else {
                    match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                        Ok(Some(p)) => vec![p],
                        Ok(None) => return,
                        Err(_) => paths.clone(),
                    }
                };
                tokio::time::sleep(SETTLE).await;
                while let Ok(p) = rx.try_recv() {
                    touched.push(p);
                }
                touched.sort();
                touched.dedup();
                for p in touched {
                    let bytes = std::fs::read(&p).ok();
                    if last.get(&p) == Some(&bytes) {
                        continue;
                    }
                    let text = bytes.as_ref().map(|b| String::from_utf8_lossy(b).into_owned());
                    last.insert(p.clone(), bytes);
                    if out.send(Changed { path: p, text }).await.is_err() {
                        return;
                    }
                }
            }
        },
    )
}
