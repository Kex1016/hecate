//! `org.freedesktop.impl.portal.Notification` (version 2), forwarded to the desktop's
//! notification server (`org.freedesktop.Notifications`, the shell's own) and back.
//!
//! | Portal | Notification server |
//! | --- | --- |
//! | `title` | summary |
//! | `markup-body`, else `body` (escaped) | body (the shell reads body markup) |
//! | `icon` `themed` | `app_icon` (the first name) |
//! | `icon` `file-descriptor` (or v1 `bytes`) | a PNG/JPEG/SVG under `$XDG_RUNTIME_DIR/hecate-crossroads/icons/`, as `image-path` |
//! | `priority` low / normal / high / urgent | `urgency` 0 / 1 / 1 / 2 |
//! | `default-action` | the `default` action |
//! | `buttons` | actions `b0`, `b1`, ... with their labels |
//! | `category` | `category` |
//! | `display-hint` `transient`, `persistent` | `transient`, `resident` |
//! | `display-hint` `show-as-new` | the old one is closed and a new one sent, instead of replacing it |
//! | `sound` `silent` | `suppress-sound` |
//! | the app id | `desktop-entry` |
//!
//! When the person picks an action: an `app.` action of a D-Bus activatable app is activated
//! through `org.freedesktop.Application.ActivateAction`; any other goes back as the portal's
//! `ActionInvoked` (with `app.` taken off, as GLib's action names expect), with the target and
//! the server's XDG activation token. Clicking a notification without a default action
//! activates a D-Bus activatable app.

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use zbus::message::Type;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, interface};

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// The largest icon read from a file descriptor.
pub const MAX_ICON: usize = 8 << 20;

/// A portal notification, ready for `Notify`.
#[derive(Debug, Default)]
pub struct Converted {
    pub summary: String,
    pub body: String,
    pub app_icon: String,
    /// `Notify`'s actions: key, label, key, label, ...
    pub actions: Vec<String>,
    pub hints: HashMap<String, OwnedValue>,
    /// Action key -> (portal action, target).
    pub keys: HashMap<String, (String, Option<OwnedValue>)>,
    /// Icon bytes to write to a file (`file-descriptor` or `bytes`).
    pub icon_bytes: Option<Vec<u8>>,
    pub show_as_new: bool,
    /// The app asked for a default action.
    pub has_default: bool,
}

fn string(v: &Value<'_>) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => string(inner),
        _ => None,
    }
}

fn strings(v: &Value<'_>) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(string).collect(),
        Value::Value(inner) => strings(inner),
        other => string(other).into_iter().collect(),
    }
}

fn bytes(v: &Value<'_>) -> Option<Vec<u8>> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|b| match b {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect(),
        Value::Value(inner) => bytes(inner),
        _ => None,
    }
}

/// Read a sealed memfd (or any file) from its start without moving its offset.
pub fn read_fd(fd: std::os::fd::BorrowedFd<'_>, max: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        // SAFETY: a valid fd and a buffer of the given length.
        let n = unsafe {
            libc::pread(
                fd.as_raw_fd(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                out.len() as libc::off_t,
            )
        };
        if n < 0 {
            return None;
        }
        if n == 0 {
            return Some(out);
        }
        out.extend_from_slice(&buf[..n as usize]);
        if out.len() > max {
            return None;
        }
    }
}

/// The icon's file type by its first bytes: png, jpg or svg (the spec's three).
pub fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    let head = String::from_utf8_lossy(&data[..data.len().min(512)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg")) {
        return Some("svg");
    }
    None
}

fn icon(conv: &mut Converted, v: &Value<'_>) {
    match v {
        Value::Str(name) => conv.app_icon = name.to_string(),
        Value::Value(inner) => icon(conv, inner),
        Value::Structure(s) => {
            let f = s.fields();
            if f.len() != 2 {
                return;
            }
            let Some(kind) = string(&f[0]) else { return };
            match kind.as_str() {
                "themed" => {
                    if let Some(first) = strings(&f[1]).into_iter().next() {
                        conv.app_icon = first;
                    }
                }
                "bytes" => conv.icon_bytes = bytes(&f[1]).filter(|b| b.len() <= MAX_ICON),
                "file-descriptor" => {
                    let fd = match &f[1] {
                        Value::Fd(fd) => Some(fd),
                        Value::Value(inner) => match &**inner {
                            Value::Fd(fd) => Some(fd),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(fd) = fd {
                        conv.icon_bytes = read_fd(fd.as_fd(), MAX_ICON);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn hint(v: impl Into<Value<'static>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).expect("no fds in hints")
}

/// Turn a portal notification into `Notify`'s arguments.
pub fn convert(app_id: &str, n: &HashMap<String, OwnedValue>) -> Converted {
    let mut c = Converted::default();
    let get = |k: &str| n.get(k).map(|v| &**v);
    c.summary = get("title").and_then(string).unwrap_or_default();
    c.body = match get("markup-body").and_then(string) {
        Some(markup) => markup,
        None => crate::refuse::escape(&get("body").and_then(string).unwrap_or_default()),
    };
    if let Some(v) = get("icon") {
        icon(&mut c, v);
    }
    let urgency: u8 = match get("priority").and_then(string).as_deref() {
        Some("low") => 0,
        Some("urgent") => 2,
        _ => 1,
    };
    c.hints.insert("urgency".into(), hint(urgency));
    if !app_id.is_empty() {
        c.hints.insert("desktop-entry".into(), hint(app_id.to_owned()));
    }
    if let Some(category) = get("category").and_then(string) {
        c.hints.insert("category".into(), hint(category));
    }
    for h in get("display-hint").map(strings).unwrap_or_default() {
        match h.as_str() {
            "transient" => {
                c.hints.insert("transient".into(), hint(true));
            }
            "persistent" => {
                c.hints.insert("resident".into(), hint(true));
            }
            "show-as-new" => c.show_as_new = true,
            _ => {}
        }
    }
    if get("sound").and_then(string).as_deref() == Some("silent") {
        c.hints.insert("suppress-sound".into(), hint(true));
    }
    if let Some(action) = get("default-action").and_then(string) {
        let target = n.get("default-action-target").and_then(|v| v.try_clone().ok());
        c.actions.extend(["default".to_owned(), String::new()]);
        c.keys.insert("default".into(), (action, target));
        c.has_default = true;
    }
    if let Some(buttons) = n
        .get("buttons")
        .and_then(|v| Vec::<HashMap<String, OwnedValue>>::try_from(v.try_clone().ok()?).ok())
    {
        for (i, b) in buttons.iter().enumerate() {
            let Some(action) = b.get("action").and_then(|v| string(v)) else {
                continue;
            };
            let label = b.get("label").and_then(|v| string(v)).unwrap_or_default();
            if label.is_empty() {
                // Purpose-only buttons (system.custom-alert) aren't shown.
                continue;
            }
            let key = format!("b{i}");
            c.actions.extend([key.clone(), label]);
            c.keys
                .insert(key, (action, b.get("target").and_then(|v| v.try_clone().ok())));
        }
    }
    c
}

/// The object path GApplication exports for `app_id`.
pub fn app_path(app_id: &str) -> String {
    let mut p = String::from("/");
    p.push_str(&app_id.replace('.', "/").replace('-', "_"));
    p
}

struct Shown {
    server_id: u32,
    keys: HashMap<String, (String, Option<OwnedValue>)>,
    has_default: bool,
    icon_file: Option<PathBuf>,
}

#[derive(Default)]
struct State {
    shown: HashMap<(String, String), Shown>,
    by_server: HashMap<u32, (String, String)>,
    tokens: HashMap<u32, String>,
}

pub struct Notifications {
    conn: Connection,
    state: Mutex<State>,
}

impl Notifications {
    pub fn new(conn: Connection) -> Arc<Notifications> {
        Arc::new(Notifications {
            conn,
            state: Mutex::default(),
        })
    }

    fn icon_dir() -> PathBuf {
        crate::runtime_dir().join("hecate-crossroads").join("icons")
    }

    fn write_icon(app_id: &str, id: &str, data: &[u8]) -> Option<PathBuf> {
        let ext = sniff(data)?;
        let dir = Self::icon_dir();
        std::fs::create_dir_all(&dir).ok()?;
        let mut h: u64 = 0xcbf29ce484222325;
        for b in app_id
            .bytes()
            .chain([0])
            .chain(id.bytes())
            .chain([0])
            .chain(data.iter().copied())
        {
            h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
        let path = dir.join(format!("{h:016x}.{ext}"));
        std::fs::write(&path, data).ok()?;
        Some(path)
    }

    fn forget_server_id(&self, server_id: u32) {
        let mut s = self.state.lock().unwrap();
        s.tokens.remove(&server_id);
        if let Some(key) = s.by_server.remove(&server_id)
            && s.shown.get(&key).is_some_and(|sh| sh.server_id == server_id)
            && let Some(shown) = s.shown.remove(&key)
            && let Some(f) = shown.icon_file
        {
            let _ = std::fs::remove_file(f);
        }
    }

    pub async fn add(&self, app_id: &str, id: &str, n: &HashMap<String, OwnedValue>) -> zbus::Result<u32> {
        let c = convert(app_id, n);
        let old = self
            .state
            .lock()
            .unwrap()
            .shown
            .get(&(app_id.to_owned(), id.to_owned()))
            .map(|s| s.server_id);
        let mut replaces = old.unwrap_or(0);
        if c.show_as_new && replaces != 0 {
            self.close_on_server(replaces).await;
            replaces = 0;
        }
        let mut hints = c.hints;
        let icon_file = c
            .icon_bytes
            .as_deref()
            .and_then(|b| Self::write_icon(app_id, id, b));
        if let Some(f) = &icon_file {
            hints.insert("image-path".into(), hint(f.to_string_lossy().into_owned()));
        }
        let hints: HashMap<&str, Value<'_>> = hints
            .iter()
            .map(|(k, v)| (k.as_str(), Value::from(v.clone())))
            .collect();
        let app_name = crate::desktop::display_name(app_id);
        let reply = self
            .conn
            .call_method(
                Some(DEST),
                PATH,
                Some(DEST),
                "Notify",
                &(
                    app_name,
                    replaces,
                    c.app_icon.as_str(),
                    c.summary.as_str(),
                    c.body.as_str(),
                    &c.actions,
                    hints,
                    -1i32,
                ),
            )
            .await?;
        let server_id: u32 = reply.body().deserialize()?;
        let mut s = self.state.lock().unwrap();
        let key = (app_id.to_owned(), id.to_owned());
        if let Some(prev) = s.shown.remove(&key) {
            if prev.server_id != server_id {
                s.by_server.remove(&prev.server_id);
            }
            if let Some(f) = prev.icon_file
                && Some(&f) != icon_file.as_ref()
            {
                let _ = std::fs::remove_file(f);
            }
        }
        s.by_server.insert(server_id, key.clone());
        s.shown.insert(
            key,
            Shown {
                server_id,
                keys: c.keys,
                has_default: c.has_default,
                icon_file,
            },
        );
        Ok(server_id)
    }

    async fn close_on_server(&self, server_id: u32) {
        let _ = self
            .conn
            .call_method(Some(DEST), PATH, Some(DEST), "CloseNotification", &(server_id,))
            .await;
        self.forget_server_id(server_id);
    }

    pub async fn remove(&self, app_id: &str, id: &str) {
        let server_id = self
            .state
            .lock()
            .unwrap()
            .shown
            .get(&(app_id.to_owned(), id.to_owned()))
            .map(|s| s.server_id);
        if let Some(server_id) = server_id {
            self.close_on_server(server_id).await;
        }
    }

    /// How many notifications are shown (tests).
    pub fn len(&self) -> usize {
        self.state.lock().unwrap().shown.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    async fn invoked(&self, server_id: u32, key: &str) {
        let (app_id, id, action, has_default, token) = {
            let s = self.state.lock().unwrap();
            let Some((app_id, id)) = s.by_server.get(&server_id).cloned() else {
                return;
            };
            let Some(shown) = s.shown.get(&(app_id.clone(), id.clone())) else {
                return;
            };
            (
                app_id,
                id,
                shown
                    .keys
                    .get(key)
                    .map(|(a, t)| (a.clone(), t.as_ref().and_then(|t| t.try_clone().ok()))),
                shown.has_default,
                s.tokens.get(&server_id).cloned(),
            )
        };
        let platform = || -> HashMap<&str, Value<'_>> {
            token
                .iter()
                .map(|t| ("activation-token", Value::from(t.as_str())))
                .collect()
        };
        let activatable = || crate::desktop::find(&app_id).is_some_and(|e| e.dbus_activatable);
        let Some((action, target)) = action else {
            if key == "default" && !has_default && activatable() {
                let r = self
                    .conn
                    .call_method(
                        Some(app_id.as_str()),
                        app_path(&app_id).as_str(),
                        Some("org.freedesktop.Application"),
                        "Activate",
                        &(platform(),),
                    )
                    .await;
                if let Err(e) = r {
                    tracing::debug!("notification: activating {app_id}: {e}");
                }
            }
            return;
        };
        let name = action.strip_prefix("app.").unwrap_or(&action).to_owned();
        if action.starts_with("app.") && activatable() {
            let params: Vec<Value<'_>> = target.iter().map(|t| Value::from(t.clone())).collect();
            let r = self
                .conn
                .call_method(
                    Some(app_id.as_str()),
                    app_path(&app_id).as_str(),
                    Some("org.freedesktop.Application"),
                    "ActivateAction",
                    &(name.as_str(), params, platform()),
                )
                .await;
            match r {
                Ok(_) => return,
                Err(e) => {
                    tracing::debug!("notification: ActivateAction on {app_id}: {e}; sending ActionInvoked")
                }
            }
        }
        let mut parameter: Vec<Value<'_>> = Vec::new();
        if let Some(t) = target {
            parameter.push(Value::from(t));
        }
        parameter.push(Value::from(platform()));
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::PORTAL_PATH)
            && let Err(e) = Interface::action_invoked(&emitter, &app_id, &id, &name, parameter).await
        {
            tracing::warn!("notification: ActionInvoked: {e}");
        }
    }

    /// Follow the server's `ActionInvoked`, `ActivationToken` and `NotificationClosed`.
    pub async fn listen(self: Arc<Self>) {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(DEST)
            .and_then(|r| r.interface(DEST))
            .and_then(|r| r.path(PATH))
            .map(|r| r.build());
        let rule = match rule {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("notification: {e}");
                return;
            }
        };
        let mut stream = match MessageStream::for_match_rule(rule, &self.conn, Some(256)).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("notification: can't follow the server: {e}");
                return;
            }
        };
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let header = msg.header();
                let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                let body = msg.body();
                match member.as_str() {
                    "ActionInvoked" => {
                        if let Ok((id, key)) = body.deserialize::<(u32, String)>() {
                            self.invoked(id, &key).await;
                        }
                    }
                    "ActivationToken" => {
                        if let Ok((id, token)) = body.deserialize::<(u32, String)>() {
                            self.state.lock().unwrap().tokens.insert(id, token);
                        }
                    }
                    "NotificationClosed" => {
                        if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                            self.forget_server_id(id);
                        }
                    }
                    _ => {}
                }
            }
        });
    }
}

pub struct Interface(pub Arc<Notifications>);

#[interface(name = "org.freedesktop.impl.portal.Notification")]
impl Interface {
    async fn add_notification(
        &self,
        app_id: &str,
        id: &str,
        notification: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        self.0
            .add(app_id, id, &notification)
            .await
            .map(|_| ())
            .map_err(|e| zbus::fdo::Error::Failed(format!("no notification server: {e}")))
    }

    async fn remove_notification(&self, app_id: &str, id: &str) {
        self.0.remove(app_id, id).await;
    }

    #[zbus(property)]
    fn supported_options(&self) -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("category".to_owned(), hint(Vec::<String>::new())),
            ("button-purpose".to_owned(), hint(Vec::<String>::new())),
        ])
    }

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        app_id: &str,
        id: &str,
        action: &str,
        parameter: Vec<Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
