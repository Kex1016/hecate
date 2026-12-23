//! `hecate-scribe-helper`: saves a file the user can't write ("save as root", plan part 10a).
//!
//! A system-bus service (`org.hecate.ScribeHelper`, started by the bus on the first call and
//! gone half a minute after the last) with one method, `Save`. Every call is checked by polkit
//! (`org.hecate.scribe.save`, an admin's password every time) with the path in the prompt, and
//! the write itself can't be steered at another file:
//!
//! - the path is absolute and plain (no `.` or `..`, no empty parts), and never in `/nix/store`;
//! - it is walked one folder at a time from `/` without following links, and every folder on the
//!   way must be owned by root and writable by nobody else, so no user can swap a folder or plant
//!   a link between the check and the write ([`write::walk`]);
//! - the file itself must be a regular file with one name, and the same file
//!   the editor opened, not written to since (device, inode, size, modification time), or must
//!   still not exist when the editor made a new one;
//! - the new text goes to a temporary file beside it (`O_EXCL|O_NOFOLLOW`), gets the old owner,
//!   group and mode, is synced and renamed over the old one ([`write::save`]).
//!
//! The text comes as a file descriptor (Scribe sends a sealed memfd), read up to [`MAX_BYTES`].
//! [`client`] is Scribe's side of the call.

pub mod client;
pub mod polkit;
pub mod service;
pub mod write;

/// The helper's well-known name on the system bus.
pub const BUS_NAME: &str = "org.hecate.ScribeHelper";
/// Its one object.
pub const OBJECT_PATH: &str = "/org/hecate/ScribeHelper";
/// Its interface.
pub const INTERFACE: &str = "org.hecate.ScribeHelper1";
/// A file as it was read, on the wire ([`write::Seen`]): device, inode, size, and modification
/// time in seconds and nanoseconds.
pub type WireSeen = (u64, u64, u64, i64, i64);
/// The polkit action every save asks for.
pub const ACTION: &str = "org.hecate.scribe.save";
/// The largest text the helper writes. Scribe opens files over 20 MiB read-only, so anything
/// bigger was never edited in it.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
