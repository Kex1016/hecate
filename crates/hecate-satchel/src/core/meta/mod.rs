//! Tags, comments and ratings, kept in extended attributes the way KDE does, so Dolphin and
//! Baloo see what Satchel writes and the other way round (decision: xattrs, not a database),
//! checksums of files, and what a folder holds.
//!
//! | what    | attribute          | value                                        |
//! |---------|--------------------|----------------------------------------------|
//! | tags    | `user.xdg.tags`    | UTF-8, comma-separated                       |
//! | comment | `user.xdg.comment` | UTF-8                                        |
//! | rating  | `user.baloo.rating`| decimal `1`..`10` (two per star); none = 0   |
//!
//! A file system without user xattrs (FAT, some network mounts) reads as "no metadata" and
//! refuses writes with [`std::io::ErrorKind::Unsupported`]; [`is_unsupported`] tells that case
//! apart so the UI can say so instead of showing a raw error.

pub mod checksum;
pub mod tally;
mod xattrs;

pub use checksum::{Algo, Checksum, file_digest};
pub use tally::{Tally, tally};
pub use xattrs::{
    Meta, Rating, add_tag, is_unsupported, read, read_many, remove_tag, set_comment, set_rating, set_tags,
};
