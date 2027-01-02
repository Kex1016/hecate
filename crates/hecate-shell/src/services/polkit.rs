//! The polkit authentication agent, replacing Quickshell's `PolkitAgent` and
//! `services/PolkitService.qml`.
//!
//! The service registers itself with polkitd for this login session, on a system-bus
//! connection of its own (dropping the service drops the connection, and polkitd forgets the
//! agent). polkitd allows one agent per session: while the QML shell's agent holds it,
//! registration fails, the service says so in its status and tries again with the usual
//! backoff, so it takes over once the QML agent is gone.
//!
//! Each `BeginAuthentication` becomes a [`Request`] (one at a time, the rest wait in a queue).
//! The password exchange is polkit's own helper, as in libpolkit-agent: the socket
//! `/run/polkit/agent-helper.socket` when polkitd offers it, else the setuid
//! `polkit-agent-helper-1` (`/run/wrappers/bin` on NixOS). The helper checks the password with
//! PAM and tells polkitd itself; the agent only relays prompts and answers, and never keeps a
//! password past the write to the helper. A failed try starts the helper again for the same
//! user, as polkit-gnome does.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::CStr;
use std::time::Duration;

use futures::StreamExt;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use zbus::interface;
use zbus::zvariant::{OwnedValue, Value};
use zeroize::Zeroizing;

use super::hub::{Backoff, Io, Service, Status};
use super::login;
use crate::panels::lock::secret::Secret;

pub const PATH: &str = "/org/hecate/PolkitAgent";
const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_IFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const SOCKET: &str = "/run/polkit/agent-helper.socket";
const WRAPPER: &str = "/run/wrappers/bin/polkit-agent-helper-1";

/// Someone who may answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub uid: u32,
    pub name: String,
}

/// What the helper asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// PAM's text, such as "Password: ".
    pub text: String,
    /// False for passwords: draw dots.
    pub echo: bool,
}

/// One authentication, as `PolkitAgent`'s flow.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// Changes with every request, so a dialog can tell a new one from the same.
    pub serial: u64,
    pub action_id: String,
    pub message: String,
    pub icon_name: String,
    pub details: BTreeMap<String, String>,
    /// Never empty. The current user first when listed.
    pub users: Vec<User>,
    /// Index into `users`.
    pub user: usize,
    /// Set while the helper waits for an answer.
    pub prompt: Option<Prompt>,
    /// PAM's last info line (fingerprint readers say "Place your finger" here).
    pub info: Option<String>,
    /// PAM's last error, or a failed try.
    pub error: Option<String>,
    pub failures: u32,
}

impl Request {
    /// `PolkitService.qml`'s `cleanMessage`: no trailing period.
    pub fn clean_message(&self) -> &str {
        self.message.strip_suffix('.').unwrap_or(&self.message)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub request: Option<Request>,
    /// Requests waiting behind it.
    pub queued: usize,
}

pub enum Command {
    /// Answer the prompt.
    Submit(Secret),
    /// Give up on the request (polkit answers the app with "cancelled").
    Cancel,
    /// Authenticate as another of the listed users.
    SelectUser(usize),
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Never log an answer.
            Command::Submit(_) => f.write_str("Submit(..)"),
            Command::Cancel => f.write_str("Cancel"),
            Command::SelectUser(i) => write!(f, "SelectUser({i})"),
        }
    }
}

pub struct Polkit;

impl Service for Polkit {
    const NAME: &'static str = "polkit";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            match serve(&mut io).await {
                Ok(()) => return,
                Err(e) => {
                    tracing::info!("polkit: {e}");
                    io.state.set(State {
                        status: Status::Unavailable(e),
                        ..State::default()
                    });
                }
            }
            while io.commands.try_recv().is_ok() {}
            backoff.wait().await;
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
}

type Done = oneshot::Sender<Result<(), AgentError>>;

/// From the D-Bus interface to the service loop.
enum Incoming {
    Begin(Begin),
    Cancel(String),
}

struct Begin {
    action_id: String,
    message: String,
    icon_name: String,
    details: HashMap<String, String>,
    cookie: String,
    users: Vec<User>,
    done: Done,
}

struct Agent {
    tx: mpsc::UnboundedSender<Incoming>,
}

#[interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    /// Returns once the user authenticated or gave up.
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> Result<(), AgentError> {
        let users = users(&identities);
        if users.is_empty() {
            return Err(AgentError::Failed("no user to authenticate as".into()));
        }
        let (done, result) = oneshot::channel();
        let begin = Begin {
            action_id,
            message,
            icon_name,
            details,
            cookie,
            users,
            done,
        };
        self.tx
            .send(Incoming::Begin(begin))
            .map_err(|_| AgentError::Failed("the agent stopped".into()))?;
        result
            .await
            .unwrap_or_else(|_| Err(AgentError::Failed("the agent stopped".into())))
    }

    async fn cancel_authentication(&self, cookie: String) {
        let _ = self.tx.send(Incoming::Cancel(cookie));
    }
}

/// The request being answered.
struct Active {
    begin: Begin,
    request: Request,
    helper: Option<Helper>,
    /// Helper runs in a row that broke before PAM said anything (no socket, no helper, it
    /// crashed) or failed at once without a question ([`Active::refused_at_once`]): retried with
    /// a growing delay, then the request fails.
    broken: u32,
    /// The helper asked for something in this run.
    asked: bool,
    /// When this run starts.
    since: std::time::Instant,
}

impl Active {
    /// The run that failed never waited for the person: a locked account, a broken PAM stack.
    /// The next one would end the same way. A finger that didn't match takes longer.
    fn refused_at_once(&self) -> bool {
        !self.asked && self.since.elapsed() < AT_ONCE
    }
}

const AT_ONCE: Duration = Duration::from_secs(5);

/// Broken helper runs before a request gives up.
const BROKEN_LIMIT: u32 = 3;

struct Helper {
    serial: u64,
    answers: mpsc::UnboundedSender<Secret>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Drops the helper process (kill_on_drop) or socket with it.
        self.task.abort();
    }
}

/// A line from the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Prompt(Prompt),
    Error(String),
    Info(String),
    Done(bool),
    /// The helper couldn't run or quit without an answer (not a PAM failure).
    Broken(String),
}

async fn serve(io: &mut Io<Polkit>) -> Result<(), String> {
    let (tx, mut incoming) = mpsc::unbounded_channel();
    let conn = zbus::connection::Builder::system()
        .map_err(|e| e.to_string())?
        .serve_at(PATH, Agent { tx })
        .map_err(|e| e.to_string())?
        .build()
        .await
        .map_err(|e| format!("system bus: {e}"))?;
    let session = login::session_id()
        .await
        .map_err(|e| format!("no login session: {e}"))?;
    let subject: (&str, HashMap<&str, Value>) = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session.as_str()))]),
    );
    let locale = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "C".into());
    conn.call_method(
        Some(AUTHORITY),
        AUTHORITY_PATH,
        Some(AUTHORITY_IFACE),
        "RegisterAuthenticationAgent",
        &(subject, locale.as_str(), PATH),
    )
    .await
    .map_err(|e| format!("registering: {e}"))?;
    tracing::info!("polkit: agent registered for session {session}");
    io.state.set(State {
        status: Status::Ready,
        ..State::default()
    });

    let (lines_tx, mut lines) = mpsc::unbounded_channel::<(u64, Line)>();
    let mut queue: VecDeque<Begin> = VecDeque::new();
    let mut active: Option<Active> = None;
    let mut serial = 0u64;
    // polkitd restarting forgets the agent: register again.
    let mut owner = super::dbus::owner_changes(&conn, AUTHORITY)
        .await
        .map_err(|e| e.to_string())?;

    loop {
        if active.is_none()
            && let Some(begin) = queue.pop_front()
        {
            serial += 1;
            let me = unsafe { libc::getuid() };
            let user = begin.users.iter().position(|u| u.uid == me).unwrap_or(0);
            let request = Request {
                serial,
                action_id: begin.action_id.clone(),
                message: begin.message.clone(),
                icon_name: begin.icon_name.clone(),
                details: begin
                    .details
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                users: begin.users.clone(),
                user,
                prompt: None,
                info: None,
                error: None,
                failures: 0,
            };
            let mut a = Active {
                begin,
                request,
                helper: None,
                broken: 0,
                asked: false,
                since: std::time::Instant::now(),
            };
            serial += 1;
            start_helper(&mut a, serial, &lines_tx, Duration::ZERO);
            active = Some(a);
        }
        io.state.modify(|s| {
            s.status = Status::Ready;
            s.request = active.as_ref().map(|a| a.request.clone());
            s.queued = queue.len();
        });

        tokio::select! {
            msg = incoming.recv() => match msg {
                Some(Incoming::Begin(b)) => queue.push_back(b),
                Some(Incoming::Cancel(cookie)) => {
                    if active.as_ref().is_some_and(|a| a.begin.cookie == cookie) {
                        finish(&mut active, Err(AgentError::Cancelled("cancelled by polkit".into())));
                    } else if let Some(i) = queue.iter().position(|b| b.cookie == cookie) {
                        let b = queue.remove(i).expect("found");
                        let _ = b.done.send(Err(AgentError::Cancelled("cancelled by polkit".into())));
                    }
                }
                None => return Ok(()),
            },
            Some((from, line)) = lines.recv() => {
                let Some(a) = active.as_mut() else { continue };
                if a.helper.as_ref().map(|h| h.serial) != Some(from) {
                    continue;
                }
                let line = match line {
                    Line::Done(false) if a.refused_at_once() => {
                        let said = a.request.error.take().or_else(|| a.request.info.clone());
                        Line::Broken(said.unwrap_or_else(|| "Authentication failed".into()))
                    }
                    line => line,
                };
                match line {
                    Line::Prompt(p) => {
                        a.broken = 0;
                        a.asked = true;
                        a.request.prompt = Some(p);
                    }
                    Line::Error(e) => a.request.error = Some(e),
                    Line::Info(i) => a.request.info = Some(i),
                    Line::Done(true) => finish(&mut active, Ok(())),
                    Line::Done(false) => {
                        a.request.failures += 1;
                        a.request.prompt = None;
                        if a.request.error.is_none() {
                            a.request.error = Some("Authentication failed".into());
                        }
                        serial += 1;
                        start_helper(a, serial, &lines_tx, Duration::ZERO);
                    }
                    Line::Broken(e) => {
                        a.broken += 1;
                        if a.broken >= BROKEN_LIMIT {
                            tracing::warn!("polkit: giving up on {}: the helper ended {BROKEN_LIMIT} times before it asked anything: {e}", a.request.action_id);
                            finish(&mut active, Err(AgentError::Failed(format!("the polkit helper ended before it asked anything: {e}"))));
                            continue;
                        }
                        a.request.prompt = None;
                        a.request.error = Some(e);
                        serial += 1;
                        // 1 s, then 2 s.
                        start_helper(a, serial, &lines_tx, Duration::from_secs(1 << (a.broken - 1)));
                    }
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let Some(a) = active.as_mut() else { continue };
                match command {
                    Command::Submit(answer) => {
                        if a.request.prompt.take().is_some()
                            && let Some(h) = &a.helper
                        {
                            a.request.error = None;
                            let _ = h.answers.send(answer);
                        }
                    }
                    Command::Cancel => {
                        finish(&mut active, Err(AgentError::Cancelled("cancelled by the user".into())));
                    }
                    Command::SelectUser(i) if i < a.request.users.len() && i != a.request.user => {
                        a.request.user = i;
                        a.request.prompt = None;
                        a.request.error = None;
                        a.request.info = None;
                        a.broken = 0;
                        serial += 1;
                        start_helper(a, serial, &lines_tx, Duration::ZERO);
                    }
                    Command::SelectUser(_) => {}
                }
            }
            Some(false) = owner.next() => {
                return Err("polkitd went away".into());
            }
        }
    }
}

fn finish(active: &mut Option<Active>, result: Result<(), AgentError>) {
    if let Some(a) = active.take() {
        drop(a.helper);
        let _ = a.begin.done.send(result);
    }
}

fn start_helper(a: &mut Active, serial: u64, lines: &mpsc::UnboundedSender<(u64, Line)>, delay: Duration) {
    a.helper = None;
    a.asked = false;
    a.since = std::time::Instant::now() + delay;
    let user = a.request.users[a.request.user].name.clone();
    let cookie = a.begin.cookie.clone();
    let (answers, rx) = mpsc::unbounded_channel();
    let lines = lines.clone();
    let task = tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let result = converse(&user, &cookie, serial, &lines, rx).await;
        if let Err(e) = result {
            tracing::warn!("polkit: helper: {e}");
            let _ = lines.send((serial, Line::Broken(e)));
        }
    });
    a.helper = Some(Helper {
        serial,
        answers,
        task,
    });
}

/// One run of the helper, until it says SUCCESS or FAILURE.
async fn converse(
    user: &str,
    cookie: &str,
    serial: u64,
    lines: &mpsc::UnboundedSender<(u64, Line)>,
    mut answers: mpsc::UnboundedReceiver<Secret>,
) -> Result<(), String> {
    let (read, mut write, _child): (
        Box<dyn AsyncRead + Send + Unpin>,
        Box<dyn AsyncWrite + Send + Unpin>,
        Option<tokio::process::Child>,
    ) = match helper_program() {
        None => {
            let stream = tokio::net::UnixStream::connect(SOCKET)
                .await
                .map_err(|e| format!("{SOCKET}: {e}"))?;
            let (r, mut w) = stream.into_split();
            w.write_all(format!("{user}\n").as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            (Box::new(r), Box::new(w), None)
        }
        Some(program) => {
            let mut child = tokio::process::Command::new(&program)
                .arg(user)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("{program}: {e}"))?;
            let r = child.stdout.take().ok_or("no stdout")?;
            let w = child.stdin.take().ok_or("no stdin")?;
            (Box::new(r), Box::new(w), Some(child))
        }
    };
    write
        .write_all(format!("{cookie}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(read).lines();
    loop {
        tokio::select! {
            line = reader.next_line() => {
                let line = line.map_err(|e| e.to_string())?.ok_or("the helper quit")?;
                let Some(parsed) = parse(&line) else { continue };
                let done = matches!(parsed, Line::Done(_));
                let _ = lines.send((serial, parsed));
                if done {
                    return Ok(());
                }
            }
            Some(answer) = answers.recv() => {
                // One write, from a buffer that never grows: the helper reads a line.
                let mut line = Zeroizing::new(Vec::with_capacity(answer.as_bytes().len() + 1));
                line.extend_from_slice(answer.as_bytes());
                line.push(b'\n');
                drop(answer);
                write.write_all(&line).await.map_err(|e| e.to_string())?;
                drop(line);
                write.flush().await.map_err(|e| e.to_string())?;
            }
        }
    }
}

/// `None` = the socket. `HECATE_SHELL_POLKIT_HELPER` names a helper to use instead (tests).
fn helper_program() -> Option<String> {
    if let Ok(p) = std::env::var("HECATE_SHELL_POLKIT_HELPER") {
        return Some(p);
    }
    if std::path::Path::new(SOCKET).exists() {
        return None;
    }
    if std::path::Path::new(WRAPPER).exists() {
        return Some(WRAPPER.into());
    }
    Some("polkit-agent-helper-1".into())
}

fn parse(line: &str) -> Option<Line> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = unescape(rest);
    Some(match word {
        "PAM_PROMPT_ECHO_OFF" => Line::Prompt(Prompt {
            text: rest,
            echo: false,
        }),
        "PAM_PROMPT_ECHO_ON" => Line::Prompt(Prompt {
            text: rest,
            echo: true,
        }),
        "PAM_ERROR_MSG" => Line::Error(rest),
        "PAM_TEXT_INFO" => Line::Info(rest),
        "SUCCESS" => Line::Done(true),
        "FAILURE" => Line::Done(false),
        _ => return None,
    })
}

/// GLib's `g_strcompress`, which undoes the helper's `g_strescape`.
fn unescape(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 == b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'0'..=b'7' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + u32::from(b[i] - b'0');
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
                continue;
            }
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// polkit's identities as users: `unix-user` as is, `unix-group` as its members. The current
/// user first.
fn users(identities: &[(String, HashMap<String, OwnedValue>)]) -> Vec<User> {
    let mut out: Vec<User> = vec![];
    let mut add = |u: User| {
        if !out.iter().any(|o| o.uid == u.uid) {
            out.push(u);
        }
    };
    for (kind, props) in identities {
        match kind.as_str() {
            "unix-user" => {
                if let Some(uid) = props.get("uid").and_then(|v| u32::try_from(v).ok())
                    && let Some(name) = user_name(uid)
                {
                    add(User { uid, name });
                }
            }
            "unix-group" => {
                if let Some(gid) = props.get("gid").and_then(|v| u32::try_from(v).ok()) {
                    for name in group_members(gid) {
                        if let Some(uid) = user_id(&name) {
                            add(User { uid, name });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let me = unsafe { libc::getuid() };
    if let Some(i) = out.iter().position(|u| u.uid == me) {
        let u = out.remove(i);
        out.insert(0, u);
    }
    out
}

/// The account name of `uid`, from the user database.
pub fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0u8; 16 * 1024];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    // SAFETY: buffers sized as given; the result points into `pwd`/`buf`, read before they drop.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn user_id(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    // SAFETY: as in `user_name`.
    let rc = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            &mut pwd,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };
    (rc == 0 && !result.is_null()).then_some(pwd.pw_uid)
}

fn group_members(gid: u32) -> Vec<String> {
    let mut buf = vec![0u8; 16384];
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    // SAFETY: as in `user_name`; `gr_mem` is a NULL-terminated array inside `buf`.
    let rc = unsafe { libc::getgrgid_r(gid, &mut grp, buf.as_mut_ptr().cast(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() {
        return vec![];
    }
    let mut out = vec![];
    let mut p = grp.gr_mem;
    unsafe {
        while !p.is_null() && !(*p).is_null() {
            out.push(CStr::from_ptr(*p).to_string_lossy().into_owned());
            p = p.add(1);
        }
    }
    out
}

#[cfg(test)]
mod tests;
