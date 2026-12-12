//! The session undo log (`u`/`Ctrl+Z`, `U`/`Ctrl+Shift+Z`): the last 100 steps.
//!
//! A [`Record`] says what an operation did, only the parts that succeeded. Undoing it does the
//! opposite *safely*: anything undo would remove (a copy, a created file, a link) goes to the
//! trash rather than being deleted, moves are moved back with the same care as any move, and
//! nothing is ever replaced (a name in the way is a conflict the user answers). What undo did
//! is itself a record, which is what redo undoes.
//!
//! A permanent delete has no record: it can't be undone, and the UI asks before doing it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use crate::core::ops::{
    self, Choice, Conflict, CopyOpts, Ctx, Done, Mode, Resolution, Transfer, TransferReport,
};
use crate::core::trash::{self, Trashed};
use crate::core::vfs::Error;

/// `(uid, gid)`.
pub type Owner = (u32, u32);

/// How many steps the log keeps.
pub const DEPTH: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// Each `(from, to)`: `from` was moved to `to`.
    Move {
        pairs: Vec<(PathBuf, PathBuf)>,
    },
    /// Copies made (`created`) and existing files a copy replaced (`replaced`: their old
    /// versions are gone; undo takes the new ones away).
    Copy {
        created: Vec<PathBuf>,
        replaced: Vec<PathBuf>,
    },
    /// A new file or folder (`a`, paste as file, new from a template, a folder a move made).
    Create {
        path: PathBuf,
    },
    /// A symlink or hard link made.
    Link {
        path: PathBuf,
    },
    Trash {
        items: Vec<Trashed>,
    },
    /// Items restored from the trash (to where they are now).
    Restored {
        paths: Vec<PathBuf>,
    },
    /// `(path, old mode, new mode)`.
    Chmod {
        items: Vec<(PathBuf, u32, u32)>,
    },
    /// `(path, old (uid, gid), new (uid, gid))`.
    Chown {
        items: Vec<(PathBuf, Owner, Owner)>,
    },
    /// Several records from one task, undone last first.
    Batch(Vec<Record>),
}

impl Record {
    /// The record of a transfer's report (`None` when it did nothing).
    pub fn from_transfer(report: &TransferReport) -> Option<Record> {
        let mut parts = Vec::new();
        let mut pairs = Vec::new();
        let (mut created, mut replaced) = (Vec::new(), Vec::new());
        let flush = |parts: &mut Vec<Record>, pairs: &mut Vec<(PathBuf, PathBuf)>| {
            if !pairs.is_empty() {
                parts.push(Record::Move {
                    pairs: std::mem::take(pairs),
                });
            }
        };
        for d in &report.done {
            match d {
                Done::Moved { from, to } => pairs.push((from.clone(), to.clone())),
                Done::Created(p) => {
                    // in a move, a created folder comes before the moves into it
                    flush(&mut parts, &mut pairs);
                    created.push(p.clone())
                }
                Done::Replaced(p) => replaced.push(p.clone()),
            }
        }
        if !created.is_empty() || !replaced.is_empty() {
            // created folders of a move must be undone after the moves out of them
            parts.insert(0, Record::Copy { created, replaced });
        }
        flush(&mut parts, &mut pairs);
        match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => Some(Record::Batch(parts)),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Record::Move { pairs } => pairs.is_empty(),
            Record::Copy { created, replaced } => created.is_empty() && replaced.is_empty(),
            Record::Trash { items } => items.is_empty(),
            Record::Restored { paths } => paths.is_empty(),
            Record::Chmod { items } => items.is_empty(),
            Record::Chown { items } => items.is_empty(),
            Record::Batch(parts) => parts.iter().all(Record::is_empty),
            Record::Rename { .. } | Record::Create { .. } | Record::Link { .. } => false,
        }
    }

    /// A short description for the status line ("undo: move 3 items").
    pub fn describe(&self) -> String {
        fn name(p: &Path) -> String {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        }
        fn n(count: usize, one: &str, many: &str) -> String {
            if count == 1 {
                one.to_owned()
            } else {
                format!("{count} {many}")
            }
        }
        match self {
            Record::Rename { from, to } => format!("rename {} to {}", name(from), name(to)),
            Record::Move { pairs } => match pairs.as_slice() {
                [(f, _)] => format!("move {}", name(f)),
                _ => format!("move {}", n(pairs.len(), "", "items")),
            },
            Record::Copy { created, replaced } => {
                let all = created.len() + replaced.len();
                match created.first().or(replaced.first()) {
                    Some(p) if all == 1 => format!("copy {}", name(p)),
                    _ => format!("copy {all} items"),
                }
            }
            Record::Create { path } => format!("create {}", name(path)),
            Record::Link { path } => format!("link {}", name(path)),
            Record::Trash { items } => match items.as_slice() {
                [t] => format!("trash {}", name(&t.original)),
                _ => format!("trash {} items", items.len()),
            },
            Record::Restored { paths } => match paths.as_slice() {
                [p] => format!("restore {}", name(p)),
                _ => format!("restore {} items", paths.len()),
            },
            Record::Chmod { items } => match items.as_slice() {
                [(p, _, _)] => format!("change the permissions of {}", name(p)),
                _ => format!("change the permissions of {} items", items.len()),
            },
            Record::Chown { items } => match items.as_slice() {
                [(p, _, _)] => format!("change the owner of {}", name(p)),
                _ => format!("change the owner of {} items", items.len()),
            },
            Record::Batch(parts) => parts.last().map(Record::describe).unwrap_or_default(),
        }
    }

    /// Whether some part of this needs root (chown of another user's file): the admin helper
    /// runs it then.
    pub fn needs_root(&self) -> bool {
        match self {
            Record::Chown { .. } => !rustix::process::geteuid().is_root(),
            Record::Batch(parts) => parts.iter().any(Record::needs_root),
            _ => false,
        }
    }
}

/// What undoing a record did.
#[derive(Debug, Default)]
pub struct UndoReport {
    /// The record of what undo did: what redo undoes. `None` when nothing could be undone.
    pub inverse: Option<Record>,
    /// Parts that couldn't be undone (a moved file that is gone now, a name in the way that was
    /// skipped); the rest was.
    pub failed: Vec<Error>,
}

/// Trashes each path that still exists; what was trashed is the inverse.
fn trash_paths(ctx: &Ctx, paths: &[PathBuf], out: &mut UndoReport) -> Option<Record> {
    let mut items = Vec::new();
    // last made first, so a folder's children never outlive it in the log
    for p in paths.iter().rev() {
        if p.symlink_metadata().is_err() {
            continue; // already gone: nothing to undo
        }
        match trash::trash(ctx, p) {
            Ok(t) => items.push(t),
            Err(e) if e.is_cancelled() => {
                out.failed.push(e);
                break;
            }
            Err(e) => out.failed.push(e),
        }
    }
    (!items.is_empty()).then_some(Record::Trash { items })
}

/// Undoes `record`. `ask` answers name conflicts (a file now where a moved one goes back);
/// "overwrite" is never offered by undo and is treated as "keep both".
pub fn undo(ctx: &Ctx, record: &Record, ask: &mut dyn FnMut(&Conflict) -> Resolution) -> UndoReport {
    let mut out = UndoReport::default();
    out.inverse = undo_into(ctx, record, ask, &mut out);
    out
}

fn undo_into(
    ctx: &Ctx,
    record: &Record,
    ask: &mut dyn FnMut(&Conflict) -> Resolution,
    out: &mut UndoReport,
) -> Option<Record> {
    if let Err(e) = ctx.checkpoint() {
        out.failed.push(e);
        return None;
    }
    let mut safe_ask = |c: &Conflict| {
        let mut r = ask(c);
        if r.choice == Choice::Overwrite {
            r.choice = if c.is_folders() {
                Choice::Merge
            } else {
                Choice::KeepBoth
            };
        }
        r
    };
    match record {
        Record::Rename { from, to } => match ops::rename(ctx, to, from) {
            Ok(()) => Some(Record::Rename {
                from: to.clone(),
                to: from.clone(),
            }),
            Err(e) => {
                out.failed.push(e);
                None
            }
        },
        Record::Move { pairs } => {
            let back: Vec<(PathBuf, PathBuf)> =
                pairs.iter().rev().map(|(f, t)| (t.clone(), f.clone())).collect();
            let report = Transfer::new(ctx, Mode::Move, CopyOpts::default(), &mut safe_ask).pairs(&back);
            out.failed
                .extend(report.failed.iter().map(|e| Error::Other(e.to_string())));
            if let Some(f) = &report.fatal {
                out.failed.push(Error::Other(f.to_string()));
            }
            Record::from_transfer(&report)
        }
        Record::Copy { created, replaced } => {
            let all: Vec<PathBuf> = created.iter().chain(replaced).cloned().collect();
            trash_paths(ctx, &all, out)
        }
        Record::Create { path } | Record::Link { path } => trash_paths(ctx, std::slice::from_ref(path), out),
        Record::Restored { paths } => trash_paths(ctx, paths, out),
        Record::Trash { items } => {
            let mut restored = Vec::new();
            for item in items.iter().rev() {
                let mut to = item.original.clone();
                loop {
                    match trash::restore(ctx, item, Some(&to)) {
                        Ok(p) => {
                            restored.push(p);
                            break;
                        }
                        Err(Error::Exists(_)) => {
                            let src_entry = crate::core::vfs::Entry::from_path(&item.file());
                            let dst_entry = crate::core::vfs::Entry::from_path(&to);
                            let (Ok(src_entry), Ok(dst_entry)) = (src_entry, dst_entry) else {
                                break;
                            };
                            let conflict = Conflict {
                                src: item.file(),
                                dst: to.clone(),
                                src_entry,
                                dst_entry,
                            };
                            match safe_ask(&conflict).choice {
                                Choice::KeepBoth | Choice::Merge | Choice::Overwrite => {
                                    let parent = to.parent().unwrap_or(Path::new("/")).to_path_buf();
                                    to = ops::names::keep_both_on_disk(
                                        &parent,
                                        item.original.file_name().unwrap_or_default(),
                                        conflict.src_entry.is_dir(),
                                    );
                                }
                                Choice::Skip => break,
                                Choice::Cancel => {
                                    out.failed.push(Error::Cancelled);
                                    return (!restored.is_empty())
                                        .then_some(Record::Restored { paths: restored });
                                }
                            }
                        }
                        Err(e) => {
                            out.failed.push(e);
                            break;
                        }
                    }
                }
            }
            (!restored.is_empty()).then_some(Record::Restored { paths: restored })
        }
        Record::Chmod { items } => {
            let mut done = Vec::new();
            for (path, old, new) in items.iter().rev() {
                match ops::chmod(ctx, path, ops::ModeSpec::Set(*old)) {
                    Ok(_) => done.push((path.clone(), *new, *old)),
                    Err(e) => out.failed.push(e),
                }
            }
            (!done.is_empty()).then_some(Record::Chmod { items: done })
        }
        Record::Chown { items } => {
            let mut done = Vec::new();
            for (path, old, new) in items.iter().rev() {
                match ops::chown(ctx, path, Some(old.0), Some(old.1)) {
                    Ok(_) => done.push((path.clone(), *new, *old)),
                    Err(e) => out.failed.push(e),
                }
            }
            (!done.is_empty()).then_some(Record::Chown { items: done })
        }
        Record::Batch(parts) => {
            let mut inverses = Vec::new();
            for part in parts.iter().rev() {
                if let Some(inv) = undo_into(ctx, part, ask, out) {
                    inverses.push(inv);
                }
                if out.failed.iter().any(Error::is_cancelled) {
                    break;
                }
            }
            match inverses.len() {
                0 => None,
                1 => inverses.pop(),
                _ => Some(Record::Batch(inverses)),
            }
        }
    }
}

/// One step in the log.
#[derive(Debug, Clone)]
pub struct Step {
    pub id: u64,
    pub record: Record,
}

/// The undo and redo stacks.
#[derive(Debug, Default)]
pub struct UndoLog {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    next: u64,
}

impl UndoLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new step from a finished operation; clears redo (a new branch of history).
    pub fn push(&mut self, record: Record) -> Option<u64> {
        if record.is_empty() {
            return None;
        }
        self.redo.clear();
        Some(self.push_undo(record))
    }

    fn push_undo(&mut self, record: Record) -> u64 {
        self.next += 1;
        self.undo.push_back(Step {
            id: self.next,
            record,
        });
        while self.undo.len() > DEPTH {
            self.undo.pop_front();
        }
        self.next
    }

    /// The step `u` would undo.
    pub fn peek_undo(&self) -> Option<&Step> {
        self.undo.back()
    }

    pub fn peek_redo(&self) -> Option<&Step> {
        self.redo.last()
    }

    /// Takes the next step to undo; give its result to [`UndoLog::undone`].
    pub fn take_undo(&mut self) -> Option<Step> {
        self.undo.pop_back()
    }

    pub fn take_redo(&mut self) -> Option<Step> {
        self.redo.pop()
    }

    /// After an undo: what it did goes on the redo stack.
    pub fn undone(&mut self, inverse: Option<Record>) {
        if let Some(r) = inverse.filter(|r| !r.is_empty()) {
            self.next += 1;
            self.redo.push(Step {
                id: self.next,
                record: r,
            });
        }
    }

    /// After a redo: what it did goes back on the undo stack (redo stays).
    pub fn redone(&mut self, inverse: Option<Record>) {
        if let Some(r) = inverse.filter(|r| !r.is_empty()) {
            self.push_undo(r);
        }
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_and_redo_branching() {
        let mut log = UndoLog::new();
        for i in 0..150 {
            log.push(Record::Create {
                path: PathBuf::from(format!("/x{i}")),
            });
        }
        assert_eq!(log.undo_len(), DEPTH);
        let s = log.take_undo().unwrap();
        assert_eq!(s.record, Record::Create { path: "/x149".into() });
        log.undone(Some(Record::Trash { items: vec![] }));
        assert_eq!(log.redo_len(), 0, "empty inverses aren't kept");
        log.undone(Some(Record::Rename {
            from: "/a".into(),
            to: "/b".into(),
        }));
        assert_eq!(log.redo_len(), 1);
        log.push(Record::Create { path: "/new".into() });
        assert_eq!(log.redo_len(), 0);
    }

    #[test]
    fn from_transfer_orders_folders_before_moves() {
        let report = TransferReport {
            done: vec![
                Done::Created("/b/dir".into()),
                Done::Moved {
                    from: "/a/dir/1".into(),
                    to: "/b/dir/1".into(),
                },
                Done::Moved {
                    from: "/a/x".into(),
                    to: "/b/x".into(),
                },
            ],
            ..Default::default()
        };
        let r = Record::from_transfer(&report).unwrap();
        let Record::Batch(parts) = r else { panic!("{r:?}") };
        assert!(
            matches!(&parts[0], Record::Copy { created, .. } if created == &vec![PathBuf::from("/b/dir")])
        );
        assert!(matches!(&parts[1], Record::Move { pairs } if pairs.len() == 2));
        assert!(Record::from_transfer(&TransferReport::default()).is_none());
    }
}
