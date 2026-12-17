//! Wisp, hecate's process monitor.
//!
//! - [`fmt`]: how numbers read, and the thresholds (gold from 70%, love from 90%) shared with
//!   the bar's ☼ window and the meters widgets;
//! - [`table`]: the process list as lines (a list, a tree by parent or by unit), sorted and
//!   filtered, plus the cursor over it;
//! - [`act`]: signals, nice, I/O priority and units, through `hecate-wisp-helper` where the
//!   caller isn't allowed to do it itself;
//! - [`history`]: the last few minutes of the numbers the graphs draw;
//! - [`keys`] and [`config`]: the keymap (yazi's format, through `hecate-keys`) and the settings;
//! - [`widgets`]: the bars and graphs;
//! - [`overlay`]: the Game Mode view's model and drawing, which the shell hosts on a layer surface;
//! - [`ui`]: the window.

pub mod act;
pub mod config;
pub mod fmt;
pub mod history;
pub mod keys;
pub mod overlay;
pub mod table;
pub mod ui;
pub mod widgets;
