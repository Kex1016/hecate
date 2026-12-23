//! `org.freedesktop.impl.portal.ScreenCast` (version 5): screens and windows as PipeWire
//! streams, made by Lens (`hecate-lens`), picked in the shell's share picker.
//!
//! - `CreateSession` exports the session; closing it (the frontend's `Close`, or the app
//!   leaving the bus) stops its casts.
//! - `SelectSources` keeps what the app asks for: `types` (1 monitor, 2 window; virtual is left
//!   out until hecate has virtual outputs), `multiple`, `cursor_mode` (1 hidden, 2 embedded,
//!   4 metadata), `persist_mode` and the `restore_data` the frontend kept from a last time.
//! - `Start` shares what a restore token stands for without asking, when every source of it is
//!   still there, the token is this app's and the session isn't locked; otherwise it asks the
//!   shell (`portal ask`, kind `screencast`, below), then starts one Lens cast per source and
//!   answers with their PipeWire nodes. With "remember" on it hands back `restore_data`
//!   (see [`crate::restore`]).
//!
//! A cast the compositor ends (the window closed, the output went away, the person pressed
//! stop) ends its session once no cast of it is left: the frontend gets `Closed`.
//!
//! # The `screencast` question (for `panels/share`)
//!
//! Besides the common fields ([`crate::shell`]): `monitors` and `windows` (which tabs to offer),
//! `multiple`, `cursor` (what the app asked: `hidden`, `embedded`, `metadata`), `persist` (0 no,
//! 1 while the app runs, 2 until revoked), `again` (when a remembered choice couldn't be
//! found: what it was, e.g. `kitty: ~/src/hecate`; empty otherwise) and `preselect` (what of it
//! is still there, or stands closest, as in the answer's `sources`: selected, never shared
//! before the person says so). The answer:
//! `{"response", "sources": [{"output": "DP-1"} | {"window": <hecate window id>}], "cursor":
//! "hidden"|"shown", "remember": bool}`. The person can hide a pointer the app asked for, never
//! show one it didn't.
//!
//! # `moe.haiiro.hecate.ScreenCasts1`
//!
//! At [`crate::control::PATH`], for the bar's capture mark and Lens: `List() -> s` (JSON: every
//! running portal cast with its app and sources), `Stop(s session)`, `Remembered() -> s` (the
//! restore tokens, by app), `Forget(s token) -> b`, and the signal `Changed()`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use hecate_ipc::{Output, Payload, Request, Window};
use hecate_lens::{Cast, CastEvent, CastOptions, CursorMode, Source, StopReason};
use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::restore::{self, Found, Remembered};
use crate::shell::{self, Outcome};

pub const MONITOR: u32 = 1;
pub const WINDOW: u32 = 2;
pub const VIRTUAL: u32 = 4;
pub const CURSOR_HIDDEN: u32 = 1;
pub const CURSOR_EMBEDDED: u32 = 2;
pub const CURSOR_METADATA: u32 = 4;

/// The D-Bus interface for the shell and Lens.
pub const CONTROL_INTERFACE: &str = "moe.haiiro.hecate.ScreenCasts1";

/// What `SelectSources` asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub types: u32,
    pub multiple: bool,
    pub cursor: CursorMode,
    pub persist_mode: u32,
    /// The token in the frontend's `restore_data`, when it is ours.
    pub restore_token: Option<String>,
}

impl Default for Selection {
    fn default() -> Self {
        Selection {
            types: MONITOR,
            multiple: false,
            cursor: CursorMode::Hidden,
            persist_mode: 0,
            restore_token: None,
        }
    }
}

fn get<T: TryFrom<OwnedValue>>(options: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    options.get(key).and_then(|v| T::try_from(v.clone()).ok())
}

/// `cursor_mode` as Lens says it.
pub fn cursor_of(mode: u32) -> CursorMode {
    match mode {
        CURSOR_EMBEDDED => CursorMode::Embedded,
        CURSOR_METADATA => CursorMode::Metadata,
        _ => CursorMode::Hidden,
    }
}

pub fn cursor_name(c: CursorMode) -> &'static str {
    match c {
        CursorMode::Hidden => "hidden",
        CursorMode::Embedded => "embedded",
        CursorMode::Metadata => "metadata",
    }
}

/// Our token in a frontend's `restore_data` `(suv)`, if it is ours.
pub fn restore_token(data: &OwnedValue) -> Option<String> {
    let Value::Structure(s) = &**data else {
        return None;
    };
    match s.fields() {
        [Value::Str(vendor), Value::U32(version), Value::Value(inner)]
            if vendor.as_str() == restore::VENDOR && *version == restore::VERSION =>
        {
            match &**inner {
                Value::Str(token) => Some(token.to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `restore_data` for a token.
pub fn restore_data(token: &str) -> OwnedValue {
    let v = Value::from((restore::VENDOR, restore::VERSION, Value::from(token.to_owned())));
    OwnedValue::try_from(v).expect("no fds in a string structure")
}

/// What `SelectSources` sends, read with the defaults the spec gives.
pub fn selection(options: &HashMap<String, OwnedValue>) -> Selection {
    let types = get::<u32>(options, "types")
        .filter(|t| *t != 0)
        .unwrap_or(MONITOR);
    Selection {
        types,
        multiple: get::<bool>(options, "multiple").unwrap_or(false),
        cursor: cursor_of(get::<u32>(options, "cursor_mode").unwrap_or(CURSOR_HIDDEN)),
        persist_mode: get::<u32>(options, "persist_mode").unwrap_or(0).min(2),
        restore_token: options.get("restore_data").and_then(restore_token),
    }
}

/// A remembered choice that has to be asked for again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Again {
    /// What it was, in words.
    pub label: String,
    /// What to preselect.
    pub guess: Vec<Found>,
}

impl Again {
    pub(crate) fn new(sources: &[Remembered], guess: Vec<Found>) -> Again {
        Again {
            label: sources
                .iter()
                .map(Remembered::label)
                .collect::<Vec<_>>()
                .join(", "),
            guess,
        }
    }
}

/// The question for the shell.
pub fn question(app_id: &str, parent_window: &str, sel: &Selection, again: Option<&Again>) -> Json {
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    let preselect: Vec<Json> = again
        .into_iter()
        .flat_map(|a| &a.guess)
        .map(|f| match f {
            Found::Output(o) => json!({ "output": o }),
            Found::Window(w) => json!({ "window": w }),
        })
        .collect();
    json!({
        "kind": "screencast",
        "app_id": app_id,
        "app_name": crate::desktop::display_name(app_id),
        "app_icon": entry.icon,
        "parent_window": parent_window,
        "monitors": sel.types & MONITOR != 0,
        "windows": sel.types & WINDOW != 0,
        "multiple": sel.multiple,
        "cursor": cursor_name(sel.cursor),
        "persist": sel.persist_mode,
        "again": again.map(|a| a.label.as_str()).unwrap_or_default(),
        "preselect": preselect,
    })
}

/// The person's choice, checked against what the app may have.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub sources: Vec<Found>,
    pub cursor: CursorMode,
    pub remember: bool,
}

/// Read the shell's answer. `None`: nothing to share (cancelled, or nothing valid chosen).
pub fn choice(answer: &Json, sel: &Selection) -> Option<Choice> {
    if shell::response(answer) != 0 {
        return None;
    }
    let mut sources: Vec<Found> = answer
        .get("sources")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            if let Some(o) = s.get("output").and_then(Json::as_str) {
                (sel.types & MONITOR != 0).then(|| Found::Output(o.to_owned()))
            } else {
                let w = s.get("window").and_then(Json::as_u64)?;
                (sel.types & WINDOW != 0).then_some(Found::Window(w))
            }
        })
        .collect();
    sources.dedup();
    if !sel.multiple {
        sources.truncate(1);
    }
    if sources.is_empty() {
        return None;
    }
    // Hiding the pointer is the person's to choose; showing one the app didn't ask for isn't.
    let cursor = match answer.get("cursor").and_then(Json::as_str) {
        Some("hidden") => CursorMode::Hidden,
        _ => sel.cursor,
    };
    let remember = sel.persist_mode > 0 && answer.get("remember").and_then(Json::as_bool) == Some(true);
    Some(Choice {
        sources,
        cursor,
        remember,
    })
}

/// One source, ready to cast: what Lens takes and what the frontend is told.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub found: Found,
    pub remembered: Remembered,
    pub label: String,
    pub source_type: u32,
    pub position: Option<(i32, i32)>,
    pub size: (i32, i32),
    /// Frames per second at most: the output's refresh (windows: the fastest output's).
    pub max_fps: u32,
}

fn hz(o: &Output) -> u32 {
    o.current_mode
        .and_then(|i| o.modes.get(i))
        .map(|m| m.refresh_rate.div_ceil(1000))
        .unwrap_or(60)
}

/// Turn found sources into targets with what hecate says about them now. `Err` names a
/// source that is gone.
pub fn targets(
    found: &[Found],
    outputs: &BTreeMap<String, Output>,
    windows: &[Window],
) -> Result<Vec<Target>, String> {
    let fastest = outputs.values().map(hz).max().unwrap_or(60).max(30);
    found
        .iter()
        .map(|f| match f {
            Found::Output(name) => {
                let o = outputs.get(name).ok_or_else(|| name.clone())?;
                let l = o.logical.as_ref().ok_or_else(|| name.clone())?;
                Ok(Target {
                    found: f.clone(),
                    remembered: Remembered::of_output(o),
                    label: name.clone(),
                    source_type: MONITOR,
                    position: Some((l.x, l.y)),
                    size: (l.width as i32, l.height as i32),
                    max_fps: hz(o).max(30),
                })
            }
            Found::Window(id) => {
                let w = windows
                    .iter()
                    .find(|w| w.id == *id)
                    .ok_or_else(|| format!("window {id}"))?;
                let r = Remembered::of_window(w);
                Ok(Target {
                    found: f.clone(),
                    label: r.label(),
                    remembered: r,
                    source_type: WINDOW,
                    position: None,
                    size: (w.geometry.width, w.geometry.height),
                    max_fps: fastest,
                })
            }
        })
        .collect()
}

/// A stream's entry in `Start`'s `streams`.
pub fn stream(node_id: u32, t: &Target) -> (u32, HashMap<String, OwnedValue>) {
    let mut props: HashMap<String, OwnedValue> = HashMap::new();
    props.insert("source_type".into(), OwnedValue::from(t.source_type));
    props.insert(
        "size".into(),
        OwnedValue::try_from(Value::from(t.size)).expect("plain tuple"),
    );
    if let Some(pos) = t.position {
        props.insert(
            "position".into(),
            OwnedValue::try_from(Value::from(pos)).expect("plain tuple"),
        );
    }
    if let Found::Output(name) = &t.found {
        // What RemoteDesktop's absolute pointer events refer to.
        props.insert(
            "mapping_id".into(),
            OwnedValue::try_from(Value::from(name.clone())).expect("string"),
        );
    }
    (node_id, props)
}

/// A running cast of a session.
struct Running {
    cast: Option<Cast>,
    target: Target,
    stopped: bool,
}

#[derive(Default)]
pub(crate) struct CastSession {
    pub(crate) app_id: String,
    pub(crate) selection: Option<Selection>,
    running: Vec<Running>,
    pub(crate) started: u64,
    /// A RemoteDesktop or InputCapture session: what it controls, for `List` (the bar's gold
    /// dot). Listed even with no screen shared.
    pub(crate) control: Option<Json>,
}

impl CastSession {
    pub(crate) fn new(app_id: &str) -> CastSession {
        CastSession {
            app_id: app_id.to_owned(),
            ..CastSession::default()
        }
    }
}

/// Every ScreenCast session.
pub struct ScreenCasts {
    pub(crate) conn: Connection,
    pub(crate) sessions: crate::session::Registry,
    pub(crate) inhibits: Arc<crate::inhibit::Inhibits>,
    pub(crate) state: Mutex<HashMap<OwnedObjectPath, CastSession>>,
    pub store: Mutex<restore::Store>,
    /// Casts that ended by themselves: (session, index).
    ended: tokio::sync::mpsc::UnboundedSender<(OwnedObjectPath, usize)>,
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// hecate's outputs and windows now.
pub(crate) async fn layout() -> Result<(BTreeMap<String, Output>, Vec<Window>), String> {
    let outputs = match crate::compositor::request(Request::Outputs).await? {
        Payload::Outputs(o) => o,
        other => return Err(format!("unexpected answer {other:?}")),
    };
    let windows = match crate::compositor::request(Request::Windows).await? {
        Payload::Windows(w) => w,
        // `Payload` is untagged: an empty list reads as the first list variant
        Payload::Workspaces(w) if w.is_empty() => Vec::new(),
        other => return Err(format!("unexpected answer {other:?}")),
    };
    Ok((outputs, windows))
}

impl ScreenCasts {
    pub fn new(
        conn: Connection,
        sessions: crate::session::Registry,
        inhibits: Arc<crate::inhibit::Inhibits>,
        store: restore::Store,
    ) -> Arc<ScreenCasts> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(OwnedObjectPath, usize)>();
        let casts = Arc::new(ScreenCasts {
            conn,
            sessions,
            inhibits,
            state: Mutex::default(),
            store: Mutex::new(store),
            ended: tx,
        });
        let weak = Arc::downgrade(&casts);
        tokio::spawn(async move {
            while let Some((path, i)) = rx.recv().await {
                let Some(casts) = weak.upgrade() else { return };
                casts.cast_ended(&path, i).await;
            }
        });
        casts
    }

    /// A cast stopped by itself: when none of its session is left, the session ends.
    async fn cast_ended(&self, path: &OwnedObjectPath, i: usize) {
        let all_gone = {
            let mut state = self.state.lock().unwrap();
            let Some(s) = state.get_mut(path) else { return };
            if let Some(r) = s.running.get_mut(i) {
                r.stopped = true;
            }
            s.running.iter().all(|r| r.stopped)
        };
        self.changed().await;
        if all_gone {
            tracing::info!("screencast {path}: every cast ended, closing the session");
            self.sessions.close(path, true).await;
        }
    }

    pub(crate) async fn changed(&self) {
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::control::PATH) {
            let _ = Control::changed(&emitter).await;
        }
    }

    /// Stop a session's casts (off the runtime: stopping joins Lens's threads).
    pub(crate) fn stop_casts(&self, path: &OwnedObjectPath) {
        let session = self.state.lock().unwrap().remove(path);
        let Some(session) = session else { return };
        let casts: Vec<Cast> = session
            .running
            .into_iter()
            .filter_map(|mut r| r.cast.take())
            .collect();
        if !casts.is_empty() {
            std::thread::spawn(move || {
                for c in casts {
                    c.stop();
                }
            });
        }
    }

    /// The running casts, for `List`.
    pub fn list(&self) -> Json {
        let state = self.state.lock().unwrap();
        Json::Array(
            state
                .iter()
                .filter(|(_, s)| s.control.is_some() || s.running.iter().any(|r| !r.stopped))
                .map(|(path, s)| {
                    json!({
                        "session": path.as_str(),
                        "app_id": s.app_id,
                        "app_name": crate::desktop::display_name(&s.app_id),
                        "started": s.started,
                        "control": s.control,
                        "sources": s.running.iter().filter(|r| !r.stopped).map(|r| json!({
                            "kind": if r.target.source_type == MONITOR { "output" } else { "window" },
                            "label": r.target.label,
                            "output": match &r.target.found { Found::Output(n) => Json::from(n.clone()), _ => Json::Null },
                            "window": match &r.target.found { Found::Window(w) => Json::from(*w), _ => Json::Null },
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        )
    }

    /// Start a cast per target, in order. On a failure the ones started are stopped.
    pub(crate) async fn start_casts(
        &self,
        app_id: &str,
        targets: &[Target],
        cursor: CursorMode,
    ) -> Result<Vec<Cast>, String> {
        let app_name = crate::desktop::display_name(app_id);
        let mut started: Vec<Cast> = Vec::new();
        for t in targets {
            let mut opts = CastOptions::new(match &t.found {
                Found::Output(n) => Source::Output(n.clone()),
                Found::Window(id) => Source::window(*id),
            });
            opts.cursor = cursor;
            opts.max_fps = t.max_fps;
            opts.node_name = "hecate-crossroads".into();
            opts.description = format!("{app_name}: {}", t.label);
            let got = tokio::task::spawn_blocking(move || Cast::start(opts))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            match got {
                Ok(c) => started.push(c),
                Err(e) => {
                    std::thread::spawn(move || started.into_iter().for_each(Cast::stop));
                    return Err(format!("{}: {e}", t.label));
                }
            }
        }
        Ok(started)
    }

    /// Hold the casts in the session and watch them end.
    pub(crate) fn keep(&self, path: &OwnedObjectPath, casts: Vec<Cast>, targets: Vec<Target>) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.get_mut(path) else {
            // Closed while we started them.
            drop(state);
            std::thread::spawn(move || casts.into_iter().for_each(Cast::stop));
            return false;
        };
        session.started = now();
        for (i, (mut cast, target)) in casts.into_iter().zip(targets).enumerate() {
            if let Some(events) = cast.take_events() {
                let tx = self.ended.clone();
                let path = path.clone();
                std::thread::spawn(move || {
                    while let Ok(e) = events.recv() {
                        if let CastEvent::Stopped(reason) = e {
                            if reason != StopReason::Requested {
                                tracing::info!("screencast {path}: cast {i} ended: {reason:?}");
                                let _ = tx.send((path, i));
                            }
                            return;
                        }
                    }
                });
            }
            session.running.push(Running {
                cast: Some(cast),
                target,
                stopped: false,
            });
        }
        true
    }

    async fn start(
        &self,
        request: &crate::request::Request,
        session: &OwnedObjectPath,
        app_id: &str,
        parent_window: &str,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let selection = {
            let state = self.state.lock().unwrap();
            match state.get(session) {
                Some(s) if s.app_id == app_id && s.running.is_empty() => {
                    s.selection.clone().unwrap_or_default()
                }
                Some(_) => {
                    tracing::warn!("screencast {session}: Start for another app or twice");
                    return (2, HashMap::new());
                }
                None => return (2, HashMap::new()),
            }
        };
        let (outputs, windows) = match layout().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("screencast: hecate: {e}");
                return (2, HashMap::new());
            }
        };

        // A remembered choice, when all of it is still there and nothing is locked.
        let mut again: Option<Again> = None;
        let mut restored: Option<(String, Vec<Target>, CursorMode)> = None;
        if let Some(token) = &selection.restore_token {
            // a RemoteDesktop or InputCapture token doesn't answer ScreenCast
            let entry = self
                .store
                .lock()
                .unwrap()
                .lookup(token, app_id)
                .filter(|e| e.grant.is_none())
                .cloned();
            match entry {
                None => {}
                Some(_) if self.inhibits.locked() => {
                    tracing::info!("screencast: locked, asking instead of restoring");
                }
                Some(entry) => {
                    let found = restore::resolve(&entry.sources, &outputs, &windows)
                        .map_err(|m| (m.gone.label(), m.guess))
                        .and_then(|f| targets(&f, &outputs, &windows).map_err(|gone| (gone, vec![])));
                    match found {
                        Ok(t) => restored = Some((token.clone(), t, entry.cursor)),
                        Err((gone, guess)) => {
                            tracing::info!("screencast: remembered {gone} is gone, asking again");
                            again = Some(Again::new(&entry.sources, guess));
                        }
                    }
                }
            }
        }

        let (targets, cursor, token) = match restored {
            Some((token, targets, cursor)) => {
                self.store.lock().unwrap().touch(&token);
                (targets, cursor, Some(token))
            }
            None => {
                let q = question(app_id, parent_window, &selection, again.as_ref());
                let answer = match shell::ask(request, q).await {
                    Outcome::Answered(a) => a,
                    Outcome::Closed => return (2, HashMap::new()),
                    Outcome::Refused(why) => {
                        crate::refuse::tell(&self.conn, app_id, "your screen", &why.0).await;
                        return (2, HashMap::new());
                    }
                };
                let Some(choice) = choice(&answer, &selection) else {
                    return (shell::response(&answer).max(1), HashMap::new());
                };
                // The layout may have moved while the person chose.
                let (outputs, windows) = match layout().await {
                    Ok(l) => l,
                    Err(_) => (outputs, windows),
                };
                let targets = match targets(&choice.sources, &outputs, &windows) {
                    Ok(t) => t,
                    Err(gone) => {
                        tracing::warn!("screencast: {gone} went away while it was chosen");
                        return (2, HashMap::new());
                    }
                };
                let token = choice.remember.then(|| {
                    self.store.lock().unwrap().remember(
                        app_id,
                        targets.iter().map(|t| t.remembered.clone()).collect(),
                        choice.cursor,
                        selection.persist_mode,
                        selection.restore_token.as_deref(),
                    )
                });
                (targets, choice.cursor, token)
            }
        };

        let casts = match self.start_casts(app_id, &targets, cursor).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("screencast: {e}");
                return (2, HashMap::new());
            }
        };
        let streams: Vec<(u32, HashMap<String, OwnedValue>)> = casts
            .iter()
            .zip(&targets)
            .map(|(c, t)| stream(c.node_id(), t))
            .collect();
        if !self.keep(session, casts, targets) {
            return (2, HashMap::new());
        }
        self.changed().await;
        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert(
            "streams".into(),
            OwnedValue::try_from(Value::from(streams)).expect("no fds in streams"),
        );
        match token {
            Some(token) => {
                results.insert("persist_mode".into(), OwnedValue::from(selection.persist_mode));
                results.insert("restore_data".into(), restore_data(&token));
            }
            None => {
                results.insert("persist_mode".into(), OwnedValue::from(0u32));
            }
        }
        (0, results)
    }
}

/// The portal interface.
pub struct Interface {
    pub casts: Arc<ScreenCasts>,
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.ScreenCast")]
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
        let session = match self
            .casts
            .sessions
            .export(session_handle, sender.as_deref(), app_id)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("screencast: session: {e}");
                return (2, HashMap::new());
            }
        };
        let path = session.path().clone();
        self.casts
            .state
            .lock()
            .unwrap()
            .insert(path.clone(), CastSession::new(app_id));
        let casts = Arc::downgrade(&self.casts);
        session.on_close(move || {
            if let Some(casts) = casts.upgrade() {
                casts.stop_casts(&path);
                tokio::spawn(async move { casts.changed().await });
            }
        });
        // The request object only lives for the call.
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

    async fn select_sources(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let _ = handle;
        let path = self.casts.sessions.of_caller(session_handle, &header);
        let mut state = self.casts.state.lock().unwrap();
        match state.get_mut(&path) {
            Some(s) if s.app_id == app_id && s.running.is_empty() => {
                let sel = selection(&options);
                tracing::debug!("screencast {path}: {sel:?}");
                s.selection = Some(sel);
                (0, HashMap::new())
            }
            _ => (2, HashMap::new()),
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
                tracing::warn!("screencast: {e}");
                return (2, HashMap::new());
            }
        };
        let session = self.casts.sessions.of_caller(session_handle, &header);
        let out = self.casts.start(&request, &session, app_id, parent_window).await;
        request.finish().await;
        out
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        // Virtual outputs aren't on hecate's master yet (WoL plan): left out until they are.
        MONITOR | WINDOW
    }

    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        // Metadata falls back to embedded when hecate can't do cursor sessions (Lens).
        CURSOR_HIDDEN | CURSOR_EMBEDDED | CURSOR_METADATA
    }

    /// Lower-case on purpose: the frontend reads `version` (P0).
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

/// One token of [`Control`]'s `Remembered`.
fn remembered_row(token: String, e: restore::Entry) -> Json {
    json!({
        "token": token,
        "app_id": e.app_id,
        "app_name": crate::desktop::display_name(&e.app_id),
        "sources": e.sources.iter().map(Remembered::label).collect::<Vec<_>>(),
        "persist_mode": e.persist_mode,
        "created": e.created,
        "last_used": e.last_used,
        "grant": e.grant,
    })
}

/// `moe.haiiro.hecate.ScreenCasts1`.
pub struct Control(pub Arc<ScreenCasts>);

#[interface(name = "moe.haiiro.hecate.ScreenCasts1")]
impl Control {
    /// Every running portal cast, as JSON.
    fn list(&self) -> String {
        self.0.list().to_string()
    }

    /// End a session (its casts stop, the app gets `Closed`).
    async fn stop(&self, session: &str) -> bool {
        let Ok(path) = ObjectPath::try_from(session) else {
            return false;
        };
        let path = OwnedObjectPath::from(path.into_owned());
        if !self.0.state.lock().unwrap().contains_key(&path) {
            return false;
        }
        tracing::info!("screencast {path}: stopped from the shell");
        self.0.sessions.close(&path, true).await;
        true
    }

    /// The restore tokens: `[{token, app_id, app_name, sources: [label], persist_mode,
    /// created, last_used, grant}]`, most recently used first.
    fn remembered(&self) -> String {
        let all = self.0.store.lock().unwrap().all();
        Json::Array(
            all.into_iter()
                .map(|(token, e)| remembered_row(token, e))
                .collect(),
        )
        .to_string()
    }

    /// Forget a restore token: the app asks again next time.
    fn forget(&self, token: &str) -> bool {
        self.0.store.lock().unwrap().forget(token)
    }

    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(pairs: &[(&str, Value<'_>)]) -> HashMap<String, OwnedValue> {
        pairs
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    OwnedValue::try_from(v.try_clone().unwrap()).unwrap(),
                )
            })
            .collect()
    }

    /// Settings › privacy shows since when each choice stands.
    #[test]
    fn a_remembered_choice_says_when_it_was_made() {
        let entry = restore::Entry {
            grant: None,
            app_id: "zen".into(),
            sources: vec![Remembered::Window {
                app_id: "zen".into(),
                title: "a page".into(),
            }],
            cursor: CursorMode::Hidden,
            created: 1_764_700_000,
            last_used: 1_764_800_000,
            persist_mode: 2,
        };
        let row = remembered_row("tok".into(), entry);
        assert_eq!(row["created"], 1_764_700_000u64);
        assert_eq!(row["last_used"], 1_764_800_000u64);
        assert_eq!(row["token"], "tok");
        assert_eq!(row["sources"][0].as_str().map(str::is_empty), Some(false));
    }

    #[test]
    fn selection_defaults_and_restore_data() {
        let s = selection(&HashMap::new());
        assert_eq!(s, Selection::default());
        let data = restore_data("abc");
        let s = selection(&opts(&[
            ("types", Value::U32(3)),
            ("multiple", Value::Bool(true)),
            ("cursor_mode", Value::U32(4)),
            ("persist_mode", Value::U32(7)),
            ("restore_data", data.try_clone().unwrap().into()),
        ]));
        assert_eq!(s.types, 3);
        assert!(s.multiple);
        assert_eq!(s.cursor, CursorMode::Metadata);
        assert_eq!(s.persist_mode, 2);
        assert_eq!(s.restore_token.as_deref(), Some("abc"));
        // Somebody else's restore data is ignored.
        let other =
            OwnedValue::try_from(Value::from(("gnome", 1u32, Value::from("abc".to_owned())))).unwrap();
        assert_eq!(restore_token(&other), None);
    }

    #[test]
    fn choices_stay_inside_what_the_app_may_have() {
        let sel = Selection {
            types: MONITOR,
            multiple: false,
            cursor: CursorMode::Metadata,
            persist_mode: 0,
            restore_token: None,
        };
        let a = json!({ "response": 0, "sources": [{"window": 3}, {"output": "DP-1"}, {"output": "DP-2"}],
                        "cursor": "shown", "remember": true });
        let c = choice(&a, &sel).unwrap();
        assert_eq!(c.sources, [Found::Output("DP-1".into())], "no windows, only one");
        assert_eq!(c.cursor, CursorMode::Metadata);
        assert!(!c.remember, "the app didn't ask to persist");
        let hidden = choice(
            &json!({ "response": 0, "sources": [{"output": "DP-1"}], "cursor": "hidden" }),
            &sel,
        );
        assert_eq!(hidden.unwrap().cursor, CursorMode::Hidden);
        let sel = Selection {
            cursor: CursorMode::Hidden,
            ..sel
        };
        let shown = choice(
            &json!({ "response": 0, "sources": [{"output": "DP-1"}], "cursor": "shown" }),
            &sel,
        );
        assert_eq!(
            shown.unwrap().cursor,
            CursorMode::Hidden,
            "never shown when not asked"
        );
        assert!(choice(&json!({ "response": 1 }), &sel).is_none());
        assert!(choice(&json!({ "response": 0, "sources": [] }), &sel).is_none());
    }
}
