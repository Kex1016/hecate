//! Crossroads' portal casts (`moe.haiiro.hecate.ScreenCasts1`), for the bar's capture dot: which
//! app shares what through the ScreenCast portal, and a way to stop it. hecate's own
//! `capture_sessions` only knows Crossroads' pid; this names the app behind each cast.
//!
//! Signal driven: `List` once Crossroads is on the bus, again on its `Changed` signal and when
//! its bus name changes hands. Nothing is polled, and Crossroads is never started by asking.

use futures::StreamExt;
use serde_json::Value;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream};

use super::hub::{Backoff, Io, Service, Status, bus};

pub const DEST: &str = "org.freedesktop.impl.portal.desktop.hecate";
const PATH: &str = "/moe/haiiro/hecate/Crossroads";
const IFACE: &str = "moe.haiiro.hecate.ScreenCasts1";

/// One portal session that casts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cast {
    /// The session's object path (`Stop` takes it).
    pub session: String,
    pub app_id: String,
    pub app_name: String,
    /// When it started, Unix seconds (0: unknown).
    pub started: u64,
    pub sources: Vec<Source>,
    /// A RemoteDesktop or InputCapture session: what it controls (the gold dot).
    pub control: Option<Control>,
}

/// What a remote session may drive (`control` in `List`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Control {
    /// It takes the input at a screen edge (InputCapture), rather than driving this desktop.
    pub capture: bool,
    pub keyboard: bool,
    pub pointer: bool,
    pub touch: bool,
    pub clipboard: bool,
    /// InputCapture: it has the input right now.
    pub active: bool,
}

impl Control {
    fn read(v: &Value) -> Option<Control> {
        let kind = v.get("kind")?.as_str()?;
        let b = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        Some(Control {
            capture: kind == "capture",
            keyboard: b("keyboard"),
            pointer: b("pointer"),
            touch: b("touch"),
            clipboard: b("clipboard"),
            active: b("active"),
        })
    }

    /// "keyboard and pointer", "keyboard, pointer and touch".
    pub fn devices(&self) -> String {
        let all: Vec<&str> = [
            (self.keyboard, "keyboard"),
            (self.pointer, "pointer"),
            (self.touch, "touch"),
        ]
        .into_iter()
        .filter_map(|(on, w)| on.then_some(w))
        .collect();
        match all.as_slice() {
            [] => "nothing".into(),
            [one] => (*one).into(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    pub label: String,
    pub output: Option<String>,
    pub window: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub casts: Vec<Cast>,
    /// Crossroads' pid, so its compositor sessions can be told apart from other clients'.
    pub pid: Option<u32>,
}

#[derive(Debug)]
pub enum Command {
    /// End a portal session (the app is told it closed).
    Stop(String),
}

pub struct Casts;

/// `List`'s JSON.
pub fn parse(json: &str) -> Vec<Cast> {
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    all.iter()
        .map(|c| Cast {
            session: s(c, "session"),
            app_id: s(c, "app_id"),
            app_name: s(c, "app_name"),
            started: c.get("started").and_then(Value::as_u64).unwrap_or(0),
            sources: c
                .get("sources")
                .and_then(Value::as_array)
                .map(|v| {
                    v.iter()
                        .map(|x| Source {
                            label: s(x, "label"),
                            output: x.get("output").and_then(Value::as_str).map(str::to_owned),
                            window: x.get("window").and_then(Value::as_u64),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            control: c.get("control").and_then(Control::read),
        })
        .filter(|c| !c.session.is_empty())
        .collect()
}

async fn has_owner(conn: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(DEST) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

async fn read(conn: &Connection) -> State {
    if !has_owner(conn).await {
        return State {
            status: Status::Unavailable("Crossroads is not running".into()),
            ..State::default()
        };
    }
    let list = conn
        .call_method(Some(DEST), PATH, Some(IFACE), "List", &())
        .await
        .and_then(|m| m.body().deserialize::<String>());
    let pid = match zbus::fdo::DBusProxy::new(conn).await {
        Ok(dbus) => match zbus::names::BusName::try_from(DEST) {
            Ok(name) => dbus.get_connection_unix_process_id(name).await.ok(),
            Err(_) => None,
        },
        Err(_) => None,
    };
    match list {
        Ok(json) => State {
            status: Status::Ready,
            casts: parse(&json),
            pid,
        },
        // an older Crossroads without ScreenCasts1
        Err(e) => State {
            status: Status::Unavailable(e.to_string()),
            casts: Vec::new(),
            pid,
        },
    }
}

async fn run_once(io: &mut Io<Casts>) -> zbus::Result<()> {
    let conn = bus::session().await?;
    let changed = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(IFACE)?
        .member("Changed")?
        .path(PATH)?
        .build();
    let owner = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, DEST)?
        .build();
    let mut changed = MessageStream::for_match_rule(changed, &conn, Some(16)).await?;
    let mut owner = MessageStream::for_match_rule(owner, &conn, Some(16)).await?;
    io.state.set(read(&conn).await);
    loop {
        tokio::select! {
            m = changed.next() => {
                m.ok_or(zbus::Error::Failure("the bus went away".into()))??;
            }
            m = owner.next() => {
                m.ok_or(zbus::Error::Failure("the bus went away".into()))??;
            }
            c = io.commands.recv() => match c {
                Some(Command::Stop(session)) => {
                    if let Err(e) = conn.call_method(Some(DEST), PATH, Some(IFACE), "Stop", &(session.as_str(),)).await {
                        tracing::warn!("casts: stopping {session}: {e}");
                    }
                }
                None => return Ok(()),
            },
        }
        io.state.set(read(&conn).await);
    }
}

impl Service for Casts {
    const NAME: &'static str = "casts";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = run_once(&mut io).await {
                tracing::debug!("casts: {e}");
                io.state.set(State {
                    status: Status::Unavailable(e.to_string()),
                    ..State::default()
                });
            }
            backoff.wait().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_list() {
        let casts = parse(
            r#"[{"session":"/org/freedesktop/portal/desktop/session/1_2/a","app_id":"com.discordapp.Discord",
                "app_name":"discord","started":1,"sources":[{"kind":"output","label":"DP-1","output":"DP-1","window":null}]},
               {"session":"","app_id":"x"}]"#,
        );
        assert_eq!(casts.len(), 1);
        assert_eq!(casts[0].app_name, "discord");
        assert_eq!(casts[0].sources[0].output.as_deref(), Some("DP-1"));
        assert!(parse("nope").is_empty());
    }
}
