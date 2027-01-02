//! Admin operations (plan part 8, "Admin"): what lands in a folder Satchel's user can't write,
//! or changes root's files, goes through `hecate-satchel-helper` on the system bus, which asks
//! polkit (and so the user's password) once per verb and batch. Each run is a task like any
//! other, shown "as root" in the task list.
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

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use hecate_satchel::core::ops::{Choice, Conflict, ModeSpec, Resolution, names::keep_both_on_disk};
use hecate_satchel::core::tasks::{CustomJob, Job, Outcome, TaskCtx};
use hecate_satchel::core::vfs::{Entry, Error};
use hecate_satchel_helper::client::{HelperProxyBlocking, Kind, kind, message};
use hecate_satchel_helper::safe::{Real, managed};
use hecate_satchel_helper::service::KEEP;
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
}

impl Run<'_> {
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
        let mut name = name.to_os_string();
        let mut dst = dir.join(&name);
        let mut replace = false;
        if dst.symlink_metadata().is_ok() {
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
            let exists_as_dir = replace && dst.is_dir();
            if !exists_as_dir && let Err(e) = self.h.make_dir(b(dir), n(&name), meta.mode() & 0o777) {
                return self.fail(err(e, &dst));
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
        match self.h.copy(b(dir), n(&name), Fd::from(file.as_fd()), replace) {
            Ok(bytes) => {
                self.task.progress().add_bytes(bytes);
                self.task.progress().add_file();
                Ok(())
            }
            Err(e) => self.fail(err(e, &dst)),
        }
    }

    fn remove(&mut self, p: &Path) -> Result<(), Error> {
        self.task.ctx.checkpoint()?;
        self.task.progress().set_current(p);
        let (dir, name) = split(p)?;
        match self.h.remove(b(&dir), n(&name)) {
            Ok(_) => {
                self.task.progress().add_file();
                Ok(())
            }
            Err(e) => self.fail(err(e, p)),
        }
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
                    self.copy(s, &dest, name)?;
                }
            }
            AdminOp::Move { sources, dest } => {
                let dest = dest
                    .canonicalize()
                    .map_err(|e| Error::io(hecate_satchel::core::vfs::Op::Stat, dest, e))?;
                self.measure(sources);
                for s in sources {
                    self.task.ctx.checkpoint()?;
                    let Some(name) = s.file_name() else { continue };
                    let (sdir, sname) = split(s)?;
                    let to = dest.join(name);
                    if to.symlink_metadata().is_err() {
                        match self.h.rename(b(&sdir), n(&sname), b(&dest), n(name), false) {
                            Ok(()) => {
                                self.task.progress().add_file();
                                continue;
                            }
                            Err(e) if kind(&e) == Kind::CrossDevice => {}
                            Err(e) => {
                                self.fail(err(e, &to))?;
                                continue;
                            }
                        }
                    }
                    // across disks, or the name is taken: copy (asking), then take the source
                    let before = self.failed.len() + self.skipped;
                    self.copy(s, &dest, name)?;
                    if self.failed.len() + self.skipped == before {
                        let gone = if writable(&sdir) {
                            if s.is_dir() && !s.is_symlink() {
                                std::fs::remove_dir_all(s)
                            } else {
                                std::fs::remove_file(s)
                            }
                            .map_err(|e| (Error::io(hecate_satchel::core::vfs::Op::Remove, s, e), false))
                        } else {
                            self.h
                                .remove(b(&sdir), n(&sname))
                                .map(|_| ())
                                .map_err(|e| err(e, s))
                        };
                        if let Err(e) = gone {
                            self.fail(e)?;
                        }
                    }
                }
            }
            AdminOp::Mkdir { path } => {
                let (dir, name) = split(path)?;
                if let Err(e) = self.h.make_dir(b(&dir), n(&name), 0o755) {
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
                if let Err(e) = self.h.copy(b(&dir), n(&name), Fd::from(f.as_fd()), false) {
                    self.fail(err(e, path))?;
                }
            }
            AdminOp::Rename { from, to } => {
                let (fd, fname) = split(from)?;
                let (td, tname) = split(to)?;
                if let Err(e) = self.h.rename(b(&fd), n(&fname), b(&td), n(&tname), false) {
                    self.fail(err(e, to))?;
                }
            }
            AdminOp::Delete { paths } => {
                self.task
                    .progress()
                    .files_total
                    .store(paths.len() as u64, std::sync::atomic::Ordering::Relaxed);
                for p in paths {
                    self.remove(p)?;
                }
            }
            AdminOp::Chmod { paths, spec } => {
                for p in paths {
                    self.task.ctx.checkpoint()?;
                    let Ok(m) = p.symlink_metadata() else { continue };
                    let (dir, name) = split(p)?;
                    let mode = spec.apply(m.mode(), m.is_dir());
                    if let Err(e) = self.h.chmod(b(&dir), n(&name), mode) {
                        self.fail(err(e, p))?;
                    }
                }
            }
            AdminOp::Chown { paths, uid, gid } => {
                for p in paths {
                    self.task.ctx.checkpoint()?;
                    let (dir, name) = split(p)?;
                    if let Err(e) = self
                        .h
                        .chown(b(&dir), n(&name), uid.unwrap_or(KEEP), gid.unwrap_or(KEEP))
                    {
                        self.fail(err(e, p))?;
                    }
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
        let mut r = Run {
            h,
            task,
            failed: Vec::new(),
            skipped: 0,
            rest: [None, None],
        };
        let end = r.run(&self.op);
        Outcome {
            // root's changes are not undoable
            record: None,
            failed: r.failed,
            fatal: end.err(),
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

    /// Runs `op` as a task through the helper on a private bus (with a fake polkit that says
    /// yes, and as whoever runs the test, so only what that user may do works).
    fn run_as_root(
        op: AdminOp,
    ) -> Option<(hecate_satchel::core::tasks::TaskInfo, Vec<String>, Option<String>)> {
        use hecate_satchel::core::tasks::{Scheduler, TaskEvent};
        let rig = zbus::block_on(hecate_satchel_helper::testing::rig())?;
        // SAFETY: only this test reads the system bus address, and it runs one at a time
        unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &rig.bus.address) };
        let (tx, rx) = std::sync::mpsc::channel();
        let sched = Scheduler::new(1, move |ev| {
            if let TaskEvent::Finished(f) = ev {
                let _ = tx.send(*f);
            }
        });
        sched.submit(Job::Custom(Box::new(AdminJob { op })));
        let f = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        Some((
            f.info,
            f.failed.iter().map(|e| e.to_string()).collect(),
            f.fatal.map(|e| e.to_string()),
        ))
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
