//! Stub ScreenCast portal backend for the spike, so OBS and browsers can reach p0-cast through
//! xdg-desktop-portal. It asks nobody: SelectSources picks the output (or, for windows, the
//! toplevel named by P0_PORTAL_TOPLEVEL), Start runs p0-cast and returns its node.
//! Name: org.freedesktop.impl.portal.desktop.hecatep0, object /org/freedesktop/portal/desktop.
//! Every call is logged on stderr (the real backend, P3, will need the same calls).

use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::AsyncBufReadExt;
use tokio::sync::Mutex;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{connection, interface};

#[derive(Default)]
struct Sess {
    types: u32,
    cursor_mode: u32,
    child: Option<tokio::process::Child>,
}

#[derive(Clone, Default)]
struct ScreenCast {
    sessions: Arc<Mutex<HashMap<OwnedObjectPath, Sess>>>,
}

struct Session {
    path: OwnedObjectPath,
    sessions: Arc<Mutex<HashMap<OwnedObjectPath, Sess>>>,
}

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl Session {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        eprintln!("p0-portal: Session.Close {}", self.path);
        if let Some(mut s) = self.sessions.lock().await.remove(&self.path)
            && let Some(mut c) = s.child.take()
        {
            let _ = c.kill().await;
        }
        let _ = server.remove::<Session, _>(&self.path).await;
    }
    #[zbus(signal)]
    async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

fn opt_u32(o: &HashMap<String, OwnedValue>, k: &str) -> Option<u32> {
    o.get(k).and_then(|v| u32::try_from(v).ok())
}

#[interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> (u32, HashMap<String, OwnedValue>) {
        eprintln!(
            "p0-portal: CreateSession handle={handle} session={session_handle} app_id={app_id:?} options={options:?}"
        );
        let path: OwnedObjectPath = session_handle.into();
        self.sessions.lock().await.insert(path.clone(), Sess::default());
        let _ = server
            .at(
                &path,
                Session {
                    path: path.clone(),
                    sessions: self.sessions.clone(),
                },
            )
            .await;
        (
            0,
            HashMap::from([(
                "session_id".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from("p0")),
            )]),
        )
    }

    async fn select_sources(
        &self,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        eprintln!(
            "p0-portal: SelectSources handle={handle} session={session_handle} app_id={app_id:?} options={options:?}"
        );
        let mut map = self.sessions.lock().await;
        let Some(s) = map.get_mut(&OwnedObjectPath::from(session_handle)) else {
            return (2, HashMap::new());
        };
        s.types = opt_u32(&options, "types").unwrap_or(1);
        s.cursor_mode = opt_u32(&options, "cursor_mode").unwrap_or(1);
        (0, HashMap::new())
    }

    async fn start(
        &self,
        handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: String,
        parent_window: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        eprintln!(
            "p0-portal: Start handle={handle} session={session_handle} app_id={app_id:?} parent={parent_window:?} options={options:?}"
        );
        let mut map = self.sessions.lock().await;
        let Some(s) = map.get_mut(&OwnedObjectPath::from(session_handle)) else {
            return (2, HashMap::new());
        };
        let window = s.types & 2 != 0 && s.types & 1 == 0;
        let cast = std::env::var("P0_CAST").unwrap_or_else(|_| "p0-cast".into());
        let mut cmd = tokio::process::Command::new(cast);
        if window {
            cmd.args([
                "--toplevel",
                &std::env::var("P0_PORTAL_TOPLEVEL").unwrap_or_else(|_| "p0-win".into()),
            ]);
        } else {
            cmd.args([
                "--output",
                &std::env::var("P0_PORTAL_OUTPUT").unwrap_or_else(|_| "headless-1".into()),
            ]);
        }
        let cursor = match s.cursor_mode {
            2 => "embedded",
            4 => "metadata",
            _ => "hidden",
        };
        let node_name = format!("p0-cast-{}", std::process::id() ^ rand_u32());
        cmd.args(["--cursor", cursor, "--max-fps", "120", "--node-name", &node_name]);
        cmd.stdout(std::process::Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("p0-portal: spawn: {e}");
                return (2, HashMap::new());
            }
        };
        let stdout = child.stdout.take().unwrap();
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let mut node = None;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while let Ok(Ok(Some(l))) = tokio::time::timeout_at(deadline, lines.next_line()).await {
            if let Some(id) = l.strip_prefix("NODE ") {
                node = id.trim().parse::<u32>().ok();
                break;
            }
        }
        // Keep draining so p0-cast never blocks on a full pipe.
        tokio::spawn(async move {
            while let Ok(Some(l)) = lines.next_line().await {
                eprintln!("p0-portal: cast: {l}")
            }
        });
        s.child = Some(child);
        let Some(node) = node else {
            eprintln!("p0-portal: no node from p0-cast");
            return (2, HashMap::new());
        };
        let props: HashMap<String, OwnedValue> = HashMap::from([
            (
                "position".to_string(),
                Value::from((0i32, 0i32)).try_into().unwrap(),
            ),
            (
                "size".to_string(),
                Value::from((1920i32, 1080i32)).try_into().unwrap(),
            ),
            (
                "source_type".to_string(),
                OwnedValue::from(if window { 2u32 } else { 1u32 }),
            ),
        ]);
        let streams = vec![(node, props)];
        eprintln!(
            "p0-portal: Start -> node {node} ({cursor} cursor, {})",
            if window { "window" } else { "monitor" }
        );
        (
            0,
            HashMap::from([("streams".to_string(), Value::from(streams).try_into().unwrap())]),
        )
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        1 | 2
    }
    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        // hecate has no cursor capture sessions (P0 finding), so no metadata mode (4).
        1 | 2
    }
    // The impl spec names it `version`, lower case; zbus would publish `Version`, which the
    // frontend doesn't read, so it treats the backend as version 0 (no cursor modes).
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

fn rand_u32() -> u32 {
    (p0_capture::now_ns() & 0xffff) as u32
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let _conn = connection::Builder::session()?
        .name("org.freedesktop.impl.portal.desktop.hecatep0")?
        .serve_at("/org/freedesktop/portal/desktop", ScreenCast::default())?
        .build()
        .await?;
    eprintln!("p0-portal: ready");
    std::future::pending::<()>().await;
    Ok(())
}
