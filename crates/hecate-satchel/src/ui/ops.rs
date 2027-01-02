//! What turns into tasks and launches: paste (and drops), links, trash and delete, create,
//! rename, archives (extract, compress, change in place), opening files, the editor, the
//! terminal and shell commands.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use haiiro_iced::iced::{Point, Task};

use hecate_satchel::core::archive::{self, Archives, Compress, CompressOpts, Edit, Extract, Selection};
use hecate_satchel::core::clipboard::{ClipFiles, ClipOp};
use hecate_satchel::core::meta::Algo;
use hecate_satchel::core::open::{Decision, FileRef, RunKind, shell_command};
use hecate_satchel::core::ops::CopyOpts;
use hecate_satchel::core::tasks::{Job, LinkKind};
use hecate_satchel::core::vfs::Loc;

use super::bus;
use super::menu::{self, Act, DropAct, Item, Menu};
use super::prompt::{ConfirmFor, InputFor, PickFor, PickItem, Prompt};
use super::{App, Event, Message, Yank};
use crate::preview::{self, Plan};
use hecate_satchel::core::keys::Command as Cmd;

/// Builds an archive job again (after the password was asked for).
pub type Retry = Box<dyn Fn(&Arc<Archives>) -> Job>;

/// Reaps launched programs so they don't linger as zombies.
pub fn detach(children: Vec<Child>) {
    if children.is_empty() {
        return;
    }
    std::thread::Builder::new()
        .name("satchel-reap".into())
        .spawn(move || {
            for mut c in children {
                let _ = c.wait();
            }
        })
        .ok();
}

pub(super) fn spawn_detached(mut c: Command) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    detach(vec![c.spawn()?]);
    Ok(())
}

/// The archive file and the path inside it, for a location inside an archive.
fn in_archive(loc: &Loc) -> Option<(Loc, PathBuf)> {
    match loc {
        Loc::Archive { archive, inner } => Some(((**archive).clone(), inner.clone())),
        _ => None,
    }
}

pub(super) fn locals(locs: &[Loc]) -> Option<Vec<PathBuf>> {
    locs.iter().map(|l| l.as_local().map(Path::to_path_buf)).collect()
}

/// Free space an archive member's copy must leave on the runtime folder.
const OPEN_RESERVE: u64 = 64 << 20;

impl App {
    /// What a command acts on: the selection (with the visual range), else the cursor's file.
    pub fn targets(&self) -> Vec<Loc> {
        let t = self.tab();
        let mut sel: Vec<Loc> = t.selected.iter().cloned().collect();
        if let (Some(range), Some((_, unset)), Some(f)) = (t.visual_range(), t.visual, self.current()) {
            // a set, or a big folder selected whole takes the square of its size
            let range: HashSet<Loc> = range.filter_map(|i| f.loc_of(i)).collect();
            if unset {
                sel.retain(|s| !range.contains(s));
            } else {
                sel.extend(range.into_iter().filter(|l| !t.selected.contains(l)));
            }
        }
        if sel.is_empty() {
            return self.cursor_loc().into_iter().collect();
        }
        // in display order
        if let Some(f) = self.current() {
            let pos = |l: &Loc| {
                l.name()
                    .and_then(|n| f.index_of(&n.to_os_string()))
                    .unwrap_or(usize::MAX)
            };
            sel.sort_by_key(pos);
        }
        sel
    }

    /// Queues `job`. One that needs root asks first (and is queued, if the answer is yes, as an
    /// admin job): then 0, which no task has.
    pub fn submit(&mut self, job: Job) -> u64 {
        match crate::dbus::admin::needs_root(&job) {
            Ok(None) => {}
            Ok(Some(op)) => {
                let undo = if matches!(op, crate::dbus::admin::AdminOp::Delete { .. }) {
                    "for good, no trash"
                } else {
                    "it can't be undone"
                };
                self.prompt = Some(Prompt::Confirm {
                    title: format!("{} as root? it asks for your password; {undo}", op.title()),
                    detail: op
                        .touched()
                        .iter()
                        .take(6)
                        .map(|p| super::fmt::tilde(p))
                        .collect(),
                    danger: true,
                    purpose: ConfirmFor::AsRoot(Box::new(op)),
                });
                return 0;
            }
            Err(why) => {
                self.say(why, true);
                return 0;
            }
        }
        self.submit_now(job)
    }

    fn submit_now(&mut self, job: Job) -> u64 {
        let dir = super::tasks::job_dir(&job);
        // asked before it starts: a quick one can be over before the list is read again
        let holds: Vec<bool> = self.ejecting.iter().map(|e| e.waits_for(&job)).collect();
        let id = self.sched.submit(job);
        for (e, holds) in self.ejecting.iter_mut().zip(holds) {
            if holds {
                e.tasks.push(id);
            }
        }
        if let Some(d) = dir {
            self.task_dirs.insert(id, d);
        }
        id
    }

    /// `y` / `x`: remember the files and put them on the clipboard.
    pub fn yank(&mut self, cut: bool) {
        let locs = self.targets();
        if locs.is_empty() {
            return;
        }
        if cut && locs.iter().any(|l| !matches!(l, Loc::Local(_))) {
            self.say(
                "only files on disk can be cut; inside an archive or the trash, yank (y) copies out",
                true,
            );
            return;
        }
        if let (Some(wl), Some(paths)) = (&self.wl, locals(&locs)) {
            wl.copy(ClipFiles::new(
                if cut { ClipOp::Cut } else { ClipOp::Copy },
                paths,
            ));
        }
        let n = locs.len();
        self.yank = Some(Yank { locs, cut });
        let t = self.tab_mut();
        t.selected.clear();
        t.visual = None;
        self.say(
            format!("{} {}", if cut { "cut" } else { "yanked" }, super::fmt::items(n)),
            false,
        );
    }

    /// `p`: our yank, else the files another app put on the clipboard, else whatever it holds
    /// as a new file.
    pub fn paste(&mut self, force: bool) {
        let dest = self.tab().cwd.clone();
        if let Some(y) = &self.yank {
            let (locs, cut) = (y.locs.clone(), y.cut);
            self.paste_locs(dest, locs, cut, force);
            if cut {
                self.yank = None;
            }
            return;
        }
        match &self.wl {
            Some(wl) => {
                self.paste_wanted = Some((dest, force));
                wl.paste();
            }
            None => self.say("nothing yanked", false),
        }
    }

    /// The clipboard's files arrived (or there were none).
    pub fn on_pasted(&mut self, files: Option<ClipFiles>) {
        let Some((dest, force)) = self.paste_wanted.take() else {
            return;
        };
        match files {
            Some(f) if !f.paths.is_empty() => {
                let locs = f.paths.into_iter().map(Loc::Local).collect();
                self.paste_locs(dest, locs, f.op == ClipOp::Cut, force);
            }
            _ => {
                let offered = self.wl.as_ref().map(|w| w.offered()).unwrap_or_default();
                match hecate_satchel::core::clipboard::paste_as_file(&offered) {
                    Some((name, mime)) => {
                        self.paste_as = Some((dest, name.to_string()));
                        if let Some(wl) = &self.wl {
                            wl.read(mime);
                        }
                    }
                    None => self.say("the clipboard holds nothing to paste", false),
                }
            }
        }
    }

    /// The clipboard's bytes for "paste as file": asks what to call it.
    pub fn on_clipboard_data(&mut self, bytes: Vec<u8>) {
        let Some((dest, name)) = self.paste_as.take() else {
            return;
        };
        let Loc::Local(dir) = dest else {
            self.say("the clipboard's text goes in folders on disk", true);
            return;
        };
        let path = hecate_satchel::core::ops::names::free_on_disk(&dir, std::ffi::OsStr::new(&name));
        if self.prompt.is_some() {
            // something else is being asked by now: don't type over it, and don't lose it
            self.submit(Job::CreateFile { path, data: bytes });
            return;
        }
        let name = path.file_name().map(super::fmt::name).unwrap_or(name);
        let mut p = Prompt::input(
            InputFor::PasteAs {
                dir,
                bytes: Arc::new(bytes),
            },
            name,
        );
        if let Prompt::Input { line, .. } = &mut p {
            line.place(hecate_satchel::core::keys::RenameCursor::BeforeExt);
        }
        self.prompt = Some(p);
    }

    /// The name was typed: the clipboard's bytes become that file.
    pub fn paste_as(&mut self, dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err("a name can't be empty or hold a /".into());
        }
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err("that name is taken".into());
        }
        self.tab_mut()
            .cursors
            .insert(Loc::Local(dir.to_path_buf()), OsString::from(name));
        self.submit(Job::CreateFile {
            path,
            data: bytes.to_vec(),
        });
        Ok(())
    }

    pub fn paste_locs(&mut self, dest: Loc, locs: Vec<Loc>, cut: bool, force: bool) {
        if locs.is_empty() {
            return;
        }
        let id = match &dest {
            Loc::Local(d) => {
                if let Some(paths) = locals(&locs) {
                    if paths.iter().any(|p| d.starts_with(p)) {
                        self.say("a folder can't go inside itself", true);
                        return;
                    }
                    let opts = CopyOpts::default();
                    Some(self.submit(if cut {
                        Job::Move {
                            sources: paths,
                            dest: d.clone(),
                            opts,
                        }
                    } else {
                        Job::Copy {
                            sources: paths,
                            dest: d.clone(),
                            opts,
                        }
                    }))
                } else if let Some((archive, _)) = in_archive(&locs[0]) {
                    // Out of an archive: extract the yanked entries here.
                    let inner: Vec<PathBuf> = locs
                        .iter()
                        .filter_map(|l| match in_archive(l) {
                            Some((a, i)) if a == archive => Some(i),
                            _ => None,
                        })
                        .collect();
                    let d = d.clone();
                    let a = archive.clone();
                    let make: Retry = Box::new(move |arcs| {
                        Job::Custom(Box::new(Extract::new(
                            arcs.clone(),
                            a.clone(),
                            Selection::Items(inner.clone()),
                            d.clone(),
                        )))
                    });
                    let id = self.submit(make(&self.archives));
                    self.retry.insert(id, (archive, make));
                    Some(id)
                } else {
                    self.say("restoring from the trash isn't in this window yet", true);
                    None
                }
            }
            Loc::Archive { archive, inner } => match locals(&locs) {
                Some(sources) => {
                    let a = (**archive).clone();
                    let edit = Edit::Add {
                        sources,
                        into: inner.clone(),
                    };
                    Some(self.change_archive(a, edit))
                }
                None => {
                    self.say("only files on disk can go into an archive", true);
                    None
                }
            },
            Loc::Trash(_) => {
                self.say("to put files in the trash, use d", true);
                None
            }
        };
        if let (Some(id), true) = (id, force) {
            self.force_tasks.insert(id);
        }
    }

    fn change_archive(&mut self, archive: Loc, edit: Edit) -> u64 {
        let a = archive.clone();
        let make: Retry = Box::new(move |arcs| {
            Job::Custom(Box::new(archive::Change::new(
                arcs.clone(),
                a.clone(),
                edit.clone(),
            )))
        });
        let id = self.submit(make(&self.archives));
        self.retry.insert(id, (archive, make));
        id
    }

    /// `-`, `_`, `Ctrl+-`: links to the yanked files here.
    pub fn link(&mut self, kind: LinkKind) {
        let Some(y) = &self.yank else {
            self.say("yank something to link to first", false);
            return;
        };
        let (Some(sources), Loc::Local(dest)) = (locals(&y.locs), self.tab().cwd.clone()) else {
            self.say("links go between files on disk", true);
            return;
        };
        self.submit(Job::Link { sources, dest, kind });
    }

    /// `d` and `D`.
    pub fn remove(&mut self, permanently: bool, force: bool) {
        let locs = self.targets();
        if locs.is_empty() {
            return;
        }
        if let Some((archive, _)) = in_archive(&locs[0]) {
            let paths: Vec<PathBuf> = locs.iter().filter_map(in_archive).map(|(_, i)| i).collect();
            let detail = paths
                .iter()
                .take(6)
                .map(|p| super::fmt::name(p.as_os_str()))
                .collect();
            self.prompt = Some(Prompt::Confirm {
                title: format!(
                    "delete {} inside {} for good? this rewrites the archive and can't be undone",
                    super::fmt::items(paths.len()),
                    archive.name().map(super::fmt::name).unwrap_or_default()
                ),
                detail,
                danger: true,
                purpose: ConfirmFor::ArchiveDelete { archive, paths },
            });
            return;
        }
        if locs.iter().any(super::trash::is_trash) {
            self.delete_from_trash();
            return;
        }
        let Some(paths) = locals(&locs) else {
            return;
        };
        let detail: Vec<String> = paths.iter().take(6).map(|p| super::fmt::tilde(p)).collect();
        if permanently {
            self.prompt = Some(Prompt::Confirm {
                title: format!(
                    "delete {} for good? this can't be undone",
                    super::fmt::items(paths.len())
                ),
                detail,
                danger: true,
                purpose: ConfirmFor::Delete(paths),
            });
        } else if self.cfg.ui.confirm_trash && !force {
            self.prompt = Some(Prompt::Confirm {
                title: format!("move {} to the trash?", super::fmt::items(paths.len())),
                detail,
                danger: false,
                purpose: ConfirmFor::Trash(paths),
            });
        } else {
            self.trash(paths);
        }
    }

    fn trash(&mut self, paths: Vec<PathBuf>) {
        let n = paths.len();
        if self.submit(Job::Trash { paths }) == 0 {
            return;
        }
        let t = self.tab_mut();
        t.selected.clear();
        t.visual = None;
        self.say(format!("{} to the trash (u undoes)", super::fmt::items(n)), false);
    }

    pub fn confirmed(&mut self, what: ConfirmFor) -> Task<Message> {
        match what {
            ConfirmFor::Trash(p) => self.trash(p),
            ConfirmFor::Delete(paths) => {
                self.submit(Job::Delete { paths });
                self.tab_mut().selected.clear();
            }
            ConfirmFor::ArchiveDelete { archive, paths } => {
                self.change_archive(archive, Edit::Delete { paths });
                self.tab_mut().selected.clear();
            }
            ConfirmFor::DeleteFromTrash(items) => {
                self.submit(Job::DeleteFromTrash { items });
                self.tab_mut().selected.clear();
            }
            ConfirmFor::EmptyTrash => {
                self.submit(Job::EmptyTrash);
            }
            ConfirmFor::AsRoot(op) => {
                self.submit_now(Job::Custom(Box::new(crate::dbus::admin::AdminJob { op: *op })));
                self.tab_mut().selected.clear();
            }
            ConfirmFor::Quit => return self.quit(true),
            ConfirmFor::Replace(p) => return self.chooser_replace(p),
            ConfirmFor::DesktopFile(p) => {
                if let Some(o) = self.opener.clone() {
                    match o.launch_desktop_file(&p) {
                        Ok(c) => detach(c),
                        Err(e) => self.say(e.to_string(), true),
                    }
                }
            }
        }
        Task::none()
    }

    /// `a`: a new file, or a folder when the name ends with `/`.
    /// The files of `~/Templates` (`XDG_TEMPLATES_DIR`), by name, for `a`.
    pub fn templates(&self) -> Vec<PathBuf> {
        let u = hecate_satchel::core::places::UserDirs::load(&self.dirs);
        let Some(dir) = u.templates else {
            return Vec::new();
        };
        let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v.truncate(100);
        v
    }

    pub fn create(&mut self, name: &str, force: bool, template: Option<&Path>) -> Result<(), String> {
        let Loc::Local(dir) = self.tab().cwd.clone() else {
            return Err("new files go in folders on disk".into());
        };
        let name = name.trim_start_matches('/');
        if name.is_empty() || name == "." || name == ".." {
            return Err("type a name; end it with / for a folder".into());
        }
        let folder = name.ends_with('/');
        let path = dir.join(name.trim_end_matches('/'));
        if !force && std::fs::symlink_metadata(&path).is_ok() {
            return Err("that name is taken".into());
        }
        if let Some(n) = path.file_name() {
            self.tab_mut()
                .cursors
                .insert(Loc::Local(dir.clone()), n.to_os_string());
        }
        let data = match template {
            Some(t) if !folder => {
                use std::io::Read;
                // a template is a small file of the user's own; read it whole (up to 16 MiB)
                let mut buf = Vec::new();
                hecate_satchel::core::vfs::open_regular(t)
                    .and_then(|f| f.take(16 << 20).read_to_end(&mut buf))
                    .map_err(|e| format!("the template {}: {e}", super::fmt::tilde(t)))?;
                buf
            }
            _ => Vec::new(),
        };
        self.submit(if folder {
            Job::Mkdir { path }
        } else {
            Job::CreateFile { path, data }
        });
        Ok(())
    }

    pub fn rename(&mut self, from: &Loc, to: &str, force: bool) -> Result<(), String> {
        let Loc::Local(from) = from else {
            return Err("only files on disk can be renamed here".into());
        };
        if to.is_empty() || to.contains('/') || to == "." || to == ".." {
            return Err("a name can't be empty or hold a /".into());
        }
        let dest = from.with_file_name(to);
        if dest == *from {
            return Ok(());
        }
        if !force && std::fs::symlink_metadata(&dest).is_ok() {
            return Err("that name is taken".into());
        }
        if let Some(dir) = from.parent() {
            self.tab_mut()
                .cursors
                .insert(Loc::Local(dir.to_path_buf()), OsString::from(to));
        }
        self.submit(Job::Rename {
            from: from.clone(),
            to: dest,
        });
        Ok(())
    }

    fn file_ref(&self, loc: &Loc) -> Option<FileRef> {
        let path = loc.as_local()?.to_path_buf();
        let row = self.row_at(loc)?;
        Some(FileRef {
            path,
            mime: row.mime.clone(),
            mode: row.entry.mode,
            is_dir: row.is_dir(),
        })
    }

    /// The row for a location in a listed folder.
    pub fn row_at(&self, loc: &Loc) -> Option<&super::model::Row> {
        if let Some(s) = &self.tab().search {
            for r in &s.folder.rows {
                if s.hits.get(r.name()).map(|h| Loc::Local(h.path.clone())) == Some(loc.clone()) {
                    return Some(r);
                }
            }
        }
        let f = self.folders.get(&loc.parent()?)?;
        let n = loc.name()?.to_os_string();
        if let Loc::Trash(_) = loc {
            // the trash's own rows go by their ids
            let by_id = f.rows.iter().find(
                |r| matches!(&r.entry.extra, hecate_satchel::core::vfs::Extra::Trash { id, .. } if *id == n),
            );
            if by_id.is_some() {
                return by_id;
            }
        }
        f.row(f.index_of(&n)?)
    }

    /// `o` / Enter (`interactive`: `O`, pick the app).
    pub fn open(&mut self, interactive: bool) -> Task<Message> {
        if !interactive && let Some(t) = self.chooser_open() {
            return t;
        }
        let locs = self.targets();
        let Some(first) = locs.first().cloned() else {
            return Task::none();
        };
        if self.tab().search.is_some() && !interactive {
            return self.leave_search_to_cursor();
        }
        if locs.len() == 1 && !interactive {
            let is_dir = self.cursor_row().is_some_and(|r| r.is_dir());
            let archive_file = self
                .cursor_row()
                .is_some_and(|r| archive::is_archive_name(r.name()) || archive::is_archive_mime(&r.mime))
                && matches!(first, Loc::Local(_));
            if is_dir || archive_file {
                return self.enter();
            }
        }
        if matches!(first, Loc::Trash(_)) {
            self.say("files in the trash open once they are restored", false);
            return Task::none();
        }
        if !interactive && self.chooser_file.is_some() {
            return self.choose(&locs);
        }
        if let Some((_, _)) = in_archive(&first) {
            self.open_from_archive(first);
            return Task::none();
        }
        let Some(opener) = self.opener.clone() else {
            self.say("still reading the installed apps...", false);
            return Task::none();
        };
        let files: Vec<FileRef> = locs.iter().filter_map(|l| self.file_ref(l)).collect();
        if interactive {
            let mime = files.first().map(|f| f.mime.clone()).unwrap_or_default();
            let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
            self.pick_app(&opener, &mime, paths);
            return Task::none();
        }
        let cwd = self.tab().cwd.as_local().map(Path::to_path_buf);
        for d in opener.plan(&files) {
            match d {
                Decision::Navigate(p) => self.cd(Loc::Local(p)),
                Decision::Launch { app, files } => match opener.launch(&app, &files, cwd.as_deref()) {
                    Ok(c) => detach(c),
                    Err(e) => self.say(e.to_string(), true),
                },
                Decision::Run { path, kind } => {
                    if kind == RunKind::DesktopFile {
                        self.prompt = Some(Prompt::Confirm {
                            title: format!(
                                "{} is a launcher that didn't come from an installed app. run it?",
                                path.file_name().map(super::fmt::name).unwrap_or_default()
                            ),
                            detail: vec![super::fmt::tilde(&path)],
                            danger: true,
                            purpose: ConfirmFor::DesktopFile(path),
                        });
                    } else {
                        let mime = files
                            .iter()
                            .find(|f| f.path == path)
                            .map(|f| f.mime.clone())
                            .unwrap_or_default();
                        let name = path.file_name().map(super::fmt::name).unwrap_or_default();
                        self.prompt = Some(Prompt::Pick {
                            title: format!("{name} is a program"),
                            items: vec![
                                PickItem {
                                    label: "run it".into(),
                                    hint: String::new(),
                                    value: "run".into(),
                                },
                                PickItem {
                                    label: "run it in a terminal".into(),
                                    hint: String::new(),
                                    value: "terminal".into(),
                                },
                                PickItem {
                                    label: "open it as a file".into(),
                                    hint: mime.clone(),
                                    value: "open".into(),
                                },
                            ],
                            // On the harmless answer: running is a choice, not a default.
                            cursor: 2,
                            purpose: PickFor::Run { path, mime },
                        });
                    }
                }
                Decision::DesktopEntry(p) => match opener.launch_desktop_file(&p) {
                    Ok(c) => detach(c),
                    Err(e) => self.say(e.to_string(), true),
                },
                Decision::Choose { mime, files } => self.pick_app(&opener, &mime, files),
            }
        }
        Task::none()
    }

    fn pick_app(&mut self, opener: &hecate_satchel::core::open::Opener, mime: &str, files: Vec<PathBuf>) {
        let c = opener.candidates(mime);
        let mut items = Vec::new();
        let name = |id: &str| {
            opener
                .apps
                .get(id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| id.to_string())
        };
        for (ids, hint) in [
            (&c.defaults, "default"),
            (&c.others, "for this type"),
            (&c.any, ""),
        ] {
            for id in ids {
                if items.iter().any(|i: &PickItem| i.value == *id) {
                    continue;
                }
                items.push(PickItem {
                    label: name(id),
                    hint: hint.to_string(),
                    value: id.clone(),
                });
            }
        }
        if items.is_empty() {
            self.say(format!("no app can open {mime}"), true);
            return;
        }
        self.prompt = Some(Prompt::Pick {
            title: format!("open with ({mime})"),
            items,
            cursor: 0,
            purpose: PickFor::OpenWith { files },
        });
    }

    pub fn picked(&mut self, purpose: PickFor, value: String) -> Task<Message> {
        let opener = self.opener.clone();
        match purpose {
            PickFor::OpenWith { files } => {
                let Some(opener) = opener else {
                    return Task::none();
                };
                let cwd = self.tab().cwd.as_local().map(Path::to_path_buf);
                match opener.launch(&value, &files, cwd.as_deref()) {
                    Ok(c) => detach(c),
                    Err(e) => self.say(e.to_string(), true),
                }
            }
            PickFor::Run { path, mime } => {
                let Some(opener) = opener else {
                    return Task::none();
                };
                match value.as_str() {
                    "run" | "terminal" => match opener.run(&path, value == "terminal") {
                        Ok(c) => detach(vec![c]),
                        Err(e) => self.say(e.to_string(), true),
                    },
                    _ => self.pick_app(&opener, &mime, vec![path]),
                }
            }
            PickFor::Sum => {
                if let Some(algo) = Algo::ALL.into_iter().find(|a| a.id() == value) {
                    self.checksum(algo);
                }
            }
            PickFor::Mark => {
                if let Some(p) = value.chars().next().and_then(|c| self.marks_file.get(c)) {
                    self.cd(Loc::Local(p));
                }
            }
        }
        Task::none()
    }

    /// A file inside an archive opens from a spooled copy (read-only for the app, in practice).
    fn open_from_archive(&mut self, loc: Loc) {
        let Some(opener) = self.opener.clone() else {
            return;
        };
        let vfs = self.vfs.clone();
        let mime = self.row_at(&loc).map(|r| r.mime.clone()).unwrap_or_default();
        let size = self.row_at(&loc).map_or(0, |r| r.entry.size);
        std::thread::Builder::new()
            .name("satchel-open".into())
            .spawn(move || {
                use std::io::Read;
                let name = loc
                    .name()
                    .map(|n| n.to_os_string())
                    .unwrap_or_else(|| "file".into());
                // The copy stays until Satchel quits: the app may read it long after it starts,
                // or hand it to a running instance and exit at once.
                let r = (|| -> Result<(PathBuf, PathBuf), String> {
                    let base = crate::preview::private_dir("open")?;
                    // Leave room on the runtime tmpfs: every app's sockets live there.
                    let free = rustix::fs::statvfs(&base)
                        .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
                        .unwrap_or(0);
                    if size.saturating_add(OPEN_RESERVE) > free {
                        return Err(format!(
                            "{} is too big to open from the archive ({} free for copies); extract it first",
                            super::fmt::name(&name),
                            super::fmt::size(free.saturating_sub(OPEN_RESERVE))
                        ));
                    }
                    let dir = base.join(format!(
                        "{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0)
                    ));
                    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
                    let path = dir.join(&name);
                    let mut r = vfs
                        .backend(&loc)
                        .and_then(|b| b.read(&loc))
                        .map_err(|e| e.to_string())?;
                    let mut f = crate::preview::create_new(&path)?;
                    let limit = free.saturating_sub(OPEN_RESERVE).min(4 << 30);
                    std::io::copy(&mut (&mut r).take(limit), &mut f).map_err(|e| e.to_string())?;
                    Ok((dir, path))
                })();
                let (dir, path) = match r {
                    Ok(v) => v,
                    Err(e) => {
                        bus::send(Event::Notice(e, true));
                        return;
                    }
                };
                let c = opener.candidates(&mime);
                match c.defaults.first().or(c.others.first()) {
                    Some(app) => match opener.launch(app, &[path], Some(&dir)) {
                        Ok(c) => detach(c),
                        Err(e) => bus::send(Event::Notice(e.to_string(), true)),
                    },
                    None => bus::send(Event::Notice(format!("no app opens {mime}"), true)),
                }
            })
            .ok();
    }

    /// `e`: Scribe when it is installed, else the default text editor.
    pub fn edit(&mut self) {
        let Some(paths) = locals(&self.targets()) else {
            self.say("only files on disk can be edited", true);
            return;
        };
        if paths.is_empty() {
            return;
        }
        if super::actions::installed("hecate-scribe") {
            let mut c = Command::new("hecate-scribe");
            c.args(&paths);
            if let Err(e) = spawn_detached(c) {
                self.say(format!("hecate-scribe: {e}"), true);
            }
            return;
        }
        let Some(opener) = self.opener.clone() else {
            return;
        };
        let c = opener.candidates("text/plain");
        match c.defaults.first().or(c.others.first()) {
            Some(app) => match opener.launch(app, &paths, None) {
                Ok(c) => detach(c),
                Err(e) => self.say(e.to_string(), true),
            },
            None => self.say("no text editor is set up", true),
        }
    }

    /// `T`: a terminal in this folder.
    pub fn terminal(&mut self) {
        match self.tab().cwd.as_local().map(Path::to_path_buf) {
            Some(dir) => self.terminal_in(&dir),
            None => self.say("a terminal opens in folders on disk", false),
        }
    }

    fn terminal_in(&mut self, dir: &Path) {
        let Some(t) = self.opener.as_ref().and_then(|o| o.terminal()) else {
            self.say("no terminal found (set $TERMINAL)", true);
            return;
        };
        if let Err(e) = spawn_detached(t.command(Some(dir), None)) {
            self.say(format!("terminal: {e}"), true);
        }
    }

    /// `;` and `:`: a shell line with the selection as `$@`.
    pub fn shell(&mut self, line: &str, block: bool) {
        let Some(dir) = self.tab().cwd.as_local().map(Path::to_path_buf) else {
            self.say("shell commands run in folders on disk", false);
            return;
        };
        let files = locals(&self.targets()).unwrap_or_default();
        let r = if block {
            let Some(t) = self.opener.as_ref().and_then(|o| o.terminal()) else {
                self.say("no terminal found (set $TERMINAL)", true);
                return;
            };
            let mut run: Vec<OsString> = vec![
                "sh".into(),
                "-c".into(),
                format!("{line}\nprintf '\\n[done: press Enter] '; read _").into(),
                "satchel".into(),
            ];
            run.extend(files.iter().map(|p| p.as_os_str().to_owned()));
            spawn_detached(t.command(Some(&dir), Some(&run)))
        } else {
            spawn_detached(shell_command(line, &files, &dir))
        };
        if let Err(e) = r {
            self.say(format!("sh: {e}"), true);
        }
    }

    /// An archive on disk, by its name or its type.
    fn is_archive(&self, loc: &Loc) -> bool {
        matches!(loc, Loc::Local(_))
            && self
                .row_at(loc)
                .is_some_and(|r| archive::is_archive_name(r.name()) || archive::is_archive_mime(&r.mime))
    }

    pub fn extract_here(&mut self) {
        let mut locs = self.targets();
        locs.retain(|l| self.is_archive(l));
        if locs.is_empty() {
            self.say("there is no archive to extract here", false);
        }
        for l in locs {
            let Loc::Local(p) = &l else { continue };
            let path = p.clone();
            let make: Retry =
                Box::new(move |arcs| Job::Custom(Box::new(Extract::here(arcs.clone(), path.clone()))));
            let id = self.submit(make(&self.archives));
            self.retry.insert(id, (l.clone(), make));
        }
    }

    pub fn extract_to(&mut self, archive: Loc, dest: &str) -> Result<(), String> {
        let dest = self.typed_path(dest)?;
        let a = archive.clone();
        let make: Retry =
            Box::new(move |arcs| Job::Custom(Box::new(Extract::to(arcs.clone(), a.clone(), dest.clone()))));
        let id = self.submit(make(&self.archives));
        self.retry.insert(id, (archive, make));
        Ok(())
    }

    /// Asks where to extract the archive to.
    pub fn ask_extract_to(&mut self) {
        let Some(l) = self.targets().into_iter().find(|l| self.is_archive(l)) else {
            self.say("there is no archive to extract here", false);
            return;
        };
        let stem = l
            .name()
            .map(archive::stem)
            .map(|s| super::fmt::name(&s))
            .unwrap_or_default();
        self.prompt = Some(Prompt::input(InputFor::ExtractTo(l), stem));
    }

    /// Asks what to call the archive of the files.
    pub fn ask_compress(&mut self) {
        let Some(paths) = locals(&self.targets()).filter(|p| !p.is_empty()) else {
            self.say("only files on disk can be compressed", false);
            return;
        };
        let base = if paths.len() == 1 {
            paths[0].file_name().map(super::fmt::name).unwrap_or_default()
        } else {
            "archive".into()
        };
        let mut p = Prompt::input(InputFor::Compress(paths), format!("{base}.tar.zst"));
        if let Prompt::Input { line, .. } = &mut p {
            line.cursor = base.len();
        }
        self.prompt = Some(p);
    }

    pub fn compress(&mut self, sources: Vec<PathBuf>, name: &str) -> Result<(), String> {
        let Loc::Local(dir) = self.tab().cwd.clone() else {
            return Err("archives are made in folders on disk".into());
        };
        if !archive::is_archive_name(name.as_ref()) {
            return Err("end the name with .zip, .7z, .tar.gz, .tar.zst, .tar.xz ...".into());
        }
        let dest = dir.join(name);
        if dest.exists() {
            return Err("that name is taken".into());
        }
        self.submit(Job::Custom(Box::new(Compress::new(
            sources,
            dest,
            CompressOpts::default(),
        ))));
        Ok(())
    }

    /// A path as typed: `~` is home, relative is from this folder.
    pub fn typed_path(&self, s: &str) -> Result<PathBuf, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("type a path".into());
        }
        let p = if s == "~" {
            self.dirs.home.clone()
        } else if let Some(rest) = s.strip_prefix("~/") {
            self.dirs.home.join(rest)
        } else if s.starts_with('/') {
            PathBuf::from(s)
        } else {
            match self.tab().cwd.as_local() {
                Some(d) => d.join(s),
                None => return Err("type an absolute path".into()),
            }
        };
        Ok(p)
    }

    pub fn undo(&mut self, redo: bool) {
        if self.tasks.values().any(|t| !is_over(t)) {
            self.say("wait for the running tasks to finish first", false);
            return;
        }
        let hint = if redo {
            self.sched.redo_hint()
        } else {
            self.sched.undo_hint()
        };
        match hint {
            Some(h) => {
                self.submit(if redo { Job::Redo } else { Job::Undo });
                self.say(format!("{}: {h}", if redo { "redo" } else { "undo" }), false);
            }
            None => self.say(
                if redo {
                    "nothing to redo"
                } else {
                    "nothing to undo"
                },
                false,
            ),
        }
    }

    /// A drop on a folder (or on the window: this folder).
    pub fn drop_into(&mut self, dest: Loc, paths: Vec<PathBuf>, act: DropAct) {
        let locs: Vec<Loc> = paths.iter().cloned().map(Loc::Local).collect();
        match act {
            DropAct::Copy => self.paste_locs(dest, locs, false, false),
            DropAct::Move => self.paste_locs(dest, locs, true, false),
            DropAct::Link => match dest {
                Loc::Local(d) => {
                    self.submit(Job::Link {
                        sources: paths,
                        dest: d,
                        kind: LinkKind::Absolute,
                    });
                }
                _ => self.say("links go between files on disk", true),
            },
            DropAct::Cancel => {}
        }
    }

    /// The context menu for the rows `targets` (empty: the folder itself).
    pub fn context_menu(&mut self, at: Point, on_row: bool) {
        let targets = if on_row { self.targets() } else { Vec::new() };
        let cwd = self.tab().cwd.clone();
        let local = matches!(cwd, Loc::Local(_));
        let in_arch = matches!(cwd, Loc::Archive { .. });
        let writable = self.current().is_some_and(|f| f.caps.writable) || in_arch;
        let k = |run: &str| self.keymap.keys_for("mgr", run).unwrap_or_default();
        let mut items = Vec::new();
        let title;
        if targets.is_empty() {
            title = super::fmt::tilde(&archive::display(&cwd));
            items.push(
                Item::new(
                    "new file or folder",
                    k("create"),
                    Act::Cmd(Cmd::Create {
                        dir: false,
                        force: false,
                    }),
                )
                .enabled(local && writable),
            );
            if local && !self.templates().is_empty() {
                items.push(
                    Item::new("new from a template...", k("template"), Act::Cmd(Cmd::Template))
                        .enabled(writable),
                );
            }
            items.push(
                Item::new(
                    "paste",
                    k("paste"),
                    Act::Cmd(Cmd::Paste {
                        force: false,
                        follow: false,
                    }),
                )
                .enabled(writable),
            );
            items.push(
                Item::new(
                    "show hidden files",
                    k("hidden toggle"),
                    Act::Cmd(Cmd::Hidden(hecate_satchel::core::keys::State::Toggle)),
                )
                .rule(),
            );
            items.push(
                Item::new("open a terminal here", k("terminal"), Act::Cmd(Cmd::Terminal)).enabled(local),
            );
            items.push(Item::new(
                "open in a new tab",
                k("tab_create --current"),
                Act::NewTab,
            ));
            items.push(Item::new(
                "copy the path",
                "c d",
                Act::Cmd(Cmd::Copy(hecate_satchel::core::keys::CopyWhat::Dirname)),
            ));
        } else {
            let one = targets.len() == 1;
            let row = self.row_at(&targets[0]).cloned();
            let is_dir = row.as_ref().is_some_and(|r| r.is_dir());
            let archives = targets.iter().all(|l| self.is_archive(l));
            let shows_as = |plan: Plan| {
                let is = |l: &Loc, r| matches!(l, Loc::Local(_)) && preview::plan(l, r) == plan;
                targets.iter().all(|l| self.row_at(l).is_some_and(|r| is(l, r)))
            };
            title = if one {
                row.as_ref().map(|r| r.shown.clone()).unwrap_or_default()
            } else {
                super::fmt::items(targets.len())
            };
            items.push(Item::new(
                "open",
                k("open"),
                Act::Cmd(Cmd::Open { interactive: false }),
            ));
            items.push(
                Item::new(
                    "open with...",
                    k("open --interactive"),
                    Act::Cmd(Cmd::Open { interactive: true }),
                )
                .enabled(!is_dir),
            );
            if shows_as(Plan::Text) {
                items.push(Item::new("open in scribe", k("edit"), Act::Cmd(Cmd::Edit)));
            }
            if shows_as(Plan::Media) {
                items.push(Item::new("open in scry", k("view"), Act::Cmd(Cmd::View)));
            }
            if is_dir {
                items.push(Item::new("open in a new tab", "", Act::NewTab));
            }
            if let (true, Loc::Local(p)) = (one, &targets[0]) {
                let dir = if is_dir { Some(p.as_path()) } else { p.parent() };
                if let Some(d) = dir {
                    items.push(Item::new(
                        "show in a terminal",
                        "",
                        Act::TerminalIn(d.to_path_buf()),
                    ));
                }
            }
            items.push(Item::new("yank (copy)", k("yank"), Act::Cmd(Cmd::Yank { cut: false })).rule());
            items.push(Item::new("cut", k("yank --cut"), Act::Cmd(Cmd::Yank { cut: true })).enabled(local));
            items.push(
                Item::new(
                    "paste here",
                    k("paste"),
                    Act::Cmd(Cmd::Paste {
                        force: false,
                        follow: false,
                    }),
                )
                .enabled(writable),
            );
            items.push(
                Item::new(
                    "rename",
                    k("rename --cursor=before_ext"),
                    Act::Cmd(Cmd::Rename {
                        cursor: hecate_satchel::core::keys::RenameCursor::BeforeExt,
                        force: false,
                    }),
                )
                .enabled(one && local && writable)
                .rule(),
            );
            let mut tools = Vec::new();
            if archives {
                let to = |to| Act::Cmd(Cmd::Extract { to });
                tools.push(Item::new("extract here", k("extract"), to(false)));
                if one {
                    tools.push(Item::new("extract to...", k("extract --to"), to(true)));
                }
            }
            if local {
                tools.push(Item::new("compress...", k("compress"), Act::Cmd(Cmd::Compress)));
            }
            if one && row.as_ref().is_some_and(super::actions::can_be_wallpaper) && local {
                tools.push(Item::new(
                    "set as wallpaper",
                    k("wallpaper"),
                    Act::Cmd(Cmd::Wallpaper),
                ));
            }
            // the user's own, `[[action]]` in the config
            for (n, name) in self.actions_for(&targets).into_iter().enumerate() {
                let key = k(&format!("action \"{name}\""));
                let item = Item::new(name.clone(), key, Act::Cmd(Cmd::Action(name)));
                tools.push(if n == 0 { item.rule() } else { item });
            }
            if let Some(first) = tools.first_mut() {
                first.rule = true;
            }
            items.append(&mut tools);
            items.push(
                Item::new(
                    "copy the path",
                    "c c",
                    Act::Cmd(Cmd::Copy(hecate_satchel::core::keys::CopyWhat::Path)),
                )
                .rule(),
            );
            if one && local && !is_dir {
                items.push(Item::new(
                    "checksums...",
                    k("checksum --pick"),
                    Act::Cmd(Cmd::Checksum(None)),
                ));
            }
            items.push(Item::new("properties", k("spot"), Act::Cmd(Cmd::Spot)).enabled(one));
            items.push(
                Item::new(
                    "move to the trash",
                    k("remove"),
                    Act::Cmd(Cmd::Remove {
                        permanently: false,
                        force: false,
                    }),
                )
                .enabled(local && writable)
                .rule(),
            );
            items.push(
                Item::new(
                    "delete for good",
                    k("remove --permanently"),
                    Act::Cmd(Cmd::Remove {
                        permanently: true,
                        force: false,
                    }),
                )
                .danger()
                .enabled((local || in_arch) && writable),
            );
        }
        self.menu_targets = targets;
        self.menu = Some(Menu::new(title, items, at));
    }

    pub fn menu_act(&mut self, act: Act) -> Task<Message> {
        match act {
            Act::Reveal(p) => self.reveal(&p),
            Act::Keys(k) => self.press_keys(&k),
            Act::Cmd(c) => self.run_command("mgr", c),
            Act::NewTab => {
                let loc = match self.menu_targets.first() {
                    Some(l) if self.row_at(l).is_some_and(|r| r.is_dir()) => l.clone(),
                    _ => self.tab().cwd.clone(),
                };
                self.new_tab(loc);
                Task::none()
            }
            Act::TerminalIn(dir) => {
                self.terminal_in(&dir);
                Task::none()
            }
            Act::Drop(d) => {
                if let Some(pd) = self.pending_drop.take() {
                    let done = match d {
                        DropAct::Copy | DropAct::Link => Some(crate::dnd::Action::Copy),
                        DropAct::Move => Some(crate::dnd::Action::Move),
                        DropAct::Cancel => None,
                    };
                    if let Some(o) = pd.offer {
                        o.finish(done);
                    }
                    self.drop_into(pd.dest, pd.paths, d);
                }
                Task::none()
            }
        }
    }

    pub fn show_drop_menu(
        &mut self,
        at: Point,
        dest: Loc,
        paths: Vec<PathBuf>,
        offer: Option<crate::dnd::Dropped>,
    ) {
        let same_fs = match (&dest, paths.first()) {
            (Loc::Local(d), Some(p)) => hecate_satchel::core::vfs::mounts::Mounts::current().same_mount(d, p),
            _ => false,
        };
        let target = dest.name().map(super::fmt::name).unwrap_or_else(|| "/".into());
        self.menu = Some(menu::drop_menu(at, paths.len(), &target, same_fs));
        self.pending_drop = Some(super::PendingDrop { paths, dest, offer });
    }
}

pub fn is_over(t: &hecate_satchel::core::tasks::TaskInfo) -> bool {
    use hecate_satchel::core::tasks::TaskState as S;
    matches!(t.state, S::Done | S::Failed | S::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;

    /// `p` with only text on the clipboard, up to where its bytes have come.
    fn pasted(rig: &mut Rig, text: &str) {
        rig.app.paste_as = Some((rig.app.tab().cwd.clone(), "Pasted text.txt".into()));
        rig.app.on_clipboard_data(text.as_bytes().to_vec());
    }

    fn typed(rig: &Rig) -> &str {
        match &rig.app.prompt {
            Some(Prompt::Input { line, .. }) => &line.text,
            _ => "",
        }
    }

    #[test]
    fn pasting_text_asks_for_the_name() {
        let mut rig = Rig::new(|_| {});
        pasted(&mut rig, "one");
        assert_eq!(rig.asked().unwrap().title(), "paste as");
        assert_eq!(typed(&rig), "Pasted text.txt", "no number: nothing has the name");
        assert!(!rig.at("Pasted text.txt").exists(), "nothing before the answer");
        rig.keys("<Enter>");
        rig.idle();
        assert_eq!(std::fs::read(rig.at("Pasted text.txt")).unwrap(), b"one");

        pasted(&mut rig, "two");
        assert_eq!(typed(&rig), "Pasted text (1).txt", "a number only on a clash");
        rig.answer("Pasted text.txt");
        assert_eq!(typed(&rig), "Pasted text.txt", "a taken name is asked again");
        rig.answer("mine.txt");
        rig.idle();
        assert_eq!(std::fs::read(rig.at("mine.txt")).unwrap(), b"two");
        assert_eq!(std::fs::read(rig.at("Pasted text.txt")).unwrap(), b"one");

        pasted(&mut rig, "three");
        rig.keys("<Esc>");
        rig.idle();
        assert_eq!(
            std::fs::read_dir(rig.at("")).unwrap().count(),
            2,
            "Esc pastes nothing"
        );
    }
}
