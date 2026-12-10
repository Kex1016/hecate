//! hecate's side of the mode switch (task G2): the `input_activity_stream` connection, which
//! says when keyboard, pointer or touch input reached hecate (never what), and `hide_pointer`,
//! sent on entering gamepad mode.
//!
//! Spoken as raw JSON lines, so the shell works against a hecate with or without G2: an older
//! hecate answers the request with an error, and the stream is then given up on (gamepad mode
//! is left by the pad's own idle rules only, which is none: it stays until a game takes over).

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use super::mode::Activity;
use crate::ipc::compositor;

/// Parse one stream line.
pub fn parse(line: &str) -> Option<Activity> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    match v.get("InputActivity")?.get("source")?.as_str()? {
        "keyboard" => Some(Activity::Keyboard),
        "pointer" => Some(Activity::Pointer),
        "touch" => Some(Activity::Touch),
        _ => None,
    }
}

/// Keep the stream open for as long as the service runs, sending what it reports to `out`.
pub async fn stream(out: mpsc::UnboundedSender<Activity>) {
    let Some(path) = compositor::socket() else {
        return std::future::pending().await;
    };
    let mut backoff = Duration::from_millis(500);
    loop {
        match stream_once(&path, &out).await {
            Ok(()) => {}
            Err(Unsupported(e)) => {
                tracing::info!(
                    "gamepad: hecate has no input_activity_stream ({e}); pad mode won't leave on keyboard or mouse"
                );
                return std::future::pending().await;
            }
            Err(Other(e)) => tracing::debug!("gamepad: input activity: {e}"),
        }
        if out.is_closed() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

enum StreamError {
    Unsupported(String),
    Other(String),
}
use StreamError::{Other, Unsupported};

async fn stream_once(path: &str, out: &mpsc::UnboundedSender<Activity>) -> Result<(), StreamError> {
    let s = UnixStream::connect(path)
        .await
        .map_err(|e| Other(e.to_string()))?;
    let (read, mut write) = s.into_split();
    write
        .write_all(b"\"input_activity_stream\"\n")
        .await
        .map_err(|e| Other(e.to_string()))?;
    let mut lines = BufReader::new(read).lines();
    let first = lines
        .next_line()
        .await
        .map_err(|e| Other(e.to_string()))?
        .ok_or_else(|| Other("closed".into()))?;
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&first)
        && let Some(e) = v.get("error")
    {
        return Err(Unsupported(e.to_string()));
    }
    while let Some(line) = lines.next_line().await.map_err(|e| Other(e.to_string()))? {
        if let Some(a) = parse(&line)
            && out.send(a).is_err()
        {
            return Ok(());
        }
    }
    Ok(())
}

/// Ask hecate to hide the pointer until it next moves.
pub async fn hide_pointer() {
    let Some(path) = compositor::socket() else {
        return;
    };
    let r = async {
        let s = UnixStream::connect(&path).await?;
        let (read, mut write) = s.into_split();
        write.write_all(b"\"hide_pointer\"\n").await?;
        BufReader::new(read).lines().next_line().await
    };
    match tokio::time::timeout(Duration::from_secs(1), r).await {
        Ok(Ok(Some(line))) if line.contains("\"error\"") => tracing::debug!("gamepad: hide_pointer: {line}"),
        Ok(Err(e)) => tracing::debug!("gamepad: hide_pointer: {e}"),
        _ => {}
    }
}
