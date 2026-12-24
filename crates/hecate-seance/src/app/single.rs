//! One process for all windows, so that a new one opens at once and costs little.
//!
//! What is run (`hecate-seance btop`) is a small program that hands its arguments, its folder and its
//! environment to the process that has the windows, over a socket only the user can reach, and starts
//! that process where there is none. It stays until its tab is closed and ends with the command's
//! status, so a script that waits for a terminal can go on doing so.
//!
//! The socket is named after the program's file and the display: a new version of Seance opens its
//! windows in a process of its own beside the old one, and so does a second session.
//!
//! What can be asked for is a new window and nothing else. No message reaches into one that is open.

use std::ffi::{OsStr, OsString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use haiiro_iced::iced::futures::Stream;
use haiiro_iced::iced::futures::channel::mpsc;

/// The only argument of the process that has the windows. The socket is its standard input.
pub const SERVE: &str = "--serve";
/// What it begins with, so that nothing else is taken for a request.
const HELLO: &[u8; 8] = b"seance 1";
/// The largest request. An environment can be large, but not without end.
const MOST: usize = 8 << 20;
/// A client that says nothing holds up the others for this long.
const PATIENCE: Duration = Duration::from_secs(2);
/// Meant for the window this very start opens, not for what is started in it.
const ONCE: [&str; 2] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"];

/// Another start of Seance, as it was.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

impl Request {
    /// This process, with `args`.
    pub fn here(args: Vec<OsString>) -> Request {
        Request {
            args,
            cwd: std::env::current_dir().unwrap_or_else(|_| "/".into()),
            env: std::env::vars_os()
                .filter(|(name, _)| ONCE.iter().all(|once| name != once))
                .collect(),
        }
    }

    fn write(&self) -> Vec<u8> {
        let mut out = vec![];
        let mut put = |bytes: &[u8]| {
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        };
        put(self.cwd.as_os_str().as_bytes());
        put(&(self.args.len() as u32).to_le_bytes());
        for arg in &self.args {
            put(arg.as_bytes());
        }
        for (name, value) in &self.env {
            put(name.as_bytes());
            put(value.as_bytes());
        }
        out
    }

    fn read(mut from: &[u8]) -> Option<Request> {
        let mut parts = vec![];
        while !from.is_empty() {
            let (length, rest) = from.split_first_chunk::<4>()?;
            let length = u32::from_le_bytes(*length) as usize;
            parts.push(rest.get(..length)?);
            from = &rest[length..];
        }
        let own = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
        let mut parts = parts.into_iter();
        let cwd = PathBuf::from(own(parts.next()?));
        let count = u32::from_le_bytes(parts.next()?.try_into().ok()?) as usize;
        let args: Vec<OsString> = parts.by_ref().take(count).map(own).collect();
        let mut env = vec![];
        while let Some(name) = parts.next() {
            env.push((own(name), own(parts.next()?)));
        }
        (args.len() == count).then_some(Request { args, cwd, env })
    }
}

/// A start of Seance that waits for its tab.
#[derive(Debug)]
pub struct Client(UnixStream);

impl Client {
    fn say(&self, words: &str) {
        // One that is gone doesn't want to know.
        let _ = (&self.0).write_all(words.as_bytes());
    }

    /// Its window is there.
    pub fn opened(&self) {
        self.say("open\n");
    }

    /// Its tab is closed, and the command ended like this.
    pub fn ended(&self, status: i32) {
        self.say(&format!("end {status}\n"));
    }
}

/// The socket of the process that has the windows.
fn place() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let mut name = DefaultHasher::new();
    std::env::current_exe().ok()?.hash(&mut name);
    for part in ["WAYLAND_DISPLAY", "DISPLAY"] {
        std::env::var_os(part).hash(&mut name);
    }
    let folder = runtime.join("hecate-seance");
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return None,
        _ => {}
    }
    Some(folder.join(format!("{:016x}.sock", name.finish())))
}

/// Has the window opened by the process that has them all. `None` when that can't be done, and this
/// process has to open it itself; otherwise the status to end with.
pub fn ask(request: &Request) -> Option<i32> {
    let place = place()?;
    let body = request.write();
    if body.len() > MOST {
        return None;
    }
    // One that is just closing its last window may take the call and not answer it.
    for _ in 0..3 {
        let stream = match connect(&place) {
            Ok(stream) => stream,
            Err(e) => {
                tracing::warn!("{}: {e}", place.display());
                return None;
            }
        };
        if let Some(status) = converse(stream, &body) {
            return Some(status);
        }
    }
    None
}

/// Sends the request and waits for the end. `None` if no window was opened.
fn converse(mut stream: UnixStream, body: &[u8]) -> Option<i32> {
    stream.write_all(HELLO).ok()?;
    stream.write_all(&(body.len() as u32).to_le_bytes()).ok()?;
    stream.write_all(body).ok()?;
    let mut lines = BufReader::new(stream).lines();
    if lines.next()?.ok()? != "open" {
        return None;
    }
    let end = lines.next().and_then(Result::ok);
    let status = end.and_then(|l| l.strip_prefix("end ")?.parse().ok());
    // it went down with the window
    Some(status.unwrap_or(1))
}

fn connect(place: &Path) -> io::Result<UnixStream> {
    if let Ok(stream) = UnixStream::connect(place) {
        return Ok(stream);
    }
    // Two that start at once: the second waits here and finds the first one's.
    let lock = std::fs::File::create(place.with_extension("lock"))?;
    lock.lock()?;
    if let Ok(stream) = UnixStream::connect(place) {
        return Ok(stream);
    }
    match std::fs::remove_file(place) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(place)?;
    start(listener)?;
    // It listens already, so this is answered as soon as the process gets to it.
    UnixStream::connect(place)
}

/// Starts the process that has the windows.
fn start(listener: UnixListener) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(SERVE)
        .stdin(OwnedFd::from(listener))
        .stdout(Stdio::null());
    // Whoever reads what we print waits for the end of it, and this process outlives us.
    if io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| std::fs::File::from(fd).metadata())
        .is_ok_and(|m| m.file_type().is_fifo())
    {
        command.stderr(Stdio::null());
    }
    for name in ONCE {
        command.env_remove(name);
    }
    if let Some(home) = std::env::var_os("HOME").filter(|h| Path::new(h).is_dir()) {
        // no folder is kept busy by a window that was started in it long ago
        command.current_dir(home);
    }
    // SAFETY: system calls only, which allocate nothing.
    unsafe {
        // ctrl c where the first window was started from isn't meant for the others
        command.pre_exec(|| {
            // nor is what it ignored, or the files it had open
            hecate_seance::widget::fresh_start();
            Ok(rustix::process::setsid().map(|_| ())?)
        });
    }
    command.spawn().map(|_| ())
}

/// The socket this process was given, and where it is.
pub fn given() -> io::Result<(UnixListener, PathBuf)> {
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    let place = listener.local_addr()?.as_pathname().map(Path::to_owned);
    let place = place.ok_or_else(|| io::Error::other("standard input is no socket with a name"))?;
    Ok((listener, place))
}

/// The windows that are asked for, for as long as the stream is listened to.
pub fn requests(listener: UnixListener) -> impl Stream<Item = (Request, Client)> {
    let (tx, rx) = mpsc::unbounded();
    let listen = move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    tracing::warn!("a window can't be asked for: {e}");
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            };
            match heard(&stream) {
                Ok(request) => {
                    if tx.unbounded_send((request, Client(stream))).is_err() {
                        return;
                    }
                }
                Err(e) => tracing::warn!("a request for a window: {e}"),
            }
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("seance-asked".into())
        .spawn(listen)
    {
        tracing::error!("no window can be asked for: {e}");
    }
    rx
}

fn heard(mut stream: &UnixStream) -> io::Result<Request> {
    let wrong = |what| io::Error::new(io::ErrorKind::InvalidData, what);
    let who = rustix::net::sockopt::socket_peercred(stream)?;
    if who.uid != rustix::process::geteuid() {
        return Err(wrong("from another user"));
    }
    stream.set_read_timeout(Some(PATIENCE))?;
    // a client that was stopped doesn't stop the windows
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut hello = [0; HELLO.len()];
    stream.read_exact(&mut hello)?;
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if &hello != HELLO || length > MOST {
        return Err(wrong("not a request"));
    }
    let mut body = vec![];
    stream.take(length as u64).read_to_end(&mut body)?;
    let request = Request::read(&body).filter(|_| body.len() == length);
    request.ok_or_else(|| wrong("cut short"))
}

/// A variable of an environment, the last one if it is there twice.
pub fn var<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    let found = env.iter().rev().find(|(n, _)| n == name)?;
    Some(&found.1)
}

/// Takes the socket away, and nothing else that may be in its place.
pub fn remove(place: &Path) {
    if std::fs::symlink_metadata(place).is_ok_and(|m| m.file_type().is_socket() && m.uid() == own()) {
        let _ = std::fs::remove_file(place);
    }
}

fn own() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[cfg(test)]
mod tests {
    use haiiro_iced::iced::futures::StreamExt;
    use haiiro_iced::iced::futures::executor::block_on;

    use super::*;

    fn request() -> Request {
        Request {
            args: vec!["-e".into(), "".into(), OsString::from_vec(vec![b'a', 0xff])],
            cwd: "/tmp/a b".into(),
            env: vec![("PATH".into(), "/bin".into()), ("EMPTY".into(), "".into())],
        }
    }

    #[test]
    fn a_request_comes_over_as_it_was() {
        assert_eq!(Request::read(&request().write()), Some(request()));
        let empty = Request::default();
        assert_eq!(Request::read(&empty.write()), Some(empty));
        let whole = request().write();
        for length in 0..whole.len() {
            assert_ne!(Request::read(&whole[..length]), Some(request()), "{length}");
        }
        assert_eq!(Request::read(&[0xff; 32]), None);
    }

    #[test]
    fn a_client_waits_for_the_status() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().join("s");
        let mut asked = Box::pin(requests(UnixListener::bind(&place).unwrap()));
        let call = |place: &Path| {
            let stream = UnixStream::connect(place).unwrap();
            std::thread::spawn(move || converse(stream, &request().write()))
        };
        // nobody gets past the first with rubbish
        UnixStream::connect(&place)
            .unwrap()
            .write_all(b"GET / HTTP/1.1\r\n\r\n")
            .unwrap();
        let waiting = call(&place);
        let (heard, client) = block_on(asked.next()).unwrap();
        assert_eq!(heard, request());
        client.opened();
        assert!(!waiting.is_finished());
        client.ended(3);
        assert_eq!(waiting.join().unwrap(), Some(3));
        // one that is let go of tries again
        let turned_away = call(&place);
        drop(block_on(asked.next()).unwrap());
        assert_eq!(turned_away.join().unwrap(), None);
        // and one whose window went down with the process says so
        let lost = call(&place);
        let (_, client) = block_on(asked.next()).unwrap();
        client.opened();
        drop(client);
        assert_eq!(lost.join().unwrap(), Some(1));
    }
}
