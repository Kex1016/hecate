//! `org.freedesktop.impl.portal.GlobalShortcuts` (version 2): keys an app gets while it is in
//! the background (push to talk, OBS's record key), bound through hecate's client shortcuts
//! (`shortcuts register`, P1b) and confirmed by the person in the shell's dialog (`portal ask`,
//! kind `shortcuts`; contract in [`crate::shell`]).
//!
//! - **CreateSession** makes the session object; nothing is bound yet.
//! - **BindShortcuts** asks the person, unless every shortcut the app lists was answered
//!   before: then the remembered triggers are bound without a dialog, as the spec suggests.
//!   The dialog shows each shortcut with the trigger the app prefers and the one it would get,
//!   and says which are taken (a trial registration on a connection of its own, dropped at
//!   once). When hecate refuses a trigger the person chose, the dialog comes back with why.
//! - Each session holds one connection to hecate, which carries its presses and releases as
//!   `Activated` / `Deactivated`. It is made again if hecate restarts, and closed with the
//!   session, which takes the shortcuts with it.
//! - **ConfigureShortcuts** opens the same dialog for the session's shortcuts;
//!   `ShortcutsChanged` follows a change.
//! - What the person chose is kept per app in `$XDG_STATE_HOME/hecate-crossroads/shortcuts.json`
//!   (`null` for one left unbound). Apps without an app id (run outside a sandbox, so the
//!   frontend can't name them) are asked every session and nothing is kept.
//!
//! Settings › shortcuts reads and changes the same through `moe.haiiro.hecate.Shortcuts1`
//! ([`Control`]) at [`crate::control::PATH`].

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hecate_ipc::{ShortcutRequest, ShortcutResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::shell::{self, Outcome};

/// How many times the dialog comes back when hecate refuses what the person chose.
const ROUNDS: usize = 3;

/// A shortcut as the portal hands it over: `(id, {description, preferred_trigger})`.
pub type Wire = (String, HashMap<String, OwnedValue>);

/// What an app asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub id: String,
    pub description: String,
    /// The trigger it prefers, in hecate's syntax (`None`: none, or none hecate can bind).
    pub asked: Option<String>,
}

pub fn wants(shortcuts: &[Wire]) -> Vec<Want> {
    let s = |m: &HashMap<String, OwnedValue>, k: &str| {
        m.get(k)
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default()
    };
    let mut out: Vec<Want> = Vec::new();
    for (id, props) in shortcuts {
        if id.is_empty() || out.iter().any(|w| &w.id == id) {
            continue;
        }
        out.push(Want {
            id: id.clone(),
            description: s(props, "description"),
            asked: crate::keys::from_portal(&s(props, "preferred_trigger")),
        });
    }
    out
}

/// A shortcut as it is bound (or left unbound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound {
    pub id: String,
    pub description: String,
    /// hecate's syntax; `None` left unbound.
    pub key: Option<String>,
}

/// The portal's list of bound shortcuts.
pub fn wire(bound: &[Bound]) -> Vec<(String, HashMap<String, OwnedValue>)> {
    bound
        .iter()
        .map(|b| {
            let mut m: HashMap<String, OwnedValue> = HashMap::new();
            let put = |m: &mut HashMap<String, OwnedValue>, k: &str, v: &str| {
                if let Ok(v) = OwnedValue::try_from(Value::from(v)) {
                    m.insert(k.to_owned(), v);
                }
            };
            put(&mut m, "description", &b.description);
            put(
                &mut m,
                "trigger_description",
                &b.key.as_deref().map(crate::keys::to_portal).unwrap_or_default(),
            );
            (b.id.clone(), m)
        })
        .collect()
}

// ---- the file ----

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    #[serde(default)]
    pub description: String,
    pub key: Option<String>,
}

/// app id -> shortcut id -> what the person chose.
pub type Store = BTreeMap<String, BTreeMap<String, Kept>>;

pub fn store_path() -> Option<PathBuf> {
    store_path_in(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

fn store_path_in(state: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    state
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("hecate-crossroads/shortcuts.json"))
}

pub fn load(path: &std::path::Path) -> Store {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(path: &std::path::Path, store: &Store) -> std::io::Result<()> {
    crate::restore::write_private(path, &serde_json::to_vec_pretty(store)?)
}

/// The remembered triggers, when every wanted id was answered before.
pub fn remembered(store: &Store, app_id: &str, wants: &[Want]) -> Option<Vec<Bound>> {
    if app_id.is_empty() {
        return None;
    }
    let kept = store.get(app_id)?;
    wants
        .iter()
        .map(|w| {
            kept.get(&w.id).map(|k| Bound {
                id: w.id.clone(),
                description: w.description.clone(),
                key: k.key.clone(),
            })
        })
        .collect()
}

// ---- hecate ----

/// What hecate said about a list of shortcuts, by id: `Ok(key as hecate writes it)` or why not.
pub type Results = BTreeMap<String, Result<String, String>>;

fn results(list: Vec<ShortcutResult>) -> Results {
    list.into_iter()
        .map(|r| {
            let v = match (r.key, r.error) {
                (_, Some(e)) => Err(e),
                (Some(k), None) => Ok(k),
                (None, None) => Err("not bound".into()),
            };
            (r.id, v)
        })
        .collect()
}

fn register_line(owner: &str, list: &[ShortcutRequest]) -> String {
    let mut line = json!({ "shortcuts": { "register": { "owner": owner, "shortcuts": list } } }).to_string();
    line.push('\n');
    line
}

/// One line from hecate on a shortcut connection.
enum Line {
    Reply(Result<Vec<ShortcutResult>, String>),
    Press { id: String, pressed: bool, time: u64 },
    Other,
}

fn parse_line(text: &str) -> Line {
    let Ok(v) = serde_json::from_str::<Json>(text) else {
        return Line::Other;
    };
    if let Some(s) = v.get("Shortcut") {
        return Line::Press {
            id: s["id"].as_str().unwrap_or_default().to_owned(),
            pressed: s["pressed"].as_bool().unwrap_or(false),
            time: s["time"].as_u64().unwrap_or(0),
        };
    }
    if let Some(e) = v.get("error") {
        return Line::Reply(Err(e.as_str().unwrap_or("error").to_owned()));
    }
    if let Some(ok) = v.get("ok") {
        return Line::Reply(serde_json::from_value(ok.clone()).map_err(|e| e.to_string()));
    }
    Line::Other
}

/// Try `list` on a connection of its own and let go at once: what would be refused now.
pub async fn trial(list: &[ShortcutRequest]) -> Result<Results, String> {
    if list.is_empty() {
        return Ok(Results::new());
    }
    let stream = crate::compositor::connect().await?;
    let (read, mut write) = stream.into_split();
    let owner = format!("crossroads-check-{}", std::process::id());
    write
        .write_all(register_line(&owner, list).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    loop {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .map_err(|_| "hecate did not answer".to_owned())?
            .map_err(|e| e.to_string())?
            .ok_or("hecate closed the connection")?;
        if let Line::Reply(r) = parse_line(&line) {
            // let go before answering, so nothing is held a moment longer than the check
            let mut bye = json!({ "shortcuts": { "unregister": {} } }).to_string();
            bye.push('\n');
            if write.write_all(bye.as_bytes()).await.is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await;
            }
            return r.map(results);
        }
    }
}

type Pending = oneshot::Sender<Result<Results, String>>;

/// A session's connection to hecate: registers its shortcuts and turns their presses into
/// signals. Dropping it closes the connection.
struct Link {
    tx: mpsc::UnboundedSender<(Vec<ShortcutRequest>, Pending)>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Link {
    fn start(conn: Connection, session: OwnedObjectPath) -> Link {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(link(conn, session, rx));
        Link { tx, task }
    }

    /// Replace the session's shortcuts with `list`; hecate's answer for each.
    async fn register(&self, list: Vec<ShortcutRequest>) -> Result<Results, String> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send((list, tx))
            .map_err(|_| "the link to hecate is gone".to_owned())?;
        tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "hecate did not answer".to_owned())?
            .map_err(|_| "the link to hecate is gone".to_owned())?
    }
}

async fn link(
    conn: Connection,
    session: OwnedObjectPath,
    mut rx: mpsc::UnboundedReceiver<(Vec<ShortcutRequest>, Pending)>,
) {
    let owner = session.to_string();
    let mut current: Vec<ShortcutRequest> = Vec::new();
    let mut backoff = Duration::from_millis(250);
    // waiting for a command before the first connection: nothing to hold yet
    let mut queued: VecDeque<(Vec<ShortcutRequest>, Pending)> = VecDeque::new();
    loop {
        if current.is_empty() && queued.is_empty() {
            match rx.recv().await {
                Some(cmd) => queued.push_back(cmd),
                None => return,
            }
        }
        let stream = match crate::compositor::connect().await {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("shortcuts {owner}: {e}");
                for (_, p) in queued.drain(..) {
                    let _ = p.send(Err(format!("hecate isn't reachable: {e}")));
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
                continue;
            }
        };
        backoff = Duration::from_millis(250);
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        // what each reply answers: Some(the caller) or None (a re-registration)
        let mut waiting: VecDeque<Option<Pending>> = VecDeque::new();
        if !current.is_empty() && queued.is_empty() {
            // hecate came back: hold the same keys again
            if write
                .write_all(register_line(&owner, &current).as_bytes())
                .await
                .is_err()
            {
                continue;
            }
            waiting.push_back(None);
        }
        let mut broken = false;
        for (list, p) in queued.drain(..) {
            if write
                .write_all(register_line(&owner, &list).as_bytes())
                .await
                .is_err()
            {
                let _ = p.send(Err("hecate closed the connection".into()));
                broken = true;
                break;
            }
            current = list;
            waiting.push_back(Some(p));
        }
        if broken {
            continue;
        }
        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    let Some((list, p)) = cmd else { return };
                    if write.write_all(register_line(&owner, &list).as_bytes()).await.is_err() {
                        queued.push_back((list, p));
                        break;
                    }
                    current = list;
                    waiting.push_back(Some(p));
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    match parse_line(&line) {
                        Line::Reply(r) => {
                            if let Some(Some(p)) = waiting.pop_front() {
                                let _ = p.send(r.map(results));
                            } else if let Err(e) = r {
                                tracing::warn!("shortcuts {owner}: hecate refused them again: {e}");
                            }
                        }
                        Line::Press { id, pressed, time } => {
                            emit_press(&conn, &session, &id, pressed, time).await;
                        }
                        Line::Other => {}
                    }
                }
            }
        }
        for p in waiting.into_iter().flatten() {
            let _ = p.send(Err("hecate closed the connection".into()));
        }
        tracing::info!("shortcuts {owner}: hecate went away, holding them again when it's back");
        tokio::time::sleep(backoff).await;
    }
}

async fn emit_press(conn: &Connection, session: &OwnedObjectPath, id: &str, pressed: bool, time: u64) {
    let Ok(emitter) = SignalEmitter::new(conn, crate::PORTAL_PATH) else {
        return;
    };
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    let path = session.as_ref();
    let r = if pressed {
        Interface::activated(&emitter, path, id, time, options).await
    } else {
        Interface::deactivated(&emitter, path, id, time, options).await
    };
    if let Err(e) = r {
        tracing::debug!("shortcuts: signal: {e}");
    }
}

// ---- the sessions ----

struct Live {
    app_id: String,
    /// What BindShortcuts settled, once it has.
    bound: Option<Vec<Bound>>,
    link: Arc<Link>,
}

pub struct Shortcuts {
    conn: Connection,
    /// `None` where there is no state folder: nothing is remembered then.
    path: Option<PathBuf>,
    live: Mutex<HashMap<OwnedObjectPath, Live>>,
}

/// Why a key was refused, with session handles turned into app names.
fn plain(err: &str, names: &[(String, String)]) -> String {
    let mut out = err.to_owned();
    for (path, name) in names {
        out = out.replace(&format!("{path}'s"), &format!("{name}'s"));
    }
    if out.contains("/org/freedesktop/portal/desktop/session/") {
        // a session that ended meanwhile
        if let Some(i) = out.find(" is already ") {
            out = format!("{} is already another program's shortcut", &out[..i]);
        }
    }
    out
}

impl Shortcuts {
    pub fn new(conn: Connection) -> Arc<Shortcuts> {
        Arc::new(Shortcuts {
            conn,
            path: store_path(),
            live: Mutex::default(),
        })
    }

    fn store(&self) -> Store {
        self.path.as_deref().map(load).unwrap_or_default()
    }

    fn write(&self, store: &Store) -> std::io::Result<()> {
        self.path.as_deref().map_or(Ok(()), |p| save(p, store))
    }

    fn keep(&self, app_id: &str, bound: &[Bound]) {
        if app_id.is_empty() {
            return;
        }
        let mut store = self.store();
        let entry = store.entry(app_id.to_owned()).or_default();
        for b in bound {
            entry.insert(
                b.id.clone(),
                Kept {
                    description: b.description.clone(),
                    key: b.key.clone(),
                },
            );
        }
        if let Err(e) = self.write(&store) {
            tracing::warn!("shortcuts: {e}");
        }
    }

    /// Every live session's handle and app name, to name the owners hecate reports.
    fn names(&self) -> Vec<(String, String)> {
        self.live
            .lock()
            .unwrap()
            .iter()
            .map(|(p, l)| (p.to_string(), crate::desktop::display_name(&l.app_id)))
            .collect()
    }

    fn link(&self, session: &OwnedObjectPath) -> Option<(String, Arc<Link>)> {
        self.live
            .lock()
            .unwrap()
            .get(session)
            .map(|l| (l.app_id.clone(), l.link.clone()))
    }

    fn open(&self, session: &crate::session::Session, app_id: &str) {
        let link = Arc::new(Link::start(self.conn.clone(), session.path().clone()));
        self.live.lock().unwrap().insert(
            session.path().clone(),
            Live {
                app_id: app_id.to_owned(),
                bound: None,
                link,
            },
        );
    }

    fn close(&self, session: &OwnedObjectPath) {
        self.live.lock().unwrap().remove(session);
    }

    fn requests(bound: &[Bound]) -> Vec<ShortcutRequest> {
        bound
            .iter()
            .filter_map(|b| {
                Some(ShortcutRequest {
                    id: b.id.clone(),
                    key: b.key.clone()?,
                    description: (!b.description.is_empty()).then(|| b.description.clone()),
                })
            })
            .collect()
    }

    /// Bind `bound` on the session's link: what hecate refused, by id.
    async fn hold(
        &self,
        session: &OwnedObjectPath,
        bound: &[Bound],
    ) -> Result<BTreeMap<String, String>, String> {
        let (_, link) = self.link(session).ok_or("the session is gone")?;
        let r = link.register(Self::requests(bound)).await?;
        let names = self.names();
        Ok(r.into_iter()
            .filter_map(|(id, v)| v.err().map(|e| (id, plain(&e, &names))))
            .collect())
    }

    /// What is taken right now among `bound`'s keys, ignoring `own` session's keys.
    async fn taken(&self, bound: &[Bound], own: &OwnedObjectPath) -> BTreeMap<String, String> {
        let list = Self::requests(bound);
        match trial(&list).await {
            Ok(r) => {
                let names = self.names();
                let own = format!("{own}'s");
                r.into_iter()
                    .filter_map(|(id, v)| v.err().map(|e| (id, e)))
                    .filter(|(_, e)| !e.contains(&own))
                    .map(|(id, e)| (id, plain(&e, &names)))
                    .collect()
            }
            Err(e) => {
                tracing::debug!("shortcuts: trial: {e}");
                BTreeMap::new()
            }
        }
    }

    /// The dialog's question.
    fn question(
        app_id: &str,
        parent_window: &str,
        configure: bool,
        wants: &[Want],
        proposed: &[Bound],
        errors: &BTreeMap<String, String>,
    ) -> Json {
        let entry = crate::desktop::find(app_id).unwrap_or_default();
        json!({
            "kind": "shortcuts",
            "app_id": app_id,
            "app_name": crate::desktop::display_name(app_id),
            "app_icon": entry.icon,
            "parent_window": parent_window,
            "configure": configure,
            "shortcuts": wants.iter().zip(proposed).map(|(w, p)| json!({
                "id": w.id,
                "description": w.description,
                "asked": w.asked.clone().unwrap_or_default(),
                "key": p.key.clone().unwrap_or_default(),
                "error": errors.get(&w.id).cloned().unwrap_or_default(),
            })).collect::<Vec<_>>(),
        })
    }

    /// The person's choice from an answer: `None` when they didn't bind.
    pub fn chosen(answer: &Json, wants: &[Want]) -> Option<Vec<Bound>> {
        if shell::response(answer) != 0 {
            return None;
        }
        let given: HashMap<&str, &str> = answer
            .get("shortcuts")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s.get("id")?.as_str()?, s.get("key")?.as_str()?)))
            .collect();
        Some(
            wants
                .iter()
                .map(|w| Bound {
                    id: w.id.clone(),
                    description: w.description.clone(),
                    key: given
                        .get(w.id.as_str())
                        .map(|k| k.trim())
                        .filter(|k| !k.is_empty())
                        .map(str::to_owned),
                })
                .collect(),
        )
    }

    /// Ask until hecate takes what the person chose, or they stop. `Err`: no answer (the
    /// portal's response).
    #[allow(clippy::too_many_arguments)]
    async fn settle(
        &self,
        id: &str,
        gone: impl Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
        session: &OwnedObjectPath,
        app_id: &str,
        parent_window: &str,
        configure: bool,
        wants: &[Want],
        mut proposed: Vec<Bound>,
    ) -> Result<Vec<Bound>, u32> {
        let mut errors = self.taken(&proposed, session).await;
        for round in 0..ROUNDS {
            let q = Self::question(app_id, parent_window, configure, wants, &proposed, &errors);
            let answer = match shell::ask_as(id, gone(), q).await {
                Outcome::Answered(a) => a,
                Outcome::Closed => return Err(2),
                Outcome::Refused(why) => {
                    crate::refuse::tell(&self.conn, app_id, "global shortcuts", &why.0).await;
                    return Err(2);
                }
            };
            let Some(chosen) = Self::chosen(&answer, wants) else {
                return Err(shell::response(&answer).max(1));
            };
            errors = match self.hold(session, &chosen).await {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("shortcuts: {e}");
                    return Err(2);
                }
            };
            let refused_ids: Vec<&String> = errors.keys().collect();
            let bound: Vec<Bound> = chosen
                .iter()
                .map(|b| Bound {
                    key: if refused_ids.contains(&&b.id) {
                        None
                    } else {
                        b.key.clone()
                    },
                    ..b.clone()
                })
                .collect();
            if errors.is_empty() || round + 1 == ROUNDS {
                return Ok(bound);
            }
            proposed = chosen;
        }
        Err(2)
    }

    async fn bind(
        &self,
        request: &crate::request::Request,
        session: &OwnedObjectPath,
        shortcuts: &[Wire],
        parent_window: &str,
    ) -> (u32, Vec<Bound>) {
        let Some((app_id, _)) = self.link(session) else {
            return (2, Vec::new());
        };
        let wants = wants(shortcuts);
        let store = self.store();
        let bound = if let Some(kept) = remembered(&store, &app_id, &wants) {
            match self.hold(session, &kept).await {
                Ok(errors) => {
                    for (id, e) in &errors {
                        tracing::info!("shortcuts: {app_id} {id}: {e}");
                    }
                    kept.into_iter()
                        .map(|b| Bound {
                            key: if errors.contains_key(&b.id) {
                                None
                            } else {
                                b.key.clone()
                            },
                            ..b
                        })
                        .collect()
                }
                Err(e) => {
                    tracing::warn!("shortcuts: {e}");
                    return (2, Vec::new());
                }
            }
        } else {
            let kept = store.get(&app_id);
            let proposed: Vec<Bound> = wants
                .iter()
                .map(|w| Bound {
                    id: w.id.clone(),
                    description: w.description.clone(),
                    key: match kept.and_then(|k| k.get(&w.id)) {
                        Some(k) => k.key.clone(),
                        None => w.asked.clone(),
                    },
                })
                .collect();
            let id = request.path().to_string();
            let gone = || -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
                let r = request.closed_owned();
                Box::pin(r)
            };
            match self
                .settle(
                    &id,
                    gone,
                    session,
                    &app_id,
                    parent_window,
                    false,
                    &wants,
                    proposed,
                )
                .await
            {
                Ok(b) => {
                    self.keep(&app_id, &b);
                    b
                }
                Err(r) => {
                    // nothing of theirs stays held
                    let _ = self.hold(session, &[]).await;
                    return (r, Vec::new());
                }
            }
        };
        if let Some(l) = self.live.lock().unwrap().get_mut(session) {
            l.bound = Some(bound.clone());
        }
        (0, bound)
    }

    /// ConfigureShortcuts: the dialog for what the session has, then `ShortcutsChanged`.
    async fn configure(
        self: Arc<Self>,
        session: OwnedObjectPath,
        parent_window: String,
        sessions: crate::session::Registry,
    ) {
        let (app_id, bound) = {
            let live = self.live.lock().unwrap();
            let Some(l) = live.get(&session) else { return };
            let Some(b) = l.bound.clone() else {
                tracing::info!("shortcuts: configure before bind on {session}: nothing to show");
                return;
            };
            (l.app_id.clone(), b)
        };
        let wants: Vec<Want> = bound
            .iter()
            .map(|b| Want {
                id: b.id.clone(),
                description: b.description.clone(),
                asked: None,
            })
            .collect();
        let id = format!("{session}/configure");
        let gone = || -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
            let s = sessions.closed_future(&session);
            Box::pin(s)
        };
        match self
            .settle(
                &id,
                gone,
                &session,
                &app_id,
                &parent_window,
                true,
                &wants,
                bound.clone(),
            )
            .await
        {
            Ok(b) => {
                self.keep(&app_id, &b);
                if let Some(l) = self.live.lock().unwrap().get_mut(&session) {
                    l.bound = Some(b.clone());
                }
                if b != bound {
                    self.changed(&session, &b).await;
                }
            }
            Err(_) => {
                // put back what it had
                let _ = self.hold(&session, &bound).await;
            }
        }
    }

    async fn changed(&self, session: &OwnedObjectPath, bound: &[Bound]) {
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::PORTAL_PATH) {
            let _ = Interface::shortcuts_changed(&emitter, session.as_ref(), wire(bound)).await;
        }
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::control::PATH) {
            let _ = Control::changed(&emitter).await;
        }
    }

    /// Settings › shortcuts: every app with kept or live shortcuts.
    pub fn listing(&self) -> Json {
        let store = self.store();
        let live = self.live.lock().unwrap();
        let mut apps: BTreeMap<String, (bool, Vec<Json>)> = BTreeMap::new();
        for (app, kept) in &store {
            let list = kept
                .iter()
                .map(|(id, k)| json!({ "id": id, "description": k.description, "key": k.key.clone().unwrap_or_default() }))
                .collect();
            apps.insert(app.clone(), (false, list));
        }
        for l in live.values() {
            let Some(bound) = &l.bound else { continue };
            let entry = apps
                .entry(l.app_id.clone())
                .or_insert_with(|| (false, Vec::new()));
            entry.0 = true;
            if l.app_id.is_empty() || entry.1.is_empty() {
                entry.1 = bound
                    .iter()
                    .map(|b| json!({ "id": b.id, "description": b.description, "key": b.key.clone().unwrap_or_default() }))
                    .collect();
            }
        }
        Json::Array(
            apps.into_iter()
                .map(|(app, (running, shortcuts))| {
                    let entry = crate::desktop::find(&app).unwrap_or_default();
                    json!({
                        "app_id": app,
                        "app_name": crate::desktop::display_name(&app),
                        "app_icon": entry.icon,
                        "running": running,
                        "kept": !app.is_empty(),
                        "shortcuts": shortcuts,
                    })
                })
                .collect(),
        )
    }

    /// Settings › shortcuts changes one: `key` in hecate's syntax, "" leaves it unbound. Running
    /// sessions of the app bind it at once; the answer is why not, or "".
    pub async fn set(&self, app_id: &str, id: &str, key: &str) -> String {
        let key = key.trim();
        let new_key = (!key.is_empty()).then(|| key.to_owned());
        let sessions: Vec<(OwnedObjectPath, Vec<Bound>)> = self
            .live
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, l)| l.app_id == app_id)
            .filter_map(|(p, l)| Some((p.clone(), l.bound.clone()?)))
            .filter(|(_, b)| b.iter().any(|b| b.id == id))
            .collect();
        let mut store = self.store();
        let known = store.get(app_id).is_some_and(|k| k.contains_key(id));
        if !known && sessions.is_empty() {
            return format!("{app_id} has no shortcut {id:?}");
        }
        if let Some(k) = &new_key {
            // check it before anything changes
            let req = [ShortcutRequest {
                id: id.to_owned(),
                key: k.clone(),
                description: None,
            }];
            if let Ok(r) = trial(&req).await
                && let Some(Err(e)) = r.get(id)
            {
                let mine = sessions.iter().any(|(p, _)| e.contains(&format!("{p}'s")));
                if !mine {
                    return plain(e, &self.names());
                }
            }
        }
        for (session, bound) in sessions {
            if bound.iter().any(|b| b.id == id && b.key == new_key) {
                continue;
            }
            let new: Vec<Bound> = bound
                .iter()
                .map(|b| {
                    if b.id == id {
                        Bound {
                            key: new_key.clone(),
                            ..b.clone()
                        }
                    } else {
                        b.clone()
                    }
                })
                .collect();
            match self.hold(&session, &new).await {
                Ok(errors) if errors.is_empty() => {}
                Ok(errors) => {
                    let _ = self.hold(&session, &bound).await;
                    return errors.into_values().next().unwrap_or_default();
                }
                Err(e) => return e,
            }
            if let Some(l) = self.live.lock().unwrap().get_mut(&session) {
                l.bound = Some(new.clone());
            }
            self.changed(&session, &new).await;
        }
        if !app_id.is_empty()
            && let Some(kept) = store.get_mut(app_id)
            && let Some(k) = kept.get_mut(id)
        {
            k.key = new_key;
            if let Err(e) = self.write(&store) {
                return e.to_string();
            }
        }
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::control::PATH) {
            let _ = Control::changed(&emitter).await;
        }
        String::new()
    }

    /// Forget an app's answers: it is asked again next time. Running sessions keep their keys.
    pub async fn forget(&self, app_id: &str) {
        let mut store = self.store();
        if store.remove(app_id).is_some()
            && let Err(e) = self.write(&store)
        {
            tracing::warn!("shortcuts: {e}");
        }
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::control::PATH) {
            let _ = Control::changed(&emitter).await;
        }
    }
}

pub struct Interface {
    pub shortcuts: Arc<Shortcuts>,
    pub requests: crate::request::Registry,
    pub sessions: crate::session::Registry,
}

type Out = (u32, HashMap<String, OwnedValue>);

#[interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl Interface {
    async fn create_session(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> Out {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("shortcuts: {e}");
                return (2, HashMap::new());
            }
        };
        let session = match self
            .sessions
            .export(session_handle, sender.as_deref(), app_id)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("shortcuts: session: {e}");
                request.finish().await;
                return (2, HashMap::new());
            }
        };
        self.shortcuts.open(&session, app_id);
        let shortcuts = self.shortcuts.clone();
        let path = session.path().clone();
        session.on_close(move || shortcuts.close(&path));
        request.finish().await;
        (0, HashMap::new())
    }

    async fn bind_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        shortcuts: Vec<Wire>,
        parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> Out {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("shortcuts: {e}");
                return (2, HashMap::new());
            }
        };
        let session = self.sessions.of_caller(session_handle, &header);
        let (response, bound) = self
            .shortcuts
            .bind(&request, &session, &shortcuts, parent_window)
            .await;
        request.finish().await;
        let mut out = HashMap::new();
        if response == 0
            && let Ok(v) = OwnedValue::try_from(Value::from(wire(&bound)))
        {
            out.insert("shortcuts".to_owned(), v);
        }
        (response, out)
    }

    async fn list_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
    ) -> Out {
        let sender = header.sender().map(|s| s.to_string());
        let request = self.requests.export(handle, sender.as_deref()).await.ok();
        let session = self.sessions.of_caller(session_handle, &header);
        let (app_id, bound) = {
            let live = self.shortcuts.live.lock().unwrap();
            match live.get(&session) {
                Some(l) => (l.app_id.clone(), l.bound.clone()),
                None => (String::new(), None),
            }
        };
        let list = bound.unwrap_or_else(|| {
            self.shortcuts
                .store()
                .get(&app_id)
                .filter(|_| !app_id.is_empty())
                .map(|kept| {
                    kept.iter()
                        .map(|(id, k)| Bound {
                            id: id.clone(),
                            description: k.description.clone(),
                            key: k.key.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        if let Some(r) = request {
            r.finish().await;
        }
        let mut out = HashMap::new();
        if let Ok(v) = OwnedValue::try_from(Value::from(wire(&list))) {
            out.insert("shortcuts".to_owned(), v);
        }
        (0, out)
    }

    async fn configure_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) {
        let session = self.sessions.of_caller(session_handle, &header);
        let shortcuts = self.shortcuts.clone();
        let sessions = self.sessions.clone();
        let parent_window = parent_window.to_owned();
        tokio::spawn(shortcuts.configure(session, parent_window, sessions));
    }

    #[zbus(signal)]
    async fn activated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn shortcuts_changed(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// `moe.haiiro.hecate.Shortcuts1`: what Settings › shortcuts reads and changes.
pub struct Control(pub Arc<Shortcuts>);

#[interface(name = "moe.haiiro.hecate.Shortcuts1")]
impl Control {
    /// Every app with kept or running shortcuts, as JSON: `[{app_id, app_name, app_icon,
    /// running, kept, shortcuts: [{id, description, key}]}]` (`key` "" is unbound).
    fn list(&self) -> String {
        self.0.listing().to_string()
    }

    /// Change one: `key` in hecate's syntax (`Ctrl+Shift+d`), "" unbinds. Answers why not, or "".
    async fn set(&self, app_id: &str, id: &str, key: &str) -> String {
        self.0.set(app_id, id, key).await
    }

    /// Forget what an app was given: it asks again next time.
    async fn forget(&self, app_id: &str) {
        self.0.forget(app_id).await
    }

    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov(s: &str) -> OwnedValue {
        OwnedValue::try_from(Value::from(s)).unwrap()
    }

    fn w(id: &str, desc: &str, trig: &str) -> Wire {
        (
            id.into(),
            HashMap::from([
                ("description".to_owned(), ov(desc)),
                ("preferred_trigger".to_owned(), ov(trig)),
            ]),
        )
    }

    #[test]
    fn the_file_is_private_and_never_in_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("hecate-crossroads/shortcuts.json");
        save(&path, &Store::new()).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
        assert_eq!(load(&path), Store::new());
        assert_eq!(store_path_in(None, None), None);
        assert_eq!(
            store_path_in(Some("relative".into()), Some("/home/d".into())),
            Some("/home/d/.local/state/hecate-crossroads/shortcuts.json".into())
        );
    }

    #[test]
    fn wants_and_memory() {
        let list = wants(&[
            w("ptt", "push to talk", "CTRL+grave"),
            w("mute", "toggle mute", "CTRL+SHIFT+m"),
            w("ptt", "twice", ""),
            w("odd", "odd trigger", "HYPER+x"),
        ]);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].asked.as_deref(), Some("Ctrl+grave"));
        assert_eq!(list[2].asked, None);

        let mut store = Store::new();
        assert!(remembered(&store, "dev.vesktop", &list).is_none());
        let kept = store.entry("dev.vesktop".into()).or_default();
        kept.insert(
            "ptt".into(),
            Kept {
                description: "x".into(),
                key: Some("Ctrl+grave".into()),
            },
        );
        kept.insert(
            "mute".into(),
            Kept {
                description: "x".into(),
                key: None,
            },
        );
        assert!(
            remembered(&store, "dev.vesktop", &list).is_none(),
            "odd was never answered"
        );
        let r = remembered(&store, "dev.vesktop", &list[..2]).unwrap();
        assert_eq!(r[0].key.as_deref(), Some("Ctrl+grave"));
        assert_eq!(r[1].key, None);
        assert!(
            remembered(&store, "", &list[..2]).is_none(),
            "no app id: always asked"
        );

        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x/shortcuts.json");
        save(&p, &store).unwrap();
        assert_eq!(load(&p), store);
    }

    #[test]
    fn answers() {
        let list = wants(&[w("a", "A", "CTRL+a"), w("b", "B", "")]);
        let a = json!({"response": 0, "shortcuts": [{"id": "a", "key": "Super+F10"}, {"id": "b", "key": ""}, {"id": "zz", "key": "F1"}]});
        let c = Shortcuts::chosen(&a, &list).unwrap();
        assert_eq!(c[0].key.as_deref(), Some("Super+F10"));
        assert_eq!(c[1].key, None);
        assert_eq!(c.len(), 2, "an id it didn't ask for is ignored");
        assert!(Shortcuts::chosen(&json!({"response": 1}), &list).is_none());

        let wired = wire(&c);
        assert_eq!(
            String::try_from(wired[0].1["trigger_description"].clone()).unwrap(),
            "LOGO+F10"
        );
        assert_eq!(
            String::try_from(wired[1].1["trigger_description"].clone()).unwrap(),
            ""
        );
    }

    #[test]
    fn hecate_lines() {
        assert!(matches!(
            parse_line(r#"{"Shortcut":{"owner":"s","id":"ptt","pressed":true,"time":5}}"#),
            Line::Press {
                pressed: true,
                time: 5,
                ..
            }
        ));
        match parse_line(
            r#"{"ok":[{"id":"a","key":"Ctrl+a","error":null},{"id":"b","key":null,"error":"no"}]}"#,
        ) {
            Line::Reply(Ok(r)) => {
                let r = results(r);
                assert_eq!(r["a"], Ok("Ctrl+a".into()));
                assert_eq!(r["b"], Err("no".into()));
            }
            _ => panic!(),
        }
        assert!(matches!(parse_line(r#"{"error":"bad"}"#), Line::Reply(Err(_))));
        let names = vec![(
            "/org/freedesktop/portal/desktop/session/1_2/a".to_owned(),
            "Vesktop".to_owned(),
        )];
        assert_eq!(
            plain(
                "Ctrl+a is already /org/freedesktop/portal/desktop/session/1_2/a's shortcut",
                &names
            ),
            "Ctrl+a is already Vesktop's shortcut"
        );
        assert_eq!(
            plain(
                "Ctrl+a is already /org/freedesktop/portal/desktop/session/9_9/z's shortcut",
                &names
            ),
            "Ctrl+a is already another program's shortcut"
        );
    }
}
