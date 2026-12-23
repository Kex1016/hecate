//! `org.freedesktop.impl.portal.InputCapture` (version 2): a program (Deskflow, Input Leap)
//! takes this desktop's keyboard and pointer when the pointer crosses a screen edge it set a
//! barrier on, and hands them back with `Release` or when the person presses the release
//! chord (Mod+Escape).
//!
//! - `CreateSession2` exports the session; `Start` asks the person (`portal ask`, kind
//!   `input_capture`, below) once per app: an allowed app is remembered until the person
//!   forgets it (`ScreenCasts1.Forget`), and later sessions start without asking. Refused while
//!   the session is locked. The deprecated `CreateSession` does both at once.
//! - `GetZones` gives the outputs (logical size and position) and a `zone_set`;
//!   `SetPointerBarriers` is checked by hecate against the outputs (a barrier must lie on the
//!   outer edge of the layout, inside one output) and against that `zone_set`.
//! - `Enable`, `Disable`, `Release` and `ConnectToEIS` go to hecate's session for it
//!   ([`crate::remote::Link`]); hecate's news comes back as `Activated`, `Deactivated`,
//!   `Disabled` and `ZonesChanged`.
//!
//! The session shows in `ScreenCasts1.List` with `control` set (`active` while it has the
//! input), for the bar's gold dot and Lens's stop button.
//!
//! # The `input_capture` question (for `panels/portal/remote.rs`)
//!
//! Besides the common fields ([`crate::shell`]): `keyboard` and `pointer` (what the app asked
//! for) and `outputs`: `[{"name", "x", "y", "width", "height"}]`, the layout to draw. The
//! answer: `{"response"}`.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use hecate_ipc::{Barrier, Output, Remote, RemoteEvent, RemoteKind};
use hecate_lens::CursorMode;
use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::PortalError;
use crate::remote::Link;
use crate::restore::Grant;
use crate::screencast::{self, CastSession, ScreenCasts};
use crate::shell::{self, Outcome};

pub const KEYBOARD: u32 = 1;
pub const POINTER: u32 = 2;
pub const TOUCHSCREEN: u32 = 4;
/// Touch isn't captured: a touch screen is under the hand that touches it.
pub const SUPPORTED: u32 = KEYBOARD | POINTER;

fn get<T: TryFrom<OwnedValue>>(options: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    options.get(key).and_then(|v| T::try_from(v.clone()).ok())
}

/// A zone: (width, height, x, y), as `GetZones` gives it.
pub type Zone = (u32, u32, i32, i32);

/// The outputs as zones, in name order.
pub fn zones(outputs: &BTreeMap<String, Output>) -> Vec<Zone> {
    outputs
        .values()
        .filter_map(|o| o.logical.as_ref())
        .map(|l| (l.width, l.height, l.x, l.y))
        .collect()
}

/// A `zone_set` that names these zones: the same layout gives the same id.
pub fn zone_set(zones: &[Zone]) -> u32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    zones.hash(&mut h);
    (h.finish() as u32).max(1)
}

/// `SetPointerBarriers`' barriers: those that can't even be read fail here.
pub fn barriers(list: &[HashMap<String, OwnedValue>]) -> (Vec<Barrier>, Vec<u32>) {
    let mut ok = Vec::new();
    let mut failed = Vec::new();
    for b in list {
        let id = get::<u32>(b, "barrier_id").unwrap_or(0);
        let pos = b
            .get("position")
            .and_then(|v| <(i32, i32, i32, i32)>::try_from(v.clone()).ok());
        match (id, pos) {
            (0, _) => {}
            (id, Some((x1, y1, x2, y2))) => ok.push(Barrier { id, x1, y1, x2, y2 }),
            (id, None) => failed.push(id),
        }
    }
    (ok, failed)
}

pub fn question(app_id: &str, parent_window: &str, caps: u32, outputs: &BTreeMap<String, Output>) -> Json {
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    let layout: Vec<Json> = outputs
        .values()
        .filter_map(|o| {
            let l = o.logical.as_ref()?;
            Some(json!({"name": o.name, "x": l.x, "y": l.y, "width": l.width, "height": l.height}))
        })
        .collect();
    json!({
        "kind": "input_capture",
        "app_id": app_id,
        "app_name": crate::desktop::display_name(app_id),
        "app_icon": entry.icon,
        "parent_window": parent_window,
        "keyboard": caps & KEYBOARD != 0,
        "pointer": caps & POINTER != 0,
        "outputs": layout,
    })
}

fn control(caps: u32, active: bool) -> Json {
    json!({
        "kind": "capture",
        "keyboard": caps & KEYBOARD != 0,
        "pointer": caps & POINTER != 0,
        "active": active,
    })
}

#[derive(Default)]
struct Ic {
    app_id: String,
    started: bool,
    caps: u32,
    link: Option<Arc<Link>>,
    zone_set: u32,
}

/// Every InputCapture session.
pub struct Captures {
    conn: Connection,
    casts: Arc<ScreenCasts>,
    state: Mutex<HashMap<OwnedObjectPath, Ic>>,
}

type Answer = (u32, HashMap<String, OwnedValue>);

fn refused() -> Answer {
    (2, HashMap::new())
}

impl Captures {
    pub fn new(conn: Connection, casts: Arc<ScreenCasts>) -> Arc<Captures> {
        Arc::new(Captures {
            conn,
            casts,
            state: Mutex::default(),
        })
    }

    async fn create(
        self: &Arc<Self>,
        session_handle: ObjectPath<'_>,
        sender: Option<&str>,
        app_id: &str,
    ) -> bool {
        let session = match self.casts.sessions.export(session_handle, sender, app_id).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("input capture: session: {e}");
                return false;
            }
        };
        let path = session.path().clone();
        self.casts
            .state
            .lock()
            .unwrap()
            .insert(path.clone(), CastSession::new(app_id));
        self.state.lock().unwrap().insert(
            path.clone(),
            Ic {
                app_id: app_id.to_owned(),
                ..Ic::default()
            },
        );
        let me = Arc::downgrade(self);
        session.on_close(move || {
            let Some(me) = me.upgrade() else { return };
            // Dropping the link ends hecate's session (and a capture of it).
            me.state.lock().unwrap().remove(&path);
            me.casts.state.lock().unwrap().remove(&path);
            tokio::spawn(async move { me.casts.changed().await });
        });
        true
    }

    async fn start(
        self: &Arc<Self>,
        request: &crate::request::Request,
        path: &OwnedObjectPath,
        app_id: &str,
        parent_window: &str,
        options: &HashMap<String, OwnedValue>,
    ) -> Answer {
        match self.state.lock().unwrap().get(path) {
            Some(ic) if ic.app_id == app_id && !ic.started => {}
            _ => return refused(),
        }
        let asked = get::<u32>(options, "capabilities").unwrap_or(0) & SUPPORTED;
        if asked == 0 {
            tracing::info!("input capture: {app_id}: asked for nothing this desktop can capture");
            return refused();
        }
        if self.casts.inhibits.locked() {
            tracing::info!("input capture: {app_id}: refused, the session is locked");
            return refused();
        }
        let persist_mode = get::<u32>(options, "persist_mode").unwrap_or(0).min(2);

        // Asked once per app: a remembered grant answers for it.
        let wanted = |g: &Grant| {
            matches!(g, Grant::Capture { keyboard, pointer }
            if (asked & KEYBOARD == 0 || *keyboard) && (asked & POINTER == 0 || *pointer))
        };
        let known = self.casts.store.lock().unwrap().grant_of(app_id, wanted);
        let token = match known {
            Some((token, _)) => {
                self.casts.store.lock().unwrap().touch(&token);
                tracing::info!("input capture: {app_id}: allowed before, not asking");
                token
            }
            None => {
                let (outputs, _) = match screencast::layout().await {
                    Ok(l) => l,
                    Err(e) => {
                        tracing::warn!("input capture: hecate: {e}");
                        return refused();
                    }
                };
                let q = question(app_id, parent_window, asked, &outputs);
                let answer = match shell::ask(request, q).await {
                    Outcome::Answered(a) => a,
                    Outcome::Closed => return refused(),
                    Outcome::Refused(why) => {
                        crate::refuse::tell(&self.conn, app_id, "your keyboard and pointer", &why.0).await;
                        return refused();
                    }
                };
                if shell::response(&answer) != 0 {
                    return (shell::response(&answer), HashMap::new());
                }
                self.casts.store.lock().unwrap().remember_grant(
                    app_id,
                    Vec::new(),
                    CursorMode::Hidden,
                    // an app the frontend can't name is never asked "once" (X3 #4): its grant
                    // is never looked up again, so it isn't kept on disk either
                    if app_id.is_empty() { 1 } else { 2 },
                    None,
                    Some(Grant::Capture {
                        keyboard: asked & KEYBOARD != 0,
                        pointer: asked & POINTER != 0,
                    }),
                )
            }
        };
        if self.casts.inhibits.locked() {
            return refused();
        }
        let kind = RemoteKind::Capture {
            keyboard: asked & KEYBOARD != 0,
            pointer: asked & POINTER != 0,
        };
        let (link, events) = match Link::open(app_id, kind).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("input capture: hecate refused: {e}");
                return refused();
            }
        };
        {
            let mut state = self.state.lock().unwrap();
            let Some(ic) = state.get_mut(path) else {
                return refused();
            };
            ic.started = true;
            ic.caps = asked;
            ic.link = Some(Arc::new(link));
        }
        self.watch(path.clone(), events);
        self.set_control(path, asked, false).await;
        tracing::info!("input capture: {app_id}: started, capabilities {asked:#x}");

        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert("capabilities".into(), OwnedValue::from(asked));
        results.insert("clipboard_enabled".into(), OwnedValue::from(false));
        if persist_mode > 0 {
            results.insert("persist_mode".into(), OwnedValue::from(persist_mode));
            results.insert("restore_data".into(), screencast::restore_data(&token));
        }
        (0, results)
    }

    async fn set_control(&self, path: &OwnedObjectPath, caps: u32, active: bool) {
        if let Some(s) = self.casts.state.lock().unwrap().get_mut(path) {
            s.control = Some(control(caps, active));
            if s.started == 0 {
                s.started = screencast::now();
            }
        }
        self.casts.changed().await;
    }

    fn watch(
        self: &Arc<Self>,
        path: OwnedObjectPath,
        mut events: tokio::sync::mpsc::UnboundedReceiver<RemoteEvent>,
    ) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let event = events.recv().await;
                let Some(me) = me.upgrade() else { return };
                let Some(caps) = me.state.lock().unwrap().get(&path).map(|ic| ic.caps) else {
                    return;
                };
                let Ok(emitter) = SignalEmitter::new(&me.conn, crate::PORTAL_PATH) else {
                    return;
                };
                let session = path.as_ref();
                match event {
                    Some(RemoteEvent::Activated {
                        activation_id,
                        barrier_id,
                        x,
                        y,
                    }) => {
                        let mut o: HashMap<&str, Value<'_>> = HashMap::new();
                        o.insert("activation_id", Value::from(activation_id));
                        o.insert("barrier_id", Value::from(barrier_id));
                        o.insert("cursor_position", Value::from((x, y)));
                        let _ = Interface::activated(&emitter, session, o).await;
                        me.set_control(&path, caps, true).await;
                    }
                    Some(RemoteEvent::Deactivated { activation_id, x, y }) => {
                        let mut o: HashMap<&str, Value<'_>> = HashMap::new();
                        o.insert("activation_id", Value::from(activation_id));
                        o.insert("cursor_position", Value::from((x, y)));
                        let _ = Interface::deactivated(&emitter, session, o).await;
                        me.set_control(&path, caps, false).await;
                    }
                    Some(RemoteEvent::Disabled) => {
                        let _ = Interface::disabled(&emitter, session, HashMap::new()).await;
                    }
                    Some(RemoteEvent::ZonesChanged) => {
                        let old = me
                            .state
                            .lock()
                            .unwrap()
                            .get(&path)
                            .map(|ic| ic.zone_set)
                            .unwrap_or(0);
                        let mut o: HashMap<&str, Value<'_>> = HashMap::new();
                        o.insert("zone_set", Value::from(old));
                        let _ = Interface::zones_changed(&emitter, session.clone(), o).await;
                        // the barriers went with the old zones: the session is disabled too
                        let _ = Interface::disabled(&emitter, session, HashMap::new()).await;
                    }
                    Some(RemoteEvent::Closed { reason }) => {
                        tracing::info!("input capture {path}: ended by hecate: {reason}");
                        me.casts.sessions.close(&path, true).await;
                        return;
                    }
                    None => {
                        tracing::info!("input capture {path}: hecate went away");
                        me.casts.sessions.close(&path, true).await;
                        return;
                    }
                }
            }
        });
    }

    fn link(&self, path: &OwnedObjectPath, app_id: &str) -> Option<Arc<Link>> {
        let state = self.state.lock().unwrap();
        let ic = state.get(path)?;
        (ic.app_id == app_id && ic.started).then(|| ic.link.clone())?
    }

    async fn ask(&self, path: &OwnedObjectPath, app_id: &str, request: Remote) -> Answer {
        let Some(link) = self.link(path, app_id) else {
            return refused();
        };
        match link.ask(request).await {
            Ok(_) => (0, HashMap::new()),
            Err(e) => {
                tracing::info!("input capture {path}: {e}");
                refused()
            }
        }
    }
}

/// The portal interface.
pub struct Interface {
    pub captures: Arc<Captures>,
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.InputCapture")]
impl Interface {
    /// Deprecated: create and start at once.
    async fn create_session(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let path = OwnedObjectPath::from(session_handle.clone().into_owned());
        if !self
            .captures
            .create(session_handle, sender.as_deref(), app_id)
            .await
        {
            return refused();
        }
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(_) => return refused(),
        };
        let (response, mut results) = self
            .captures
            .start(&request, &path, app_id, parent_window, &options)
            .await;
        request.finish().await;
        results.insert(
            "session_id".into(),
            OwnedValue::try_from(Value::from(path.to_string())).expect("string"),
        );
        (response, results)
    }

    async fn create_session2(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> Result<HashMap<String, OwnedValue>, PortalError> {
        let sender = header.sender().map(|s| s.to_string());
        if !self
            .captures
            .create(session_handle, sender.as_deref(), app_id)
            .await
        {
            return Err(PortalError::Failed("no session".into()));
        }
        Ok(HashMap::new())
    }

    async fn start(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(_) => return refused(),
        };
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        let out = self
            .captures
            .start(&request, &path, app_id, parent_window, &options)
            .await;
        request.finish().await;
        out
    }

    async fn get_zones(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        if let Ok(r) = self.requests.export(handle, sender.as_deref()).await {
            r.finish().await;
        }
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        if self.captures.link(&path, app_id).is_none() {
            return refused();
        }
        let zones = match screencast::layout().await {
            Ok((outputs, _)) => zones(&outputs),
            Err(e) => {
                tracing::warn!("input capture: hecate: {e}");
                return refused();
            }
        };
        let set = zone_set(&zones);
        if let Some(ic) = self.captures.state.lock().unwrap().get_mut(&path) {
            ic.zone_set = set;
        }
        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert(
            "zones".into(),
            OwnedValue::try_from(Value::from(zones)).expect("plain tuples"),
        );
        results.insert("zone_set".into(), OwnedValue::from(set));
        (0, results)
    }

    #[allow(clippy::too_many_arguments)]
    async fn set_pointer_barriers(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
        barriers: Vec<HashMap<String, OwnedValue>>,
        zone_set: u32,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        if let Ok(r) = self.requests.export(handle, sender.as_deref()).await {
            r.finish().await;
        }
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        let Some(link) = self.captures.link(&path, app_id) else {
            return refused();
        };
        let (list, mut failed) = self::barriers(&barriers);
        let current = self
            .captures
            .state
            .lock()
            .unwrap()
            .get(&path)
            .map(|ic| ic.zone_set);
        let list = if current != Some(zone_set) {
            // Set against zones that are no longer what GetZones said: none of them holds.
            tracing::info!("input capture {path}: stale zone_set {zone_set}");
            failed.extend(list.iter().map(|b| b.id));
            Vec::new()
        } else {
            list
        };
        match link.ask(Remote::Barriers { barriers: list }).await {
            Ok(v) => failed.extend(
                v.get("failed")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f.as_u64().map(|f| f as u32)),
            ),
            Err(e) => {
                tracing::info!("input capture {path}: {e}");
                return refused();
            }
        }
        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert(
            "failed_barriers".into(),
            OwnedValue::try_from(Value::from(failed)).expect("plain list"),
        );
        (0, results)
    }

    async fn enable(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        self.captures.ask(&path, app_id, Remote::Enable).await
    }

    async fn disable(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        let out = self.captures.ask(&path, app_id, Remote::Disable).await;
        if out.0 == 0 {
            let caps = self
                .captures
                .state
                .lock()
                .unwrap()
                .get(&path)
                .map(|ic| ic.caps)
                .unwrap_or(0);
            self.captures.set_control(&path, caps, false).await;
        }
        out
    }

    async fn release(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        let activation_id = get::<u32>(&options, "activation_id");
        let cursor = options
            .get("cursor_position")
            .and_then(|v| <(f64, f64)>::try_from(v.clone()).ok());
        let out = self
            .captures
            .ask(
                &path,
                app_id,
                Remote::Release {
                    activation_id,
                    cursor,
                },
            )
            .await;
        if out.0 == 0 {
            let caps = self
                .captures
                .state
                .lock()
                .unwrap()
                .get(&path)
                .map(|ic| ic.caps)
                .unwrap_or(0);
            self.captures.set_control(&path, caps, false).await;
        }
        out
    }

    #[zbus(name = "ConnectToEIS")]
    async fn connect_to_eis(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        let path = self.captures.casts.sessions.of_caller(session_handle, &header);
        let link = self
            .captures
            .link(&path, app_id)
            .ok_or_else(|| PortalError::Failed("the session isn't started".into()))?;
        let fd = crate::remote::eis(link.id).await.map_err(|e| {
            tracing::warn!("input capture {path}: EIS: {e}");
            PortalError::Failed(e)
        })?;
        tracing::info!("input capture {path}: EI connection handed to {app_id}");
        Ok(fd.into())
    }

    #[zbus(signal)]
    async fn disabled(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn zones_changed(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn supported_capabilities(&self) -> u32 {
        SUPPORTED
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
    fn barriers_without_a_position_fail_and_zero_ids_are_dropped() {
        let b = |id: u32, pos: Option<(i32, i32, i32, i32)>| {
            let mut m: HashMap<String, OwnedValue> = HashMap::new();
            m.insert("barrier_id".into(), OwnedValue::from(id));
            if let Some(p) = pos {
                m.insert("position".into(), OwnedValue::try_from(Value::from(p)).unwrap());
            }
            m
        };
        let (ok, failed) = barriers(&[b(1, Some((0, 0, 0, 1079))), b(2, None), b(0, Some((0, 0, 0, 5)))]);
        assert_eq!(
            ok,
            [Barrier {
                id: 1,
                x1: 0,
                y1: 0,
                x2: 0,
                y2: 1079
            }]
        );
        assert_eq!(failed, [2]);
    }

    #[test]
    fn the_same_layout_gives_the_same_zone_set() {
        let a = vec![(1920, 1080, 0, 0), (2560, 1440, 1920, 0)];
        let mut b = a.clone();
        assert_eq!(zone_set(&a), zone_set(&b));
        b[1].2 = 1921;
        assert_ne!(zone_set(&a), zone_set(&b));
        assert_ne!(zone_set(&[]), 0);
    }
}
