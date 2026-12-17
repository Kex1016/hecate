//! Tailscale, for Ley's VPN page and the quick panel's VPN list: up and down, the account and
//! tailnet, the exit node (and "allow LAN access"), every machine with its Tailscale IPs and
//! MagicDNS name, and the login link when it needs one.
//!
//! It talks to tailscaled's **LocalAPI**, plain HTTP on its unix socket, as the `tailscale`
//! CLI does: `GET /localapi/v0/status` and `/prefs`, `PATCH /prefs` with masked prefs,
//! `POST /login-interactive`, and `GET /watch-ipn-bus` as a stream of state changes (without
//! the netmap, so peers' online state is polled every [`POLL`]). Reading works for every
//! user; changing anything needs the user to be tailscaled's operator (`--operator`, which
//! cakeos sets, task T2), else the state says so in [`State::can_change`].
//!
//! No `tailscale` binary and no HTTP library: [`http`] is the little HTTP/1.1 client it
//! needs (`Connection: close`, chunked bodies).

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value as Json;
use tokio::sync::mpsc;

use super::super::hub::{Backoff, Io, Service, Status};

/// Where NixOS's tailscaled listens.
pub const SOCKET: &str = "/run/tailscale/tailscaled.sock";
/// How often peers are read again (their online state isn't in the watched stream).
pub const POLL: Duration = Duration::from_secs(15);
/// `NotifyInitialState | NotifyInitialPrefs | NotifyNoPrivateKeys`.
const WATCH_MASK: u32 = 2 | 4 | 16;

static TEST_SOCKET: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
pub fn set_test_socket(path: PathBuf) {
    let _ = TEST_SOCKET.set(path);
}

/// `$HECATE_SHELL_TAILSCALE_SOCKET`, else [`SOCKET`].
pub fn socket() -> PathBuf {
    if let Some(p) = TEST_SOCKET.get() {
        return p.clone();
    }
    std::env::var_os("HECATE_SHELL_TAILSCALE_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| SOCKET.into())
}

/// tailscaled's backend state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    NoState,
    NeedsLogin,
    NeedsMachineAuth,
    Stopped,
    Starting,
    Running,
    InUseOtherUser,
    Other(String),
}

impl Backend {
    fn from(s: &str) -> Backend {
        match s {
            "NoState" | "" => Backend::NoState,
            "NeedsLogin" => Backend::NeedsLogin,
            "NeedsMachineAuth" => Backend::NeedsMachineAuth,
            "Stopped" => Backend::Stopped,
            "Starting" => Backend::Starting,
            "Running" => Backend::Running,
            "InUseOtherUser" => Backend::InUseOtherUser,
            s => Backend::Other(s.to_owned()),
        }
    }

    /// The `ipn.State` number in the watched stream.
    fn from_number(n: i64) -> Backend {
        match n {
            1 => Backend::InUseOtherUser,
            2 => Backend::NeedsLogin,
            3 => Backend::NeedsMachineAuth,
            4 => Backend::Stopped,
            5 => Backend::Starting,
            6 => Backend::Running,
            _ => Backend::NoState,
        }
    }
}

/// A machine on the tailnet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Peer {
    /// tailscaled's stable node id (what the exit node is set by).
    pub id: String,
    pub name: String,
    /// The MagicDNS name, without the trailing dot.
    pub dns_name: String,
    pub ips: Vec<String>,
    pub os: String,
    pub online: bool,
    /// Offers itself as an exit node.
    pub exit_node_option: bool,
    /// Is the exit node in use.
    pub exit_node: bool,
    /// RFC 3339; empty while online or unknown.
    pub last_seen: String,
    /// The owner's login, when it isn't the user's.
    pub owner: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub backend: Backend,
    /// The "up" switch (`WantRunning`).
    pub want_running: bool,
    /// Open this to sign in (while it needs a login and one was started).
    pub auth_url: Option<String>,
    pub tailnet: String,
    pub magic_dns_suffix: String,
    /// The signed-in account's login.
    pub account: String,
    pub me: Option<Peer>,
    /// Online first, then by name.
    pub peers: Vec<Peer>,
    /// The exit node's id, if one is set.
    pub exit_node: Option<String>,
    pub allow_lan: bool,
    /// The operator tailscaled allows to change settings (empty: root only).
    pub operator: String,
    /// This user may change settings (is root or the operator).
    pub can_change: bool,
    /// When this machine's key runs out (RFC 3339), if it does.
    pub key_expiry: Option<String>,
    /// A change is running.
    pub busy: bool,
    /// The last failure, for a toast.
    pub error: Option<String>,
}

impl State {
    pub fn connected(&self) -> bool {
        self.backend == Backend::Running
    }

    pub fn exit_node_peer(&self) -> Option<&Peer> {
        let id = self.exit_node.as_ref()?;
        self.peers.iter().find(|p| &p.id == id)
    }

    /// Peers that offer to be an exit node.
    pub fn exit_nodes(&self) -> impl Iterator<Item = &Peer> {
        self.peers.iter().filter(|p| p.exit_node_option)
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    SetRunning(bool),
    ToggleRunning,
    /// An exit node by peer id, or none.
    SetExitNode(Option<String>),
    SetAllowLan(bool),
    /// Start an interactive login; the link arrives in [`State::auth_url`].
    Login,
    Refresh,
}

pub struct Tailscale;

impl Service for Tailscale {
    const NAME: &'static str = "tailscale";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = serve(&mut io).await {
                tracing::debug!("tailscale: {e}");
                io.state.modify(|s| {
                    *s = State {
                        status: Status::Unavailable(e),
                        ..State::default()
                    }
                });
            }
            while io.commands.try_recv().is_ok() {}
            backoff.wait().await;
        }
    }
}

fn user() -> String {
    std::env::var("USER").unwrap_or_default()
}

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).unwrap_or_default().to_owned()
}

fn b(v: &Json, k: &str) -> bool {
    v.get(k).and_then(Json::as_bool).unwrap_or(false)
}

fn peer(v: &Json, users: &Json, me_user: Option<i64>) -> Peer {
    let owner_id = v.get("UserID").and_then(Json::as_i64);
    let owner = match owner_id {
        Some(id) if Some(id) != me_user => users
            .get(id.to_string())
            .map(|u| s(u, "LoginName"))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let online = b(v, "Online");
    let last_seen = s(v, "LastSeen");
    Peer {
        id: s(v, "ID"),
        name: s(v, "HostName"),
        dns_name: s(v, "DNSName").trim_end_matches('.').to_owned(),
        ips: v
            .get("TailscaleIPs")
            .and_then(Json::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        os: s(v, "OS"),
        online,
        exit_node_option: b(v, "ExitNodeOption"),
        exit_node: b(v, "ExitNode"),
        // Go's zero time means never.
        last_seen: if online || last_seen.starts_with("0001-") {
            String::new()
        } else {
            last_seen
        },
        owner,
    }
}

/// `/status` and `/prefs` into the state (everything but `status`, `busy`, `error`).
pub fn read(status: &Json, prefs: &Json, me: &str, into: &mut State) {
    into.backend = Backend::from(&s(status, "BackendState"));
    let auth = s(status, "AuthURL");
    into.auth_url = if auth.is_empty() || into.backend == Backend::Running {
        None
    } else {
        Some(auth)
    };
    let tailnet = status.get("CurrentTailnet").cloned().unwrap_or(Json::Null);
    into.tailnet = s(&tailnet, "Name");
    into.magic_dns_suffix = s(&tailnet, "MagicDNSSuffix");
    let users = status.get("User").cloned().unwrap_or(Json::Null);
    let me_node = status.get("Self");
    let me_user = me_node.and_then(|n| n.get("UserID")).and_then(Json::as_i64);
    into.account = me_user
        .and_then(|id| users.get(id.to_string()))
        .map(|u| s(u, "LoginName"))
        .unwrap_or_default();
    into.me = me_node.filter(|n| !n.is_null()).map(|n| peer(n, &users, me_user));
    into.key_expiry = me_node
        .map(|n| s(n, "KeyExpiry"))
        .filter(|k| !k.is_empty() && !k.starts_with("0001-"));
    let mut peers: Vec<Peer> = status
        .get("Peer")
        .and_then(Json::as_object)
        .map(|m| m.values().map(|v| peer(v, &users, me_user)).collect())
        .unwrap_or_default();
    peers.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    into.peers = peers;
    into.want_running = b(prefs, "WantRunning");
    let exit = s(prefs, "ExitNodeID");
    into.exit_node = (!exit.is_empty()).then_some(exit);
    into.allow_lan = b(prefs, "ExitNodeAllowLANAccess");
    into.operator = s(prefs, "OperatorUser");
    // SAFETY: getuid can't fail.
    let root = unsafe { libc::getuid() } == 0;
    into.can_change = root || (!into.operator.is_empty() && into.operator == me);
}

/// The masked-prefs body of a change.
pub fn patch(command: &Command) -> Option<Json> {
    use serde_json::json;
    Some(match command {
        Command::SetRunning(on) => json!({ "WantRunning": on, "WantRunningSet": true }),
        Command::SetExitNode(id) => json!({
            "ExitNodeID": id.clone().unwrap_or_default(),
            "ExitNodeIDSet": true,
            "ExitNodeIP": "",
            "ExitNodeIPSet": true,
        }),
        Command::SetAllowLan(on) => {
            json!({ "ExitNodeAllowLANAccess": on, "ExitNodeAllowLANAccessSet": true })
        }
        _ => return None,
    })
}

async fn refresh(io: &Io<Tailscale>, sock: &std::path::Path) -> Result<(), String> {
    let status = http::json(sock, "GET", "/localapi/v0/status", None).await?;
    let prefs = http::json(sock, "GET", "/localapi/v0/prefs", None).await?;
    let me = user();
    io.state.modify(|st| {
        st.status = Status::Ready;
        read(&status, &prefs, &me, st);
    });
    Ok(())
}

fn refused(e: String, s: &State) -> String {
    if e.starts_with("403") && !s.can_change {
        "Only Tailscale's operator can change it: set your user as the operator \
         (tailscale set --operator=$USER)"
            .into()
    } else {
        e
    }
}

async fn serve(io: &mut Io<Tailscale>) -> Result<(), String> {
    let sock = socket();
    if !sock.exists() {
        return Err("tailscaled is not running".into());
    }
    refresh(io, &sock).await?;
    let (tx, mut notes) = mpsc::unbounded_channel::<Json>();
    let watcher = {
        let sock = sock.clone();
        tokio::spawn(async move {
            let path = format!("/localapi/v0/watch-ipn-bus?mask={WATCH_MASK}");
            if let Err(e) = http::stream(&sock, &path, |line| tx.send(line).is_ok()).await {
                tracing::debug!("tailscale: watch: {e}");
            }
        })
    };
    struct Abort(tokio::task::JoinHandle<()>);
    impl Drop for Abort {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _watcher = Abort(watcher);
    let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + POLL, POLL);
    let mut again: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { return Err("tailscaled went away".into()) };
                io.state.modify(|st| {
                    if let Some(n) = note.get("State").and_then(Json::as_i64) {
                        st.backend = Backend::from_number(n);
                    }
                    if let Some(url) = note.get("BrowseToURL").and_then(Json::as_str) {
                        st.auth_url = Some(url.to_owned());
                    }
                    // As in `read`: no login link while running. A login's note can arrive
                    // after the status that already says Running.
                    if st.backend == Backend::Running {
                        st.auth_url = None;
                    }
                    if let Some(e) = note.get("ErrMessage").and_then(Json::as_str) {
                        st.error = Some(e.to_owned());
                    }
                });
                // A burst of notes reads the status once.
                again.get_or_insert(tokio::time::Instant::now() + Duration::from_millis(150));
            }
            () = async {
                match again {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                again = None;
                refresh(io, &sock).await?;
            }
            _ = poll.tick() => refresh(io, &sock).await?,
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let command = match command {
                    Command::ToggleRunning => Command::SetRunning(!io.state.get().want_running),
                    c => c,
                };
                if matches!(command, Command::Refresh) {
                    refresh(io, &sock).await?;
                    continue;
                }
                io.state.modify(|st| {
                    st.busy = true;
                    st.error = None;
                });
                let r = match patch(&command) {
                    Some(body) => http::json(&sock, "PATCH", "/localapi/v0/prefs", Some(&body.to_string())).await.map(|_| ()),
                    None => http::request(&sock, "POST", "/localapi/v0/login-interactive", None).await.and_then(|(code, body)| {
                        if (200..300).contains(&code) { Ok(()) } else { Err(http::error(code, &body)) }
                    }),
                };
                io.state.modify(|st| {
                    st.busy = false;
                    if let Err(e) = r {
                        tracing::debug!("tailscale: {command:?}: {e}");
                        st.error = Some(refused(e, st));
                    }
                });
                refresh(io, &sock).await?;
            }
        }
    }
}

/// Just enough HTTP/1.1 over a unix socket for the LocalAPI.
pub mod http {
    use std::path::Path;

    use serde_json::Value as Json;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    /// The Host tailscaled wants (it refuses others, and any Origin or Referer).
    pub const HOST: &str = "local-tailscaled.sock";
    /// Bodies bigger than this are refused (a big tailnet's status is a few hundred KiB).
    const MAX_BODY: usize = 16 << 20;

    async fn send(
        sock: &Path,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<BufReader<UnixStream>, String> {
        let mut s = UnixStream::connect(sock)
            .await
            .map_err(|e| format!("{}: {e}", sock.display()))?;
        let body = body.unwrap_or("");
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {HOST}\r\nUser-Agent: hecate-shell\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).await.map_err(|e| e.to_string())?;
        s.write_all(body.as_bytes()).await.map_err(|e| e.to_string())?;
        Ok(BufReader::new(s))
    }

    /// The status code and whether the body is chunked, else its length.
    async fn head(r: &mut BufReader<UnixStream>) -> Result<(u16, bool, Option<usize>), String> {
        let mut line = String::new();
        r.read_line(&mut line).await.map_err(|e| e.to_string())?;
        let code = line
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("not HTTP: {}", line.trim()))?;
        let (mut chunked, mut length) = (false, None);
        loop {
            line.clear();
            if r.read_line(&mut line).await.map_err(|e| e.to_string())? == 0 {
                return Err("the reply ended in its headers".into());
            }
            let l = line.trim_end();
            if l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "transfer-encoding" => chunked = v.trim().eq_ignore_ascii_case("chunked"),
                    "content-length" => length = v.trim().parse().ok(),
                    _ => {}
                }
            }
        }
        Ok((code, chunked, length))
    }

    /// One chunk of a chunked body; `None` at the end.
    async fn chunk(r: &mut BufReader<UnixStream>) -> Result<Option<Vec<u8>>, String> {
        let mut line = String::new();
        if r.read_line(&mut line).await.map_err(|e| e.to_string())? == 0 {
            return Ok(None);
        }
        let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)
            .map_err(|_| format!("bad chunk size {:?}", line.trim()))?;
        if size > MAX_BODY {
            return Err("chunk too big".into());
        }
        if size == 0 {
            return Ok(None);
        }
        let mut buf = vec![0; size + 2];
        r.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
        buf.truncate(size);
        Ok(Some(buf))
    }

    /// One request: the status code and the body.
    pub async fn request(
        sock: &Path,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<(u16, Vec<u8>), String> {
        let mut r = send(sock, method, path, body).await?;
        let (code, chunked, length) = head(&mut r).await?;
        let mut out = Vec::new();
        if chunked {
            while let Some(c) = chunk(&mut r).await? {
                out.extend_from_slice(&c);
                if out.len() > MAX_BODY {
                    return Err("reply too big".into());
                }
            }
        } else if let Some(n) = length {
            if n > MAX_BODY {
                return Err("reply too big".into());
            }
            out.resize(n, 0);
            r.read_exact(&mut out).await.map_err(|e| e.to_string())?;
        } else {
            (&mut r)
                .take(MAX_BODY as u64)
                .read_to_end(&mut out)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok((code, out))
    }

    pub fn error(code: u16, body: &[u8]) -> String {
        format!("{code}: {}", String::from_utf8_lossy(body).trim())
    }

    /// A request whose 2xx reply is JSON.
    pub async fn json(sock: &Path, method: &str, path: &str, body: Option<&str>) -> Result<Json, String> {
        let (code, body) = request(sock, method, path, body).await?;
        if !(200..300).contains(&code) {
            return Err(error(code, &body));
        }
        serde_json::from_slice(&body).map_err(|e| format!("{path}: {e}"))
    }

    /// A streamed reply, one JSON value per line, until the stream ends or `f` says stop.
    pub async fn stream(sock: &Path, path: &str, mut f: impl FnMut(Json) -> bool) -> Result<(), String> {
        let mut r = send(sock, "GET", path, None).await?;
        let (code, chunked, _) = head(&mut r).await?;
        if code != 200 {
            return Err(format!("{code}"));
        }
        let mut pending: Vec<u8> = vec![];
        loop {
            let data = if chunked {
                chunk(&mut r).await?
            } else {
                let mut buf = vec![0; 8192];
                let n = r.read(&mut buf).await.map_err(|e| e.to_string())?;
                (n > 0).then(|| {
                    buf.truncate(n);
                    buf
                })
            };
            let Some(data) = data else { return Ok(()) };
            pending.extend_from_slice(&data);
            while let Some(i) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=i).collect();
                if let Ok(v) = serde_json::from_slice::<Json>(&line)
                    && !f(v)
                {
                    return Ok(());
                }
            }
            if pending.len() > MAX_BODY {
                return Err("line too long".into());
            }
        }
    }
}

#[cfg(test)]
mod tests;
