//! Image helpers: what `thumbgen.py`, `find_regions.py` and `text_color.py` did, in Rust, so
//! numpy, opencv and PyGObject's GnomeDesktop leave the shell's closure and no call pays
//! Python's start-up.
//!
//! - [`thumbs`]: freedesktop thumbnail cache (`~/.cache/thumbnails/<size>/<md5 of uri>.png`)
//! - [`regions`]: selective search for the region selector's image regions
//! - [`color`]: background and text colour of a cropped screenshot
//! - [`cli`]: the old scripts' command lines and output, for the QML shell until its call
//!   sites move to the native panels

pub mod cli;
pub mod color;
pub mod regions;
pub mod thumbs;
