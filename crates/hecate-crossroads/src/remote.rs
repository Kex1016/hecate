//! A remote session in hecate (`hecate-ipc`'s `remote` requests), shared by RemoteDesktop and
//! InputCapture.
//!
//! hecate ties a remote session to the connection that opened it: [`Link::open`] keeps that
//! connection in a task, and dropping the [`Link`] closes it, which ends the session in
//! hecate (the app's EI connections are cut). hecate's news for the session arrives on the
//! receiver [`Link::open`] hands back; it closes when hecate does.
//!
//! [`eis`] makes the file descriptor `ConnectToEIS` returns: a new connection that hecate turns
//! into an EI connection for the session.

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::time::Duration;

use hecate_ipc::{Event, Remote, RemoteEvent, RemoteInput, RemoteKind, Request};
use serde_json::Value as Json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

type Reply = oneshot::Sender<Result<Json, String>>;

/// hecate's side of one portal session.
pub struct Link {
    /// hecate's id for it.
    pub id: u64,
    tx: mpsc::UnboundedSender<(Remote, Option<Reply>)>,
}

fn line(request: &Request) -> Result<Vec<u8>, String> {
    let mut l = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    l.push(b'\n');
    Ok(l)
}

/// A reply line: `Some(Ok)`/`Some(Err)`, or `None` for an event line.
fn reply(value: &Json) -> Option<Result<Json, String>> {
    let obj = value.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    if let Some(ok) = obj.get("ok") {
        return Some(Ok(ok.clone()));
    }
    obj.get("error")
        .map(|e| Err(e.as_str().map(str::to_owned).unwrap_or_else(|| e.to_string())))
}

impl Link {
    /// Open a session for `app`. Only once the person allowed it.
    pub async fn open(
        app: &str,
        kind: RemoteKind,
    ) -> Result<(Link, mpsc::UnboundedReceiver<RemoteEvent>), String> {
        let stream = crate::compositor::connect().await?;
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        write
            .write_all(&line(&Request::Remote(Remote::Open {
                app: app.to_owned(),
                kind,
            }))?)
            .await
            .map_err(|e| e.to_string())?;
        let first = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .map_err(|_| "hecate did not answer".to_owned())?
            .map_err(|e| e.to_string())?
            .ok_or("hecate closed the connection")?;
        let value: Json = serde_json::from_str(&first).map_err(|e| e.to_string())?;
        let id = match reply(&value) {
            Some(Ok(v)) => v
                .get("session")
                .and_then(Json::as_u64)
                .ok_or_else(|| format!("unexpected answer {v}"))?,
            Some(Err(e)) => return Err(e),
            None => return Err(format!("unexpected answer {first}")),
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<(Remote, Option<Reply>)>();
        let (events_tx, events) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut waiting: VecDeque<Reply> = VecDeque::new();
            loop {
                tokio::select! {
                    asked = rx.recv() => {
                        // Every Link is gone: closing the connection ends the session.
                        let Some((request, answer)) = asked else { return };
                        let Ok(bytes) = line(&Request::Remote(request)) else { continue };
                        if write.write_all(&bytes).await.is_err() {
                            return;
                        }
                        if let Some(a) = answer {
                            waiting.push_back(a);
                        }
                    }
                    got = lines.next_line() => {
                        let Ok(Some(got)) = got else { return };
                        let Ok(value) = serde_json::from_str::<Json>(&got) else { continue };
                        if let Some(r) = reply(&value) {
                            if let Some(a) = waiting.pop_front() {
                                let _ = a.send(r);
                            }
                            continue;
                        }
                        if let Ok(Event::Remote { event, .. }) = serde_json::from_value::<Event>(value) {
                            let _ = events_tx.send(event);
                        }
                    }
                }
            }
        });
        Ok((Link { id, tx }, events))
    }

    /// A request with a reply.
    pub async fn ask(&self, request: Remote) -> Result<Json, String> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send((request, Some(tx)))
            .map_err(|_| "hecate closed the connection".to_owned())?;
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| "hecate did not answer".to_owned())?
            .map_err(|_| "hecate closed the connection".to_owned())?
    }

    /// `Notify*` input: no reply.
    pub fn input(&self, input: RemoteInput) {
        let _ = self.tx.send((Remote::Input(input), None));
    }
}

/// A new EI connection to hecate for `session`, for the app.
pub async fn eis(session: u64) -> Result<OwnedFd, String> {
    let mut stream = crate::compositor::connect().await?;
    stream
        .write_all(&line(&Request::Remote(Remote::Eis { session }))?)
        .await
        .map_err(|e| e.to_string())?;
    // Byte by byte: whatever follows the newline is EI, and belongs to the app.
    let mut got = Vec::new();
    let read = async {
        loop {
            let b = stream.read_u8().await.map_err(|e| e.to_string())?;
            if b == b'\n' {
                return Ok::<_, String>(());
            }
            got.push(b);
            if got.len() > 4096 {
                return Err("hecate's answer is too long".to_owned());
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .map_err(|_| "hecate did not answer".to_owned())??;
    let value: Json = serde_json::from_slice(&got).map_err(|e| e.to_string())?;
    match reply(&value) {
        Some(Ok(_)) => {}
        Some(Err(e)) => return Err(e),
        None => return Err("unexpected answer".to_owned()),
    }
    let std = stream.into_std().map_err(|e| e.to_string())?;
    // The app's libei sets the flags it wants; start it as a plain blocking socket.
    std.set_nonblocking(false).map_err(|e| e.to_string())?;
    Ok(OwnedFd::from(std))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replies_and_events_are_told_apart() {
        assert_eq!(
            reply(&json!({"ok": {"session": 3}})),
            Some(Ok(json!({"session": 3})))
        );
        assert_eq!(reply(&json!({"error": "locked"})), Some(Err("locked".into())));
        assert_eq!(
            reply(&json!({"Remote": {"session": 3, "event": "disabled"}})),
            None
        );
        let e: Event =
            serde_json::from_value(json!({"Remote": {"session": 3, "event": "zones_changed"}})).unwrap();
        assert_eq!(
            e,
            Event::Remote {
                session: 3,
                event: RemoteEvent::ZonesChanged
            }
        );
    }
}
