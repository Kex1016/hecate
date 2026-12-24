//! The notices: a command that ran for a while has ended, or a program has something to say,
//! and its tab isn't being looked at. They go to the desktop's notification server, and its
//! "show" brings that tab to the front.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::future::Either;
use futures::{SinkExt, Stream, StreamExt};
use haiiro_iced::iced;
use hecate_ipc::{Payload, Reply, Request, Selector};
use hecate_seance::widget::plain;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy};

use crate::tabs::took;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    Command,
    Program,
}

/// One notice. The words are as they are shown, without any markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    /// The tab's id, which "show" answers with.
    pub tab: u64,
    pub about: About,
    pub summary: String,
    pub body: String,
}

/// A command's words are cut to this, so that how it ended is still seen.
const WORDS: usize = 60;
const BODY: usize = 200;

impl Toast {
    /// A command ended. `number` is the tab's place in its window, from 1.
    pub fn command(tab: u64, number: usize, words: &str, failed: bool, ran: Duration, folder: &str) -> Toast {
        let words = match plain(words.trim(), WORDS) {
            words if words.is_empty() => "a command".into(),
            words => words,
        };
        let how = if failed { "failed" } else { "finished" };
        Toast {
            tab,
            about: About::Command,
            summary: format!("{words} {how}"),
            body: format!("{} · tab {number} · {}", took(ran), plain(folder, WORDS * 2)),
        }
    }

    /// A program asked for a notice. Its words come after the tab's number and name, so that
    /// they can't pose as anything else.
    pub fn program(tab: u64, number: usize, name: &str, title: &str, body: &str) -> Toast {
        let body = match title.trim() {
            "" => plain(body.trim(), BODY),
            title => plain(&format!("{title}: {}", body.trim()), BODY),
        };
        Toast {
            tab,
            about: About::Program,
            summary: format!("tab {number} · {}", plain(name, WORDS)),
            body,
        }
    }
}

/// The least time between two notices of one kind from one tab.
const PACE: Duration = Duration::from_secs(2);

/// Where the app puts its notices.
pub struct Post {
    to: UnboundedSender<Toast>,
    last: HashMap<(u64, About), Instant>,
}

impl Post {
    pub fn new() -> (Post, UnboundedReceiver<Toast>) {
        let (to, from) = mpsc::unbounded();
        let last = HashMap::new();
        (Post { to, last }, from)
    }

    /// Sends it on, unless its tab just had one: a program can't bury the desktop in them.
    pub fn send(&mut self, toast: Toast, now: Instant) {
        self.last
            .retain(|_, then| now.saturating_duration_since(*then) < PACE);
        if let Entry::Vacant(free) = self.last.entry((toast.tab, toast.about)) {
            free.insert(now);
            // nobody is left to take it only while the app ends
            let _ = self.to.unbounded_send(toast);
        }
    }
}

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// The longest wait for the server to take a notice.
const ANSWER: Duration = Duration::from_secs(5);

/// The connection to the notification server, and the notices that are up.
struct Server {
    proxy: Proxy<'static>,
    signals: zbus::proxy::SignalStream<'static>,
    /// It reads the body as markup.
    markup: bool,
    /// Each tab's notice of each kind: the next one takes its place.
    up: HashMap<(u64, About), u32>,
    /// The numbers are those of the process that has the server's name. This says when it lets
    /// go of it.
    owners: zbus::fdo::NameOwnerChangedStream,
}

impl Server {
    async fn new(conn: Connection) -> zbus::Result<Server> {
        let proxy = Proxy::new(&conn, NAME, PATH, NAME).await?;
        // listening before asking: an answer can't slip in between
        let signals = proxy.receive_all_signals().await?;
        let bus = zbus::fdo::DBusProxy::new(&conn).await?;
        let owners = bus.receive_name_owner_changed_with_args(&[(0, NAME)]).await?;
        let can: Vec<String> = proxy.call("GetCapabilities", &()).await?;
        Ok(Server {
            proxy,
            signals,
            markup: can.iter().any(|c| c == "body-markup"),
            up: HashMap::new(),
            owners,
        })
    }

    async fn show(&mut self, toast: Toast) -> zbus::Result<()> {
        let key = (toast.tab, toast.about);
        let replaces = self.up.get(&key).copied().unwrap_or(0);
        let body = if self.markup {
            escape(&toast.body)
        } else {
            toast.body
        };
        let actions: &[&str] = &["default", "show", "show", "show"];
        let hints = HashMap::from([("desktop-entry", Value::from("hecate-seance"))]);
        let notice = (
            "seance",
            replaces,
            "hecate-seance",
            toast.summary.as_str(),
            body.as_str(),
            actions,
            hints,
            -1i32,
        );
        let id: u32 = self.proxy.call("Notify", &notice).await?;
        self.up.insert(key, id);
        Ok(())
    }

    /// The tab a signal asks to see.
    fn heard(&mut self, signal: &zbus::Message) -> Option<u64> {
        let member = signal.header().member().map(|m| m.to_string())?;
        match member.as_str() {
            "ActionInvoked" => {
                let (id, _): (u32, String) = signal.body().deserialize().ok()?;
                let of = self.up.iter().find(|(_, up)| **up == id)?;
                Some(of.0.0)
            }
            "NotificationClosed" => {
                let (id, _): (u32, u32) = signal.body().deserialize().ok()?;
                self.up.retain(|_, up| *up != id);
                None
            }
            _ => None,
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Puts up what arrives, on the session bus, and gives the tabs that are asked for.
pub fn serve(toasts: UnboundedReceiver<Toast>) -> impl Stream<Item = u64> {
    serve_on(toasts, Connection::session)
}

fn serve_on<F, C>(mut toasts: UnboundedReceiver<Toast>, connect: F) -> impl Stream<Item = u64>
where
    F: Fn() -> C + Send + 'static,
    C: Future<Output = zbus::Result<Connection>> + Send,
{
    iced::stream::channel(8, async move |mut asked| {
        enum In {
            Toast(Option<Toast>),
            Signal(Option<zbus::Message>),
            /// The server's name changed hands: whether it had an owner before.
            Owner(Option<bool>),
        }
        // not before the first notice: most windows never have one
        let mut server: Option<Server> = None;
        loop {
            let next = match &mut server {
                // the name first: a notice or a signal after it belongs to who has it now
                Some(s) => {
                    let rest = futures::future::select(toasts.next(), s.signals.next());
                    match futures::future::select(s.owners.next(), rest).await {
                        Either::Left((owner, _)) => {
                            In::Owner(owner.map(|o| o.args().is_ok_and(|a| a.old_owner().is_some())))
                        }
                        Either::Right((Either::Left((toast, _)), _)) => In::Toast(toast),
                        Either::Right((Either::Right((signal, _)), _)) => In::Signal(signal),
                    }
                }
                None => In::Toast(toasts.next().await),
            };
            match next {
                In::Toast(Some(toast)) => {
                    let put = async {
                        if server.is_none() {
                            server = Some(Server::new(connect().await?).await?);
                        }
                        match &mut server {
                            Some(server) => server.show(toast).await,
                            None => Ok(()),
                        }
                    };
                    match tokio::time::timeout(ANSWER, put).await {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            tracing::debug!("notice: {e}");
                            server = None;
                        }
                        Err(_) => {
                            tracing::debug!("notice: the server doesn't answer");
                            server = None;
                        }
                    }
                }
                In::Toast(None) => break,
                In::Signal(Some(signal)) => {
                    if let Some(tab) = server.as_mut().and_then(|s| s.heard(&signal))
                        && asked.send(tab).await.is_err()
                    {
                        break;
                    }
                }
                In::Signal(None) | In::Owner(None) => server = None,
                // a server that was there is gone, and its numbers with it
                In::Owner(Some(had_one)) => {
                    if had_one {
                        server = None;
                    }
                }
            }
        }
    })
}

/// What the title of the window meant starts with while hecate is asked for it: windows can be
/// called the same, and this is nothing that is seen. No two numbers give marks of which one
/// starts the other.
pub fn mark(serial: u64) -> String {
    let digits: String = format!("{serial:b}")
        .chars()
        .map(|d| if d == '0' { '\u{200b}' } else { '\u{200c}' })
        .collect();
    format!("\u{2063}{digits}\u{2063}")
}

/// The title is set only after the app's next update: how often hecate is asked, and how far apart.
const LOOKS: u32 = 20;
const APART: Duration = Duration::from_millis(10);

/// Asks hecate to give the keys to Seance's window whose title carries `mark`, or to its only
/// window. Where neither can be told, no window is picked. Where hecate isn't running, the
/// window is left to ask for the keys itself.
pub fn raise(socket: &Path, pid: u32, mark: &str) -> Option<()> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(200))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(200))).ok()?;
    let mut answers = BufReader::new(stream.try_clone().ok()?);
    let mut ask = |request: &Request| {
        let mut line = serde_json::to_string(request).ok()?;
        line.push('\n');
        stream.write_all(line.as_bytes()).ok()?;
        let mut answer = String::new();
        answers.read_line(&mut answer).ok()?;
        serde_json::from_str::<Reply>(&answer).ok()
    };
    let pid = i32::try_from(pid).ok();
    let marked = |w: &&hecate_ipc::Window| w.title.as_deref().is_some_and(|t| t.starts_with(mark));
    for look in 0..LOOKS {
        if look > 0 {
            std::thread::sleep(APART);
        }
        let Reply::Ok(Payload::Windows(windows)) = ask(&Request::Windows)? else {
            return None;
        };
        let ours: Vec<_> = windows.into_iter().filter(|w| w.pid == pid).collect();
        let meant = match ours.iter().find(marked) {
            Some(window) => window,
            None if ours.len() == 1 => &ours[0],
            None => continue,
        };
        ask(&Request::Action {
            action: serde_json::json!("focus"),
            target: Some(Selector::Id(meant.id)),
        })?;
        return Some(());
    }
    None
}
