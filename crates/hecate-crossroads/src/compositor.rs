//! hecate's own socket (`hecate-ipc`): one-off requests and the event stream.
//!
//! `$HECATE_SOCKET` names the socket, but it carries hecate's pid: Crossroads is started once
//! per login and outlives a compositor restart, so when that socket is gone the newest live
//! `hecate.<WAYLAND_DISPLAY>.*.sock` in the runtime directory is used instead.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use hecate_ipc::{Event, Payload, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::broadcast;

/// hecate's sockets to try, best first.
pub fn sockets() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os(hecate_ipc::SOCKET_ENV).filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(p));
    }
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    if display.is_empty() || display.contains('/') {
        return out;
    }
    out.extend(scan(&crate::runtime_dir(), &display));
    out
}

/// `hecate.<display>.<pid>.sock` files in `dir`, newest first.
pub fn scan(dir: &Path, display: &str) -> Vec<PathBuf> {
    let prefix = format!("hecate.{display}.");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&prefix) && name.ends_with(".sock")
        })
        .map(|e| {
            let t = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (t, e.path())
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, p)| p).collect()
}

pub async fn connect() -> Result<UnixStream, String> {
    let candidates = sockets();
    if candidates.is_empty() {
        return Err(format!("{} is not set", hecate_ipc::SOCKET_ENV));
    }
    let mut last = String::new();
    for path in candidates {
        match UnixStream::connect(&path).await {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("{}: {e}", path.display()),
        }
    }
    Err(last)
}

/// One request on its own connection.
pub async fn request(request: Request) -> Result<Payload, String> {
    request_on(connect().await?, request).await
}

async fn request_on(stream: UnixStream, request: Request) -> Result<Payload, String> {
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    let reply = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .map_err(|_| "hecate did not answer".to_owned())?
        .map_err(|e| e.to_string())?
        .ok_or("hecate closed the connection")?;
    match serde_json::from_str::<Reply>(&reply).map_err(|e| e.to_string())? {
        Reply::Ok(payload) => Ok(payload),
        Reply::Error(e) => Err(e),
    }
}

/// A config value (`hecate msg get <path>`) of the hecate behind `socket`.
pub async fn get(socket: &Path, path: &str) -> Result<serde_json::Value, String> {
    let stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("{}: {e}", socket.display()))?;
    match request_on(stream, Request::Get { path: path.into() }).await? {
        Payload::Value(v) => Ok(v),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// What the event stream says, to every part that listens.
#[derive(Debug, Clone)]
pub enum Update {
    Connected,
    Disconnected,
    Event(Box<Event>),
}

/// The event stream, shared: started on first use, reconnecting for as long as Crossroads
/// runs.
pub fn events() -> broadcast::Receiver<Update> {
    static TX: OnceLock<broadcast::Sender<Update>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, _) = broadcast::channel(64);
        let out = tx.clone();
        tokio::spawn(async move {
            let mut backoff = Duration::from_millis(250);
            loop {
                if let Err(e) = stream_once(&out, &mut backoff).await {
                    tracing::debug!("hecate events: {e}");
                }
                let _ = out.send(Update::Disconnected);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        });
        tx
    })
    .subscribe()
}

async fn stream_once(out: &broadcast::Sender<Update>, backoff: &mut Duration) -> Result<(), String> {
    let stream = connect().await?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&Request::EventStream).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    let first = lines
        .next_line()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("hecate closed the connection")?;
    if let Reply::Error(e) = serde_json::from_str::<Reply>(&first).map_err(|e| e.to_string())? {
        return Err(e);
    }
    *backoff = Duration::from_millis(250);
    let _ = out.send(Update::Connected);
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        match serde_json::from_str::<Event>(&line) {
            Ok(event) => {
                let _ = out.send(Update::Event(Box::new(event)));
            }
            Err(e) => tracing::trace!("hecate: unknown event {line}: {e}"),
        }
    }
    Ok(())
}
