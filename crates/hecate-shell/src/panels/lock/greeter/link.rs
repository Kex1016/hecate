//! The greeter's line to its supervisor, `hecate-greetd ui`.
//!
//! The supervisor holds greetd's socket and does every greetd request itself, one at a time
//! and each with its own answer, so no answer is ever taken for another request's. The greeter
//! never talks to greetd. They share a socket pair: the supervisor passes its end as the fd
//! named by [`FD_ENV`], and both write one JSON object per line.
//!
//! - Up (greeter to supervisor): [`Up`]. `start` opens a conversation for a user, `answer`
//!   answers its last prompt, `cancel` ends it, `launch` starts the session once it succeeded,
//!   `select` asks for another user's keyboard and monitor layout, and `access` carries what
//!   the accessibility list was set to.
//! - Down (supervisor to greeter): [`Down`]. Who and what can log in, then each
//!   conversation's prompts, info and error lines and its outcome, tagged with its id.
//!
//! Every conversation has an id; the supervisor drops anything for an id that is not the one
//! in flight, so a late answer or cancel can't reach the next user's session, and the greeter
//! drops events of any conversation but its own. That id is why the greeter drives
//! [`super::super::auth::Auth`] itself instead of through an `auth::Backend`: it maps the
//! machine's serial to the link's id.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::super::secret::Secret;
use super::access::Access;

/// The fd of the greeter's end of the socket pair.
pub const FD_ENV: &str = "HECATE_GREETD_FD";

/// Greeter to supervisor.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    /// Another user is picked: the supervisor gives hecate their layout.
    Select { user: String },
    /// greetd's `create_session` for `user`, in place of any open one.
    Start { id: u64, user: String },
    /// greetd's `post_auth_message_response` to the last prompt.
    Answer { id: u64, text: String },
    /// greetd's `cancel_session`.
    Cancel { id: u64 },
    /// greetd's `start_session` with this session's command, after a success.
    Launch { id: u64, session: String },
    /// The accessibility list was changed: carry it out and keep it.
    Access(Access),
}

impl std::fmt::Debug for Up {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Up::Select { user } => write!(f, "Select({user})"),
            Up::Start { id, user } => write!(f, "Start({id}, {user})"),
            // What is typed never shows.
            Up::Answer { id, .. } => write!(f, "Answer({id}, ..)"),
            Up::Cancel { id } => write!(f, "Cancel({id})"),
            Up::Access(a) => write!(f, "{a:?}"),
            Up::Launch { id, session } => write!(f, "Launch({id}, {session})"),
        }
    }
}

/// Supervisor to greeter.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    /// Who and what can log in; sent first.
    Choices(Choices),
    /// What the accessibility list is now (another user brings their own settings).
    Access(Access),
    Prompt {
        id: u64,
        text: String,
        secret: bool,
    },
    Info {
        id: u64,
        text: String,
    },
    Error {
        id: u64,
        text: String,
    },
    /// greetd will start a session for this conversation's user.
    Success {
        id: u64,
    },
    Failure {
        id: u64,
        text: String,
    },
    /// greetd refused `start_session`; the conversation is over.
    LaunchFailed {
        id: u64,
        text: String,
    },
    /// The supervisor is gone (never sent: the end of the stream).
    #[serde(skip)]
    Closed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Choices {
    pub users: Vec<UserChoice>,
    /// Off: `users` is empty, and every login starts at a typed name.
    #[serde(default = "yes")]
    pub list_users: bool,
    pub sessions: Vec<SessionChoice>,
    /// Who the screen opens on.
    #[serde(default)]
    pub user: Option<String>,
    /// What they log into, unless they pick another.
    #[serde(default)]
    pub session: Option<String>,
    /// What each user logged into last.
    #[serde(default)]
    pub last_sessions: BTreeMap<String, String>,
    #[serde(default)]
    pub access: Access,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UserChoice {
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    /// The directory their picture is in, as `.face`.
    #[serde(default)]
    pub picture: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionChoice {
    pub id: String,
    pub name: String,
}

pub struct Link {
    writer: Mutex<UnixStream>,
    next: AtomicU64,
    /// What the supervisor says, until the panel takes it.
    inbox: Mutex<Option<UnboundedReceiver<Down>>>,
}

/// The supervisor's link, from [`FD_ENV`]; `None` when not started by hecate-greetd.
pub fn global() -> Option<Arc<Link>> {
    static LINK: OnceLock<Option<Arc<Link>>> = OnceLock::new();
    LINK.get_or_init(|| {
        let fd: RawFd = std::env::var(FD_ENV).ok()?.trim().parse().ok()?;
        if fd < 3 {
            return None;
        }
        // Only this process uses it: nothing it starts (a poweroff, say) inherits it.
        // SAFETY: fcntl on an fd number only reads and sets its flags.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            tracing::warn!("greeter: {FD_ENV}={fd} is not open");
            return None;
        }
        // SAFETY: the supervisor gave this process the fd for this, and OnceLock takes it once.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        Some(Link::over(stream))
    })
    .clone()
}

impl Link {
    /// A link over `stream`, with its reader running on a thread of its own.
    pub fn over(stream: UnixStream) -> Arc<Link> {
        let (tx, rx) = unbounded();
        match stream.try_clone() {
            Ok(reader) => {
                std::thread::Builder::new()
                    .name("greeter-link".into())
                    .spawn(move || read(reader, tx))
                    .map(|_| ())
                    .unwrap_or_else(|e| tracing::error!("greeter: no reader thread: {e}"));
            }
            Err(e) => tracing::error!("greeter: the link can't be read: {e}"),
        }
        Arc::new(Link {
            writer: Mutex::new(stream),
            next: AtomicU64::new(1),
            inbox: Mutex::new(Some(rx)),
        })
    }

    /// What the supervisor says; there is one taker.
    pub fn take_inbox(&self) -> Option<UnboundedReceiver<Down>> {
        self.inbox.lock().ok()?.take()
    }

    /// Write one line. The serialized line is zeroed after: an answer is in it.
    pub fn send(&self, up: Up) {
        let mut line = match serde_json::to_vec(&up) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("greeter: {e}");
                return;
            }
        };
        if let Up::Answer { mut text, .. } = up {
            text.zeroize();
        }
        line.push(b'\n');
        if let Ok(mut w) = self.writer.lock()
            && let Err(e) = w.write_all(&line)
        {
            tracing::warn!("greeter: writing to the supervisor: {e}");
        }
        line.zeroize();
    }

    /// Open a conversation for `user` (in place of any open one): its id.
    pub fn start(&self, user: &str) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.send(Up::Start {
            id,
            user: user.to_owned(),
        });
        id
    }

    /// Answer conversation `id`'s last prompt. The copy that goes out is zeroed once written.
    pub fn answer(&self, id: u64, answer: &Secret) {
        self.send(Up::Answer {
            id,
            text: answer.as_str().to_owned(),
        });
    }
}

fn read(stream: UnixStream, inbox: UnboundedSender<Down>) {
    let mut lines = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        match serde_json::from_str::<Down>(line.trim_end()) {
            Ok(down) => {
                if inbox.unbounded_send(down).is_err() {
                    return;
                }
            }
            Err(e) => tracing::warn!("greeter: a line from the supervisor that isn't one: {e}"),
        }
    }
    let _ = inbox.unbounded_send(Down::Closed);
}
