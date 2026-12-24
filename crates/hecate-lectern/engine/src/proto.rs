//! What the engine and its helper say to each other, over one socket.
//!
//! A frame is its length (4 bytes, little endian) and a `postcard` message. The engine asks one
//! thing at a time and the helper answers it; only [`Request::Cancel`] may come in between.
//! The two are always built from the same tree, so there are no versions.
//!
//! The helper reads hostile files and may end up in their hands. The engine therefore takes
//! nothing it says on trust: frames have a longest length, descriptors are never accepted, and
//! `document.rs` checks every number against what was asked.

use std::fmt;
use std::io::{self, IoSlice, IoSliceMut};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage,
    SendFlags, Shutdown, recv, recvmsg, send, sendmsg, shutdown,
};
use serde::de::{self, DeserializeOwned, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroize;

use crate::fields::{Field, Fill, Highlight};
use crate::model::{Dest, Info, OutlineItem, PageInfo, PageItems, RenderRequest};
use crate::reply::lock;
use crate::text::RawText;

/// The longest frame. A page of [`MAX_CHARS`](crate::text::MAX_CHARS) characters is 5 MB.
const MAX_FRAME: usize = 32 << 20;
/// The most page sizes in one answer.
pub const MAX_SIZES: u32 = 1024;
/// The most entries in the other lists of an answer. The helper keeps to them.
pub const MAX_OUTLINE: usize = 20_000;
pub const MAX_LINKS: usize = 20_000;
pub const MAX_LINK_RECTS: usize = 100;
pub const MAX_IMAGES: usize = 50_000;
pub const MAX_FONTS: usize = 1000;
pub const MAX_FIELDS: usize = 5000;
/// The entries of one list to choose from, and of all lists on a page.
pub const MAX_OPTIONS: usize = 2000;
pub const MAX_ALL_OPTIONS: usize = 20_000;
/// How much longer than the file a copy with notes and filled fields may be, in bytes.
pub const MAX_ADDED: u64 = 64 << 20;

/// Reads a list and gives up when it is longer than `MAX`. An entry of one byte can take a
/// hundred in memory, so the longest frame alone is no limit to what an answer costs.
pub(crate) fn at_most<'de, D, T, const MAX: usize>(from: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct List<T, const MAX: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for List<T, MAX> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {MAX} entries")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(entry) = entries.next_element()? {
                if out.len() == MAX {
                    return Err(de::Error::invalid_length(MAX + 1, &self));
                }
                out.push(entry);
            }
            Ok(out)
        }
    }

    from.deserialize_seq(List::<T, MAX>(PhantomData))
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// The first message, with the document's descriptor. The helper locks itself down before
    /// it answers.
    Init {
        fonts: Vec<PathBuf>,
        /// The most address space it may use, in bytes.
        memory: u64,
        max_pixels: u32,
    },
    Open {
        password: Option<String>,
    },
    Sizes {
        from: u32,
        count: u32,
    },
    Outline,
    Items {
        page: u32,
    },
    Text {
        page: u32,
    },
    Locate(Dest),
    /// Draws into the shared memory that comes along.
    Render(RenderRequest),
    /// The form's fields on a page.
    Fields {
        page: u32,
    },
    /// Fills in a field, for this process's own copy of the document.
    Fill {
        page: u32,
        field: u32,
        fill: Fill,
    },
    /// Adds highlights, for the copy that is written next. A copy can have more of them than fit
    /// in one message.
    Mark(Vec<Highlight>),
    /// Writes the document as it is now and keeps the result: the file with what is new after it,
    /// or all of it `anew`.
    Save {
        anew: bool,
    },
    /// Copies a part of what [`Request::Save`] kept into the shared memory that comes along.
    Take {
        from: u64,
        length: u32,
    },
    /// Stops the request with this id, if it is still being worked on. Has no answer.
    Cancel,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Ready,
    Opened(Info),
    Sizes(#[serde(deserialize_with = "at_most::<_, _, { MAX_SIZES as usize }>")] Vec<PageInfo>),
    Outline(#[serde(deserialize_with = "at_most::<_, _, MAX_OUTLINE>")] Vec<OutlineItem>),
    Items(PageItems),
    Text(RawText),
    Located {
        x: Option<f32>,
        y: Option<f32>,
    },
    /// The shared memory holds what was asked for.
    Rendered,
    Fields(#[serde(deserialize_with = "at_most::<_, _, MAX_FIELDS>")] Vec<Field>),
    Filled,
    Marked,
    /// The copy is the first `same` bytes of the file, and `more` others after them.
    Saved {
        same: u64,
        more: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    /// The process couldn't lock itself down, so it opened nothing.
    Sandbox(String),
    /// Locked with a password: none was given, or the wrong one.
    Password,
    /// Locked in a way PDFium doesn't know.
    UnknownLock,
    NotPdf,
    NoSuchPage,
    BrokenPage,
    TooLarge,
    /// There is no such field, or it doesn't take this.
    NotAField,
    Cancelled,
}

#[derive(Serialize, Deserialize)]
pub struct Ask<R = Request> {
    pub id: u32,
    pub request: R,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub id: u32,
    pub result: Result<Response, Fault>,
}

/// The sending side, shared by whoever asks and whoever cancels.
pub struct Sender(Mutex<OwnedFd>);

pub struct Receiver(OwnedFd);

/// Both sides of one end of a socket.
pub fn split(socket: OwnedFd) -> io::Result<(Sender, Receiver)> {
    Ok((Sender(Mutex::new(socket.try_clone()?)), Receiver(socket)))
}

impl Sender {
    /// Asks something, with a descriptor for the helper to keep. Never waits longer than
    /// `patience`: a helper that reads its requests always has room for the next one, so one
    /// without room has stopped listening. After an error the connection is closed.
    pub fn send(
        &self,
        id: u32,
        request: &Request,
        fd: Option<BorrowedFd<'_>>,
        patience: Duration,
    ) -> io::Result<()> {
        self.write(&Ask { id, request }, fd, Some(Instant::now() + patience))
    }

    /// The helper's side, which may wait for the engine.
    pub fn answer(&self, answer: &Answer) -> io::Result<()> {
        self.write(answer, None, None)
    }

    fn write(
        &self,
        message: &impl Serialize,
        fd: Option<BorrowedFd<'_>>,
        deadline: Option<Instant>,
    ) -> io::Result<()> {
        let mut frame = postcard::to_extend(message, vec![0; 4]).map_err(io::Error::other)?;
        let length = u32::try_from(frame.len() - 4).map_err(io::Error::other)?;
        frame[..4].copy_from_slice(&length.to_le_bytes());
        let socket = lock(&self.0);
        let result = Self::write_frame(&socket, &frame, fd, deadline);
        if result.is_err() {
            // half a frame may be out, and nothing that follows it would make sense
            let _ = shutdown(&*socket, Shutdown::Both);
        }
        // it may hold a password
        frame.zeroize();
        result
    }

    fn write_frame(
        socket: &OwnedFd,
        frame: &[u8],
        fd: Option<BorrowedFd<'_>>,
        deadline: Option<Instant>,
    ) -> io::Result<()> {
        let flags = match deadline {
            Some(_) => SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
            None => SendFlags::NOSIGNAL,
        };
        let mut sent = 0;
        if let Some(fd) = fd {
            let fds = [fd];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            control.push(SendAncillaryMessage::ScmRights(&fds));
            // the first bytes bring the descriptor, so they go out in one piece or not at all
            sent = retry(|| sendmsg(socket, &[IoSlice::new(frame)], &mut control, flags))?;
        }
        while sent < frame.len() {
            sent += match (retry(|| send(socket, &frame[sent..], flags)), deadline) {
                (Err(e), Some(deadline)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left == Duration::ZERO {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    let mut fds = [PollFd::new(socket, PollFlags::OUT)];
                    retry(|| poll(&mut fds, Some(&timespec(left))))?;
                    0
                }
                (result, _) => result?,
            };
        }
        Ok(())
    }
}

/// Gives the time by which an answer has to be there.
pub type Deadline<'a> = &'a dyn Fn() -> Instant;

/// How often a wait asks for its deadline again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub enum ReceiveError {
    TimedOut,
    /// The other side is gone.
    Closed,
    /// What came isn't a message.
    Nonsense,
}

impl Receiver {
    /// The engine's side: waits for an answer until `deadline`, which may come closer meanwhile.
    /// A descriptor sent along is dropped by the kernel, because no room is made for one.
    pub fn answer(&mut self, deadline: Deadline<'_>) -> Result<Answer, ReceiveError> {
        let mut head = [0; 4];
        self.fill(&mut head, Some(deadline))?;
        self.body(head, Some(deadline))
    }

    /// The helper's side: waits for the next request, however long that takes.
    pub fn request(&mut self) -> Result<(Ask, Option<OwnedFd>), ReceiveError> {
        let mut head = [0; 4];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let flags = RecvFlags::CMSG_CLOEXEC | RecvFlags::WAITALL;
        let got = retry(|| recvmsg(&self.0, &mut [IoSliceMut::new(&mut head)], &mut control, flags))
            .map_err(|_| ReceiveError::Closed)?;
        let fd = control.drain().find_map(|m| match m {
            RecvAncillaryMessage::ScmRights(mut fds) => fds.next(),
            _ => None,
        });
        if got.bytes == 0 {
            return Err(ReceiveError::Closed);
        }
        self.fill(&mut head[got.bytes..], None)?;
        Ok((self.body(head, None)?, fd))
    }

    /// Whether something has come that wasn't read yet.
    pub fn has_message(&self) -> bool {
        let mut fds = [PollFd::new(&self.0, PollFlags::IN)];
        let now = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        matches!(poll(&mut fds, Some(&now)), Ok(1..))
    }

    fn body<T: DeserializeOwned>(
        &mut self,
        head: [u8; 4],
        deadline: Option<Deadline<'_>>,
    ) -> Result<T, ReceiveError> {
        let length = u32::from_le_bytes(head) as usize;
        if length > MAX_FRAME {
            return Err(ReceiveError::Nonsense);
        }
        let mut frame = Vec::new();
        // memory is only taken for what really came
        while frame.len() < length {
            let from = frame.len();
            frame.resize(length.min(from + (1 << 20)), 0);
            self.fill(&mut frame[from..], deadline)?;
        }
        let message = postcard::from_bytes(&frame).map_err(|_| ReceiveError::Nonsense);
        frame.zeroize();
        message
    }

    fn fill(&mut self, mut buffer: &mut [u8], deadline: Option<Deadline<'_>>) -> Result<(), ReceiveError> {
        while !buffer.is_empty() {
            if let Some(deadline) = deadline {
                self.wait(deadline)?;
            }
            match retry(|| recv(&self.0, &mut *buffer, RecvFlags::empty())) {
                Ok((0, _)) | Err(_) => return Err(ReceiveError::Closed),
                Ok((n, _)) => buffer = &mut buffer[n..],
            }
        }
        Ok(())
    }

    fn wait(&self, deadline: Deadline<'_>) -> Result<(), ReceiveError> {
        loop {
            let left = deadline().saturating_duration_since(Instant::now());
            if left == Duration::ZERO {
                return Err(ReceiveError::TimedOut);
            }
            let left = left.min(LOOK_AGAIN);
            let mut fds = [PollFd::from_borrowed_fd(self.0.as_fd(), PollFlags::IN)];
            match poll(&mut fds, Some(&timespec(left))) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                Ok(_) => return Ok(()),
                Err(_) => return Err(ReceiveError::Closed),
            }
        }
    }
}

fn timespec(time: Duration) -> Timespec {
    Timespec {
        tv_sec: time.as_secs() as i64,
        tv_nsec: time.subsec_nanos().into(),
    }
}

fn retry<T>(mut call: impl FnMut() -> rustix::io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(rustix::io::Errno::INTR) => {}
            result => return result.map_err(io::Error::from),
        }
    }
}
