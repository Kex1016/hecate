//! The helper process: started, asked one thing at a time, and killed when it takes too long.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::fs::{
    FallocateFlags, MemfdFlags, SealFlags, fallocate, fcntl_add_seals, ftruncate, memfd_create,
};
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};

use crate::model::one_line;
use crate::proto::{Answer, Fault, ReceiveError, Receiver, Request, Response, Sender, split};
use crate::reply::Cancel;
use crate::{Error, Limits, Stop, fonts};

/// The helper's name, next to the program or wherever `HECATE_LECTERN_HELPER` says.
const HELPER: &str = "hecate-lectern-helper";

/// Time to start and lock down. Nothing of the document is read yet.
const START: Duration = Duration::from_secs(10);

pub(crate) struct Helper {
    child: Child,
    sender: Arc<Sender>,
    receiver: Receiver,
    /// Where it draws, kept for the next picture.
    canvas: Option<Canvas>,
    next: u32,
    /// Requests answered, so a helper that dies at its first one can be told apart.
    pub served: u32,
    /// How many of the document's edits it has.
    pub filled: usize,
    /// The edits among them that it didn't take, though another helper did before.
    pub missed: Vec<usize>,
}

/// `$HECATE_LECTERN_HELPER`, then the path set at build time (`HECATE_LECTERN_HELPER` when
/// compiling, set by the Nix packages), then beside this program.
fn helper_path() -> Option<PathBuf> {
    let set = std::env::var_os("HECATE_LECTERN_HELPER")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    let built = || {
        option_env!("HECATE_LECTERN_HELPER")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    };
    let beside = || Some(std::env::current_exe().ok()?.parent()?.join(HELPER)).filter(|p| p.is_file());
    set.or_else(built).or_else(beside)
}

impl Helper {
    pub fn start(file: &File, limits: &Limits) -> Result<Helper, Error> {
        let path = helper_path().ok_or_else(|| Error::Helper(format!("{HELPER} isn't installed")))?;
        let failed = |e: io::Error| Error::Helper(format!("{}: {e}", path.display()));
        let (ours, theirs) = socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC,
            None,
        )
        .map_err(|e| failed(e.into()))?;
        let (sender, receiver) = split(ours).map_err(failed)?;
        let child = Command::new(&path)
            // nothing of ours goes along: no variables, no folder, no output
            .env_clear()
            .current_dir(Path::new("/"))
            .stdin(Stdio::from(theirs))
            .stdout(Stdio::null())
            .stderr(if cfg!(debug_assertions) {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .spawn()
            .map_err(failed)?;
        let mut helper = Helper {
            child,
            sender: Arc::new(sender),
            receiver,
            canvas: None,
            next: 0,
            served: 0,
            filled: 0,
            missed: vec![],
        };
        let init = Request::Init {
            fonts: fonts::folders().to_vec(),
            memory: limits.memory,
            max_pixels: limits.max_pixels,
        };
        let id = helper.next_id();
        // a helper that is gone already shows in the answer
        let _ = helper.sender.send(id, &init, Some(file.as_fd()), START);
        match helper.answer(id, START, &Cancel::default()) {
            Ok(Ok(Response::Ready)) => {
                helper.served = 0;
                Ok(helper)
            }
            Ok(Err(Fault::Sandbox(why))) => Err(Error::Helper(one_line(&why, 200))),
            Ok(_) => Err(Error::Helper("the helper didn't answer as expected".into())),
            Err(stop) => Err(Error::Helper(format!("the helper didn't start: {stop}"))),
        }
    }

    pub fn sender(&self) -> Arc<Sender> {
        self.sender.clone()
    }

    pub fn next_id(&mut self) -> u32 {
        self.next = self.next.wrapping_add(1);
        self.next
    }

    /// Asks and waits. After an `Err` the process is of no use any more.
    pub fn ask(
        &mut self,
        id: u32,
        request: &Request,
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Result<Response, Fault>, Stop> {
        self.send(id, request, None, Duration::ZERO)?;
        self.answer(id, limit, cancel)
    }

    /// The same for a request larger than the socket has room for at once. It may wait as long to be
    /// sent as for its answer, so this is only for a thread that nobody waits for.
    pub fn ask_much(
        &mut self,
        id: u32,
        request: &Request,
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Result<Response, Fault>, Stop> {
        self.send(id, request, None, limit)?;
        self.answer(id, limit, cancel)
    }

    /// Asks for a picture, or a part of a copy, of `bytes` bytes and takes it out of the shared
    /// memory.
    pub fn draw(
        &mut self,
        id: u32,
        request: &Request,
        bytes: usize,
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Result<Vec<u8>, Fault>, Stop> {
        let canvas = match self.canvas.take() {
            Some(canvas) if canvas.size >= bytes => canvas,
            _ => Canvas::new(bytes).map_err(|_| Stop::Crashed)?,
        };
        self.send(id, request, Some(canvas.memory.as_fd()), Duration::ZERO)?;
        let result = match self.answer(id, limit, cancel)? {
            Ok(Response::Rendered) => {
                // read, not mapped: the helper can still write to it
                let mut pixels = vec![0; bytes];
                canvas
                    .memory
                    .read_exact_at(&mut pixels, 0)
                    .map_err(|_| Stop::Crashed)?;
                Ok(pixels)
            }
            Ok(_) => return Err(Stop::Crashed),
            Err(fault) => Err(fault),
        };
        canvas.empty();
        self.canvas = Some(canvas);
        Ok(result)
    }

    fn send(
        &self,
        id: u32,
        request: &Request,
        fd: Option<BorrowedFd<'_>>,
        patience: Duration,
    ) -> Result<(), Stop> {
        self.sender
            .send(id, request, fd, patience)
            .map_err(|_| Stop::Crashed)
    }

    /// `Stop::TooSlow` also when the request was cancelled and the helper doesn't let go of it.
    fn answer(&mut self, id: u32, limit: Duration, cancel: &Cancel) -> Result<Result<Response, Fault>, Stop> {
        let limit = Instant::now() + limit;
        match self
            .receiver
            .answer(&|| cancel.deadline().map_or(limit, |c| c.min(limit)))
        {
            Ok(Answer { id: about, result }) if about == id => {
                self.served = self.served.saturating_add(1);
                Ok(result)
            }
            Err(ReceiveError::TimedOut) => Err(Stop::TooSlow),
            // an answer to something else is as good as a crash
            Ok(_) | Err(ReceiveError::Closed | ReceiveError::Nonsense) => Err(Stop::Crashed),
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Memory of a fixed size to draw into: sealed, so the helper can neither shrink it under our
/// reading nor grow it.
///
/// The helper may keep every descriptor it gets, and memory it doesn't map escapes its own limit. So
/// there is one for all pictures, and the sizes are powers of two: all that a helper can collect is
/// less than four times the largest picture it was asked for.
struct Canvas {
    memory: File,
    size: usize,
}

impl Canvas {
    fn new(bytes: usize) -> io::Result<Canvas> {
        // whole pages, which can be given back
        let size = bytes.next_power_of_two().max(1 << 16);
        let fd: OwnedFd = memfd_create("lectern-page", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
        ftruncate(&fd, size as u64)?;
        fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        Ok(Canvas {
            memory: File::from(fd),
            size,
        })
    }

    /// Gives the memory back until the next picture.
    fn empty(&self) {
        let hole = FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE;
        // without it the memory stays, no more
        let _ = fallocate(&self.memory, hole, 0, self.size as u64);
    }
}
