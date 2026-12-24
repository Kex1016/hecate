//! hecate's IPC, typed by the `hecate-ipc` crate: one event-stream connection that keeps the
//! shell's picture of outputs, workspaces and windows current, and one-off requests.
//!
//! The stream reconnects when hecate restarts (backing off to 5 s) and reports the gap, so
//! panels can show stale data as such. Without `$HECATE_SOCKET` (another compositor, demo
//! mode) it reports `Unavailable` once and stays quiet.

use std::collections::BTreeMap;
use std::time::Duration;

use futures::{SinkExt, Stream};
use hecate_ipc::{Event, Output, Payload, Reply, Request, Window, Workspace};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// What the event stream reports.
#[derive(Debug, Clone)]
pub enum Update {
    /// No hecate to talk to.
    Unavailable,
    Connected,
    /// The connection dropped; it is retried.
    Disconnected(String),
    Event(Box<Event>),
}

/// The compositor as the shell knows it, kept by [`State::apply`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub connected: bool,
    pub outputs: BTreeMap<String, Output>,
    pub workspaces: Vec<Workspace>,
    pub windows: Vec<Window>,
    pub focused_window: Option<u64>,
    pub focused_output: Option<String>,
    pub overview_open: bool,
    /// The session is locked, by this shell or any other locker (hecate's `LockChanged`).
    pub session_locked: bool,
    /// Live screen and window captures (hecate's `CaptureSessionsChanged`), for the bar's
    /// capture dot.
    pub captures: Vec<hecate_ipc::CaptureSession>,
    /// The live screen zoom and the modifiers sticky keys hold (hecate's `AccessibilityChanged`).
    pub accessibility: hecate_ipc::Accessibility,
    /// Caps Lock is on (hecate's `CapsLockChanged`), for the login and lock screens' warning.
    pub caps_lock: bool,
    /// hecate has said whether the session is locked (its first `LockChanged`, which opens
    /// every event stream). Until then `session_locked` is a guess: a service that must not run
    /// under the lock waits for it (the clipboard history, auto-mounting).
    pub lock_known: bool,
}

impl State {
    /// Fold one update in. Returns whether anything changed.
    pub fn apply(&mut self, update: &Update) -> bool {
        let before = self.clone();
        match update {
            Update::Unavailable => *self = State::default(),
            Update::Connected => self.connected = true,
            Update::Disconnected(_) => self.connected = false,
            Update::Event(event) => self.apply_event(event),
        }
        *self != before
    }

    fn apply_event(&mut self, event: &Event) {
        match event {
            Event::WorkspacesChanged { workspaces } => self.workspaces = workspaces.clone(),
            Event::WindowsChanged { windows } => {
                self.windows = windows.clone();
                self.focused_window = windows.iter().find(|w| w.is_focused).map(|w| w.id);
            }
            Event::OutputsChanged { outputs } => {
                self.outputs = outputs.clone();
                if let Some(o) = outputs.values().find(|o| o.is_focused) {
                    self.focused_output = Some(o.name.clone());
                }
            }
            Event::WindowFocusChanged { id } => {
                self.focused_window = *id;
                for w in &mut self.windows {
                    w.is_focused = Some(w.id) == *id;
                }
            }
            Event::WorkspaceActivated { id, focused } => {
                let output = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == *id)
                    .and_then(|w| w.output.clone());
                for w in &mut self.workspaces {
                    if w.output == output {
                        w.is_active = w.id == *id;
                    }
                    if *focused {
                        w.is_focused = w.id == *id;
                    }
                }
            }
            Event::OutputFocusChanged { output } => {
                self.focused_output = output.clone();
                for o in self.outputs.values_mut() {
                    o.is_focused = Some(&o.name) == output.as_ref();
                }
            }
            Event::OverviewChanged { open } => self.overview_open = *open,
            Event::CaptureSessionsChanged { sessions } => self.captures = sessions.clone(),
            Event::AccessibilityChanged(now) => {
                crate::core::arm::set_slow_keys(now.slow_key_ms);
                self.accessibility = now.clone();
            }
            Event::CapsLockChanged { on } => self.caps_lock = *on,
            Event::LockChanged { locked } => {
                self.session_locked = *locked;
                self.lock_known = true;
            }
            Event::KeyboardLayoutsChanged { .. }
            | Event::KeyboardLayoutSwitched { .. }
            | Event::ConfigReloaded { .. }
            | Event::Signal { .. }
            // The keys panel's, which says that a program reads the keyboard.
            | Event::ChordChanged { .. }
            // Only on `input_activity_stream` connections (the gamepad service's own).
            | Event::InputActivity { .. }
            // Only on the connection that registered the shortcut (the portal's).
            | Event::Shortcut { .. }
            // Only on the connection that opened the remote session (the portal's).
            | Event::Remote { .. } => {}
        }
    }

    pub fn focused_window(&self) -> Option<&Window> {
        let id = self.focused_window?;
        self.windows.iter().find(|w| w.id == id)
    }
}

/// hecate's socket, if this session has one.
pub fn socket() -> Option<String> {
    std::env::var(hecate_ipc::SOCKET_ENV)
        .ok()
        .filter(|s| !s.is_empty())
}

/// One request on its own connection.
pub async fn request(request: Request) -> Result<Payload, String> {
    let path = socket().ok_or_else(|| format!("{} is not set", hecate_ipc::SOCKET_ENV))?;
    let stream = UnixStream::connect(&path)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    let reply = lines
        .next_line()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("hecate closed the connection")?;
    match serde_json::from_str::<Reply>(&reply).map_err(|e| e.to_string())? {
        Reply::Ok(payload) => Ok(payload),
        Reply::Error(e) => Err(e),
    }
}

/// Run an action, as a bind would (`{"action": "close"}`, ...), for panels' buttons.
pub async fn action(action: serde_json::Value) -> Result<(), String> {
    request(Request::Action { action, target: None })
        .await
        .map(|_| ())
}

/// The event stream, reconnecting for as long as the shell runs.
pub fn events() -> impl Stream<Item = Update> {
    iced::stream::channel(
        64,
        async move |mut out: futures::channel::mpsc::Sender<Update>| {
            let Some(path) = socket() else {
                let _ = out.send(Update::Unavailable).await;
                return std::future::pending().await;
            };
            let mut backoff = Duration::from_millis(250);
            loop {
                let err = match stream_once(&path, &mut out, &mut backoff).await {
                    Ok(()) => "hecate closed the event stream".to_owned(),
                    Err(e) => e,
                };
                if out.send(Update::Disconnected(err)).await.is_err() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        },
    )
}

async fn stream_once(
    path: &str,
    out: &mut futures::channel::mpsc::Sender<Update>,
    backoff: &mut Duration,
) -> Result<(), String> {
    let stream = UnixStream::connect(path)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&Request::EventStream).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    // The first line answers the request; the full state follows as events.
    let first = lines
        .next_line()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("hecate closed the connection")?;
    if let Reply::Error(e) = serde_json::from_str::<Reply>(&first).map_err(|e| e.to_string())? {
        return Err(e);
    }
    *backoff = Duration::from_millis(250);
    out.send(Update::Connected)
        .await
        .map_err(|_| "shell stopped".to_owned())?;
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        match serde_json::from_str::<Event>(&line) {
            Ok(event) => out
                .send(Update::Event(Box::new(event)))
                .await
                .map_err(|_| "shell stopped".to_owned())?,
            // A newer hecate's event this build doesn't know: skip it.
            Err(e) => tracing::debug!("hecate: unknown event {line}: {e}"),
        }
    }
    Ok(())
}
