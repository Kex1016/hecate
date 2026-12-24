//! Folders, tabs and the cursor: listing and watching what's on screen, moving around, and
//! keeping every column (and the preview) in step after each change.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use haiiro_iced::iced::{Rectangle, Task};

use hecate_satchel::core::archive;
use hecate_satchel::core::state::folders::ViewSettings;
use hecate_satchel::core::vfs::{ListEvent, Loc, WatchMode};

use super::bus::{self, Take};
use super::list::{self, Col};
use super::model::{Folder, Listing, Row};
use super::prompt::{InputFor, Prompt};
use super::{App, Event, Listed, Message};
use crate::preview::pages::{PDF, Pages};
use crate::preview::{self, Plan, Shown};

/// Pixels of the header line and the status line.
pub const HEADER: f32 = 24.;
pub const STATUS: f32 = 24.;
/// Rows kept between the cursor and the edge (yazi's scrolloff).
const SCROLLOFF: usize = 5;
/// Folders kept listed beyond what's on screen.
const KEEP: usize = 48;

impl App {
    /// The height of the lines under the columns.
    pub fn bottom(&self) -> f32 {
        let lines = match (&self.prompt, &self.chooser) {
            (Some(p), Some(c)) => p.lines() as f32 * 24. + 1. + c.height(),
            (Some(p), None) => p.lines() as f32 * 24. + 1.,
            (None, Some(c)) => c.height(),
            (None, None) => STATUS,
        };
        lines + if self.osk_hints().is_some() { STATUS } else { 0. }
    }

    /// The area of the columns.
    pub fn body(&self) -> Rectangle {
        let bottom = self.bottom();
        let bottom = bottom + self.osk_room(bottom);
        Rectangle::new(
            haiiro_iced::iced::Point::new(0., HEADER),
            haiiro_iced::iced::Size::new(self.size.width, (self.size.height - HEADER - bottom).max(0.)),
        )
    }

    /// Rows that fit in a column.
    pub fn rows(&self) -> usize {
        ((self.body().height / self.row_h).floor() as usize).max(1)
    }

    /// The columns' rectangles, by the ratio (a zero hides a column), 1px rules between them.
    pub fn columns(&self) -> Vec<(Col, Rectangle)> {
        let b = self.body();
        if self.chooser.is_some() {
            return self.chooser_columns(b);
        }
        let r = self.cfg.mgr.ratio;
        let cols = [
            (Col::Parent, r[0]),
            (Col::Current, r[1].max(1)),
            (Col::Preview, r[2]),
        ];
        let shown: Vec<_> = cols.iter().filter(|(_, w)| *w > 0).collect();
        let total: u16 = shown.iter().map(|(_, w)| *w).sum();
        let rules = shown.len().saturating_sub(1) as f32;
        let free = (b.width - rules).max(0.);
        let mut x = b.x;
        let mut out = Vec::new();
        for (i, (c, w)) in shown.iter().enumerate() {
            let width = if i + 1 == shown.len() {
                b.x + b.width - x
            } else {
                (free * *w as f32 / total as f32).floor()
            };
            out.push((
                *c,
                Rectangle::new(
                    haiiro_iced::iced::Point::new(x, b.y),
                    haiiro_iced::iced::Size::new(width, b.height),
                ),
            ));
            x += width + 1.;
        }
        out
    }

    pub fn current(&self) -> Option<&Folder> {
        self.folders.get(&self.tab().cwd)
    }

    pub fn parent_loc(&self) -> Option<Loc> {
        self.tab().cwd.parent()
    }

    pub fn cursor_row(&self) -> Option<&Row> {
        let t = self.tab();
        match &t.search {
            Some(s) => s.folder.row(s.cursor),
            None => self.current()?.row(t.cursor),
        }
    }

    /// Where the cursor's file is.
    pub fn cursor_loc(&self) -> Option<Loc> {
        let t = self.tab();
        match &t.search {
            Some(s) => {
                let r = s.folder.row(s.cursor)?;
                let hit = s.hits.get(r.name())?;
                Some(Loc::Local(hit.path.clone()))
            }
            None => self.current()?.loc_of(t.cursor),
        }
    }

    fn view_for(&self, loc: &Loc) -> ViewSettings {
        match loc {
            Loc::Local(p) if self.cfg.mgr.per_folder_state => self.folder_state.view(p, &self.cfg.mgr),
            _ => self.folder_state.view(Path::new(""), &self.cfg.mgr),
        }
    }

    /// Lists a folder unless it is already listed (or being listed).
    pub fn ensure(&mut self, loc: &Loc) {
        if let Some(f) = self.folders.get_mut(loc) {
            f.used = SystemTime::now();
            return;
        }
        let caps = self
            .vfs
            .backend(loc)
            .map(|b| b.caps(loc))
            .unwrap_or(hecate_satchel::core::vfs::Caps {
                writable: false,
                watch: WatchMode::None,
                remote: false,
            });
        let mut f = Folder::new(loc.clone(), self.view_for(loc), caps);
        f.pick = self.chooser_pick();
        f.handle = Some(self.list(loc));
        self.folders.insert(loc.clone(), f);
    }

    fn list(&self, loc: &Loc) -> hecate_satchel::core::vfs::ListHandle {
        let mimes = self.mimes.clone();
        let at = loc.clone();
        self.lister.list(loc.clone(), move |id, ev| {
            let ev = match ev {
                ListEvent::Batch(entries) => Listed::Batch(Take::new(
                    entries.into_iter().map(|e| Row::new(e, &mimes)).collect(),
                )),
                ListEvent::Slow => Listed::Slow,
                ListEvent::Done(r) => {
                    let problem = r.as_ref().err().and_then(archive::problem);
                    Listed::Done(r.map_err(|e| e.to_string()), problem)
                }
            };
            bus::send(Event::Listed {
                id,
                loc: at.clone(),
                ev,
            });
        })
    }

    /// Lists a folder again, keeping its rows until the new listing is in.
    pub fn reload(&mut self, loc: &Loc) {
        self.relist(loc);
        if let Loc::Local(p) = loc {
            self.git_asked.remove(p);
        }
    }

    /// Lists a folder again, keeping its rows and its git badges.
    fn relist(&mut self, loc: &Loc) {
        if !self.folders.contains_key(loc) {
            return;
        }
        let h = self.list(loc);
        if let Some(f) = self.folders.get_mut(loc) {
            f.begin_reload(h);
        }
    }

    /// The folders some column shows: every tab's, their parents and the preview's.
    fn on_screen(&self) -> Vec<Loc> {
        let mut out: Vec<Loc> = Vec::new();
        for t in &self.tabs {
            out.push(t.cwd.clone());
            out.extend(t.cwd.parent());
        }
        if let Shown::Folder(l) = &self.preview.shown {
            out.push(l.clone());
        }
        out
    }

    /// Lists the folders inside archives (and the trash) again, as nothing watches them. The
    /// ones off screen are forgotten: they are listed when they are gone to.
    pub fn reload_unwatched(&mut self) {
        let shown = self.on_screen();
        self.folders
            .retain(|l, f| f.is_watchable() || matches!(l, Loc::Local(_)) || shown.contains(l));
        for l in shown {
            if self.folders.get(&l).is_some_and(|f| !f.is_watchable()) {
                self.reload(&l);
            }
        }
    }

    /// Notes that an archive wants its password: it is asked for once no other prompt is open.
    pub fn needs_password(&mut self, archive: Loc, why: archive::Problem, job: Option<super::ops::Retry>) {
        if matches!(
            why,
            archive::Problem::NeedsPassword | archive::Problem::WrongPassword
        ) {
            self.locked.push(super::Locked {
                archive,
                wrong: why == archive::Problem::WrongPassword,
                job,
            });
        }
    }

    /// Asks for the first password still wanted.
    fn ask_password(&mut self) {
        while self.prompt.is_none() && !self.locked.is_empty() {
            let l = self.locked.remove(0);
            let here = matches!(&self.tab().cwd, Loc::Archive { archive, .. } if **archive == l.archive);
            if l.job.is_none() && !here {
                continue; // it was left before it could be asked
            }
            self.after_password = l.job;
            let mut pr = Prompt::input(InputFor::Password { archive: l.archive }, "");
            if l.wrong
                && let Prompt::Input { note, .. } = &mut pr
            {
                *note = Some("that password didn't open it; try again".into());
            }
            self.prompt = Some(pr);
        }
    }

    pub fn on_listed(&mut self, id: u64, loc: Loc, ev: Listed) -> Task<Message> {
        let Some(f) = self.folders.get_mut(&loc) else {
            return Task::none();
        };
        if f.handle.as_ref().map(|h| h.id) != Some(id) {
            return Task::none();
        }
        match ev {
            Listed::Batch(rows) => {
                if let Some(rows) = rows.take() {
                    f.push(rows);
                }
            }
            Listed::Slow => {
                if f.listing == Listing::Loading {
                    f.listing = Listing::Slow;
                }
            }
            Listed::Done(result, problem) => {
                f.done(result.clone());
                // asked for by going there: a preview or a folder left behind only says so
                if let (Err(_), Some(p), Loc::Archive { archive, .. }) = (&result, problem, &loc)
                    && loc == self.tab().cwd
                {
                    let archive = (**archive).clone();
                    self.needs_password(archive, p, None);
                }
                if result.is_ok() {
                    self.after_listing(&loc);
                }
            }
        }
        Task::none()
    }

    /// A listed folder's own row in its parent (when that is listed) shows its new item count.
    fn count_in_parent(&mut self, loc: &Loc) {
        let (Loc::Local(dir), Some(parent)) = (loc, loc.parent()) else {
            return;
        };
        let (Some(name), Some(n)) = (
            dir.file_name().map(OsString::from),
            self.folders
                .get(loc)
                .filter(|f| f.listing == Listing::Done && f.incoming.is_none())
                .map(|f| f.rows.len() as u32),
        ) else {
            return;
        };
        if let Some(p) = self.folders.get_mut(&parent)
            && let Some(r) = p.row_mut_by_name(&name)
            && r.items != Some(n)
        {
            r.items = Some(n);
            if p.view.sort_by == hecate_satchel::core::config::SortBy::Size {
                p.resort();
            }
        }
    }

    /// Folder sizes and git badges, on workers, for a local folder that's done listing.
    fn after_listing(&mut self, loc: &Loc) {
        self.count_in_parent(loc);
        let Some(f) = self.folders.get(loc) else {
            return;
        };
        let Loc::Local(dir) = loc else {
            return;
        };
        if f.caps.remote {
            return;
        }
        let subdirs: Vec<OsString> = f
            .rows
            .iter()
            .filter(|r| r.is_dir())
            .map(|r| r.name().clone())
            .take(4000)
            .collect();
        count_items(loc, dir, subdirs);
        if self.git_asked.insert(dir.clone()) {
            if let Some(st) = self.git.get(dir).cloned() {
                self.apply_git(dir, &st);
            }
            let dir = dir.clone();
            std::thread::Builder::new()
                .name("satchel-git".into())
                .spawn(move || {
                    if !hecate_satchel::core::git::inside_work_tree(&dir) {
                        return;
                    }
                    let pending = hecate_satchel::core::git::spawn(dir.clone(), Default::default());
                    let status = match pending.wait() {
                        Some(Ok(Some(s))) => Some(Arc::new(s)),
                        _ => None,
                    };
                    bus::send(Event::Git { dir, status });
                })
                .ok();
        }
    }

    pub fn apply_git(&mut self, dir: &Path, st: &hecate_satchel::core::git::RepoStatus) {
        if let Some(f) = self.folders.get_mut(&Loc::Local(dir.to_path_buf())) {
            for r in &mut f.rows {
                r.git = st.flags(&dir.join(r.name())).badge();
            }
            f.repo = Some(st.root.clone());
        }
    }

    /// Goes to a folder, recording where it came from.
    pub fn cd(&mut self, loc: Loc) {
        let from = self.tab().cwd.clone();
        if from == loc {
            return;
        }
        let t = self.tab_mut();
        t.back.push(from);
        t.forward.clear();
        self.go(loc);
    }

    /// Goes to a folder without touching the history.
    pub fn go(&mut self, loc: Loc) {
        if let Some(f) = self.folders.get(&self.tab().cwd) {
            let f_loc = f.loc.clone();
            let name = f.row(self.tab().cursor).map(|r| r.name().clone());
            if let Some(n) = name {
                self.tab_mut().cursors.insert(f_loc.clone(), n.clone());
                if let Loc::Local(p) = &f_loc {
                    self.folder_state.set_cursor(p, &n);
                }
            }
        }
        let t = self.tab_mut();
        t.cwd = loc.clone();
        t.visual = None;
        t.selected.clear();
        t.find = None;
        t.search = None;
        t.offset = 0;
        t.cursor = 0;
        if !t.cursors.contains_key(&loc)
            && let Loc::Local(p) = &loc
            && let Some(n) = self.folder_state.cursor(p)
        {
            self.tab_mut().cursors.insert(loc.clone(), n);
        }
        // a filter belongs to the folder it was typed in
        for f in self.folders.values_mut() {
            if f.filter.is_some() {
                f.set_filter(None);
            }
        }
        if loc == Loc::trash_root() {
            self.refresh_trash_size();
        }
        // what failed before (a locked archive in the preview, a drive that wasn't there) is
        // tried again: going there is asking
        if self
            .folders
            .get(&loc)
            .is_some_and(|f| matches!(f.listing, Listing::Failed(_)))
        {
            self.folders.remove(&loc);
        }
        self.ensure(&loc);
        self.refresh_free();
    }

    /// The free space of the current folder's file system, for the status line, off-thread.
    pub fn refresh_free(&self) {
        if let Loc::Local(p) = &self.tab().cwd {
            let p = p.clone();
            std::thread::Builder::new()
                .name("satchel-statvfs".into())
                .spawn(move || {
                    if let Ok(s) = rustix::fs::statvfs(&p) {
                        bus::send(Event::Free {
                            path: p,
                            free: s.f_bavail.saturating_mul(s.f_frsize),
                        });
                    }
                })
                .ok();
        }
    }

    /// `l`: into the folder (or archive) under the cursor; a file opens.
    pub fn enter(&mut self) -> Task<Message> {
        if self.tab().search.is_some() {
            return self.leave_search_to_cursor();
        }
        let Some(row) = self.cursor_row().cloned() else {
            return Task::none();
        };
        let Some(loc) = self.cursor_loc() else {
            return Task::none();
        };
        if row.is_dir() {
            self.cd(loc);
        } else if matches!(loc, Loc::Local(_))
            && (archive::is_archive_name(row.name()) || archive::is_archive_mime(&row.mime))
        {
            self.cd(Loc::Archive {
                archive: Box::new(loc),
                inner: PathBuf::new(),
            });
        }
        Task::none()
    }

    /// From a search result to its folder, the cursor on it.
    pub fn leave_search_to_cursor(&mut self) -> Task<Message> {
        let Some(Loc::Local(p)) = self.cursor_loc() else {
            return Task::none();
        };
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
            return Task::none();
        };
        let dir = Loc::Local(dir.to_path_buf());
        self.tab_mut().cursors.insert(dir.clone(), name.to_os_string());
        self.tab_mut().search = None;
        self.cd(dir);
        Task::none()
    }

    /// `h`: up a level, the cursor on where we were.
    pub fn leave(&mut self) {
        if self.tab().search.is_some() {
            self.tab_mut().search = None;
            return;
        }
        let cwd = self.tab().cwd.clone();
        let Some(parent) = cwd.parent() else {
            return;
        };
        let name = match &cwd {
            Loc::Archive { archive, inner } if inner.as_os_str().is_empty() => {
                archive.name().map(|n| n.to_os_string())
            }
            l => l.name().map(|n| n.to_os_string()),
        };
        if let Some(n) = name {
            self.tab_mut().cursors.insert(parent.clone(), n);
        }
        self.cd(parent);
    }

    pub fn back(&mut self) {
        let t = self.tab_mut();
        if let Some(l) = t.back.pop() {
            let cur = t.cwd.clone();
            t.forward.push(cur);
            self.go(l);
        }
    }

    pub fn forward(&mut self) {
        let t = self.tab_mut();
        if let Some(l) = t.forward.pop() {
            let cur = t.cwd.clone();
            t.back.push(cur);
            self.go(l);
        }
    }

    /// Puts the cursor on display row `i` (clamped) and remembers it by name.
    pub fn set_cursor(&mut self, i: usize) {
        let rows = self.rows();
        let t = &mut self.tabs[self.active];
        if let Some(s) = &mut t.search {
            let len = s.folder.len();
            s.cursor = i.min(len.saturating_sub(1));
            s.offset = list::follow(s.offset, s.cursor, len, rows, SCROLLOFF.min(rows / 2));
            return;
        }
        let Some(f) = self.folders.get(&t.cwd) else {
            return;
        };
        t.cursor = i.min(f.len().saturating_sub(1));
        if let Some(r) = f.row(t.cursor) {
            t.cursors.insert(f.loc.clone(), r.name().clone());
        }
    }

    /// Moves the list under a finger by whole rows.
    pub fn scroll_rows(&mut self, by: i32) {
        let rows = self.rows();
        let off = SCROLLOFF.min(rows / 2);
        let t = &mut self.tabs[self.active];
        let (offset, cursor, len) = match &mut t.search {
            Some(s) => (&mut s.offset, s.cursor, s.folder.len()),
            None => match self.folders.get(&t.cwd) {
                Some(f) => (&mut t.offset, t.cursor, f.len()),
                None => return,
            },
        };
        let (to, cursor) = list::scrolled(*offset, cursor, len, rows, off, by);
        *offset = to;
        self.set_cursor(cursor);
    }

    /// Keeps everything in step after a change: cursors on their names, offsets around them,
    /// the parent and preview columns, the preview, what's watched, the folder cache.
    pub fn settle(&mut self) -> Task<Message> {
        self.ask_password();
        if self.pending_spot
            && self
                .current()
                .is_some_and(|f| f.listing == super::model::Listing::Done)
        {
            self.pending_spot = false;
            self.open_spot();
        }
        let rows = self.rows();
        let off = SCROLLOFF.min(rows / 2);
        let cwd = self.tab().cwd.clone();
        self.ensure(&cwd);
        // current column
        {
            let t = &mut self.tabs[self.active];
            if let Some(f) = self.folders.get(&cwd) {
                let len = f.len();
                let named = t.cursors.get(&cwd).and_then(|n| f.index_of(n));
                match named {
                    Some(i) => t.cursor = i,
                    None => {
                        t.cursor = t.cursor.min(len.saturating_sub(1));
                        if f.listing != Listing::Loading
                            && let Some(r) = f.row(t.cursor)
                        {
                            t.cursors.insert(cwd.clone(), r.name().clone());
                        }
                    }
                }
                t.offset = list::follow(t.offset, t.cursor, len, rows, off);
                if let Some((start, _)) = t.visual
                    && start >= len
                {
                    t.visual = Some((len.saturating_sub(1), t.visual.unwrap().1));
                }
            }
            if let Some(s) = &mut t.search {
                let len = s.folder.len();
                s.cursor = s.cursor.min(len.saturating_sub(1));
                s.offset = list::follow(s.offset, s.cursor, len, rows, off);
            }
        }
        // parent column
        if let Some(parent) = self.parent_loc() {
            self.ensure(&parent);
            let name = match &cwd {
                Loc::Archive { archive, inner } if inner.as_os_str().is_empty() => archive.name(),
                l => l.name(),
            }
            .map(|n| n.to_os_string());
            let t = &self.tabs[self.active];
            if let (Some(f), Some(n)) = (self.folders.get(&parent), name) {
                let i = f.index_of(&n).unwrap_or(0);
                let o = list::follow(t.parent_offset, i, f.len(), rows, off);
                self.tabs[self.active].parent_offset = o;
            }
        }
        // what the spot shows changes under it (a `chmod`, a write)
        if let Some(s) = &self.spot
            && let Some(row) = self.row_at(&s.loc).filter(|r| r.entry != s.row.entry).cloned()
            && let Some(s) = &mut self.spot
        {
            s.row = row;
        }
        let task = self.settle_preview(rows, off);
        self.settle_watch();
        self.evict();
        task
    }

    fn settle_preview(&mut self, rows: usize, off: usize) -> Task<Message> {
        let (Some(row), Some(loc)) = (self.cursor_row().cloned(), self.cursor_loc()) else {
            if self.preview.loc.is_some() {
                self.preview.clear();
                self.scry.stop();
            }
            // An empty folder: its own card, so the column doesn't go blank.
            self.preview.shown = self.empty_folder_info().unwrap_or(Shown::Nothing);
            return Task::none();
        };
        let plan = preview::plan(&loc, &row);
        if let Plan::Folder(l) = &plan {
            self.ensure(l);
            let t = &self.tabs[self.active];
            if let Some(f) = self.folders.get(l) {
                let i = t.cursors.get(l).and_then(|n| f.index_of(n)).unwrap_or(0);
                let o = list::follow(t.preview_offset.min(i), i, f.len(), rows, off);
                self.tabs[self.active].preview_offset = o;
            }
        }
        if self.preview.loc.as_ref() == Some(&loc) {
            let density = self.density();
            return match &mut self.preview.shown {
                Shown::Pdf(pages) => pages.settle(density),
                _ => Task::none(),
            };
        }
        if self.scry.is_playing() {
            self.scry.stop();
        }
        self.tabs[self.active].preview_offset = 0;
        match plan {
            Plan::Folder(l) => {
                self.preview.generation += 1;
                self.preview.loc = Some(loc);
                self.preview.shown = Shown::Folder(l);
                Task::none()
            }
            Plan::Text => {
                let max = self.cfg.preview.max_text_bytes;
                self.preview.load_text(&self.vfs, loc, max);
                Task::none()
            }
            Plan::Media => match &loc {
                Loc::Local(p) => {
                    self.preview.generation += 1;
                    self.preview.loc = Some(loc.clone());
                    self.preview.shown = Shown::Media;
                    let task = self.scry.open(p.clone()).map(Message::Scry);
                    self.prefetch_neighbours();
                    task
                }
                _ => {
                    let size = row.entry.size;
                    self.preview.spool(&self.vfs, loc, size);
                    Task::none()
                }
            },
            Plan::Pdf => match &loc {
                Loc::Local(p) if self.preview.may_open(&loc, p) => self.open_pages(p.clone(), &row),
                Loc::Local(_) => Task::none(),
                _ => {
                    let size = row.entry.size;
                    self.preview.spool(&self.vfs, loc, size);
                    Task::none()
                }
            },
            Plan::Info => {
                self.preview.generation += 1;
                self.preview.loc = Some(loc);
                self.preview.shown = Shown::Info {
                    row: Box::new(row),
                    hex: None,
                    why: None,
                };
                Task::none()
            }
        }
    }

    fn density(&self) -> f32 {
        self.scale * haiiro_iced::access::scale()
    }

    /// Shows a PDF file, which `row` is about.
    pub fn open_pages(&mut self, path: PathBuf, row: &Row) -> Task<Message> {
        let opens = self.opener.as_ref().and_then(|o| {
            let id = o.candidates(PDF).defaults.into_iter().next()?;
            Some(o.apps.get(&id)?.name.to_lowercase())
        });
        let (pages, task) = Pages::open(path, row.shown.to_string(), opens, self.density());
        self.preview.shown = Shown::Pdf(Box::new(pages));
        task
    }

    /// The info card of the folder the cursor is in, when it shows nothing: the row its parent
    /// column already has (no disk call here, the folder may be on a slow mount).
    fn empty_folder_info(&self) -> Option<Shown> {
        let f = self.current()?;
        if !f.is_empty() || matches!(f.listing, Listing::Loading) {
            return None;
        }
        let name = match &self.tab().cwd {
            Loc::Archive { archive, inner } if inner.as_os_str().is_empty() => archive.name(),
            l => l.name(),
        }?
        .to_os_string();
        let parent = self.folders.get(&self.parent_loc()?)?;
        let row = parent.row_by_name(&name)?.clone();
        let why = match &f.listing {
            Listing::Failed(e) => e.clone(),
            _ if f.filter.is_some() => "nothing matches the filter".into(),
            _ => match f.hidden_count() {
                0 => "empty folder".into(),
                1 => "1 hidden file (. shows it)".into(),
                n => format!("{n} hidden files (. shows them)"),
            },
        };
        Some(Shown::Info {
            row: Box::new(row),
            hex: None,
            why: Some(why),
        })
    }

    /// Tells Scry the files around the cursor, so the next image is decoded before it's shown.
    fn prefetch_neighbours(&self) {
        let t = self.tab();
        let Some(f) = self.current() else {
            return;
        };
        let Loc::Local(dir) = &f.loc else {
            return;
        };
        // the neighbours are files the cursor isn't on: not on a slow mount unless asked
        if f.caps.remote && !self.cfg.preview.remote {
            return;
        }
        let from = t.cursor.saturating_sub(2);
        let list: Vec<PathBuf> = (from..(t.cursor + 3).min(f.len()))
            .filter_map(|i| f.row(i))
            .filter(|r| r.mime.starts_with("image/"))
            .map(|r| dir.join(r.name()))
            .collect();
        let here = list
            .iter()
            .position(|p| p.file_name() == f.row(t.cursor).map(|r| r.name().as_os_str()));
        if let Some(i) = here {
            self.scry.focus(&list, i);
        }
    }

    /// The local folders on screen in any tab, for the watcher.
    fn settle_watch(&mut self) {
        let mut want: Vec<(PathBuf, WatchMode)> = Vec::new();
        let mut add = |l: &Loc, folders: &std::collections::HashMap<Loc, Folder>| {
            if let (Loc::Local(p), Some(f)) = (l, folders.get(l))
                && f.is_watchable()
                && !want.iter().any(|(w, _)| w == p)
            {
                want.push((p.clone(), f.caps.watch));
            }
        };
        for t in &self.tabs {
            add(&t.cwd, &self.folders);
            if let Some(p) = t.cwd.parent() {
                add(&p, &self.folders);
            }
        }
        if let Shown::Folder(l) = &self.preview.shown {
            add(l, &self.folders);
        }
        want.sort_by(|a, b| a.0.cmp(&b.0));
        if want != self.watched {
            self.watcher.set(&want);
            // Nothing watched a folder while it was off screen, so one that comes back from
            // the cache is listed again (behind its old rows) now that the watch is in place.
            let back: Vec<Loc> = want
                .iter()
                .filter(|(p, _)| !self.watched.iter().any(|(w, _)| w == p))
                .map(|(p, _)| Loc::Local(p.clone()))
                .filter(|l| self.folders.get(l).is_some_and(|f| f.handle.is_none()))
                .collect();
            self.watched = want;
            for l in back {
                self.relist(&l);
            }
        }
    }

    /// Drops folders that are off screen once there are too many.
    fn evict(&mut self) {
        if self.folders.len() <= KEEP {
            return;
        }
        let keep = self.on_screen();
        let mut old: Vec<(SystemTime, Loc)> = self
            .folders
            .iter()
            .filter(|(l, _)| !keep.contains(l))
            .map(|(l, f)| (f.used, l.clone()))
            .collect();
        old.sort();
        let n = self.folders.len() - KEEP;
        for (_, l) in old.into_iter().take(n) {
            self.folders.remove(&l);
        }
    }

    /// The watcher: a folder changed.
    pub fn on_changed(&mut self, dir: PathBuf, mut rows: Vec<(OsString, Option<Row>)>) {
        let loc = Loc::Local(dir.clone());
        if let Some(f) = self.folders.get_mut(&loc) {
            // a folder that appeared (made, moved or extracted here) gets its item count too
            let fresh: Vec<OsString> = rows
                .iter()
                .filter(|(n, r)| {
                    r.as_ref().is_some_and(Row::is_dir)
                        && f.row_mut_by_name(n).is_none_or(|old| old.items.is_none())
                })
                .map(|(n, _)| n.clone())
                .collect();
            if !f.caps.remote {
                count_items(&loc, &dir, fresh);
            }
            let git = self.git.get(&dir);
            for r in rows.iter_mut().filter_map(|(_, r)| r.as_mut()) {
                r.git = git.and_then(|st| st.flags(&dir.join(r.name())).badge());
            }
            f.apply(rows);
            self.count_in_parent(&loc);
        }
    }

    /// The folder itself went away: anyone in it goes up to what's left.
    pub fn on_gone(&mut self, dir: PathBuf) {
        let loc = Loc::Local(dir.clone());
        self.folders.remove(&loc);
        for i in 0..self.tabs.len() {
            let inside = match &self.tabs[i].cwd {
                Loc::Local(p) => p.starts_with(&dir),
                _ => false,
            };
            if inside {
                let mut up = dir.clone();
                while !up.is_dir() && up.pop() {}
                let active = self.active;
                self.active = i;
                self.go(Loc::Local(up));
                self.active = active;
            }
        }
    }
}

/// Counts what is in each of these subfolders on a worker, for the size column.
fn count_items(loc: &Loc, dir: &Path, subdirs: Vec<OsString>) {
    if subdirs.is_empty() {
        return;
    }
    let dir = dir.to_path_buf();
    let at = loc.clone();
    std::thread::Builder::new()
        .name("satchel-count".into())
        .spawn(move || {
            let counts = subdirs
                .into_iter()
                .filter_map(|n| {
                    let rd = std::fs::read_dir(dir.join(&n)).ok()?;
                    Some((n, rd.take(100_000).count() as u32))
                })
                .collect();
            bus::send(Event::Items {
                loc: at,
                counts: Take::new(counts),
            });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;
    use hecate_satchel::core::archive::{Compress, CompressOpts};
    use hecate_satchel::core::tasks::Job;

    /// A folder with `secret.7z` (its names are encrypted too) and `plain.txt`.
    fn with_secret() -> (Rig, Loc) {
        let mut rig = Rig::new(|at| {
            std::fs::write(at.join("plain.txt"), "words").unwrap();
        });
        let archive = rig.at("secret.7z");
        rig.app.submit(Job::Custom(Box::new(Compress::new(
            vec![rig.at("plain.txt")],
            archive.clone(),
            CompressOpts {
                password: Some("pw".into()),
                ..CompressOpts::default()
            },
        ))));
        rig.idle();
        rig.until("it is listed", |a| {
            a.current()
                .is_some_and(|f| f.index_of(&"secret.7z".into()).is_some())
        });
        (rig, Loc::Local(archive))
    }

    fn inside(archive: &Loc) -> Loc {
        Loc::Archive {
            archive: Box::new(archive.clone()),
            inner: PathBuf::new(),
        }
    }

    fn locked(a: &App, l: &Loc) -> bool {
        a.folders
            .get(l)
            .is_some_and(|f| matches!(f.listing, Listing::Failed(_)))
    }

    fn asks_for(rig: &Rig, of: &Loc) -> bool {
        matches!(rig.asked(), Some(InputFor::Password { archive }) if archive == of)
    }

    #[test]
    fn a_locked_archive_asks_when_it_is_entered_not_when_it_is_previewed() {
        let (mut rig, archive) = with_secret();
        let root = inside(&archive);
        rig.on("secret.7z");
        rig.until("the preview fails", |a| locked(a, &root));
        assert!(rig.app.prompt.is_none(), "a preview asks for nothing");
        rig.keys("l");
        rig.until("it asks", |a| a.prompt.is_some());
        assert!(asks_for(&rig, &archive));
        assert_eq!(rig.asked().unwrap().title(), "password for secret.7z");
        rig.answer("wrong");
        rig.until("it asks again", |a| a.prompt.is_some());
        assert!(asks_for(&rig, &archive));
        rig.answer("pw");
        rig.until("it opens", |a| a.current().is_some_and(|f| f.len() == 1));
        assert!(rig.app.prompt.is_none());
    }

    #[test]
    fn a_task_that_ends_elsewhere_asks_for_no_password() {
        let (mut rig, archive) = with_secret();
        let root = inside(&archive);
        rig.on("secret.7z");
        rig.until("the preview fails", |a| locked(a, &root));
        // on another file, and on screen still: both ways a task used to bring the prompt up
        for name in ["plain.txt", "secret.7z"] {
            rig.on(name);
            let path = rig.at(format!("made next to {name}"));
            rig.app.submit(Job::CreateFile { path, data: vec![] });
            rig.idle();
            std::thread::sleep(std::time::Duration::from_millis(200));
            rig.pump();
            assert!(rig.app.prompt.is_none(), "on {name}");
        }
        // left, so it isn't kept, and asks again on the next visit
        rig.keys("l");
        rig.until("it asks", |a| a.prompt.is_some());
        rig.keys("<Esc>");
        assert_eq!(rig.app.tab().cwd, archive.parent().unwrap());
        rig.keys("l");
        rig.until("it asks again", |a| a.prompt.is_some());
    }

    #[test]
    fn a_job_that_needs_a_password_waits_for_the_open_prompt() {
        let (mut rig, archive) = with_secret();
        rig.on("secret.7z");
        rig.app.extract_here();
        rig.keys("a");
        assert!(matches!(rig.asked(), Some(InputFor::Create { .. })));
        rig.until("the extraction stops", |a| {
            !a.ended.is_empty() && a.locked.len() == 1
        });
        assert!(
            matches!(rig.asked(), Some(InputFor::Create { .. })),
            "what is being typed stays"
        );
        rig.keys("<Esc>");
        assert!(asks_for(&rig, &archive));
        rig.answer("pw");
        rig.idle();
        assert_eq!(std::fs::read(rig.at("secret/plain.txt")).unwrap(), b"words");
    }
}
