//! Previews shared by Scry (the viewer), Satchel (the file manager), Scribe (the editor) and the
//! shell (plan part 10, task V1). Every part is a cargo feature, so a user takes only what it
//! needs: Satchel's engine `mime`, the shell `thumbs`.
//!
//! - [`mime`]: shared-mime-info in process (names in O(1), magic on demand)
//! - [`thumbs`]: the freedesktop thumbnail cache (moved here from the shell)
//! - [`decode`]: the native still decoder and the native-or-mpv [`decode::Route`]
//! - [`exif`]: the EXIF fields a person reads
//! - [`syntax`]: bat's grammars and themes, and the haiiro theme
//! - [`gallery`]: a folder's images, video and audio in natural order
//! - [`cache`]: decode-ahead with a byte budget
//! - [`widget`]: the iced still-image widget (zoom, pan, rotate, flip)

#[cfg(feature = "mime")]
pub mod mime;

#[cfg(feature = "thumbs")]
pub mod thumbs;

#[cfg(feature = "decode")]
pub mod decode;

#[cfg(feature = "svg")]
mod svg;

#[cfg(feature = "decode")]
pub mod cache;

#[cfg(feature = "exif")]
pub mod exif;

#[cfg(feature = "syntax")]
pub mod syntax;

#[cfg(feature = "gallery")]
pub mod gallery;

#[cfg(feature = "widget")]
pub mod widget;
