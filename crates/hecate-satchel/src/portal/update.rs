//! The chooser's keys and clicks, and choosing: what Enter picks in each mode, the save name's
//! checks and the replace question, cancel.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use haiiro_iced::iced::{Task, clipboard};
use hecate_keys::{Key, KeyCode};
use hecate_mpv::RawHandles;

use hecate_satchel::core::keys::{KillKind, RenameCursor};
use hecate_satchel::core::open::uri::path_to_uri;
use hecate_satchel::core::vfs::Loc;

use super::{Answer, Focus, Kind, refusal, send};
use crate::ui::model::Pick;
use crate::ui::prompt::{ConfirmFor, Prompt};
use crate::ui::{App, Message};

#[derive(Clone, Debug)]
pub enum Msg {
    Filter(usize),
    /// Set a select's value.
    Choice(usize, String),
    /// Flip a switch (or step a select).
    Step(usize),
    /// The accept button.
    Accept,
    /// Folder mode: the folder you are in.
    Here,
    Cancel,
    Place(usize),
    FocusName,
    /// A key went up (for the arm's held keys).
    KeyUp(KeyCode),
    /// The window got the keyboard: arm again.
    Focused,
}

/// Whether `path` may be written into (a save's folder).
pub fn writable(dir: &Path) -> bool {
    rustix::fs::access(dir, rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK).is_ok()
}

impl App {
    pub fn is_chooser(&self) -> bool {
        self.chooser.is_some()
    }

    /// The predicate a folder's files are shown by, under the current filter.
    pub fn chooser_pick(&self) -> Option<Pick> {
        let c = self.chooser.as_ref()?;
        let i = c.filter?;
        let filters = c.filters.clone();
        Some(Arc::new(move |r: &crate::ui::model::Row| {
            filters.matches(i, &r.entry.name, &r.mime)
        }))
    }

    /// Apply a changed filter to every folder on screen, keeping the cursor on its row.
    fn chooser_refilter(&mut self) {
        let pick = self.chooser_pick();
        let cursor_name = self.cursor_row().map(|r| r.name().clone());
        for f in self.folders.values_mut() {
            f.set_pick(pick.clone());
        }
        let cwd = self.tab().cwd.clone();
        let at = cursor_name
            .and_then(|n| self.folders.get(&cwd).and_then(|f| f.index_of(&n)))
            .unwrap_or(0);
        self.set_cursor(at);
    }

    /// Satchel's own Escape has nothing left to do.
    fn nothing_to_escape(&self) -> bool {
        let t = self.tab();
        t.find.is_none()
            && t.visual.is_none()
            && t.selected.is_empty()
            && t.search.is_none()
            && self.current().is_none_or(|f| f.filter.is_none())
    }

    /// The window is up: become the app's window's child.
    pub fn chooser_attach(&mut self, h: RawHandles) {
        let Some(c) = &mut self.chooser else { return };
        // The window is up now: the arm counts from here (and again on every focus).
        c.arm.start();
        if c.parent.is_some() {
            return;
        }
        let Some(handle) = c.ask.wayland_parent().map(str::to_owned) else {
            return;
        };
        // SAFETY: the handles are this window's, taken on iced's thread; `parent` is dropped
        // in `chooser_finish` and `quit`, before the window closes.
        match unsafe { super::parent::set(h, &handle) } {
            Ok(p) => c.parent = Some(p),
            Err(e) => tracing::info!("parenting the chooser: {e}"),
        }
    }

    pub fn chooser_msg(&mut self, m: Msg) -> Task<Message> {
        let Some(c) = &mut self.chooser else {
            return Task::none();
        };
        match m {
            Msg::Filter(i) => {
                c.set_filter(i);
                self.chooser_refilter();
            }
            Msg::Choice(i, v) => c.set_choice(i, v),
            Msg::Step(i) => c.step_choice(i, false),
            Msg::Accept => return self.chooser_accept(false),
            Msg::Here => return self.chooser_accept(true),
            Msg::Cancel => return self.chooser_cancel(),
            Msg::KeyUp(code) => c.arm.release(code),
            Msg::Focused => c.arm.start(),
            Msg::FocusName => {
                if c.ask.kind == Kind::Save {
                    c.focus = Focus::Name;
                }
            }
            Msg::Place(i) => {
                if let Some(p) = c.places.get(i) {
                    let path = p.path.clone();
                    self.go(Loc::Local(path));
                }
            }
        }
        Task::none()
    }

    /// Keys the chooser takes before Satchel's keymap: `None` lets them through.
    pub fn chooser_key(&mut self, k: &Key, text: Option<&str>) -> Option<Task<Message>> {
        self.chooser.as_ref()?;
        if self.menu.is_some() || self.help.is_some() || self.prompt.is_some() || self.spot.is_some() {
            return None;
        }
        let m = k.mods;
        // Alt chords work from the name field and the list alike.
        if m.alt && !m.ctrl && !m.logo {
            if let KeyCode::Char(ch) = k.code {
                let c = self.chooser.as_mut()?;
                match ch {
                    'f' | 'F' => {
                        c.step_filter(ch == 'F');
                        self.chooser_refilter();
                        return Some(Task::none());
                    }
                    '1'..='9' => {
                        let i = ch as usize - '1' as usize;
                        c.step_choice(i, false);
                        return Some(Task::none());
                    }
                    _ => {}
                }
            }
            return None;
        }
        if !self.pending.is_empty() {
            return None;
        }
        let c = self.chooser.as_ref()?;
        let saving = c.ask.kind == Kind::Save;
        let in_name = saving && c.focus == Focus::Name;
        match k.code {
            KeyCode::Enter if !m.alt && !m.logo => return Some(self.chooser_accept(m.ctrl)),
            KeyCode::Tab if saving && !m.ctrl && !m.alt => {
                let c = self.chooser.as_mut()?;
                c.focus = if c.focus == Focus::Name {
                    Focus::List
                } else {
                    Focus::Name
                };
                return Some(Task::none());
            }
            KeyCode::Esc if in_name || self.nothing_to_escape() => return Some(self.chooser_cancel()),
            _ => {}
        }
        if !in_name {
            return None;
        }
        Some(self.name_key(k, text))
    }

    /// Typing in the save name.
    fn name_key(&mut self, k: &Key, text: Option<&str>) -> Task<Message> {
        let m = k.mods;
        // Up and Down still walk the list.
        let rows = self.current().map_or(0, |f| f.len());
        let cursor = self.tab().cursor;
        let page = self.rows().max(2) - 1;
        let to = match k.code {
            KeyCode::Up => Some(cursor.saturating_sub(1)),
            KeyCode::Down => Some((cursor + 1).min(rows.saturating_sub(1))),
            KeyCode::PageUp => Some(cursor.saturating_sub(page)),
            KeyCode::PageDown => Some((cursor + page).min(rows.saturating_sub(1))),
            _ => None,
        };
        if let Some(i) = to {
            self.set_cursor(i);
            return Task::none();
        }
        let Some(c) = &mut self.chooser else {
            return Task::none();
        };
        let line = &mut c.name;
        let fresh = std::mem::replace(&mut c.name_fresh, false);
        match (k.code, m.ctrl) {
            (KeyCode::Char('v'), true) => {
                c.name_fresh = fresh;
                return clipboard::read().map(Message::PasteText);
            }
            (KeyCode::Char('u'), true) => line.kill(KillKind::LineStart),
            (KeyCode::Char('k'), true) => line.kill(KillKind::LineEnd),
            (KeyCode::Char('w'), true) | (KeyCode::Backspace, true) => line.kill(KillKind::WordBackward),
            (KeyCode::Char('z'), true) if m.shift => line.redo(),
            (KeyCode::Char('Z'), true) => line.redo(),
            (KeyCode::Char('z'), true) => line.undo(),
            (KeyCode::Char('a'), true) => line.home(),
            (KeyCode::Char('e'), true) => line.end(),
            (KeyCode::Left, true) => line.word(-1),
            (KeyCode::Right, true) => line.word(1),
            (KeyCode::Left, false) => line.move_by(-1),
            (KeyCode::Right, false) => line.move_by(1),
            (KeyCode::Home, _) => line.home(),
            (KeyCode::End, _) => line.end(),
            (KeyCode::Backspace, false) => {
                if fresh {
                    line.kill(KillKind::LineStart);
                } else {
                    line.backspace();
                }
            }
            (KeyCode::Delete, _) => line.delete(),
            (KeyCode::Char(_), false) if !m.logo => {
                let typed = text.unwrap_or_default();
                if fresh && !typed.is_empty() {
                    line.kill(KillKind::LineStart);
                }
                line.insert(&typed.replace('\n', ""));
            }
            _ => c.name_fresh = fresh,
        }
        Task::none()
    }

    /// Pasted text for the name field (Ctrl+V).
    pub fn chooser_paste(&mut self, t: &str) -> bool {
        let Some(c) = &mut self.chooser else {
            return false;
        };
        if c.ask.kind != Kind::Save || c.focus != Focus::Name || self.prompt.is_some() {
            return false;
        }
        if std::mem::take(&mut c.name_fresh) {
            c.name.kill(KillKind::LineStart);
        }
        c.name.insert(t.lines().next().unwrap_or(""));
        true
    }

    /// `open` (Enter, double click) inside the chooser chooses instead of launching an app.
    pub fn chooser_open(&mut self) -> Option<Task<Message>> {
        self.chooser.as_ref()?;
        Some(self.chooser_accept(false))
    }

    fn cwd_local(&self) -> Option<PathBuf> {
        self.tab().cwd.as_local().map(Path::to_path_buf)
    }

    /// Every key down, before it is handled: note whether it may answer (the arm).
    pub fn chooser_key_down(&mut self, k: &Key, repeat: bool) {
        if let Some(c) = &mut self.chooser {
            c.key_may_answer = Some(c.arm.press(k.code, repeat));
        }
    }

    /// The key is handled.
    pub fn chooser_key_done(&mut self) {
        if let Some(c) = &mut self.chooser {
            c.key_may_answer = None;
        }
    }

    /// Enter: choose what the mode picks (`here`: folder mode's "the folder you are in").
    pub fn chooser_accept(&mut self, here: bool) -> Task<Message> {
        self.osk_entered();
        let Some(c) = &self.chooser else {
            return Task::none();
        };
        // Enter, Ctrl+Enter, `l`, a double click or the button: none answer before the arm.
        if !c.key_may_answer.unwrap_or_else(|| c.arm.ready()) {
            return Task::none();
        }
        let Some(cwd) = self.cwd_local() else {
            self.say(
                "pick something on disk: files inside an archive or the trash can't be handed to an app",
                true,
            );
            return Task::none();
        };
        if self.tab().search.is_some() && !here {
            // A search result row: go to it first, like Enter in Satchel.
            if self.cursor_row().is_some_and(|r| r.is_dir()) {
                return self.leave_search_to_cursor();
            }
        }
        match (c.ask.kind, c.ask.folders()) {
            (Kind::Save, _) => self.accept_save(&cwd),
            (_, true) => self.accept_folder(&cwd, here),
            (_, false) => self.accept_files(&cwd),
        }
    }

    fn accept_files(&mut self, cwd: &Path) -> Task<Message> {
        let Some(c) = &self.chooser else {
            return Task::none();
        };
        let multiple = c.ask.multiple;
        let selected = !self.tab().selected.is_empty() || self.tab().visual.is_some();
        if !selected && self.cursor_row().is_some_and(|r| r.is_dir()) {
            return self.enter();
        }
        let targets = self.targets();
        let mut files: Vec<PathBuf> = Vec::new();
        for l in &targets {
            match l {
                Loc::Local(p) if !p.is_dir() => files.push(p.clone()),
                Loc::Local(_) => {}
                _ => {
                    self.say(
                        "files inside an archive or the trash can't be handed to an app",
                        true,
                    );
                    return Task::none();
                }
            }
        }
        if files.is_empty() {
            self.say("nothing to open: pick a file", false);
            return Task::none();
        }
        if !multiple && files.len() > 1 {
            self.say(format!("{} takes one file: pick one", self.chooser_who()), true);
            return Task::none();
        }
        let uris = files.iter().map(|p| path_to_uri(p)).collect();
        let answer = self.chooser.as_ref().map(|c| c.answer(uris, cwd));
        self.chooser_finish(answer)
    }

    fn accept_folder(&mut self, cwd: &Path, here: bool) -> Task<Message> {
        let Some(c) = &self.chooser else {
            return Task::none();
        };
        let save_files = c.ask.kind == Kind::SaveFiles;
        let multiple = c.ask.multiple;
        let mut folders: Vec<PathBuf> = if here {
            vec![cwd.to_path_buf()]
        } else {
            let selected: Vec<PathBuf> = self
                .targets()
                .into_iter()
                .filter_map(|l| l.as_local().map(Path::to_path_buf))
                .filter(|p| p.is_dir())
                .collect();
            let any_selection = !self.tab().selected.is_empty() || self.tab().visual.is_some();
            if any_selection && !selected.is_empty() {
                selected
            } else {
                vec![self.chooser_target_folder(cwd)]
            }
        };
        if !multiple || save_files {
            folders.truncate(1);
        }
        let Some(first) = folders.first().cloned() else {
            return Task::none();
        };
        if save_files && !writable(&first) {
            self.say(
                format!("you can't write in {}", crate::ui::fmt::tilde(&first)),
                true,
            );
            return Task::none();
        }
        let answer = self.chooser.as_ref().map(|c| {
            if save_files {
                c.answer(Vec::new(), &first)
            } else {
                c.answer(folders.iter().map(|p| path_to_uri(p)).collect(), cwd)
            }
        });
        self.chooser_finish(answer)
    }

    /// Folder mode's answer for Enter: the folder under the cursor, else the one you're in.
    pub fn chooser_target_folder(&self, cwd: &Path) -> PathBuf {
        if self.tab().search.is_none()
            && let Some(r) = self.cursor_row()
            && r.is_dir()
            && let Some(Loc::Local(p)) = self.cursor_loc()
        {
            return p;
        }
        cwd.to_path_buf()
    }

    fn accept_save(&mut self, cwd: &Path) -> Task<Message> {
        let Some(focus) = self.chooser.as_ref().map(|c| c.focus) else {
            return Task::none();
        };
        // From the list, Enter on a file takes its name (and asks before replacing it).
        if focus == Focus::List
            && let Some(r) = self.cursor_row()
        {
            if r.is_dir() {
                return self.enter();
            }
            let name = r.shown.clone();
            if let Some(c) = &mut self.chooser {
                c.name.set(name);
                c.name.place(RenameCursor::BeforeExt);
                c.name_fresh = false;
                c.focus = Focus::Name;
            }
        }
        let (typed, offered) = match &self.chooser {
            Some(c) => (c.name.text.trim().to_owned(), c.ask.name.clone()),
            None => return Task::none(),
        };
        if typed.is_empty() {
            if let Some(c) = &mut self.chooser {
                c.focus = Focus::Name;
            }
            self.say("type a name to save as", true);
            return Task::none();
        }
        let target = match typed.strip_prefix("~/") {
            Some(rest) => self.dirs.home.join(rest),
            None => cwd.join(&typed),
        };
        let target = hecate_satchel::core::ops::names::normalize(&target);
        if target.is_dir() {
            // A folder's name: go there and keep the name that was offered.
            if let Some(c) = &mut self.chooser {
                c.name.set(offered);
                c.name.place(RenameCursor::BeforeExt);
                c.name_fresh = true;
            }
            self.go(Loc::Local(target));
            return Task::none();
        }
        let Some(dir) = target.parent().map(Path::to_path_buf) else {
            return Task::none();
        };
        if target.file_name().is_none_or(|n| n == OsStr::new("..")) {
            self.say("that isn't a file name", true);
            return Task::none();
        }
        if !dir.is_dir() {
            self.say(
                format!("there is no folder {}", crate::ui::fmt::tilde(&dir)),
                true,
            );
            return Task::none();
        }
        if !writable(&dir) {
            self.say(
                format!("you can't write in {}", crate::ui::fmt::tilde(&dir)),
                true,
            );
            return Task::none();
        }
        if std::fs::symlink_metadata(&target).is_ok() {
            let name = target.file_name().map(crate::ui::fmt::name).unwrap_or_default();
            let detail = std::fs::metadata(&target)
                .map(|m| {
                    format!(
                        "{} · {}",
                        crate::ui::fmt::size(m.len()),
                        crate::ui::fmt::short_time(m.modified().ok())
                    )
                })
                .unwrap_or_default();
            self.prompt = Some(Prompt::Confirm {
                title: format!("replace {name}?"),
                detail: vec![detail],
                danger: true,
                purpose: ConfirmFor::Replace(target),
            });
            return Task::none();
        }
        let answer = self
            .chooser
            .as_ref()
            .map(|c| c.answer(vec![path_to_uri(&target)], &dir));
        self.chooser_finish(answer)
    }

    /// The person said yes to replacing `target`.
    pub fn chooser_replace(&mut self, target: PathBuf) -> Task<Message> {
        let dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
        let answer = self
            .chooser
            .as_ref()
            .map(|c| c.answer(vec![path_to_uri(&target)], &dir));
        self.chooser_finish(answer)
    }

    pub fn chooser_cancel(&mut self) -> Task<Message> {
        self.chooser_finish(Some(Answer {
            folder: self.cwd_local().map(|p| path_to_uri(&p)).unwrap_or_default(),
            ..refusal(1)
        }))
    }

    fn chooser_finish(&mut self, answer: Option<Answer>) -> Task<Message> {
        let Some(c) = &mut self.chooser else {
            return Task::none();
        };
        if !c.done {
            c.done = true;
            if let Some(a) = answer {
                send(&a);
            }
        }
        c.parent = None;
        // Not `quit`: it keeps the person's folder settings, session and cwd file, and the
        // chooser is no browsing of theirs (X3 #2). Only the cleanup.
        self.sched.cancel_all();
        crate::preview::clean_spool();
        self.scry.stop();
        self.wl = None;
        haiiro_iced::iced::exit()
    }

    fn chooser_who(&self) -> String {
        self.chooser.as_ref().map(|c| c.ask.who()).unwrap_or_default()
    }
}
