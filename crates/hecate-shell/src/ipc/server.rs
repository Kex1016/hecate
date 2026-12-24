//! The shell's socket: accepts connections and hands each request to the app as an
//! [`Incoming`], whose [`Responder`] carries the answer back.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::{SinkExt, Stream};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::oneshot;

use super::{Request, Response};

/// A request on its way to the app.
#[derive(Debug, Clone)]
pub struct Incoming {
    pub request: Request,
    pub responder: Responder,
}

/// Answers one request. Cloneable (app messages must be), but only the first answer counts;
/// dropping every clone unanswered answers `not_mine`.
#[derive(Clone)]
pub struct Responder(
    Arc<Mutex<Option<oneshot::Sender<Response>>>>,
    /// The caller stopped sending (its connection closed, or it shut down its write side).
    Arc<std::sync::atomic::AtomicBool>,
);

impl std::fmt::Debug for Responder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Responder")
    }
}

impl Responder {
    pub fn new() -> (Responder, oneshot::Receiver<Response>) {
        let (tx, rx) = oneshot::channel();
        (Responder(Arc::new(Mutex::new(Some(tx))), Arc::default()), rx)
    }

    pub fn send(&self, response: Response) {
        if let Some(tx) = self.0.lock().ok().and_then(|mut t| t.take()) {
            let _ = tx.send(response);
        }
    }

    /// Answered already, or the caller is gone: its connection closed (or shut its write side)
    /// while the request was held. A `portal ask` whose asker left ends there; Crossroads keeps
    /// its side open for as long as it waits.
    pub fn is_gone(&self) -> bool {
        self.1.load(std::sync::atomic::Ordering::Relaxed)
            || self
                .0
                .lock()
                .map(|t| t.as_ref().is_none_or(|tx| tx.is_closed()))
                .unwrap_or(true)
    }
}

/// What the server tells the app besides requests.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    Listening(PathBuf),
    /// Another shell holds the socket, or it can't be bound: the IPC is off.
    Failed(String),
    Request(Incoming),
    /// The caller of a request that isn't answered yet is gone ([`Responder::is_gone`]). An idle
    /// shell has no other message to notice it on.
    HungUp,
}

/// Bind `path` (taking over a stale socket, never a live one) and serve it.
pub fn serve(path: PathBuf) -> impl Stream<Item = ServerEvent> {
    iced::stream::channel(
        32,
        async move |mut out: futures::channel::mpsc::Sender<ServerEvent>| {
            let listener = match bind(&path).await {
                Ok(l) => l,
                Err(e) => {
                    let _ = out.send(ServerEvent::Failed(e)).await;
                    return std::future::pending().await;
                }
            };
            let _ = out.send(ServerEvent::Listening(path.clone())).await;
            let _guard = RemoveOnDrop(path);
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tokio::spawn(connection(stream, out.clone()));
                    }
                    Err(e) => {
                        tracing::warn!("ipc: accept failed: {e}");
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                }
            }
        },
    )
}

async fn bind(path: &Path) -> Result<UnixListener, String> {
    if UnixStream::connect(path).await.is_ok() {
        return Err(format!(
            "{} answers already: is another hecate-shell running?",
            path.display()
        ));
    }
    let _ = std::fs::remove_file(path);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn connection(stream: UnixStream, mut out: futures::channel::mpsc::Sender<ServerEvent>) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    // A line read while an answer was awaited (a caller that doesn't wait): handled next.
    let mut early: Option<String> = None;
    loop {
        let line = match early.take() {
            Some(l) => l,
            None => match lines.next_line().await {
                Ok(Some(l)) => l,
                _ => return,
            },
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Err(e) => Response::Error(format!("bad request: {e}")),
            Ok(request) => {
                let (responder, mut rx) = Responder::new();
                let hung_up = responder.1.clone();
                if out
                    .send(ServerEvent::Request(Incoming { request, responder }))
                    .await
                    .is_err()
                {
                    return;
                }
                // Watch the connection while the answer is awaited, so a held request
                // (`portal ask`) sees its asker hang up. The answer is still written, for a
                // caller that only shut its write side.
                let mut closed = false;
                loop {
                    if early.is_some() || closed {
                        break rx.await.unwrap_or(Response::NotMine);
                    }
                    tokio::select! {
                        r = &mut rx => break r.unwrap_or(Response::NotMine),
                        // Cancel safe (tokio's docs): no half line is lost.
                        l = lines.next_line() => match l {
                            Ok(Some(l)) => early = Some(l),
                            _ => {
                                closed = true;
                                hung_up.store(true, std::sync::atomic::Ordering::Relaxed);
                                let _ = out.send(ServerEvent::HungUp).await;
                            }
                        },
                    }
                }
            }
        };
        let mut text = serde_json::to_string(&response).unwrap_or_else(|_| "{}".into());
        text.push('\n');
        if write.write_all(text.as_bytes()).await.is_err() {
            return;
        }
    }
}
