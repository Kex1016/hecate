//! The helper process: started, asked one thing at a time, and killed when it takes too long.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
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
    next: u32,
    /// Requests answered, so a helper that dies at its first one can be told apart.
    pub served: u32,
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
            next: 0,
            served: 0,
        };
        let init = Request::Init {
            fonts: fonts::folders().to_vec(),
            memory: limits.memory,
            max_pixels: limits.max_pixels,
        };
        let id = helper.next_id();
        // a helper that is gone already shows in the answer
        let _ = helper.sender.send(id, &init, Some(file.as_fd()));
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
        // when it can't be sent, the answer says how the helper ended
        let _ = self.sender.send(id, request, None);
        self.answer(id, limit, cancel)
    }

    /// Asks for a picture of `bytes` bytes and copies it out of the shared memory.
    pub fn draw(
        &mut self,
        id: u32,
        request: &Request,
        bytes: usize,
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Result<Vec<u8>, Fault>, Stop> {
        // a new one each time: nothing stays allocated between pages
        let canvas = new_canvas(bytes).map_err(|_| Stop::Crashed)?;
        let _ = self.sender.send(id, request, Some(canvas.as_fd()));
        match self.answer(id, limit, cancel)? {
            Ok(Response::Rendered) => {
                // read, not mapped: the helper can still write to it
                let mut pixels = vec![0; bytes];
                canvas.read_exact_at(&mut pixels, 0).map_err(|_| Stop::Crashed)?;
                Ok(Ok(pixels))
            }
            Ok(_) => Err(Stop::Crashed),
            Err(fault) => Ok(Err(fault)),
        }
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

/// Memory of a fixed size: sealed, so the helper can neither shrink it under our reading nor
/// grow it.
fn new_canvas(bytes: usize) -> io::Result<File> {
    let fd: OwnedFd = memfd_create("lectern-page", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
    ftruncate(&fd, bytes as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
    Ok(File::from(fd))
}
