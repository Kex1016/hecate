//! What can be known about a line without running anything that the folder brings: names read from
//! git's files, and carapace where it can start no program.

use std::ffi::OsString;
use std::sync::atomic::AtomicBool;

use super::{List, Place, Source, Told};

/// Looks for what fits at `place`, which is the shell's reading of the line with this `number`. `env` is
/// what the tab's shell was started with.
///
/// It reads files and may take a while: it is called on a thread of its own. Once `stop` is set the
/// answer is of no use to anybody.
pub fn look(
    number: u64,
    _told: &Told,
    _place: &Place,
    _env: &[(OsString, OsString)],
    _stop: &AtomicBool,
) -> List {
    List::new(number, Source::Quiet)
}
