//! Admin operations (plan part 8, "Admin"): what lands in a folder Satchel's user can't write,
//! or changes root's files, goes through `hecate-satchel-helper` on the system bus, which asks
//! polkit (and so the user's password) once per task, for the files of that task, or a few times
//! when they are more than one prompt can name. Each run is a task like any other, shown "as root"
//! in the task list.
//!
//! [`needs_root`] looks at a job before it is queued: if the folder it writes is not writable,
//! or the files it changes are not the user's, the UI asks "do it as root?" and queues an
//! [`AdminJob`] instead. Nix-managed paths are refused here already, with the helper's reason,
//! so no password is asked for nothing.
//!
//! Sources are opened here, with the user's rights, and handed to the helper as descriptors;
//! the helper opens every destination without following a symlink. Root's changes are not
//! undoable (no record): the confirm says so. Deleting as root is for good: there is no trash
//! for root's files in the user's session.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use hecate_satchel::core::ops::{
    Choice, Conflict, INSIDE_ITSELF, ModeSpec, Resolution, lands_inside, names::keep_both_on_disk, still,
};
use hecate_satchel::core::tasks::{CustomJob, Job, Outcome, TaskCtx};
use hecate_satchel::core::vfs::{Entry, Error};
use hecate_satchel_helper::client::{HelperProxyBlocking, Kind, kind, message};
use hecate_satchel_helper::safe::{Real, managed};
use hecate_satchel_helper::service::KEEP;
use hecate_satchel_helper::task::{Allowed, Change, parts};
use zbus::zvariant::Fd;

/// A job, as root.
#[derive(Clone, Debug)]
pub enum AdminOp {
    Copy {
        sources: Vec<PathBuf>,
        dest: PathBuf,
    },
    Move {
        sources: Vec<PathBuf>,
        dest: PathBuf,
    },
    Mkdir {
        path: PathBuf,
    },
    CreateFile {
        path: PathBuf,
        data: Vec<u8>,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// For good, never the trash.
    Delete {
        paths: Vec<PathBuf>,
    },
    Chmod {
        paths: Vec<PathBuf>,
        spec: ModeSpec,
    },
    Chown {
        paths: Vec<PathBuf>,
        uid: Option<u32>,
        gid: Option<u32>,
    },
}

fn writable(dir: &Path) -> bool {
    match rustix::fs::access(dir, rustix::fs::Access::WRITE_OK) {
        Ok(()) => true,
        // a read-only disk isn't something root can fix
        Err(e) => !(e == rustix::io::Errno::ACCESS || e == rustix::io::Errno::PERM),
    }
}

fn parent(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("/"))
}

fn mine(p: &Path) -> bool {
    let me = rustix::process::geteuid().as_raw();
    p.symlink_metadata().map(|m| m.uid() == me).unwrap_or(true)
}

/// What a job writes or changes that isn't the user's, as root: `None` when the user can do it
/// (or it isn't an admin kind of job). `Err` when it is Nix's: the reason, no password asked.
pub fn needs_root(job: &Job) -> Result<Option<AdminOp>, String> {
    let op = match job {
        Job::Copy { sources, dest, .. } if !writable(dest) => AdminOp::Copy {
            sources: sources.clone(),
            dest: dest.clone(),
        },
        Job::Move { sources, dest, .. }
            if !writable(dest) || sources.iter().any(|s| !writable(parent(s))) =>
        {
            AdminOp::Move {
                sources: sources.clone(),
                dest: dest.clone(),
            }
        }
        Job::Rename { from, to } if !writable(parent(from)) || !writable(parent(to)) => AdminOp::Rename {
            from: from.clone(),
            to: to.clone(),
        },
        Job::Mkdir { path } if !writable(parent(path)) => AdminOp::Mkdir { path: path.clone() },
        Job::CreateFile { path, data } if !writable(parent(path)) => AdminOp::CreateFile {
            path: path.clone(),
            data: data.clone(),
        },
        Job::Trash { paths } | Job::Delete { paths } if paths.iter().any(|p| !writable(parent(p))) => {
            AdminOp::Delete { paths: paths.clone() }
        }
        Job::Chmod {
            paths,
            spec,
            recursive: false,
        } if paths.iter().any(|p| !mine(p)) => AdminOp::Chmod {
            paths: paths.clone(),
            spec: *spec,
        },
        Job::Chown {
            paths,
            uid,
            gid,
            recursive: false,
        } if paths.iter().any(|p| !mine(p))
            || uid.is_some_and(|u| u != rustix::process::geteuid().as_raw()) =>
        {
            AdminOp::Chown {
                paths: paths.clone(),
                uid: *uid,
                gid: *gid,
            }
        }
        _ => return Ok(None),
    };
    for p in op.touched() {
        if let Some(why) = managed(&p, &Real) {
            return Err(why);
        }
    }
    Ok(Some(op))
}

fn items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

fn short(p: &Path) -> String {
    hecate_satchel::core::ops::names::shown(p.as_os_str())
}

impl AdminOp {
    /// Every path it writes or changes (for the Nix check and the task's paths).
    pub fn touched(&self) -> Vec<PathBuf> {
        let into = |sources: &[PathBuf], dest: &Path| -> Vec<PathBuf> {
            sources
                .iter()
                .filter_map(|s| Some(dest.join(s.file_name()?)))
                .collect()
        };
        match self {
            AdminOp::Copy { sources, dest } => into(sources, dest),
            AdminOp::Move { sources, dest } => {
                let mut v = into(sources, dest);
                v.extend(sources.iter().cloned());
                v
            }
            AdminOp::Mkdir { path } | AdminOp::CreateFile { path, .. } => vec![path.clone()],
            AdminOp::Rename { from, to } => vec![from.clone(), to.clone()],
            AdminOp::Delete { paths } | AdminOp::Chmod { paths, .. } | AdminOp::Chown { paths, .. } => {
                paths.clone()
            }
        }
    }

    /// The task's title and the confirm's question.
    pub fn title(&self) -> String {
        match self {
            AdminOp::Copy { sources, dest } => format!("copy {} into {}", items(sources.len()), short(dest)),
            AdminOp::Move { sources, dest } => format!("move {} into {}", items(sources.len()), short(dest)),
            AdminOp::Mkdir { path } => format!("create the folder {}", short(path)),
            AdminOp::CreateFile { path, .. } => format!("create {}", short(path)),
            AdminOp::Rename { from, to } => format!("rename {} to {}", short(from), short(to)),
            AdminOp::Delete { paths } => format!("delete {} for good", items(paths.len())),
            AdminOp::Chmod { paths, .. } => format!("change the permissions of {}", items(paths.len())),
            AdminOp::Chown { paths, .. } => format!("change the owner of {}", items(paths.len())),
        }
    }
}

/// An [`AdminOp`] as a task.
pub struct AdminJob {
    pub op: AdminOp,
}

fn split(p: &Path) -> Result<(PathBuf, OsString), Error> {
    let name = p
        .file_name()
        .ok_or_else(|| Error::Other(format!("{} has no name", p.display())))?;
    // the folder as it is now, with no links in it: the helper refuses a link it meets
    let dir = parent(p)
        .canonicalize()
        .map_err(|e| Error::io(hecate_satchel::core::vfs::Op::Stat, parent(p), e))?;
    Ok((dir, name.to_os_string()))
}

fn b(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

fn n(o: &OsStr) -> &[u8] {
    o.as_bytes()
}

/// A helper error as the task's error. Not authorized and a missing helper end the task.
fn err(e: zbus::Error, what: &Path) -> (Error, bool) {
    match kind(&e) {
        Kind::NotAuthorized => (
            Error::Other("not allowed: the password wasn't given".into()),
            true,
        ),
        Kind::Missing => (
            Error::Other("the admin helper (hecate-satchel-helper) isn't installed".into()),
            true,
        ),
        Kind::Exists => (Error::Exists(what.to_path_buf()), false),
        _ => (Error::Other(message(&e)), false),
    }
}

struct Run<'a> {
    h: HelperProxyBlocking<'a>,
    task: &'a TaskCtx,
    failed: Vec<Error>,
    skipped: usize,
    /// An answer meant for the rest: (for folders, the answer).
    rest: [Option<Choice>; 2],
    /// The folders made, by device and inode: met again as a source, the walk is inside its own
    /// copy.
    made: HashSet<(u64, u64)>,
    /// In a move: what was copied, as it was before, and where to. Nothing else is taken away.
    copied: Option<HashMap<PathBuf, (Entry, PathBuf)>>,
    /// What the task will do, each part with a password of its own. Nearly always one part.
    ahead: Vec<(Vec<Change>, Allowed)>,
    /// What the last password was for.
    now: Allowed,
    /// How many of the task's things are done, and whether something of the next one is.
    done: usize,
    begun: bool,
}

/// Puts together what one prompt can say together.
fn sort(op: &mut AdminOp) {
    match op {
        AdminOp::Move { sources: p, .. } | AdminOp::Delete { paths: p } | AdminOp::Chown { paths: p, .. } => {
            p.sort_by(|a, b| parent(a).cmp(parent(b)));
        }
        AdminOp::Chmod { paths, spec } => paths.sort_by_cached_key(|p| {
            let mode = p.symlink_metadata().map(|m| spec.apply(m.mode(), m.is_dir()));
            (mode.unwrap_or(0), parent(p).to_path_buf())
        }),
        _ => {}
    }
}

/// What `op` will do, as far as it can be told before it starts. What this turns out not to
/// cover asks for a password of its own. The folders come without links, as the helper gets them.
fn changes(op: &AdminOp) -> Vec<Change> {
    let at = |p: &PathBuf| split(p).ok().map(|(dir, name)| dir.join(name));
    // the names that are taken, or will be by then
    let mut taken = HashSet::new();
    let mut put = |source: &PathBuf, dest: &Path| {
        let to = dest.canonicalize().ok()?.join(source.file_name()?);
        let again = !taken.insert(to.clone());
        (!lands_inside(source, &to)).then(|| (again || to.symlink_metadata().is_ok(), to))
    };
    match op {
        AdminOp::Copy { sources, dest } => sources
            .iter()
            .filter_map(|s| put(s, dest).map(|(replace, to)| Change::Write { to, replace }))
            .collect(),
        AdminOp::Move { sources, dest } => sources
            .iter()
            .filter_map(|s| {
                let (replace, to) = put(s, dest)?;
                let from = at(s).filter(|_| !same(s, &to))?;
                Some(Change::Move { from, to, replace })
            })
            .collect(),
        AdminOp::Delete { paths } => {
            let paths = paths.iter().filter_map(at);
            paths.map(|at| Change::Delete { at }).collect()
        }
        AdminOp::Chmod { paths, spec } => paths
            .iter()
            .filter_map(|p| {
                let m = p.symlink_metadata().ok()?;
                let mode = spec.apply(m.mode(), m.is_dir());
                Some(Change::Chmod { at: at(p)?, mode })
            })
            .collect(),
        AdminOp::Chown { paths, uid, gid } => {
            let (uid, gid) = (uid.unwrap_or(KEEP), gid.unwrap_or(KEEP));
            let paths = paths.iter().filter_map(at);
            paths.map(|at| Change::Chown { at, uid, gid }).collect()
        }
        // one change, which needs no list
        AdminOp::Mkdir { .. } | AdminOp::CreateFile { .. } | AdminOp::Rename { .. } => vec![],
    }
}

/// Whether both names are of one file or folder, whatever path leads to each.
fn same(a: &Path, b: &Path) -> bool {
    matches!(
        (a.symlink_metadata(), b.symlink_metadata()),
        (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino())
    )
}

impl<'a> Run<'a> {
    /// The helper, for this change. The first of a part asks for the password for all of it, and
    /// not sooner: the answers to the questions may leave nothing to do. Satchel always asks
    /// before the call, so that a cancel while the password box is open comes between the two.
    fn helper(&mut self, change: Change) -> Result<HelperProxyBlocking<'a>, Error> {
        self.task.ctx.checkpoint()?;
        if !self.now.covers(&change) {
            let part = self.ahead.iter().find(|(_, all)| all.covers(&change));
            let part = part.map_or_else(|| vec![change], |(part, _)| part.clone());
            let wire: Vec<_> = part.iter().map(Change::wire).collect();
            self.h.begin(&wire).map_err(|e| err(e, Path::new("")).0)?;
            self.now = Allowed::new(&part);
            self.task.ctx.checkpoint()?;
        }
        Ok(self.h.clone())
    }

    /// Ends the task (`Err`) or notes a failure and goes on.
    fn fail(&mut self, (e, fatal): (Error, bool)) -> Result<(), Error> {
        if fatal {
            return Err(e);
        }
        self.failed.push(e);
        Ok(())
    }

    fn ask(&mut self, src: &Path, dst: &Path) -> Choice {
        let (Ok(se), Ok(de)) = (Entry::from_path(src), Entry::from_path(dst)) else {
            return Choice::Skip;
        };
        let c = Conflict {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            src_entry: se,
            dst_entry: de,
        };
        let slot = usize::from(c.is_folders());
        if let Some(choice) = self.rest[slot] {
            return choice;
        }
        let Resolution {
            choice,
            apply_to_rest,
        } = self.task.ask(&c);
        if apply_to_rest {
            self.rest[slot] = Some(choice);
        }
        choice
    }

    /// Copies `src` (a file or a whole folder) to `dir/name`.
    fn copy(&mut self, src: &Path, dir: &Path, name: &OsStr) -> Result<(), Error> {
        self.task.ctx.checkpoint()?;
        let meta = match src.symlink_metadata() {
            Ok(m) => m,
            Err(e) => return self.fail((Error::io(hecate_satchel::core::vfs::Op::Stat, src, e), false)),
        };
        if meta.is_dir() && self.made.contains(&(meta.dev(), meta.ino())) {
            return self.fail((Error::unsupported(src, INSIDE_ITSELF), false));
        }
        let was = match Entry::from_path(src) {
            Ok(e) => e,
            Err(e) => return self.fail((e, false)),
        };
        let mut name = name.to_os_string();
        let mut dst = dir.join(&name);
        let mut replace = false;
        if same(src, &dst) {
            if self.copied.is_some() {
                // in a folder that is moved: to take it away here could take it away there
                return self.fail((
                    Error::Other(format!(
                        "{} is the same file as {}: left where it is",
                        src.display(),
                        dst.display()
                    )),
                    false,
                ));
            }
            // pasted where it already is: a numbered copy, no question
            dst = keep_both_on_disk(dir, &name, meta.is_dir());
            name = dst.file_name().unwrap_or_default().to_os_string();
        } else if dst.symlink_metadata().is_ok() {
            match self.ask(src, &dst) {
                Choice::Cancel => return Err(Error::Cancelled),
                Choice::Skip => {
                    self.skipped += 1;
                    return Ok(());
                }
                Choice::KeepBoth => {
                    dst = keep_both_on_disk(dir, &name, meta.is_dir());
                    name = dst.file_name().unwrap_or_default().to_os_string();
                }
                Choice::Merge | Choice::Overwrite => replace = true,
            }
        }
        self.task.progress().set_current(src);
        if meta.file_type().is_symlink() {
            return self.fail((
                Error::Other(format!("{}: links aren't copied as root", src.display())),
                false,
            ));
        }
        if meta.is_dir() {
            // a link to a folder is not one: it may lead back to the source
            let exists_as_dir = replace && dst.symlink_metadata().is_ok_and(|m| m.is_dir());
            if !exists_as_dir {
                if let Err(e) = self.helper(Change::Folder { at: dst.clone() })?.make_dir(
                    b(dir),
                    n(&name),
                    meta.mode() & 0o777,
                ) {
                    return self.fail(err(e, &dst));
                }
                self.begun = true;
                if let Ok(m) = dst.symlink_metadata() {
                    self.made.insert((m.dev(), m.ino()));
                }
            }
            let entries = match std::fs::read_dir(src) {
                Ok(r) => r,
                Err(e) => return self.fail((Error::io(hecate_satchel::core::vfs::Op::List, src, e), false)),
            };
            for e in entries {
                match e {
                    Ok(e) => self.copy(&e.path(), &dst, &e.file_name())?,
                    Err(e) => self.fail((Error::io(hecate_satchel::core::vfs::Op::List, src, e), false))?,
                }
            }
            self.task.progress().add_file();
            if let Some(copied) = &mut self.copied {
                copied.insert(src.to_path_buf(), (was, dst));
            }
            return Ok(());
        }
        if !meta.is_file() {
            return self.fail((
                Error::Other(format!(
                    "{}: only files and folders are copied as root",
                    src.display()
                )),
                false,
            ));
        }
        let file = match File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(src)
        {
            Ok(f) => f,
            Err(e) => return self.fail((Error::io(hecate_satchel::core::vfs::Op::Read, src, e), false)),
        };
        match self
            .helper(Change::Write {
                to: dst.clone(),
                replace,
            })?
            .copy(b(dir), n(&name), Fd::from(file.as_fd()), replace)
        {
            Ok(bytes) => {
                self.begun = true;
                self.task.progress().add_bytes(bytes);
                self.task.progress().add_file();
                if let Some(copied) = &mut self.copied {
                    copied.insert(src.to_path_buf(), (was, dst));
                }
                Ok(())
            }
            Err(e) => self.fail(err(e, &dst)),
        }
    }

    /// Whether the move may take `src` away: everything in it now was copied, is still what it
    /// was then, and has a whole copy that is another file.
    fn all_copied(&self, src: &Path) -> Result<(), Error> {
        let mut open = vec![src.to_path_buf()];
        while let Some(p) = open.pop() {
            let Some((was, dst)) = self.copied.as_ref().and_then(|c| c.get(&p)) else {
                return Err(Error::Other(format!(
                    "{} appeared during the move: {} was copied, and left where it was",
                    p.display(),
                    src.display()
                )));
            };
            still(&p, was)?;
            let copy = Entry::from_path(dst)?;
            if (copy.dev, copy.ino) == (was.dev, was.ino)
                || copy.kind != was.kind
                || (!was.is_dir() && copy.size != was.size)
            {
                return Err(Error::Other(format!(
                    "{} has no whole copy: left where it was",
                    p.display()
                )));
            }
            if was.is_dir() {
                let list = |e| Error::io(hecate_satchel::core::vfs::Op::List, &p, e);
                for e in std::fs::read_dir(&p).map_err(list)? {
                    open.push(e.map_err(list)?.path());
                }
            }
        }
        Ok(())
    }

    fn remove(&mut self, p: &Path) -> Result<(), Error> {
        self.task.ctx.checkpoint()?;
        self.task.progress().set_current(p);
        let (dir, name) = split(p)?;
        match self
            .helper(Change::Delete { at: dir.join(&name) })?
            .remove(b(&dir), n(&name))
        {
            Ok(_) => {
                self.task.progress().add_file();
                Ok(())
            }
            Err(e) => self.fail(err(e, p)),
        }
    }

    /// Does one of the task's things, and counts it when nothing of it failed or was skipped.
    fn each(&mut self, one: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        let before = self.failed.len() + self.skipped;
        self.begun = false;
        one(self)?;
        self.done += usize::from(self.failed.len() + self.skipped == before);
        self.begun = false;
        Ok(())
    }

    /// What ended the task early, after what was done until then. A later password may be refused
    /// when the first one's changes are long made.
    fn halfway(&self, op: &AdminOp, why: Error) -> Error {
        let (all, done) = match op {
            AdminOp::Copy { sources, .. } => (sources.len(), "copied"),
            AdminOp::Move { sources, .. } => (sources.len(), "moved"),
            AdminOp::Delete { paths } => (paths.len(), "deleted"),
            AdminOp::Chmod { paths, .. } | AdminOp::Chown { paths, .. } => (paths.len(), "changed"),
            AdminOp::Mkdir { .. } | AdminOp::CreateFile { .. } | AdminOp::Rename { .. } => return why,
        };
        if why.is_cancelled() || (self.done == 0 && !self.begun) {
            return why;
        }
        let part = if self.begun { " and one in part" } else { "" };
        Error::Other(format!(
            "{} of {all} {done}{part}, then it stopped: {why}",
            self.done
        ))
    }

    /// Moves `s` into `dest`: by its name on one disk, or copied and then taken away.
    fn move_one(&mut self, s: &Path, dest: &Path) -> Result<(), Error> {
        self.task.ctx.checkpoint()?;
        let Some(name) = s.file_name() else { return Ok(()) };
        let (sdir, sname) = split(s)?;
        let to = dest.join(name);
        if same(s, &to) {
            // onto itself: nothing to do
            self.task.progress().add_file();
            return Ok(());
        }
        if lands_inside(s, &to) {
            self.fail((Error::unsupported(s, INSIDE_ITSELF), false))?;
            return Ok(());
        }
        if to.symlink_metadata().is_err() {
            match self
                .helper(Change::Rename {
                    from: sdir.join(&sname),
                    to: to.clone(),
                })?
                .rename(b(&sdir), n(&sname), b(dest), n(name), false)
            {
                Ok(()) => {
                    self.task.progress().add_file();
                    return Ok(());
                }
                Err(e) if kind(&e) == Kind::CrossDevice => {}
                Err(e) => {
                    self.fail(err(e, &to))?;
                    return Ok(());
                }
            }
        }
        // across disks, or the name is taken: copy (asking), then take the source
        let before = self.failed.len() + self.skipped;
        self.copied = Some(HashMap::new());
        self.copy(s, dest, name)?;
        if self.failed.len() + self.skipped == before {
            if let Err(e) = self.all_copied(s) {
                self.fail((e, false))?;
                return Ok(());
            }
            self.task.ctx.checkpoint()?;
            let gone = if writable(&sdir) {
                if s.is_dir() && !s.is_symlink() {
                    std::fs::remove_dir_all(s)
                } else {
                    std::fs::remove_file(s)
                }
                .map_err(|e| (Error::io(hecate_satchel::core::vfs::Op::Remove, s, e), false))
            } else {
                self.helper(Change::Delete {
                    at: sdir.join(&sname),
                })?
                .remove(b(&sdir), n(&sname))
                .map(|_| ())
                .map_err(|e| err(e, s))
            };
            if let Err(e) = gone {
                self.fail(e)?;
            }
        }
        Ok(())
    }

    fn run(&mut self, op: &AdminOp) -> Result<(), Error> {
        match op {
            AdminOp::Copy { sources, dest } => {
                let dest = dest
                    .canonicalize()
                    .map_err(|e| Error::io(hecate_satchel::core::vfs::Op::Stat, dest, e))?;
                self.measure(sources);
                for s in sources {
                    let Some(name) = s.file_name() else { continue };
                    if lands_inside(s, &dest.join(name)) {
                        self.fail((Error::unsupported(s, INSIDE_ITSELF), false))?;
                        continue;
                    }
                    self.each(|r| r.copy(s, &dest, name))?;
                }
            }
            AdminOp::Move { sources, dest } => {
                let dest = dest
                    .canonicalize()
                    .map_err(|e| Error::io(hecate_satchel::core::vfs::Op::Stat, dest, e))?;
                self.measure(sources);
                for s in sources {
                    self.each(|r| r.move_one(s, &dest))?;
                }
            }
            AdminOp::Mkdir { path } => {
                let (dir, name) = split(path)?;
                if let Err(e) =
                    self.helper(Change::Folder { at: dir.join(&name) })?
                        .make_dir(b(&dir), n(&name), 0o755)
                {
                    self.fail(err(e, path))?;
                }
            }
            AdminOp::CreateFile { path, data } => {
                let (dir, name) = split(path)?;
                let fd = rustix::fs::memfd_create("satchel-new-file", rustix::fs::MemfdFlags::CLOEXEC)
                    .map_err(|e| Error::Other(format!("a buffer for {}: {e}", path.display())))?;
                let mut f = File::from(fd);
                f.write_all(data)
                    .and_then(|_| f.rewind())
                    .map_err(|e| Error::Other(format!("a buffer for {}: {e}", path.display())))?;
                if let Err(e) = self
                    .helper(Change::Write {
                        to: dir.join(&name),
                        replace: false,
                    })?
                    .copy(b(&dir), n(&name), Fd::from(f.as_fd()), false)
                {
                    self.fail(err(e, path))?;
                }
            }
            AdminOp::Rename { from, to } => {
                let (fd, fname) = split(from)?;
                let (td, tname) = split(to)?;
                if let Err(e) = self
                    .helper(Change::Rename {
                        from: fd.join(&fname),
                        to: td.join(&tname),
                    })?
                    .rename(b(&fd), n(&fname), b(&td), n(&tname), false)
                {
                    self.fail(err(e, to))?;
                }
            }
            AdminOp::Delete { paths } => {
                self.task
                    .progress()
                    .files_total
                    .store(paths.len() as u64, std::sync::atomic::Ordering::Relaxed);
                for p in paths {
                    self.each(|r| r.remove(p))?;
                }
            }
            AdminOp::Chmod { paths, spec } => {
                for p in paths {
                    self.each(|r| {
                        r.task.ctx.checkpoint()?;
                        let Ok(m) = p.symlink_metadata() else {
                            return Ok(());
                        };
                        let (dir, name) = split(p)?;
                        let mode = spec.apply(m.mode(), m.is_dir());
                        if let Err(e) = r
                            .helper(Change::Chmod {
                                at: dir.join(&name),
                                mode,
                            })?
                            .chmod(b(&dir), n(&name), mode)
                        {
                            r.fail(err(e, p))?;
                        }
                        Ok(())
                    })?;
                }
            }
            AdminOp::Chown { paths, uid, gid } => {
                for p in paths {
                    self.each(|r| {
                        r.task.ctx.checkpoint()?;
                        let (dir, name) = split(p)?;
                        if let Err(e) = r
                            .helper(Change::Chown {
                                at: dir.join(&name),
                                uid: uid.unwrap_or(KEEP),
                                gid: gid.unwrap_or(KEEP),
                            })?
                            .chown(b(&dir), n(&name), uid.unwrap_or(KEEP), gid.unwrap_or(KEEP))
                        {
                            r.fail(err(e, p))?;
                        }
                        Ok(())
                    })?;
                }
            }
        }
        Ok(())
    }

    /// Totals for the progress bar.
    fn measure(&self, sources: &[PathBuf]) {
        fn walk(p: &Path, bytes: &mut u64, files: &mut u64) {
            let Ok(m) = p.symlink_metadata() else { return };
            *files += 1;
            if m.is_dir() {
                for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                    walk(&e.path(), bytes, files);
                }
            } else {
                *bytes += m.len();
            }
        }
        let (mut bytes, mut files) = (0, 0);
        for s in sources {
            walk(s, &mut bytes, &mut files);
        }
        let p = self.task.progress();
        p.bytes_total.store(bytes, std::sync::atomic::Ordering::Relaxed);
        p.files_total.store(files, std::sync::atomic::Ordering::Relaxed);
    }
}

impl CustomJob for AdminJob {
    fn title(&self) -> String {
        self.op.title()
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.op.touched()
    }

    fn as_root(&self) -> bool {
        true
    }

    fn run(&mut self, task: &TaskCtx) -> Outcome {
        let fatal = |e: Error| Outcome {
            fatal: Some(e),
            ..Outcome::default()
        };
        let conn = match zbus::blocking::Connection::system() {
            Ok(c) => c,
            Err(e) => return fatal(Error::Other(format!("no system bus for the admin helper: {e}"))),
        };
        let h = match HelperProxyBlocking::new(&conn) {
            Ok(h) => h,
            Err(e) => return fatal(Error::Other(format!("the admin helper: {e}"))),
        };
        sort(&mut self.op);
        let mut r = Run {
            h,
            task,
            failed: Vec::new(),
            skipped: 0,
            rest: [None, None],
            made: HashSet::new(),
            copied: None,
            ahead: parts(&changes(&self.op))
                .into_iter()
                .map(|p| (p.to_vec(), Allowed::new(p)))
                .collect(),
            now: Allowed::default(),
            done: 0,
            begun: false,
        };
        let end = r.run(&self.op);
        let fatal = end.err().map(|e| r.halfway(&self.op, e));
        Outcome {
            // root's changes are not undoable
            record: None,
            failed: r.failed,
            fatal,
            skipped: r.skipped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_the_user_can_do_stay_theirs_and_nix_paths_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let mine = t.path().join("f");
        std::fs::write(&mine, "x").unwrap();
        let job = Job::Copy {
            sources: vec![mine.clone()],
            dest: t.path().to_path_buf(),
            opts: Default::default(),
        };
        assert!(matches!(needs_root(&job), Ok(None)));
        let job = Job::Chmod {
            paths: vec![mine],
            spec: ModeSpec::Set(0o600),
            recursive: false,
        };
        assert!(matches!(needs_root(&job), Ok(None)));
        // the store is never writable, and the reason is the helper's
        let job = Job::Mkdir {
            path: "/nix/store/new".into(),
        };
        if !writable(Path::new("/nix/store")) {
            let e = needs_root(&job).unwrap_err();
            assert!(e.contains("Nix store"), "{e}");
        }
    }

    #[test]
    fn titles_say_what_root_will_do() {
        let op = AdminOp::Delete {
            paths: vec!["/srv/a".into(), "/srv/b".into()],
        };
        assert_eq!(op.title(), "delete 2 items for good");
        let op = AdminOp::Move {
            sources: vec!["/home/d/x.conf".into()],
            dest: "/etc/cakeos".into(),
        };
        assert_eq!(
            op.touched(),
            [
                PathBuf::from("/etc/cakeos/x.conf"),
                PathBuf::from("/home/d/x.conf")
            ]
        );
    }

    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    type Ran = (hecate_satchel::core::tasks::TaskInfo, Vec<String>, Option<String>);

    /// Runs `op` as a task through the helper on a private bus (with a fake polkit that says
    /// yes, and as whoever runs the test, so only what that user may do works). `answer` gets
    /// every question; `None` when there is no bus to run on.
    fn run_answering(
        op: AdminOp,
        answer: impl Fn(&Conflict) -> Choice + Send + Sync + 'static,
    ) -> Option<Ran> {
        Some(run_asking(op, answer)?.0)
    }

    /// The same, with what each password prompt said.
    fn run_asking(
        op: AdminOp,
        answer: impl Fn(&Conflict) -> Choice + Send + Sync + 'static,
    ) -> Option<(Ran, Vec<String>)> {
        run_rigged(op, answer, |_| {})
    }

    /// Says no to prompt number `n` and every later one.
    fn refuse_from(rig: &hecate_satchel_helper::testing::Rig, n: usize) {
        let (deny, mut asked) = (rig.deny.clone(), 0);
        *rig.during.lock().unwrap() = Some(Box::new(move || {
            asked += 1;
            if asked >= n {
                let all = hecate_satchel_helper::names::ACTIONS.map(String::from);
                deny.lock().unwrap().extend(all);
            }
        }));
    }

    /// The same, on a bus that `rigged` changed first.
    fn run_rigged(
        op: AdminOp,
        answer: impl Fn(&Conflict) -> Choice + Send + Sync + 'static,
        rigged: impl FnOnce(&hecate_satchel_helper::testing::Rig),
    ) -> Option<(Ran, Vec<String>)> {
        use hecate_satchel::core::tasks::{Scheduler, TaskEvent};
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = zbus::block_on(hecate_satchel_helper::testing::rig())?;
        rigged(&rig);
        // SAFETY: only these tests read the system bus address, and they run one at a time
        unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &rig.bus.address) };
        let (tx, rx) = std::sync::mpsc::channel();
        let sched = Scheduler::new(1, move |ev| match ev {
            TaskEvent::Finished(f) => {
                let _ = tx.send(*f);
            }
            TaskEvent::Ask { conflict, reply, .. } => reply.send(Resolution {
                choice: answer(&conflict),
                apply_to_rest: false,
            }),
            _ => {}
        });
        sched.submit(Job::Custom(Box::new(AdminJob { op })));
        let f = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        let ran = (
            f.info,
            f.failed.iter().map(|e| e.to_string()).collect(),
            f.fatal.map(|e| e.to_string()),
        );
        // the yes ends with the task
        let over = || rig.idle.expired(std::time::Duration::ZERO);
        let wait = std::time::Duration::from_millis(20);
        assert!((0..200).any(|_| over() || {
            std::thread::sleep(wait);
            false
        }));
        let said = rig.said.lock().unwrap().clone();
        Some((ran, said))
    }

    fn run_as_root(op: AdminOp) -> Option<Ran> {
        run_answering(op, |c| panic!("no question expected: {}", c.dst.display()))
    }

    /// Every path below `dir` with its text (`None` for a folder or a link), sorted.
    fn tree(dir: &Path) -> Vec<(PathBuf, Option<String>)> {
        let mut out = vec![];
        let mut open = vec![dir.to_path_buf()];
        while let Some(d) = open.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let t = e.file_type().unwrap();
                if t.is_dir() {
                    open.push(e.path());
                }
                let text = t.is_file().then(|| std::fs::read_to_string(e.path()).unwrap());
                out.push((e.path().strip_prefix(dir).unwrap().to_path_buf(), text));
            }
        }
        out.sort();
        out
    }

    fn base() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        (t, base)
    }

    fn moving(source: PathBuf, dest: PathBuf) -> AdminOp {
        AdminOp::Move {
            sources: vec![source],
            dest,
        }
    }

    fn files(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
        std::fs::create_dir_all(dir).unwrap();
        for n in names {
            std::fs::write(dir.join(n), "new").unwrap();
        }
        names.iter().map(|n| dir.join(n)).collect()
    }

    /// One password per task, whatever the task has to do on the way.
    #[test]
    fn a_task_asks_for_the_password_once() {
        let (_t, base) = base();
        let from = base.join("from");
        let to = base.join("to");
        let mut sources = files(&from, &["a", "b", "c.txt"]);
        files(&from.join("d/deep"), &["x", "y"]);
        sources.push(from.join("d"));
        files(&to, &["a", "c.txt"]);
        files(&to.join("d/deep"), &["x"]);
        let copy = AdminOp::Copy {
            sources: sources.clone(),
            dest: to.clone(),
        };
        let paths = vec![to.join("a"), to.join("b")];
        for (what, op, choice) in [
            ("overwrite", copy.clone(), Choice::Overwrite),
            ("keep both", copy, Choice::KeepBoth),
            (
                "in place",
                AdminOp::Copy {
                    sources: paths.clone(),
                    dest: to.clone(),
                },
                Choice::Cancel,
            ),
            (
                "chmod",
                AdminOp::Chmod {
                    paths: paths.clone(),
                    spec: ModeSpec::Set(0o600),
                },
                Choice::Cancel,
            ),
            (
                "chown",
                AdminOp::Chown {
                    paths: paths.clone(),
                    uid: Some(rustix::process::geteuid().as_raw()),
                    gid: None,
                },
                Choice::Cancel,
            ),
            ("delete", AdminOp::Delete { paths }, Choice::Cancel),
            (
                "move",
                AdminOp::Move {
                    sources,
                    dest: to.clone(),
                },
                Choice::Overwrite,
            ),
        ] {
            let Some(((_, failed, fatal), said)) = run_asking(op, move |_| choice) else {
                return;
            };
            assert_eq!((failed, fatal), (vec![], None), "{what}");
            assert_eq!(said.len(), 1, "{what}: {said:#?}");
        }
        assert!(to.join("c (1).txt").exists() && to.join("d (1)/deep/y").exists());
        assert!(to.join("a (1)").exists() && to.join("b (1)").exists());
        assert_eq!(tree(&from), []);
    }

    /// Cancelled while the password box is open: the password that still comes changes nothing.
    #[test]
    fn a_yes_after_the_cancel_changes_nothing() {
        use hecate_satchel::core::tasks::{Scheduler, TaskEvent};
        let (_t, base) = base();
        let from = base.join("from");
        let to = base.join("to");
        let sources = files(&from, &["a", "b"]);
        std::fs::create_dir(&to).unwrap();
        let before = tree(&base);
        let (from, a) = (from.clone(), sources[0].clone());
        for (what, op) in [
            (
                "copy",
                AdminOp::Copy {
                    sources: sources.clone(),
                    dest: to.clone(),
                },
            ),
            (
                "move",
                AdminOp::Move {
                    sources: sources.clone(),
                    dest: to.clone(),
                },
            ),
            ("delete", AdminOp::Delete { paths: sources }),
            ("mkdir", AdminOp::Mkdir { path: to.join("new") }),
            (
                "create",
                AdminOp::CreateFile {
                    path: to.join("new"),
                    data: vec![],
                },
            ),
            (
                "rename",
                AdminOp::Rename {
                    from: a.clone(),
                    to: from.join("z"),
                },
            ),
        ] {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let Some(rig) = zbus::block_on(hecate_satchel_helper::testing::rig()) else {
                return;
            };
            // SAFETY: as in `run_asking`
            unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &rig.bus.address) };
            let (tx, rx) = std::sync::mpsc::channel();
            let sched = std::sync::Arc::new(Scheduler::new(1, move |ev| {
                if let TaskEvent::Finished(f) = ev {
                    let _ = tx.send(*f);
                }
            }));
            let cancel = sched.clone();
            *rig.during.lock().unwrap() = Some(Box::new(move || cancel.cancel_all()));
            sched.submit(Job::Custom(Box::new(AdminJob { op })));
            let f = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
            assert_eq!(rig.said.lock().unwrap().len(), 1, "{what}");
            assert_eq!(tree(&base), before, "{what}");
            assert!(matches!(f.fatal, Some(Error::Cancelled)), "{what}: {:?}", f.fatal);
            *rig.during.lock().unwrap() = None;
        }
    }

    /// Outside the folders people keep files in, every name is in a prompt, so many take a few.
    #[test]
    fn a_task_too_long_for_one_prompt_asks_for_each_part() {
        let (_t, base) = base();
        let names: Vec<_> = (0..60).map(|n| format!("file-{n}-{}", "n".repeat(60))).collect();
        let sources = files(
            &base.join("from"),
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let to = base.join("to");
        std::fs::create_dir(&to).unwrap();
        let op = AdminOp::Copy {
            sources,
            dest: to.clone(),
        };
        let Some(((_, failed, fatal), said)) = run_asking(op, |_| Choice::Cancel) else {
            return;
        };
        assert_eq!((failed, fatal), (vec![], None));
        assert!((2..=3).contains(&said.len()), "{said:#?}");
        for n in &names {
            let named = said.iter().filter(|s| s.contains(&format!("“{n}”"))).count();
            assert_eq!(named, 1, "{n}: {said:#?}");
            assert!(to.join(n).exists());
        }
    }

    /// The second password is refused: what the first was for is done, and the task says so.
    #[test]
    fn a_task_refused_halfway_says_what_was_done() {
        let (_t, base) = base();
        let names: Vec<_> = (0..40).map(|n| format!("{n}-{}", "n".repeat(90))).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let to = base.join("to");
        for what in ["copied", "moved", "deleted", "changed"] {
            let sources = files(&base.join(what), &names);
            let _ = std::fs::remove_dir_all(&to);
            std::fs::create_dir(&to).unwrap();
            let op = match what {
                "copied" => AdminOp::Copy {
                    sources: sources.clone(),
                    dest: to.clone(),
                },
                "moved" => AdminOp::Move {
                    sources: sources.clone(),
                    dest: to.clone(),
                },
                "deleted" => AdminOp::Delete {
                    paths: sources.clone(),
                },
                _ => AdminOp::Chmod {
                    paths: sources.clone(),
                    spec: ModeSpec::Set(0o600),
                },
            };
            let Some(((_, failed, fatal), said)) =
                run_rigged(op, |_| panic!("no question expected"), |rig| refuse_from(rig, 2))
            else {
                return;
            };
            assert_eq!((said.len(), failed), (2, vec![]), "{what}");
            let done = match what {
                "copied" | "moved" => tree(&to).len(),
                "deleted" => 40 - tree(&base.join(what)).len(),
                _ => {
                    let set = |p: &&PathBuf| p.metadata().unwrap().mode() & 0o777 == 0o600;
                    sources.iter().filter(set).count()
                }
            };
            assert!((1..40).contains(&done), "{what}: {done}");
            assert_eq!(
                fatal.unwrap(),
                format!("{done} of 40 {what}, then it stopped: not allowed: the password wasn't given")
            );
        }
        // refused at once: nothing was done, and nothing else is said
        let paths = files(&base.join("x"), &["a", "b"]);
        let ((_, _, fatal), _) = run_rigged(
            AdminOp::Delete { paths },
            |_| Choice::Skip,
            |rig| refuse_from(rig, 1),
        )
        .unwrap();
        assert_eq!(fatal.unwrap(), "not allowed: the password wasn't given");
    }

    /// Two folders, picked in turns: each is one prompt.
    #[test]
    fn a_long_task_asks_by_folder() {
        let (_t, base) = base();
        let names: Vec<_> = (0..20).map(|n| format!("{n}-{}", "n".repeat(40))).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let [a, b] = ["a", "b"].map(|d| files(&base.join(format!("{d}-{}", "d".repeat(90))), &names));
        let paths = a.into_iter().zip(b).flat_map(|(a, b)| [a, b]).collect();
        let Some(((_, failed, fatal), said)) = run_asking(AdminOp::Delete { paths }, |_| Choice::Skip) else {
            return;
        };
        assert_eq!((failed, fatal), (vec![], None));
        assert_eq!(said.len(), 2, "{said:#?}");
    }

    /// Cancelled when all is copied and nothing is taken away yet.
    #[test]
    fn a_move_cancelled_before_it_takes_the_source_away_keeps_it() {
        use hecate_satchel::core::tasks::{Scheduler, TaskEvent};
        let (_t, base) = base();
        let (from, to) = (base.join("from/d"), base.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(to.join("d")).unwrap();
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rig) = zbus::block_on(hecate_satchel_helper::testing::rig()) else {
            return;
        };
        // SAFETY: as in `run_rigged`
        unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &rig.bus.address) };
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::OnceLock::<std::sync::Arc<Scheduler>>::new());
        let all = cancel.clone();
        let sched = std::sync::Arc::new(Scheduler::new(1, move |ev| match ev {
            TaskEvent::Finished(f) => {
                let _ = tx.send(*f);
            }
            // an empty folder onto an empty one: after this question only the removal is left
            TaskEvent::Ask { reply, .. } => {
                all.wait().cancel_all();
                reply.send(Resolution {
                    choice: Choice::Merge,
                    apply_to_rest: false,
                });
            }
            _ => {}
        }));
        let _ = cancel.set(sched.clone());
        sched.submit(Job::Custom(Box::new(AdminJob {
            op: moving(from.clone(), to),
        })));
        let f = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert!(matches!(f.fatal, Some(Error::Cancelled)), "{:?}", f.fatal);
        assert!(from.exists());
    }

    /// Two sources of one name: the second meets the first.
    #[test]
    fn two_sources_of_one_name_ask_for_the_password_once() {
        let (_t, base) = base();
        let to = base.join("to");
        std::fs::create_dir(&to).unwrap();
        let mut sources = files(&base.join("1"), &["same"]);
        sources.extend(files(&base.join("2"), &["same"]));
        let op = AdminOp::Copy { sources, dest: to };
        let Some(((_, failed, _), said)) = run_asking(op, |_| Choice::Overwrite) else {
            return;
        };
        assert_eq!(failed, Vec::<String>::new());
        assert_eq!(said.len(), 1, "{said:#?}");
    }

    /// What needs nothing from root asks for nothing.
    #[test]
    fn a_task_with_nothing_to_do_asks_for_no_password() {
        let (_t, base) = base();
        let sources = files(&base, &["a"]);
        let op = AdminOp::Move {
            sources: sources.clone(),
            dest: base.clone(),
        };
        let Some((_, said)) = run_asking(op, |_| Choice::Overwrite) else {
            return;
        };
        assert_eq!(said, Vec::<String>::new());
        let other = files(&base.join("other"), &["a"]);
        let op = AdminOp::Copy {
            sources: other,
            dest: base.clone(),
        };
        let (_, said) = run_asking(op, |_| Choice::Skip).unwrap();
        assert_eq!(said, Vec::<String>::new());
    }

    /// Cut and pasted where it already is, by its own path or another one.
    #[test]
    fn a_move_onto_itself_as_root_leaves_everything() {
        let (_t, base) = base();
        std::fs::create_dir_all(base.join("in/d")).unwrap();
        std::fs::write(base.join("in/f"), "precious").unwrap();
        std::fs::write(base.join("in/d/f"), "precious").unwrap();
        std::os::unix::fs::symlink("in", base.join("via")).unwrap();
        let before = tree(&base);
        for name in ["f", "d"] {
            for (from, to) in [("in", "in"), ("via", "in"), ("in", "via")] {
                for choice in [Choice::Overwrite, Choice::Merge] {
                    let op = moving(base.join(from).join(name), base.join(to));
                    let Some((_, failed, fatal)) = run_answering(op, move |_| choice) else {
                        return;
                    };
                    assert_eq!(tree(&base), before, "{name} {from} {to} {choice:?}");
                    assert!(failed.is_empty() && fatal.is_none(), "{failed:?} {fatal:?}");
                }
            }
        }
    }

    #[test]
    fn a_copy_onto_itself_as_root_is_numbered() {
        let (_t, base) = base();
        std::fs::write(base.join("f"), "x").unwrap();
        let op = AdminOp::Copy {
            sources: vec![base.join("f")],
            dest: base.clone(),
        };
        let Some((_, failed, _)) = run_as_root(op) else {
            return;
        };
        assert!(failed.is_empty(), "{failed:?}");
        let x = Some("x".to_string());
        assert_eq!(tree(&base), [("f".into(), x.clone()), ("f (1)".into(), x)]);
    }

    /// The name that is taken is another name of the same file, at the top and in a folder.
    #[test]
    fn a_move_as_root_over_a_hard_link_to_the_same_file_loses_neither_name() {
        for source in ["a/d/f", "a/d"] {
            let (_t, base) = base();
            std::fs::create_dir_all(base.join("a/d")).unwrap();
            std::fs::create_dir_all(base.join("b/d")).unwrap();
            std::fs::write(base.join("a/d/f"), "x").unwrap();
            std::fs::hard_link(base.join("a/d/f"), base.join("b/d/f")).unwrap();
            let before = tree(&base);
            let dest = base
                .join(source.replacen('a', "b", 1))
                .parent()
                .unwrap()
                .to_path_buf();
            let Some((..)) = run_answering(moving(base.join(source), dest), |_| Choice::Overwrite) else {
                return;
            };
            assert_eq!(tree(&base), before, "{source}");
        }
    }

    #[test]
    fn a_folder_moved_as_root_over_a_link_to_itself_stays() {
        let (_t, base) = base();
        std::fs::create_dir_all(base.join("a/d")).unwrap();
        std::fs::create_dir(base.join("b")).unwrap();
        std::os::unix::fs::symlink("../a/d", base.join("b/d")).unwrap();
        let before = tree(&base);
        let op = moving(base.join("a/d"), base.join("b"));
        let Some((_, failed, _)) = run_answering(op, |_| Choice::Merge) else {
            return;
        };
        assert_eq!(tree(&base), before);
        assert_eq!(failed.len(), 1, "{failed:?}");
    }

    /// A mount for as long as it is held; `None` where the test may not mount.
    struct Mounted(PathBuf);

    impl Mounted {
        fn new(args: &[&OsStr], at: PathBuf) -> Option<Self> {
            let out = std::process::Command::new("mount").args(args).arg(&at).output();
            out.is_ok_and(|o| o.status.success()).then_some(Mounted(at))
        }
    }

    impl Drop for Mounted {
        fn drop(&mut self) {
            let _ = std::process::Command::new("umount").arg(&self.0).status();
        }
    }

    /// One folder in two places, by a bind mount (the same device and inode) and by an overlay
    /// (another device): what is moved from one to the other is the same file.
    #[test]
    fn a_move_as_root_between_two_views_of_a_folder_loses_nothing() {
        for overlay in [false, true] {
            for source in ["real/f", "real/d"] {
                let (_t, base) = base();
                for d in ["real/d", "low", "work", "view"] {
                    std::fs::create_dir_all(base.join(d)).unwrap();
                }
                std::fs::write(base.join("real/f"), "precious").unwrap();
                std::fs::write(base.join("real/d/f"), "precious").unwrap();
                let before = tree(&base.join("real"));
                let view = base.join("view");
                let at = |d: &str| base.join(d).display().to_string();
                let options = format!(
                    "lowerdir={},upperdir={},workdir={}",
                    at("low"),
                    at("real"),
                    at("work")
                );
                let mounted = if overlay {
                    let args = ["-t", "overlay", "overlay", "-o", &options].map(OsStr::new);
                    Mounted::new(&args, view.clone())
                } else {
                    Mounted::new(&["--bind".as_ref(), base.join("real").as_ref()], view.clone())
                };
                if mounted.is_none() {
                    eprintln!("skipped: no mount here (overlay: {overlay})");
                    continue;
                }
                let op = moving(base.join(source), view);
                let ran = run_answering(op, |_| Choice::Overwrite);
                drop(mounted);
                if ran.is_none() {
                    return;
                }
                assert_eq!(tree(&base.join("real")), before, "{source}, overlay: {overlay}");
            }
        }
    }

    /// The same for a folder that goes into itself: the path to the mount doesn't say so.
    #[test]
    fn a_folder_copied_into_itself_through_a_mount_as_root_ends() {
        let (_t, base) = base();
        std::fs::create_dir_all(base.join("a/sub")).unwrap();
        std::fs::create_dir(base.join("view")).unwrap();
        let sub = base.join("a/sub");
        let bind = ["--bind".as_ref(), sub.as_os_str()];
        let Some(mounted) = Mounted::new(&bind, base.join("view")) else {
            eprintln!("skipped: no mount here");
            return;
        };
        let op = AdminOp::Copy {
            sources: vec![base.join("a")],
            dest: base.join("view"),
        };
        let ran = run_as_root(op);
        drop(mounted);
        let Some((_, failed, _)) = ran else { return };
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(tree(&base).len() < 8, "{:?}", tree(&base));
    }

    /// What was written to the source after it was copied isn't in the copy.
    #[test]
    fn a_source_that_changes_during_a_move_as_root_is_kept() {
        for add in [false, true] {
            let (_t, base) = base();
            std::fs::create_dir_all(base.join("a/d")).unwrap();
            std::fs::create_dir_all(base.join("b/d")).unwrap();
            for f in ["a/d/1", "a/d/2", "b/d/1", "b/d/2"] {
                std::fs::write(base.join(f), f).unwrap();
            }
            let first = std::sync::Mutex::new(None::<PathBuf>);
            let changed = base.join("a/d/new");
            let op = moving(base.join("a/d"), base.join("b"));
            let Some((_, failed, _)) = run_answering(op, move |c| {
                if !c.is_folders() {
                    let mut first = first.lock().unwrap();
                    match &*first {
                        // the second file: the first is copied by now
                        Some(f) => std::fs::write(if add { &changed } else { f }, "newer").unwrap(),
                        None => *first = Some(c.src.clone()),
                    }
                }
                Choice::Overwrite
            }) else {
                return;
            };
            let kept = tree(&base.join("a"));
            assert!(
                kept.iter().any(|(_, t)| t.as_deref() == Some("newer")),
                "{kept:?}"
            );
            assert_eq!(failed.len(), 1, "{failed:?}");
        }
    }

    #[test]
    fn a_folder_is_not_put_into_itself_as_root() {
        for via in ["a/sub", "link"] {
            for cut in [false, true] {
                let (_t, base) = base();
                std::fs::create_dir_all(base.join("a/sub")).unwrap();
                std::fs::write(base.join("a/f"), "x").unwrap();
                std::os::unix::fs::symlink("a/sub", base.join("link")).unwrap();
                let before = tree(&base);
                let (sources, dest) = (vec![base.join("a")], base.join(via));
                let op = if cut {
                    AdminOp::Move { sources, dest }
                } else {
                    AdminOp::Copy { sources, dest }
                };
                let Some((_, failed, _)) = run_as_root(op) else {
                    return;
                };
                assert!(tree(&base) == before, "{via} {cut}: the tree changed");
                assert_eq!(failed.len(), 1, "{failed:?}");
                assert!(failed[0].contains("inside itself"), "{failed:?}");
            }
        }
    }

    #[test]
    fn a_tree_is_copied_through_the_helper_and_the_task_says_as_root() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("src/sub")).unwrap();
        std::fs::write(base.join("src/a.txt"), "aaa").unwrap();
        std::fs::write(base.join("src/sub/b.txt"), "bb").unwrap();
        std::os::unix::fs::symlink("a.txt", base.join("src/link")).unwrap();
        std::fs::create_dir(base.join("dest")).unwrap();
        let op = AdminOp::Copy {
            sources: vec![base.join("src")],
            dest: base.join("dest"),
        };
        let Some((info, failed, fatal)) = run_as_root(op) else {
            return;
        };
        assert!(info.as_root);
        assert_eq!(fatal, None);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("links aren't copied as root"));
        assert_eq!(
            std::fs::read_to_string(base.join("dest/src/a.txt")).unwrap(),
            "aaa"
        );
        assert_eq!(
            std::fs::read_to_string(base.join("dest/src/sub/b.txt")).unwrap(),
            "bb"
        );
        assert_eq!(info.bytes_done, 5);

        let op = AdminOp::Delete {
            paths: vec![base.join("dest/src")],
        };
        let (_, failed, fatal) = run_as_root(op).unwrap();
        assert!(failed.is_empty() && fatal.is_none(), "{failed:?} {fatal:?}");
        assert!(!base.join("dest/src").exists());
    }
}
