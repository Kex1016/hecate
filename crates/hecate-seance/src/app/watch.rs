//! Sees when the settings or the keymap change on disk.

use std::path::{Path, PathBuf};
use std::time::Duration;

use haiiro_iced::iced::Subscription;
use haiiro_iced::iced::futures::channel::mpsc;
use haiiro_iced::iced::futures::{SinkExt, Stream, StreamExt};
use haiiro_iced::iced::stream;
use notify::{RecursiveMode, Watcher};

/// An editor writes a file in several steps.
const SETTLE: Duration = Duration::from_millis(100);

/// Says so after every change to a file in `config`'s `hecate-seance`.
pub fn subscription(config: PathBuf) -> Subscription<()> {
    Subscription::run_with(config, |config| changes(config.join("hecate-seance")))
}

fn changes(folder: PathBuf) -> impl Stream<Item = ()> {
    stream::channel(1, async move |mut out: mpsc::Sender<()>| {
        let (tx, mut events) = mpsc::unbounded::<()>();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            // reading them is no change
            if event.is_ok_and(|e| !e.kind.is_access()) {
                let _ = tx.unbounded_send(());
            }
        });
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(e) => return tracing::warn!("changes to the settings are not seen: {e}"),
        };
        let mut watched: Vec<PathBuf> = vec![];
        loop {
            // The folder, or the nearest one above it that is there. The one above it as well, since the
            // folder itself can be put in another's place.
            let now: Vec<PathBuf> = folder
                .ancestors()
                .filter(|d| d.is_dir())
                .take(2)
                .map(Path::to_owned)
                .collect();
            for old in watched.iter().filter(|w| !now.contains(w)) {
                let _ = watcher.unwatch(old);
            }
            for new in &now {
                if let Err(e) = watcher.watch(new, RecursiveMode::NonRecursive) {
                    tracing::warn!("{}: {e}", new.display());
                }
            }
            watched = now;
            if events.next().await.is_none() {
                return;
            }
            tokio::time::sleep(SETTLE).await;
            while events.try_recv().is_ok() {}
            if out.send(()).await.is_err() {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_comes_later_is_seen_and_so_is_every_change_in_it() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("hecate-seance");
        let mut seen = Box::pin(changes(folder.clone()));
        let mut wait = |what: &str| {
            let next = async { tokio::time::timeout(Duration::from_secs(10), seen.next()).await };
            assert_eq!(runtime.block_on(next), Ok(Some(())), "{what}");
        };
        let later = |act: Box<dyn FnOnce() + Send>| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                act();
            })
        };
        let file = folder.join("config.toml");
        let t = later(Box::new({
            let folder = folder.clone();
            move || std::fs::create_dir(folder).unwrap()
        }));
        wait("the folder");
        t.join().unwrap();
        for text in ["one", "two"] {
            let (new, file) = (folder.join("new"), file.clone());
            let t = later(Box::new(move || {
                std::fs::write(&new, text).unwrap();
                std::fs::rename(new, file).unwrap();
            }));
            wait(text);
            t.join().unwrap();
        }
    }
}
