//! The engine's error type. Every error that touches a file carries the path and what was being
//! done, so a task can end with "permission denied writing ~/x" instead of "os error 13".

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What the engine was doing when a call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    List,
    Stat,
    Open,
    Read,
    Write,
    Create,
    Rename,
    Remove,
    Link,
    Mkdir,
    Chmod,
    Chown,
    Times,
    Xattr,
    Sync,
    Trash,
    Restore,
    Mount,
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Op::List => "listing",
            Op::Stat => "reading the details of",
            Op::Open => "opening",
            Op::Read => "reading",
            Op::Write => "writing",
            Op::Create => "creating",
            Op::Rename => "renaming",
            Op::Remove => "removing",
            Op::Link => "linking",
            Op::Mkdir => "creating the folder",
            Op::Chmod => "changing the permissions of",
            Op::Chown => "changing the owner of",
            Op::Times => "setting the times of",
            Op::Xattr => "copying the attributes of",
            Op::Sync => "syncing",
            Op::Trash => "moving to the trash",
            Op::Restore => "restoring",
            Op::Mount => "mounting",
        })
    }
}

/// The few kinds of failure the UI words differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    NoSpace,
    PermissionDenied,
    NotFound,
    ReadOnly,
    Exists,
    Io,
    Cancelled,
    TimedOut,
    Unsupported,
    Verify,
    Other,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{op} {}: {source}", path.display())]
    Io {
        op: Op,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cancelled")]
    Cancelled,
    #[error("{} already exists", .0.display())]
    Exists(PathBuf),
    #[error("{} didn't answer in time", .0.display())]
    TimedOut(PathBuf),
    #[error("{what}: {}", path.display())]
    Unsupported { path: PathBuf, what: &'static str },
    #[error("the copy of {} doesn't match it ({what})", path.display())]
    Verify { path: PathBuf, what: String },
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn io(op: Op, path: impl AsRef<Path>, source: io::Error) -> Self {
        Error::Io {
            op,
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    pub fn errno(op: Op, path: impl AsRef<Path>, errno: rustix::io::Errno) -> Self {
        Self::io(op, path, io::Error::from_raw_os_error(errno.raw_os_error()))
    }

    pub fn unsupported(path: impl AsRef<Path>, what: &'static str) -> Self {
        Error::Unsupported {
            path: path.as_ref().to_path_buf(),
            what,
        }
    }

    /// The raw OS error, when there is one.
    pub fn raw_os_error(&self) -> Option<i32> {
        match self {
            Error::Io { source, .. } => source.raw_os_error(),
            _ => None,
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Io { source, .. } => match source.raw_os_error() {
                Some(libc::ENOSPC | libc::EDQUOT) => ErrorKind::NoSpace,
                Some(libc::EACCES | libc::EPERM) => ErrorKind::PermissionDenied,
                Some(libc::ENOENT) => ErrorKind::NotFound,
                Some(libc::EROFS) => ErrorKind::ReadOnly,
                Some(libc::EEXIST) => ErrorKind::Exists,
                Some(libc::EIO) => ErrorKind::Io,
                Some(libc::ETIMEDOUT) => ErrorKind::TimedOut,
                Some(libc::EOPNOTSUPP | libc::ENOSYS) => ErrorKind::Unsupported,
                _ => match source.kind() {
                    io::ErrorKind::NotFound => ErrorKind::NotFound,
                    io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                    io::ErrorKind::AlreadyExists => ErrorKind::Exists,
                    _ => ErrorKind::Other,
                },
            },
            Error::Cancelled => ErrorKind::Cancelled,
            Error::Exists(_) => ErrorKind::Exists,
            Error::TimedOut(_) => ErrorKind::TimedOut,
            Error::Unsupported { .. } => ErrorKind::Unsupported,
            Error::Verify { .. } => ErrorKind::Verify,
            Error::Other(_) => ErrorKind::Other,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Error::Cancelled)
    }

    /// The path the error is about, when it has one.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Error::Io { path, .. }
            | Error::Exists(path)
            | Error::TimedOut(path)
            | Error::Unsupported { path, .. }
            | Error::Verify { path, .. } => Some(path),
            Error::Cancelled | Error::Other(_) => None,
        }
    }
}

/// `io::Result` → `Result` with the operation and path filled in.
pub trait IoContext<T> {
    fn ctx(self, op: Op, path: &Path) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn ctx(self, op: Op, path: &Path) -> Result<T> {
        self.map_err(|e| Error::io(op, path, e))
    }
}

impl<T> IoContext<T> for std::result::Result<T, rustix::io::Errno> {
    fn ctx(self, op: Op, path: &Path) -> Result<T> {
        self.map_err(|e| Error::errno(op, path, e))
    }
}
