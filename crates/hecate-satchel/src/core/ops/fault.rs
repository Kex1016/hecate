//! Fault points: named places in the operations where a test can make the next call fail with
//! an errno, or run something first (remove the source, fill the disk).
//!
//! Only test builds and the `fault-injection` feature have them; elsewhere [`super::Ctx::fault`]
//! is an empty inline function.

use std::path::Path;

#[cfg(any(test, feature = "fault-injection"))]
use std::sync::Mutex;

use crate::core::vfs::Result;
#[cfg(any(test, feature = "fault-injection"))]
use crate::core::vfs::{Error, Op};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Point {
    /// Opening a source file.
    OpenSource,
    /// Creating the temporary file, a folder or a link at the destination.
    Create,
    /// Each chunk read from a source.
    Read,
    /// Each chunk written (or cloned) to the destination.
    Write,
    /// Each `copy_file_range` call, which reads and writes in one.
    CopyRange,
    /// Syncing a written file.
    Sync,
    /// Setting permissions, times or attributes.
    Attrs,
    /// Giving a copied file its mode.
    Mode,
    /// Giving a copied file its times.
    Times,
    /// The rename into place of a copy, a trash or a restore.
    Rename,
    /// The rename a move tries first (fails with `EXDEV` across filesystems: tests fail it with
    /// that to move "across filesystems" inside one temporary folder).
    MoveRename,
    /// Removing a file or link (a moved source, a temporary file isn't counted).
    Unlink,
    /// Removing a folder.
    Rmdir,
}

#[cfg(any(test, feature = "fault-injection"))]
impl Point {
    fn op(self) -> Op {
        match self {
            Point::OpenSource => Op::Open,
            Point::Create => Op::Create,
            Point::Read => Op::Read,
            Point::Write | Point::CopyRange => Op::Write,
            Point::Sync => Op::Sync,
            Point::Attrs | Point::Times => Op::Times,
            Point::Mode => Op::Chmod,
            Point::Rename | Point::MoveRename => Op::Rename,
            Point::Unlink | Point::Rmdir => Op::Remove,
        }
    }
}

#[cfg(any(test, feature = "fault-injection"))]
pub enum Action {
    /// Fail with this errno.
    Fail(i32),
    /// Run this, then carry on.
    Run(Box<dyn Fn(&Path) + Send + Sync>),
}

#[cfg(any(test, feature = "fault-injection"))]
struct Rule {
    point: Point,
    /// Skip this many hits first.
    skip: usize,
    action: Action,
    /// Fire on every hit after `skip`, not just the first.
    sticky: bool,
    fired: bool,
}

/// The faults one operation sees.
#[cfg(any(test, feature = "fault-injection"))]
#[derive(Default)]
pub struct Faults {
    rules: Mutex<Vec<Rule>>,
    hits: Mutex<std::collections::HashMap<Point, usize>>,
}

#[cfg(any(test, feature = "fault-injection"))]
impl Faults {
    pub fn new() -> Self {
        Self::default()
    }

    /// The `skip + 1`th hit of `point` fails with `errno`.
    pub fn fail(self, point: Point, skip: usize, errno: i32) -> Self {
        self.rule(point, skip, Action::Fail(errno), false)
    }

    /// Every hit of `point` from the `skip + 1`th on fails with `errno` (a full disk stays full).
    pub fn fail_from(self, point: Point, skip: usize, errno: i32) -> Self {
        self.rule(point, skip, Action::Fail(errno), true)
    }

    /// Runs `f` with the path at the `skip + 1`th hit of `point`.
    pub fn run(self, point: Point, skip: usize, f: impl Fn(&Path) + Send + Sync + 'static) -> Self {
        self.rule(point, skip, Action::Run(Box::new(f)), false)
    }

    fn rule(self, point: Point, skip: usize, action: Action, sticky: bool) -> Self {
        self.rules.lock().unwrap().push(Rule {
            point,
            skip,
            action,
            sticky,
            fired: false,
        });
        self
    }

    /// How often `point` was reached.
    pub fn hits(&self, point: Point) -> usize {
        self.hits.lock().unwrap().get(&point).copied().unwrap_or(0)
    }

    /// Whether every rule fired at least once.
    pub fn all_fired(&self) -> bool {
        self.rules.lock().unwrap().iter().all(|r| r.fired)
    }

    pub(crate) fn hit(&self, point: Point, path: &Path) -> Result<()> {
        let n = {
            let mut hits = self.hits.lock().unwrap();
            let n = hits.entry(point).or_insert(0);
            *n += 1;
            *n - 1
        };
        let mut rules = self.rules.lock().unwrap();
        for rule in rules.iter_mut() {
            if rule.point != point || n < rule.skip || (n > rule.skip && !rule.sticky) {
                continue;
            }
            rule.fired = true;
            match &rule.action {
                Action::Fail(errno) => {
                    return Err(Error::io(
                        point.op(),
                        path,
                        std::io::Error::from_raw_os_error(*errno),
                    ));
                }
                Action::Run(f) => f(path),
            }
        }
        Ok(())
    }
}

/// Without fault injection there is nothing to hold.
#[cfg(not(any(test, feature = "fault-injection")))]
pub struct Faults;

#[cfg(not(any(test, feature = "fault-injection")))]
impl Faults {
    #[allow(dead_code)]
    pub(crate) fn hit(&self, _: Point, _: &Path) -> Result<()> {
        Ok(())
    }
}
