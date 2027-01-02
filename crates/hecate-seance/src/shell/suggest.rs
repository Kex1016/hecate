//! The suggestions' end at the shell: what nushell is told to run so that it says its line, and the socket it
//! says it on.
//!
//! Every tab has a folder of its own in the runtime folder, which only the user can enter, with the socket and
//! the script in it. Being in there is not enough: any program of the user could be. [`Socket::serve`] answers
//! only the process that Seance started as this tab's shell, which the kernel vouches for, and only as long as
//! that is still the program it was (`exec` keeps the process).
//!
//! What comes in is what somebody types. It is kept in memory and never written to a log, not even where it
//! can't be read.

use std::fs::{DirBuilder, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use hecate_seance::suggest::{Listener, Look, Reply, wire};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::Shutdown;
use rustix::process::{Pid, PidfdFlags, pidfd_open};

/// What goes into the folder. The first runs, and brings in one of the others.
const SCRIPTS: [(&str, &str); 3] = [
    ("suggest.nu", include_str!("suggest/suggest.nu")),
    ("since-117.nu", include_str!("suggest/since-117.nu")),
    ("before-117.nu", include_str!("suggest/before-117.nu")),
];
/// The name the script knows.
const SOCKET: &str = "socket";

/// How long one request may take to come in. nushell sends it in one go.
const PATIENCE: Duration = Duration::from_millis(250);
/// Bytes of a request before its body. nushell needs 200.
const MOST_HEAD: usize = 4 << 10;
/// A line can come this late. What looks older was sent after somebody set the clock back.
const LATE: i64 = 5_000_000_000;

/// A tab's folder. It goes with this.
#[derive(Debug)]
struct Folder(PathBuf);

impl Folder {
    fn new(runtime: &Path) -> io::Result<Folder> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let all = runtime.join("hecate-seance");
        match DirBuilder::new().mode(0o700).create(&all) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        // The shell runs what stands in here. If somebody else could write to it, they could put a folder of
        // theirs in the place of this one.
        let ours = |m: &Metadata| {
            m.is_dir() && m.uid() == rustix::process::geteuid().as_raw() && m.mode() & 0o077 == 0
        };
        if !ours(&std::fs::symlink_metadata(&all)?) {
            return Err(io::Error::other(format!("{} is open to others", all.display())));
        }
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let folder = all.join(format!("shell-{}-{number}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&folder) {
                Ok(()) => return Ok(Folder(folder)),
                // left behind by a Seance that had the same number and was killed
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("{}: {e}", self.0.display());
        }
    }
}

/// The socket of a tab whose shell isn't started yet. What the shell says before [`Socket::serve`] waits in
/// line.
#[derive(Debug)]
pub struct Socket {
    listener: UnixListener,
    folder: Folder,
}

impl Socket {
    /// Fails without a runtime folder. Then the shell is started without suggestions.
    pub fn open() -> io::Result<Socket> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|r| Path::new(r).is_absolute());
        Socket::open_in(Path::new(
            &runtime.ok_or_else(|| io::Error::other("no XDG_RUNTIME_DIR"))?,
        ))
    }

    fn open_in(runtime: &Path) -> io::Result<Socket> {
        let folder = Folder::new(runtime)?;
        for (name, text) in SCRIPTS {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(folder.0.join(name))?
                .write_all(text.as_bytes())?;
        }
        let listener = UnixListener::bind(folder.0.join(SOCKET))?;
        let socket = Socket { listener, folder };
        // better now than as an error in the shell
        socket.script()?;
        Ok(socket)
    }

    /// What nushell has to run. Before 0.115 it has nothing to complete a line with, so there it reads
    /// nothing and stays as it is.
    pub fn script(&self) -> io::Result<String> {
        let path = self.folder.0.join(SCRIPTS[0].0);
        let path = path
            .to_str()
            .filter(|p| !p.chars().any(char::is_control))
            .ok_or_else(|| io::Error::other("the runtime folder's name can't be written in a script"))?;
        let path = path.replace('\\', "\\\\").replace('"', "\\\"");
        Ok(format!(
            "source (if (version).major > 0 or (version).minor >= 115 {{ \"{path}\" }} else {{ null }})\n"
        ))
    }

    /// Answers the process `shell`, which has to be a child of this one that wasn't waited for yet, and
    /// nobody else. It ends with what this returns.
    pub fn serve(self, shell: u32, hears: Arc<dyn Listener>) -> io::Result<Serving> {
        let pid = i32::try_from(shell).ok().and_then(Pid::from_raw);
        let pid = pid.ok_or_else(|| io::Error::other("no such process"))?;
        let Socket { listener, folder } = self;
        let listener = Arc::new(listener);
        let over = Arc::new(AtomicBool::new(false));
        let serving = Serving {
            over: over.clone(),
            listener: Arc::downgrade(&listener),
            _folder: folder,
        };
        let mut shell = Shell {
            pid,
            alive: pidfd_open(pid, PidfdFlags::empty())?,
            program: None,
        };
        std::thread::Builder::new()
            .name("seance-shell".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                // one after the other, in order
                let mut order = Order::default();
                while let Ok((stream, _)) = listener.accept() {
                    if over.load(Ordering::Acquire) {
                        break;
                    }
                    if shell.is(&stream) {
                        answer(stream, &*hears, &mut order, &over);
                    } else {
                        tracing::warn!("somebody other than the shell came to its socket");
                    }
                }
            })?;
        Ok(serving)
    }
}

/// Hears a tab's shell until it is dropped.
#[derive(Debug)]
pub struct Serving {
    over: Arc<AtomicBool>,
    /// The thread's: if that should ever end, the shell finds a closed socket and doesn't wait for one
    /// that nobody answers.
    listener: Weak<UnixListener>,
    _folder: Folder,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
        if let Some(listener) = self.listener.upgrade() {
            // wakes the thread
            let _ = rustix::net::shutdown(listener.as_fd(), Shutdown::Both);
        }
    }
}

/// Who may speak.
struct Shell {
    pid: Pid,
    /// Readable once it has ended. Until then no other process can have its number.
    alive: OwnedFd,
    /// The file of its program, from the first time it spoke.
    program: Option<(u64, u64)>,
}

impl Shell {
    fn is(&mut self, stream: &UnixStream) -> bool {
        let Ok(peer) = rustix::net::sockopt::socket_peercred(stream) else {
            return false;
        };
        peer.pid == self.pid && self.is_alive() && self.is_itself()
    }

    fn is_alive(&self) -> bool {
        let mut ended = [PollFd::new(&self.alive, PollFlags::IN)];
        matches!(poll(&mut ended, Some(&Timespec::default())), Ok(0))
    }

    /// `exec` puts another program into the same process.
    fn is_itself(&mut self) -> bool {
        let program = std::fs::metadata(format!("/proc/{}/exe", self.pid.as_raw_nonzero()));
        let Ok(program) = program.map(|m| (m.dev(), m.ino())) else {
            return false;
        };
        *self.program.get_or_insert(program) == program
    }
}

/// When the newest line was told, in nanoseconds by the shell's clock.
///
/// nushell sends each request in a thread of its own, also one that it stopped waiting for. On a busy machine such
/// a line arrives after a newer one, and Seance would take it for what stands in the shell.
#[derive(Default)]
struct Order(Option<i64>);

impl Order {
    /// Whether what was told at `when` is the newest.
    fn is_next(&mut self, when: Option<i64>) -> bool {
        let Some(when) = when else { return true };
        let old = self.0.is_some_and(|newest| {
            let late = newest.saturating_sub(when);
            late > 0 && late < LATE
        });
        if !old {
            self.0 = Some(when);
        }
        !old
    }
}

/// Why a request isn't heard.
#[derive(Debug)]
enum Refused {
    /// It broke off or took too long.
    Broken(io::Error),
    /// It isn't HTTP as nushell speaks it.
    Http,
    Wire(wire::Wrong),
}

impl From<io::Error> for Refused {
    fn from(e: io::Error) -> Refused {
        Refused::Broken(e)
    }
}

impl From<wire::Wrong> for Refused {
    fn from(e: wire::Wrong) -> Refused {
        Refused::Wire(e)
    }
}

/// Never with a word of what was sent: what serde says about wrong JSON quotes it.
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Broken(e) => write!(f, "{}", e.kind()),
            Refused::Http => f.write_str("not a request"),
            Refused::Wire(wire::Wrong::Json(e)) => write!(f, "wrong JSON ({:?})", e.classify()),
            Refused::Wire(e) => write!(f, "{e}"),
        }
    }
}

/// Hears one request and answers it.
fn answer(mut stream: UnixStream, hears: &dyn Listener, order: &mut Order, over: &AtomicBool) {
    let said = request(&mut stream).and_then(|request| {
        let said = wire::read(&request.path, &request.body)?;
        Ok((said, order.is_next(request.when)))
    });
    if over.load(Ordering::Acquire) {
        return;
    }
    let (status, body) = match said {
        Ok((wire::Said::Told(told), true)) => ("200 OK", wire::write(&hears.told(told))),
        Ok((wire::Said::Told(_), false)) => {
            let nothing = Reply {
                number: 0,
                rest: None,
                look: Look::No,
            };
            ("200 OK", wire::write(&nothing))
        }
        Ok((said, _)) => {
            match said {
                wire::Said::Hello(hello) => hears.hello(hello),
                wire::Said::List(list) => hears.list(list),
                wire::Said::Ran(line) => hears.ran(line),
                wire::Said::Told(_) => unreachable!("answered above"),
            }
            ("204 No Content", vec![])
        }
        Err(e) => {
            // One that was stopped in the middle is a lookup that a newer line made useless.
            tracing::debug!("the shell was not understood: {e}");
            ("400 Bad Request", vec![])
        }
    };
    let mut answer = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    if !status.starts_with("204") {
        answer += &format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    answer += "\r\n";
    let mut answer = answer.into_bytes();
    answer.extend_from_slice(&body);
    // Whoever gave up waiting doesn't want to know.
    let _ = stream.set_write_timeout(Some(PATIENCE));
    let _ = stream.write_all(&answer);
}

struct Request {
    path: String,
    /// When the shell made it: what stands behind a `?` in the path.
    when: Option<i64>,
    body: Vec<u8>,
}

fn request(stream: &mut UnixStream) -> Result<Request, Refused> {
    let until = Instant::now() + PATIENCE;
    let mut got = vec![];
    let ((path, when), length, head) = loop {
        more(stream, &mut got, MOST_HEAD, until)?;
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&got) {
            Ok(httparse::Status::Complete(head)) => {
                let path = request.path.unwrap_or_default();
                let (path, when) = match path.split_once('?') {
                    Some((path, when)) => (path, Some(when.parse().map_err(|_| Refused::Http)?)),
                    None => (path, None),
                };
                let length = length(&request).ok_or(Refused::Http)?;
                break ((path.to_owned(), when), length, head);
            }
            Ok(httparse::Status::Partial) if got.len() < MOST_HEAD => {}
            _ => return Err(Refused::Http),
        }
    };
    let most = wire::most(&path)?;
    if length > most {
        return Err(wire::Wrong::Long(most).into());
    }
    got.drain(..head);
    while got.len() < length {
        more(stream, &mut got, length, until)?;
    }
    got.truncate(length);
    Ok(Request {
        path,
        when,
        body: got,
    })
}

/// How long the body of a request is that nushell could have sent.
fn length(request: &httparse::Request<'_, '_>) -> Option<usize> {
    if request.method != Some("POST") {
        return None;
    }
    let mut lengths = request
        .headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("content-length"));
    let length = std::str::from_utf8(lengths.next()?.value).ok()?.parse().ok()?;
    lengths.next().is_none().then_some(length)
}

/// Waits for more, until there are at most `most` bytes.
fn more(stream: &mut UnixStream, got: &mut Vec<u8>, most: usize, until: Instant) -> io::Result<()> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    stream.set_read_timeout(Some(left))?;
    let mut some = [0; 16 << 10];
    let room = some.len().min(most.saturating_sub(got.len()));
    match stream.read(&mut some[..room]) {
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(n) => {
            got.extend_from_slice(&some[..n]);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests;
