//! `org.freedesktop.impl.portal.RemoteDesktop` (version 2): a program drives this desktop's
//! keyboard, pointer and touch screen, and may see a screen (through ScreenCast's
//! `SelectSources` on the same session) and use the clipboard ([`crate::clipboard`]).
//!
//! - `CreateSession` exports the session and gives it a place among the ScreenCast sessions,
//!   so ScreenCast's `SelectSources` works on it and its screen is cast by Lens like any other.
//! - `SelectDevices` keeps the device types, `persist_mode` and the frontend's `restore_data`.
//! - `Start` is refused while the session is locked. Otherwise a remembered grant (a restore
//!   token of this app, everything in it still there) starts without asking; else the shell
//!   asks (`portal ask`, kind `remote_desktop`, below). Then hecate opens the session
//!   ([`crate::remote::Link`]), Lens casts the screen, and the answer carries `devices`,
//!   `streams`, `clipboard_enabled` and, when remembered, `restore_data`.
//! - `ConnectToEIS` hands the app a connection to hecate's EIS server for the session;
//!   `Notify*` sends the same input through hecate's socket.
//!
//! hecate ends the session when the person takes the keyboard and pointer back (the release
//! chord, Mod+Escape): the frontend gets `Closed`. The session shows in `ScreenCasts1.List`
//! with `control` set, for the bar's gold dot and Lens's stop button.
//!
//! # The `remote_desktop` question (for `panels/portal/remote.rs`)
//!
//! Besides the common fields ([`crate::shell`]): `keyboard`, `pointer`, `touch` (what the app
//! asked for), `clipboard` (asked for), `screen` (it asked to see a screen), `outputs` (the
//! screens to pick from, the focused one first), `windows` (it can only have windows: the
//! share picker follows) and `persist`. The answer: `{"response", "keyboard", "pointer",
//! "touch", "clipboard", "output": "DP-1" | null, "remember": bool}`. Anything the app didn't
//! ask for is ignored.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use hecate_ipc::{RemoteEvent, RemoteInput, RemoteKind};
use hecate_lens::CursorMode;
use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::remote::Link;
use crate::restore::{self, Found, Grant};
use crate::screencast::{self, CastSession, MONITOR, ScreenCasts, Selection, Target, WINDOW};
use crate::shell::{self, Outcome};
use crate::{PortalError, clipboard::Clipboard};

pub const KEYBOARD: u32 = 1;
pub const POINTER: u32 = 2;
pub const TOUCHSCREEN: u32 = 4;
pub const ALL: u32 = KEYBOARD | POINTER | TOUCHSCREEN;

fn get<T: TryFrom<OwnedValue>>(options: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    options.get(key).and_then(|v| T::try_from(v.clone()).ok())
}

/// What `SelectDevices` asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Devices {
    pub types: u32,
    pub persist_mode: u32,
    pub restore_token: Option<String>,
}

impl Default for Devices {
    fn default() -> Self {
        Devices {
            types: ALL,
            persist_mode: 0,
            restore_token: None,
        }
    }
}

pub fn devices(options: &HashMap<String, OwnedValue>) -> Devices {
    Devices {
        types: get::<u32>(options, "types").unwrap_or(ALL) & ALL,
        persist_mode: get::<u32>(options, "persist_mode").unwrap_or(0).min(2),
        restore_token: options.get("restore_data").and_then(screencast::restore_token),
    }
}

/// The question for the shell.
pub fn question(
    app_id: &str,
    parent_window: &str,
    asked: &Devices,
    clipboard: bool,
    screen: Option<&Selection>,
    outputs: &[String],
) -> Json {
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    let monitors = screen.is_some_and(|s| s.types & MONITOR != 0);
    json!({
        "kind": "remote_desktop",
        "app_id": app_id,
        "app_name": crate::desktop::display_name(app_id),
        "app_icon": entry.icon,
        "parent_window": parent_window,
        "keyboard": asked.types & KEYBOARD != 0,
        "pointer": asked.types & POINTER != 0,
        "touch": asked.types & TOUCHSCREEN != 0,
        "clipboard": clipboard,
        "screen": screen.is_some(),
        "outputs": if monitors { outputs.to_vec() } else { Vec::new() },
        "windows": screen.is_some() && !monitors,
        "persist": asked.persist_mode,
    })
}

/// The person's choice, inside what the app asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub devices: u32,
    pub clipboard: bool,
    pub output: Option<String>,
    pub remember: bool,
}

pub fn choice(answer: &Json, asked: &Devices, clipboard: bool, outputs: &[String]) -> Option<Choice> {
    if shell::response(answer) != 0 {
        return None;
    }
    let on = |k: &str| answer.get(k).and_then(Json::as_bool) == Some(true);
    let mut devices = 0;
    for (k, bit) in [
        ("keyboard", KEYBOARD),
        ("pointer", POINTER),
        ("touch", TOUCHSCREEN),
    ] {
        if on(k) {
            devices |= bit;
        }
    }
    Some(Choice {
        devices: devices & asked.types,
        clipboard: clipboard && on("clipboard"),
        output: answer
            .get("output")
            .and_then(Json::as_str)
            .filter(|o| outputs.iter().any(|n| n == o))
            .map(str::to_owned),
        remember: asked.persist_mode > 0 && on("remember"),
    })
}

/// What the bar and Lens are told the session controls.
pub fn control(devices: u32, clipboard: bool) -> Json {
    json!({
        "kind": "desktop",
        "keyboard": devices & KEYBOARD != 0,
        "pointer": devices & POINTER != 0,
        "touch": devices & TOUCHSCREEN != 0,
        "clipboard": clipboard,
    })
}

#[derive(Default)]
struct Rd {
    app_id: String,
    asked: Devices,
    started: bool,
    devices: u32,
    link: Option<Arc<Link>>,
    /// PipeWire node -> the output it shows (absolute input refers to streams).
    streams: Vec<(u32, String)>,
}

/// Every RemoteDesktop session.
pub struct RemoteDesktops {
    conn: Connection,
    casts: Arc<ScreenCasts>,
    clipboard: Arc<Clipboard>,
    state: Mutex<HashMap<OwnedObjectPath, Rd>>,
}

/// What `Start` hands back: (response, results).
type Answer = (u32, HashMap<String, OwnedValue>);

fn refused() -> Answer {
    (2, HashMap::new())
}

impl RemoteDesktops {
    pub fn new(conn: Connection, casts: Arc<ScreenCasts>, clipboard: Arc<Clipboard>) -> Arc<RemoteDesktops> {
        Arc::new(RemoteDesktops {
            conn,
            casts,
            clipboard,
            state: Mutex::default(),
        })
    }

    /// hecate's session id of a started session of `app_id`, for `ConnectToEIS`.
    fn link(&self, path: &OwnedObjectPath, app_id: &str) -> Option<Arc<Link>> {
        let state = self.state.lock().unwrap();
        let rd = state.get(path)?;
        (rd.app_id == app_id && rd.started).then(|| rd.link.clone())?
    }

    async fn start(
        self: &Arc<Self>,
        request: &crate::request::Request,
        path: &OwnedObjectPath,
        app_id: &str,
        parent_window: &str,
    ) -> Answer {
        let asked = {
            let state = self.state.lock().unwrap();
            match state.get(path) {
                Some(rd) if rd.app_id == app_id && !rd.started => rd.asked.clone(),
                _ => return refused(),
            }
        };
        if self.casts.inhibits.locked() {
            tracing::info!("remote desktop: {app_id}: refused, the session is locked");
            return refused();
        }
        let screen: Option<Selection> = self
            .casts
            .state
            .lock()
            .unwrap()
            .get(path)
            .and_then(|s| s.selection.clone());
        let clipboard_asked = self.clipboard.requested(path);
        let (outputs, windows) = match screencast::layout().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("remote desktop: hecate: {e}");
                return refused();
            }
        };
        let mut names: Vec<String> = outputs
            .values()
            .filter(|o| o.logical.is_some())
            .map(|o| o.name.clone())
            .collect();
        if let Some(i) = outputs
            .values()
            .find(|o| o.is_focused)
            .and_then(|f| names.iter().position(|n| *n == f.name))
        {
            let focused = names.remove(i);
            names.insert(0, focused);
        }
        let cursor = screen.as_ref().map(|s| s.cursor).unwrap_or(CursorMode::Embedded);

        // A remembered grant, when everything in it is still there.
        let mut restored: Option<(String, Choice, Vec<Target>)> = None;
        let mut again: Option<screencast::Again> = None;
        if let Some(token) = &asked.restore_token {
            let entry = self.casts.store.lock().unwrap().lookup(token, app_id).cloned();
            if let Some(entry) = entry
                && let Some(Grant::Desktop {
                    keyboard,
                    pointer,
                    touch,
                    clipboard,
                }) = entry.grant
            {
                let found = restore::resolve(&entry.sources, &outputs, &windows)
                    .map_err(|m| (m.gone.label(), m.guess))
                    .and_then(|f| screencast::targets(&f, &outputs, &windows).map_err(|gone| (gone, vec![])));
                match found {
                    Ok(targets) => {
                        let mut devices = 0;
                        for (on, bit) in [(keyboard, KEYBOARD), (pointer, POINTER), (touch, TOUCHSCREEN)] {
                            if on {
                                devices |= bit;
                            }
                        }
                        let c = Choice {
                            devices: devices & asked.types,
                            clipboard: clipboard && clipboard_asked,
                            output: None,
                            remember: true,
                        };
                        restored = Some((token.clone(), c, targets));
                    }
                    Err((gone, guess)) => {
                        tracing::info!("remote desktop: remembered {gone} is gone, asking again");
                        again = Some(screencast::Again::new(&entry.sources, guess));
                    }
                }
            }
        }

        let (choice, targets, token) = match restored {
            Some((token, c, t)) => {
                self.casts.store.lock().unwrap().touch(&token);
                tracing::info!("remote desktop: {app_id}: restored without asking");
                (c, t, Some(token))
            }
            None => {
                let q = question(
                    app_id,
                    parent_window,
                    &asked,
                    clipboard_asked,
                    screen.as_ref(),
                    &names,
                );
                let answer = match shell::ask(request, q).await {
                    Outcome::Answered(a) => a,
                    Outcome::Closed => return refused(),
                    Outcome::Refused(why) => {
                        crate::refuse::tell(&self.conn, app_id, "control of this computer", &why.0).await;
                        return refused();
                    }
                };
                let Some(c) = choice(&answer, &asked, clipboard_asked, &names) else {
                    return (shell::response(&answer).max(1), HashMap::new());
                };
                if self.casts.inhibits.locked() {
                    return refused();
                }
                // The screen: the one picked in the dialog, or windows through the share picker.
                let mut found: Vec<Found> = Vec::new();
                if let Some(o) = &c.output {
                    found.push(Found::Output(o.clone()));
                } else if let Some(sel) = screen
                    .as_ref()
                    .filter(|s| s.types & MONITOR == 0 && s.types & WINDOW != 0)
                {
                    let q = screencast::question(app_id, parent_window, sel, again.as_ref());
                    match shell::ask(request, q).await {
                        Outcome::Answered(a) => match screencast::choice(&a, sel) {
                            Some(sc) => found = sc.sources,
                            None => return (shell::response(&a).max(1), HashMap::new()),
                        },
                        _ => return refused(),
                    }
                }
                let (outputs, windows) = screencast::layout().await.unwrap_or((outputs, windows));
                let targets = match screencast::targets(&found, &outputs, &windows) {
                    Ok(t) => t,
                    Err(gone) => {
                        tracing::warn!("remote desktop: {gone} went away while it was chosen");
                        return refused();
                    }
                };
                let token = c.remember.then(|| {
                    self.casts.store.lock().unwrap().remember_grant(
                        app_id,
                        targets.iter().map(|t| t.remembered.clone()).collect(),
                        cursor,
                        asked.persist_mode,
                        asked.restore_token.as_deref(),
                        Some(Grant::Desktop {
                            keyboard: c.devices & KEYBOARD != 0,
                            pointer: c.devices & POINTER != 0,
                            touch: c.devices & TOUCHSCREEN != 0,
                            clipboard: c.clipboard,
                        }),
                    )
                });
                (c, targets, token)
            }
        };

        // hecate's session: the input, and the chord that takes it back.
        let link = if choice.devices != 0 {
            let kind = RemoteKind::Desktop {
                keyboard: choice.devices & KEYBOARD != 0,
                pointer: choice.devices & POINTER != 0,
                touch: choice.devices & TOUCHSCREEN != 0,
            };
            match Link::open(app_id, kind).await {
                Ok((link, events)) => {
                    self.watch(path.clone(), events);
                    Some(Arc::new(link))
                }
                Err(e) => {
                    tracing::warn!("remote desktop: hecate refused: {e}");
                    return refused();
                }
            }
        } else {
            None
        };

        let casts = match self.casts.start_casts(app_id, &targets, cursor).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("remote desktop: {e}");
                return refused();
            }
        };
        let streams: Vec<(u32, HashMap<String, OwnedValue>)> = casts
            .iter()
            .zip(&targets)
            .map(|(c, t)| screencast::stream(c.node_id(), t))
            .collect();
        let by_node: Vec<(u32, String)> = casts
            .iter()
            .zip(&targets)
            .filter_map(|(c, t)| match &t.found {
                Found::Output(name) => Some((c.node_id(), name.clone())),
                Found::Window(_) => None,
            })
            .collect();
        if !targets.is_empty() && !self.casts.keep(path, casts, targets) {
            return refused();
        }
        {
            let mut state = self.state.lock().unwrap();
            let Some(rd) = state.get_mut(path) else {
                return refused();
            };
            rd.started = true;
            rd.devices = choice.devices;
            rd.link = link;
            rd.streams = by_node;
        }
        if choice.clipboard {
            self.clipboard.enable(path).await;
        }
        if let Some(s) = self.casts.state.lock().unwrap().get_mut(path) {
            s.control = Some(control(choice.devices, choice.clipboard));
            if s.started == 0 {
                s.started = screencast::now();
            }
        }
        self.casts.changed().await;
        tracing::info!(
            "remote desktop: {app_id}: devices {:#x}, {} stream(s), clipboard {}",
            choice.devices,
            streams.len(),
            choice.clipboard
        );

        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert("devices".into(), OwnedValue::from(choice.devices));
        results.insert("clipboard_enabled".into(), OwnedValue::from(choice.clipboard));
        if !streams.is_empty() {
            results.insert(
                "streams".into(),
                OwnedValue::try_from(Value::from(streams)).expect("no fds in streams"),
            );
        }
        match token {
            Some(token) => {
                results.insert("persist_mode".into(), OwnedValue::from(asked.persist_mode));
                results.insert("restore_data".into(), screencast::restore_data(&token));
            }
            None => {
                results.insert("persist_mode".into(), OwnedValue::from(0u32));
            }
        }
        (0, results)
    }

    /// hecate's news: the session ends when hecate ends it (the person took the input back) or
    /// goes away.
    fn watch(
        self: &Arc<Self>,
        path: OwnedObjectPath,
        mut events: tokio::sync::mpsc::UnboundedReceiver<RemoteEvent>,
    ) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let why = loop {
                match events.recv().await {
                    Some(RemoteEvent::Closed { reason }) => break reason,
                    Some(_) => {}
                    None => break "hecate went away".to_owned(),
                }
            };
            let Some(me) = me.upgrade() else { return };
            if !me.state.lock().unwrap().contains_key(&path) {
                return;
            }
            tracing::info!("remote desktop {path}: ended by hecate: {why}");
            me.casts.sessions.close(&path, true).await;
        });
    }

    /// `Notify*`: only for what was granted, only once started.
    fn input(&self, path: &OwnedObjectPath, needs: u32, make: impl FnOnce(&Rd) -> Option<RemoteInput>) {
        let state = self.state.lock().unwrap();
        let Some(rd) = state.get(path) else { return };
        if !rd.started || rd.devices & needs == 0 {
            return;
        }
        let (Some(link), Some(input)) = (rd.link.as_ref(), make(rd)) else {
            return;
        };
        link.input(input);
    }
}

fn output_of(rd: &Rd, stream: u32) -> Option<String> {
    rd.streams
        .iter()
        .find(|(n, _)| *n == stream)
        .map(|(_, o)| o.clone())
        // An app with one screen may name no stream it knows: that screen.
        .or_else(|| (rd.streams.len() == 1).then(|| rd.streams[0].1.clone()))
}

/// The portal interface.
pub struct Interface {
    pub desktops: Arc<RemoteDesktops>,
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.RemoteDesktop")]
impl Interface {
    async fn create_session(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let casts = &self.desktops.casts;
        let session = match casts
            .sessions
            .export(session_handle, sender.as_deref(), app_id)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("remote desktop: session: {e}");
                return refused();
            }
        };
        let path = session.path().clone();
        casts
            .state
            .lock()
            .unwrap()
            .insert(path.clone(), CastSession::new(app_id));
        self.desktops.state.lock().unwrap().insert(
            path.clone(),
            Rd {
                app_id: app_id.to_owned(),
                ..Rd::default()
            },
        );
        let me = Arc::downgrade(&self.desktops);
        session.on_close(move || {
            let Some(me) = me.upgrade() else { return };
            // Dropping the link ends hecate's session: the app's EI connections are cut.
            me.state.lock().unwrap().remove(&path);
            me.casts.stop_casts(&path);
            tokio::spawn(async move {
                me.clipboard.end(&path).await;
                me.casts.changed().await;
            });
        });
        if let Ok(r) = self.requests.export(handle, sender.as_deref()).await {
            r.finish().await;
        }
        let mut results = HashMap::new();
        results.insert(
            "session_id".to_owned(),
            OwnedValue::try_from(Value::from(session.path().to_string())).expect("string"),
        );
        (0, results)
    }

    async fn select_devices(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let _ = handle;
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        let mut state = self.desktops.state.lock().unwrap();
        match state.get_mut(&path) {
            Some(rd) if rd.app_id == app_id && !rd.started => {
                rd.asked = devices(&options);
                tracing::debug!("remote desktop {path}: {:?}", rd.asked);
                (0, HashMap::new())
            }
            _ => refused(),
        }
    }

    async fn start(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("remote desktop: {e}");
                return refused();
            }
        };
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        let out = self.desktops.start(&request, &path, app_id, parent_window).await;
        // A refused Start: the frontend closes the session itself.
        request.finish().await;
        out
    }

    async fn notify_pointer_motion(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        dx: f64,
        dy: f64,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops
            .input(&path, POINTER, |_| Some(RemoteInput::PointerMotion { dx, dy }));
    }

    async fn notify_pointer_motion_absolute(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        stream: u32,
        x: f64,
        y: f64,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, POINTER, |rd| {
            Some(RemoteInput::PointerAbsolute {
                output: output_of(rd, stream)?,
                x,
                y,
            })
        });
    }

    async fn notify_pointer_button(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        button: i32,
        state: u32,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, POINTER, |_| {
            Some(RemoteInput::Button {
                button: u32::try_from(button).ok()?,
                pressed: state != 0,
            })
        });
    }

    async fn notify_pointer_axis(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
        dx: f64,
        dy: f64,
    ) {
        let finish = get::<bool>(&options, "finish").unwrap_or(false);
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops
            .input(&path, POINTER, |_| Some(RemoteInput::Axis { dx, dy, finish }));
    }

    async fn notify_pointer_axis_discrete(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        axis: u32,
        steps: i32,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, POINTER, |_| {
            Some(RemoteInput::AxisDiscrete { axis, steps })
        });
    }

    async fn notify_keyboard_keycode(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        keycode: i32,
        state: u32,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, KEYBOARD, |_| {
            Some(RemoteInput::Key {
                key: u32::try_from(keycode).ok()?,
                pressed: state != 0,
            })
        });
    }

    async fn notify_keyboard_keysym(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        keysym: i32,
        state: u32,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, KEYBOARD, |_| {
            Some(RemoteInput::Keysym {
                keysym: keysym as u32,
                pressed: state != 0,
            })
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify_touch_down(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        stream: u32,
        slot: u32,
        x: f64,
        y: f64,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, TOUCHSCREEN, |rd| {
            Some(RemoteInput::TouchDown {
                output: output_of(rd, stream)?,
                slot,
                x,
                y,
            })
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify_touch_motion(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        stream: u32,
        slot: u32,
        x: f64,
        y: f64,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops.input(&path, TOUCHSCREEN, |rd| {
            Some(RemoteInput::TouchMotion {
                output: output_of(rd, stream)?,
                slot,
                x,
                y,
            })
        });
    }

    async fn notify_touch_up(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        slot: u32,
    ) {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        self.desktops
            .input(&path, TOUCHSCREEN, |_| Some(RemoteInput::TouchUp { slot }));
    }

    #[zbus(name = "ConnectToEIS")]
    async fn connect_to_eis(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        let path = self.desktops.casts.sessions.of_caller(session_handle, &header);
        let link = self
            .desktops
            .link(&path, app_id)
            .ok_or_else(|| PortalError::Failed("no input was granted to this session".into()))?;
        let fd = crate::remote::eis(link.id).await.map_err(|e| {
            tracing::warn!("remote desktop {path}: EIS: {e}");
            PortalError::Failed(e)
        })?;
        tracing::info!("remote desktop {path}: EI connection handed to {app_id}");
        Ok(fd.into())
    }

    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        ALL
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_stay_inside_what_was_asked() {
        let asked = Devices {
            types: KEYBOARD | POINTER,
            persist_mode: 0,
            restore_token: None,
        };
        let outputs = vec!["DP-1".to_owned(), "HDMI-A-1".to_owned()];
        let a = json!({"response": 0, "keyboard": true, "pointer": true, "touch": true,
                       "clipboard": true, "output": "DP-2", "remember": true});
        let c = choice(&a, &asked, false, &outputs).unwrap();
        assert_eq!(c.devices, KEYBOARD | POINTER, "touch wasn't asked for");
        assert!(!c.clipboard, "nor the clipboard");
        assert_eq!(c.output, None, "not a screen on offer");
        assert!(!c.remember, "the app didn't ask to persist");
        let a = json!({"response": 0, "keyboard": false, "pointer": true, "clipboard": true, "output": "HDMI-A-1"});
        let c = choice(&a, &asked, true, &outputs).unwrap();
        assert_eq!(c.devices, POINTER);
        assert!(c.clipboard);
        assert_eq!(c.output.as_deref(), Some("HDMI-A-1"));
        assert!(choice(&json!({"response": 1}), &asked, true, &outputs).is_none());
    }

    #[test]
    fn select_devices_defaults_to_everything() {
        assert_eq!(devices(&HashMap::new()), Devices::default());
        let opts: HashMap<String, OwnedValue> = [
            ("types".to_owned(), OwnedValue::from(9u32)),
            ("persist_mode".to_owned(), OwnedValue::from(5u32)),
        ]
        .into();
        let d = devices(&opts);
        assert_eq!(d.types, KEYBOARD, "unknown bits dropped");
        assert_eq!(d.persist_mode, 2);
    }

    #[test]
    fn the_question_offers_screens_only_when_asked() {
        let asked = Devices::default();
        let outs = vec!["DP-1".to_owned()];
        let q = question("org.example.rd", "", &asked, true, None, &outs);
        assert_eq!(q["screen"], false);
        assert_eq!(q["outputs"], json!([]));
        assert_eq!(q["touch"], true);
        let sel = Selection::default();
        let q = question("org.example.rd", "", &asked, true, Some(&sel), &outs);
        assert_eq!(q["outputs"], json!(["DP-1"]));
        assert_eq!(q["windows"], false);
        let windows = Selection {
            types: WINDOW,
            ..Selection::default()
        };
        let q = question("org.example.rd", "", &asked, true, Some(&windows), &outs);
        assert_eq!(q["outputs"], json!([]));
        assert_eq!(q["windows"], true);
    }
}
