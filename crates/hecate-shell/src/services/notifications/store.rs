//! The notification list and its rules, with no D-Bus in it (so the rules are tested on their
//! own). Same rules and same file as `services/Notifications.qml`:
//!
//! - Every notification goes to the list (the history). It pops up unless popups are held off
//!   (do-not-disturb, the quick panel open) or it is a Claude permission request (those have
//!   their own toast and only go to the history).
//! - A popup times out after its own `expire_timeout`, or the config's
//!   `notifications.timeout` when the app left it to the server (-1). 0 never times out.
//!   Urgent ones (critical, the `permission` category, Claude asking to allow something) never
//!   time out. A timed-out popup stays in the history, except a transient one, which goes.
//! - The history is `$XDG_CACHE_HOME/quickshell/notifications/notifications.json`, written on
//!   every add and remove, in the QML shell's format (hecate-mcp reads it too).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Why a notification closed (`NotificationClosed`'s reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    /// The app called `CloseNotification`.
    Closed = 3,
    Undefined = 4,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    pub fn from_byte(b: u8) -> Urgency {
        match b {
            0 => Urgency::Low,
            2 => Urgency::Critical,
            _ => Urgency::Normal,
        }
    }

    /// The file's form. The QML shell wrote whatever Quickshell's enum printed, so reading
    /// takes numbers and names.
    pub fn as_str(self) -> &'static str {
        match self {
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::Critical => "critical",
        }
    }

    pub fn parse(s: &str) -> Urgency {
        let s = s.to_ascii_lowercase();
        if s == "0" || s.contains("low") {
            Urgency::Low
        } else if s == "2" || s.contains("critical") {
            Urgency::Critical
        } else {
            Urgency::Normal
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub identifier: String,
    pub text: String,
}

/// One notification, live (its app can still be told about actions) or from the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// The D-Bus id, which is also the shell's id: one counter that starts above every id in
    /// the file.
    pub id: u32,
    pub app_name: String,
    /// An icon name, a path or a `file://` URL, as the app sent it.
    pub app_icon: String,
    pub summary: String,
    /// The body with the app's markup (`<b>`, `<i>`, `<u>`, `<a href>`, `<img>`).
    pub body: String,
    /// A path, `file://` URL or icon name; pixel data is saved as a PNG under the cache and
    /// given here as its path.
    pub image: String,
    pub actions: Vec<Action>,
    /// The `default` action is the notification itself (a click on the card), not a button.
    pub has_default_action: bool,
    pub urgency: Urgency,
    pub category: String,
    pub desktop_entry: String,
    /// When it arrived, ms since the epoch.
    pub time: i64,
    pub popup: bool,
    pub transient: bool,
    /// Stays after an action is invoked.
    pub resident: bool,
    /// A Claude permission request (hint `x-hecate-claude-request`).
    pub claude_request: bool,
    /// Never times out and never gets through do-not-disturb (see [`is_urgent`]).
    pub urgent: bool,
    /// The `value` hint, 0 to 100: how far a copy or download has got.
    pub progress: Option<u8>,
    /// When its popup times out, ms since the epoch.
    pub expires: Option<i64>,
    /// Still tracked by the server: its actions can be invoked. False for ones from the file.
    pub live: bool,
}

/// What an app sent, already taken apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Incoming {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    /// Pairs of (identifier, text).
    pub actions: Vec<Action>,
    pub urgency: Urgency,
    pub category: String,
    pub desktop_entry: String,
    pub image: String,
    pub transient: bool,
    pub resident: bool,
    pub claude_request: bool,
    /// The `value` hint, 0 to 100.
    pub progress: Option<u8>,
    /// ms; -1 the server's choice, 0 never.
    pub expire_timeout: i32,
}

/// Critical, or a request that needs an answer (the `permission` category, or Claude asking
/// whether it may do something). Kept in step with the QML shell's `isUrgent`.
pub fn is_urgent(n: &Incoming) -> bool {
    if n.urgency == Urgency::Critical {
        return true;
    }
    if n.category == "permission" || n.category == "permission.request" {
        return true;
    }
    let app = n.app_name.to_lowercase();
    let summary = n.summary.to_lowercase();
    app.contains("claude")
        && ["permission", "allow", "approve"]
            .iter()
            .any(|w| summary.contains(w))
}

/// What a change means for the apps: signals to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Closed(u32, CloseReason),
    Action(u32, String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Store {
    /// Oldest first.
    pub list: Vec<Notification>,
    /// Popups since the history was last looked at.
    pub unread: u32,
    /// Do-not-disturb (not kept across restarts, like the QML shell).
    pub silent: bool,
    /// Popups held off by a panel (the quick panel open, a fullscreen game).
    pub popups_inhibited: bool,
    next_id: u32,
}

impl Store {
    pub fn new(list: Vec<Notification>) -> Store {
        let next_id = list.iter().map(|n| n.id).max().unwrap_or(0).saturating_add(1);
        Store {
            list,
            next_id: next_id.max(1),
            ..Default::default()
        }
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    pub fn get(&self, id: u32) -> Option<&Notification> {
        self.list.iter().find(|n| n.id == id)
    }

    /// The popups, oldest first.
    pub fn popups(&self) -> impl Iterator<Item = &Notification> {
        self.list.iter().filter(|n| n.popup)
    }

    /// A new notification (or a replacement of a live one). Returns its id.
    pub fn notify(&mut self, n: Incoming, now: i64, default_timeout_ms: i64) -> u32 {
        let urgent = is_urgent(&n);
        let replacing = (n.replaces_id != 0)
            .then(|| self.list.iter().position(|o| o.id == n.replaces_id && o.live))
            .flatten();
        let (id, was_popup) = match replacing {
            Some(i) => {
                let old = self.list.remove(i);
                (old.id, old.popup)
            }
            None => (self.take_id(), false),
        };
        let has_default_action = n.actions.iter().any(|a| a.identifier == "default");
        let mut notification = Notification {
            id,
            app_name: n.app_name,
            app_icon: n.app_icon,
            summary: n.summary,
            body: n.body,
            image: n.image,
            actions: n
                .actions
                .into_iter()
                .filter(|a| a.identifier != "default")
                .collect(),
            has_default_action,
            urgency: n.urgency,
            category: n.category,
            desktop_entry: n.desktop_entry,
            time: now,
            popup: false,
            transient: n.transient,
            resident: n.resident,
            claude_request: n.claude_request,
            urgent,
            progress: n.progress,
            expires: None,
            live: true,
        };
        if !notification.claude_request && !self.silent && !self.popups_inhibited {
            notification.popup = true;
            if !urgent && n.expire_timeout != 0 {
                let ms = if n.expire_timeout < 0 {
                    default_timeout_ms.max(0)
                } else {
                    n.expire_timeout as i64
                };
                notification.expires = Some(now + ms);
            }
            // a copy or download moving its bar is the same message, not a new one
            if !(was_popup && n.progress.is_some()) {
                self.unread += 1;
            }
        }
        self.list.push(notification);
        id
    }

    /// The next popup timeout, if any.
    pub fn next_expiry(&self) -> Option<i64> {
        self.list
            .iter()
            .filter(|n| n.popup)
            .filter_map(|n| n.expires)
            .min()
    }

    /// Time popups out. Transient ones leave the history too.
    pub fn tick(&mut self, now: i64) -> Vec<Outgoing> {
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for n in &mut self.list {
            if n.popup && n.expires.is_some_and(|t| t <= now) {
                n.expires = None;
                n.popup = false;
                if n.transient {
                    gone.push(n.id);
                }
            }
        }
        for id in gone {
            if let Some(n) = self.remove(id)
                && n.live
            {
                out.push(Outgoing::Closed(id, CloseReason::Expired));
            }
        }
        out
    }

    fn remove(&mut self, id: u32) -> Option<Notification> {
        let i = self.list.iter().position(|n| n.id == id)?;
        Some(self.list.remove(i))
    }

    /// The user dismissed them.
    pub fn discard(&mut self, ids: &[u32]) -> Vec<Outgoing> {
        ids.iter()
            .filter_map(|&id| self.remove(id))
            .filter(|n| n.live)
            .map(|n| Outgoing::Closed(n.id, CloseReason::Dismissed))
            .collect()
    }

    pub fn discard_all(&mut self) -> Vec<Outgoing> {
        let ids: Vec<u32> = self.list.iter().map(|n| n.id).collect();
        self.discard(&ids)
    }

    /// The app closed it. Returns whether it existed.
    pub fn close(&mut self, id: u32) -> bool {
        self.remove(id).is_some()
    }

    /// An action (or `default` for a click on the card). The notification goes unless it is
    /// resident. Nothing happens for one that isn't live or has no such action.
    pub fn invoke(&mut self, id: u32, action: &str) -> Vec<Outgoing> {
        let Some(n) = self.get(id) else {
            return vec![];
        };
        let known = if action == "default" {
            n.has_default_action
        } else {
            n.actions.iter().any(|a| a.identifier == action)
        };
        let mut out = Vec::new();
        if n.live && known {
            out.push(Outgoing::Action(id, action.to_owned()));
        }
        if !n.resident || !n.live {
            out.extend(self.discard(&[id]));
        }
        out
    }

    /// Keep a popup up (the pointer is over it).
    pub fn cancel_timeout(&mut self, id: u32) {
        if let Some(n) = self.list.iter_mut().find(|n| n.id == id) {
            n.expires = None;
        }
    }

    /// Take a popup down now (it stays in the history).
    pub fn timeout(&mut self, id: u32) {
        if let Some(n) = self.list.iter_mut().find(|n| n.id == id) {
            n.popup = false;
            n.expires = None;
        }
    }

    pub fn timeout_all(&mut self) {
        for n in &mut self.list {
            n.popup = false;
            n.expires = None;
        }
    }

    pub fn mark_all_read(&mut self) {
        self.unread = 0;
    }

    /// The history as the file holds it.
    pub fn to_json(&self) -> String {
        let v: Vec<Saved> = self.list.iter().map(Saved::from).collect();
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "[]".into())
    }
}

/// One entry of `notifications.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    notification_id: u32,
    actions: Vec<Action>,
    app_icon: String,
    app_name: String,
    body: String,
    image: String,
    summary: String,
    time: f64,
    urgency: Value,
}

impl From<&Notification> for Saved {
    fn from(n: &Notification) -> Saved {
        Saved {
            notification_id: n.id,
            actions: n.actions.clone(),
            app_icon: n.app_icon.clone(),
            app_name: n.app_name.clone(),
            body: n.body.clone(),
            image: n.image.clone(),
            summary: n.summary.clone(),
            time: n.time as f64,
            urgency: Value::String(n.urgency.as_str().into()),
        }
    }
}

/// Read the file. A broken file is an empty history (and is overwritten on the next change),
/// as in the QML shell.
pub fn parse(text: &str) -> Vec<Notification> {
    let saved: Vec<Saved> = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("notifications: unreadable history, starting empty: {e}");
            return vec![];
        }
    };
    saved
        .into_iter()
        .map(|s| Notification {
            id: s.notification_id,
            app_name: s.app_name,
            app_icon: s.app_icon,
            summary: s.summary,
            body: s.body,
            image: s.image,
            // Actions mean nothing once the sender is gone.
            actions: vec![],
            has_default_action: false,
            urgency: match &s.urgency {
                Value::String(u) => Urgency::parse(u),
                Value::Number(n) => Urgency::from_byte(n.as_u64().unwrap_or(1) as u8),
                _ => Urgency::Normal,
            },
            category: String::new(),
            desktop_entry: String::new(),
            time: s.time as i64,
            popup: false,
            transient: false,
            resident: false,
            claude_request: false,
            urgent: false,
            progress: None,
            expires: None,
            live: false,
        })
        .collect()
}

/// `$XDG_CACHE_HOME/quickshell/notifications/notifications.json`.
pub fn path() -> PathBuf {
    cache_dir().join("notifications/notifications.json")
}

/// Where pixel-data images are saved.
pub fn images_dir() -> PathBuf {
    cache_dir().join("notifications/images")
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("quickshell")
}

/// Write the file atomically (a temp file, then rename).
pub fn save(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

/// Pixel data (`image-data`, `iiibiiay`) as RGBA8, for the PNG writer.
pub fn to_rgba(
    width: i32,
    height: i32,
    rowstride: i32,
    has_alpha: bool,
    bits: i32,
    channels: i32,
    data: &[u8],
) -> Option<(u32, u32, Vec<u8>)> {
    if width <= 0 || height <= 0 || bits != 8 || !(3..=4).contains(&channels) {
        return None;
    }
    let (w, h, stride, ch) = (
        width as usize,
        height as usize,
        rowstride as usize,
        channels as usize,
    );
    if has_alpha != (ch == 4) || stride < w * ch || data.len() < stride * (h - 1) + w * ch {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &data[y * stride..y * stride + w * ch];
        for px in row.chunks_exact(ch) {
            out.extend_from_slice(&px[..3]);
            out.push(if ch == 4 { px[3] } else { 255 });
        }
    }
    Some((w as u32, h as u32, out))
}

/// Encode RGBA8 as a PNG file.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    w.write_image_data(rgba).map_err(std::io::Error::other)
}
