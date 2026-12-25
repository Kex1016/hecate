//! Messages, keys and the commands they run.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced::{Point, Task, clipboard, window};
use hecate_keys::{Key, KeyCode, Outcome};

use hecate_satchel::core::keys::{Command, CopyWhat, InputMove, JumpKind, MarkOp, Move, SearchVia, State};
use hecate_satchel::core::meta::Algo;
use hecate_satchel::core::ops::{Choice, Resolution};
use hecate_satchel::core::search::{self, NameFilter, next_match};
use hecate_satchel::core::tasks::{Job, LinkKind};
use hecate_satchel::core::vfs::{Entry, Loc};

use super::bus::{self, Take};
use super::hints::{Help, Hint};
use super::list::{self, Col, ListMsg};
use super::menu::DropAct;
use super::model::{Folder, Listing, Row};
use super::prompt::{ConfirmFor, InputFor, PickFor, PickItem, Prompt};
use super::spot::{self, Spot};
use super::tab::{Find, SearchView, Tab};
use super::{App, DragIn, Event, Message, SearchNote, TaskNote};
use crate::dnd::{Action, Wl, WlEvent};
use crate::preview::Shown;
use crate::preview::pages::PDF;

/// How long a drag rests on a folder before it opens.
const SPRING: Duration = Duration::from_millis(700);

/// How long an answering prompt ignores answers after it opens, longer with slow keys on.
const ARM: Duration = Duration::from_millis(400);

impl App {
    pub fn update(&mut self, msg: Message) -> Task<Message> {
        let task = self.handle(msg);
        let tag = self.prompt.as_ref().and_then(Prompt::answer_tag);
        if tag != self.prompt_tag {
            self.armed_until = tag
                .as_ref()
                .map(|_| Instant::now() + ARM + hecate_ipc::slow_keys_delay());
            self.prompt_tag = tag;
        }
        self.settle_osk();
        let settled = self.settle();
        Task::batch([task, settled])
    }

    /// Whether a key may reach the open prompt: an answering prompt drops auto-repeats, and
    /// right after it opens takes nothing but Esc.
    fn key_reaches_prompt(&self, k: &Key, repeat: bool) -> bool {
        if self.prompt_tag.is_none() {
            return true;
        }
        if repeat {
            return false;
        }
        k.code == KeyCode::Esc || self.armed_until.is_none_or(|t| Instant::now() >= t)
    }

    fn handle(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Bus(ev) => self.on_event(ev),
            Message::Opened(Some(id)) => {
                self.window = Some(id);
                Task::batch([
                    self.scry.attach(id).map(Message::Scry),
                    window::run(id, |w| hecate_mpv::raw_handles(w)).map(Message::Handles),
                    window::size(id).map(Message::Resized),
                    window::scale_factor(id).map(Message::Scale),
                ])
            }
            Message::Opened(None) => Task::none(),
            Message::Handles(Some(h)) => {
                self.chooser_attach(h);
                if self.wl.is_none() {
                    // SAFETY: the handles are this window's, taken on iced's thread; `wl` is
                    // dropped in `leave_window` before the window closes.
                    match unsafe { Wl::start(h) } {
                        Ok(wl) => self.wl = Some(wl),
                        Err(e) => self.say(format!("drag and drop is off: {e}"), true),
                    }
                }
                Task::none()
            }
            Message::Handles(None) => {
                self.say("drag and drop needs Wayland", false);
                Task::none()
            }
            Message::Scry(m) => self.scry.update(m).map(Message::Scry),
            Message::Pages(m) => match &mut self.preview.shown {
                Shown::Pdf(pages) => pages.update(m),
                _ => Task::none(),
            },
            Message::Scale(scale) => {
                self.scale = scale;
                Task::none()
            }
            Message::Bulk(i) => self.bulk_input(i),
            Message::Scribe(i) => match &mut self.preview.shown {
                Shown::Text(ed) => ed.update(i).task.map(Message::Scribe),
                _ => Task::none(),
            },
            Message::Key {
                key,
                modified,
                mods,
                text,
                repeat,
            } => {
                self.mods = mods;
                let Some(k) = hecate_scribe::widget::keys::from_iced(&key, &modified, mods) else {
                    return Task::none();
                };
                self.chooser_key_down(&k, repeat);
                let t = if self.key_reaches_prompt(&k, repeat) {
                    // The file chooser's own keys first (Enter chooses, Esc cancels...).
                    match self.chooser_key(&k, text.as_deref()) {
                        Some(t) => t,
                        None => self.on_key(k, text, repeat),
                    }
                } else {
                    Task::none()
                };
                self.chooser_key_done();
                t
            }
            Message::Modifiers(m) => {
                self.mods = m;
                Task::none()
            }
            Message::Resized(s) => {
                self.size = s;
                Task::none()
            }
            Message::List(col, m) => self.on_list(col, m),
            Message::MenuHover(i) => {
                if let Some(m) = &mut self.menu
                    && m.items.get(i).is_some_and(|it| it.enabled)
                {
                    m.cursor = i;
                }
                Task::none()
            }
            Message::MenuPick(i) => self.menu_pick(i),
            Message::MenuClose => {
                self.close_menu();
                Task::none()
            }
            Message::MenuStep(by) => {
                if let Some(m) = &mut self.menu {
                    m.step(by);
                }
                Task::none()
            }
            Message::TabClick(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                    self.refresh_free();
                }
                Task::none()
            }
            Message::Route(r) => self.on_route(r),
            Message::Tick => {
                self.tick();
                Task::none()
            }
            Message::CloseRequested if self.is_chooser() => self.chooser_cancel(),
            Message::CloseRequested => self.quit(false),
            Message::Portal(m) => self.chooser_msg(m),
            Message::PasteText(Some(t)) if self.chooser_paste(&t) => Task::none(),
            Message::PasteText(t) => {
                if let (Some(t), Some(Prompt::Input { line, .. })) = (t, &mut self.prompt) {
                    line.insert(t.lines().next().unwrap_or(""));
                }
                self.after_edit();
                Task::none()
            }
        }
    }

    fn tick(&mut self) {
        if self.notice.as_ref().is_some_and(|n| Instant::now() >= n.until) {
            self.notice = None;
        }
        let spring = self
            .drag_in
            .as_ref()
            .and_then(|d| d.over)
            .filter(|(_, _, since)| since.elapsed() >= SPRING);
        if let Some((col, i, _)) = spring {
            if let Some(d) = &mut self.drag_in {
                d.over = None;
            }
            if let Some(loc) = self.folder_row_loc(col, i) {
                self.cd(loc);
            }
        }
    }

    pub fn quit(&mut self, forced: bool) -> Task<Message> {
        // The file chooser is no browsing of the person's: it ends without touching their
        // folder settings, session or cwd file (X3 #2).
        if self.is_chooser() {
            return self.chooser_cancel();
        }
        if !forced && self.tasks.values().any(|t| !super::ops::is_over(t)) {
            self.prompt = Some(Prompt::Confirm {
                title: "tasks are still running. quit and stop them?".into(),
                detail: self.tasks.values().map(|t| t.title.clone()).take(6).collect(),
                danger: true,
                purpose: ConfirmFor::Quit,
            });
            return Task::none();
        }
        self.sched.cancel_all();
        if let Err(e) = self.folder_state.save() {
            tracing::warn!("saving folder settings: {e}");
        }
        self.save_session();
        self.write_cwd_file();
        crate::preview::clean_spool();
        self.leave_window();
        haiiro_iced::iced::exit()
    }

    /// Lets go of everything that stands on the window's own Wayland connection, which is
    /// gone once the window is.
    pub(crate) fn leave_window(&mut self) {
        self.scry.stop();
        self.pending_drop = None;
        self.wl = None;
    }

    fn close_menu(&mut self) {
        self.menu = None;
        self.menu_targets.clear();
        if let Some(pd) = self.pending_drop.take()
            && let Some(o) = pd.offer
        {
            o.finish(None);
        }
    }

    fn menu_pick(&mut self, i: usize) -> Task<Message> {
        let Some(m) = self.menu.take() else {
            return Task::none();
        };
        let Some(item) = m.items.get(i).filter(|it| it.enabled) else {
            self.menu = Some(m);
            return Task::none();
        };
        let act = item.act.clone();
        let t = self.menu_act(act);
        self.menu_targets.clear();
        t
    }

    // ---- events from workers ----

    fn on_event(&mut self, ev: Event) -> Task<Message> {
        match ev {
            Event::Listed { id, loc, ev } => return self.on_listed(id, loc, ev),
            Event::Changed { dir, rows } => {
                if let Some(rows) = rows.take() {
                    self.on_changed(dir, rows);
                }
            }
            Event::Rescan(dir) => self.reload(&Loc::Local(dir)),
            Event::Gone(dir) => self.on_gone(dir),
            Event::Items { loc, counts } => {
                if let (Some(f), Some(counts)) = (self.folders.get_mut(&loc), counts.take()) {
                    for (n, c) in counts {
                        if let Some(r) = f.row_mut_by_name(&n) {
                            r.items = Some(c);
                        }
                    }
                    if f.view.sort_by == hecate_satchel::core::config::SortBy::Size {
                        f.resort();
                    }
                }
            }
            Event::Git { dir, status } => {
                if let Some(st) = status {
                    self.git.insert(dir.clone(), st.clone());
                    self.apply_git(&dir, &st);
                }
            }
            Event::Task(n) => self.on_task(n),
            Event::Preview(note) => {
                let row = self.cursor_row().cloned();
                if let Some(path) = self.preview.take(note, row.as_ref()) {
                    if let Some(row) = row.filter(|r| r.mime == PDF) {
                        return self.open_pages(path, &row);
                    }
                    return self.scry.open(path).map(Message::Scry);
                }
            }
            Event::Search { generation, note } => self.on_search(generation, note),
            Event::Opener(o) => {
                if let Some(o) = o.take() {
                    self.opener = Some(Arc::new(o));
                }
            }
            Event::Free { path, free } => {
                self.free.insert(path, free);
            }
            Event::Spot { id, fact } => {
                if let Some(s) = self.spot.as_mut().filter(|s| s.id == id)
                    && let Err(e) = s.learn(fact)
                {
                    self.say(e, true);
                }
            }
            Event::Wl(e) => return self.on_wl(e),
            Event::Notice(t, err) => self.say(t, err),
            Event::TrashSize(b) => self.trash_size = Some(b),
            Event::Drives(d) => self.drives = d,
            Event::DriveOpened(p) => self.cd(Loc::Local(p)),
            Event::Connected {
                uri,
                remember,
                password,
                result,
            } => self.connected(uri, remember, password, result),
            Event::Show { how, paths, token } => return self.show(how, paths, token),
        }
        Task::none()
    }

    fn on_task(&mut self, n: TaskNote) {
        match n {
            TaskNote::Info(i) => {
                if i.short_of > 0 && self.tasks.get(&i.id).is_none_or(|t| t.short_of == 0) {
                    self.say(
                        format!("{}: {} (w shows it)", i.title, super::tasks::short_text(&i)),
                        true,
                    );
                }
                self.tasks.insert(i.id, i);
            }
            TaskNote::Ask(ask) => {
                if self.force_tasks.contains(&ask.task) {
                    if let Some(r) = ask.reply.take() {
                        r.send(Resolution {
                            choice: Choice::Overwrite,
                            apply_to_rest: true,
                        });
                    }
                } else if self.prompt.is_none() {
                    self.prompt = Some(Prompt::Conflict {
                        ask,
                        apply_to_rest: false,
                    });
                } else {
                    self.asks.push(ask);
                }
            }
            TaskNote::Finished {
                info,
                failed,
                fatal,
                problem,
                skipped,
            } => {
                self.tasks.remove(&info.id);
                self.force_tasks.remove(&info.id);
                super::tasks::remember(
                    &mut self.ended,
                    super::tasks::Ended {
                        info: info.clone(),
                        error: fatal.clone().or_else(|| failed.first().cloned()),
                        failed: failed.len(),
                        skipped,
                        at: Instant::now(),
                    },
                );
                self.refresh_free();
                if self.tabs.iter().any(|t| super::trash::is_trash(&t.cwd)) {
                    self.refresh_trash_size();
                    // the trash's watch is on every trash's info/: list it again anyway, a
                    // restore or delete there must not leave the row behind
                    if self.folders.contains_key(&Loc::trash_root()) {
                        self.reload(&Loc::trash_root());
                    }
                }
                let retry = self.retry.remove(&info.id);
                use hecate_satchel::core::archive::Problem;
                if let (Some(p @ (Problem::NeedsPassword | Problem::WrongPassword)), Some((archive, make))) =
                    (problem, retry)
                {
                    self.needs_password(archive, p, Some(make));
                } else if let Some(f) = fatal {
                    self.say(format!("{}: {f}", info.title), true);
                } else if let Some(first) = failed.first() {
                    let more = failed.len() - 1;
                    let tail = if more > 0 {
                        format!(" (and {more} more)")
                    } else {
                        String::new()
                    };
                    self.say(format!("{}: {first}{tail}", info.title), true);
                } else if skipped > 0 {
                    self.say(format!("{}: {skipped} skipped", info.title), false);
                }
                self.reload_unwatched();
                self.after_task(&info);
            }
        }
    }

    fn on_search(&mut self, generation: u64, note: SearchNote) {
        if generation != self.search_generation {
            return;
        }
        let Some(s) = self.tabs.iter_mut().find_map(|t| t.search.as_mut()) else {
            return;
        };
        match note {
            SearchNote::Hits(h) => {
                let Some(h) = h.take() else { return };
                let mut rows = Vec::with_capacity(h.len());
                for (hit, row) in h {
                    s.hits.insert(row.name().clone(), hit);
                    rows.push(row);
                }
                s.folder.push(rows);
            }
            SearchNote::Done(sum) => {
                s.folder.done(Ok(()));
                s.done = Some(sum);
            }
        }
    }

    fn on_wl(&mut self, e: WlEvent) -> Task<Message> {
        self.on_wl_at(e, haiiro_iced::access::scale())
    }

    /// Drag and drop has its own connection, so its points are the window's: `scale` of them
    /// make one of iced's (the text size).
    pub(crate) fn on_wl_at(&mut self, e: WlEvent, scale: f32) -> Task<Message> {
        let point = |x: f64, y: f64| Point::new(x as f32 / scale, y as f32 / scale);
        match e {
            WlEvent::Ready => {}
            WlEvent::Failed(e) => {
                self.wl = None;
                self.say(format!("drag and drop stopped: {e}"), true);
            }
            WlEvent::Enter { x, y, files } => {
                self.drag_in = Some(DragIn {
                    at: point(x, y),
                    over: None,
                    files,
                });
                self.drag_motion(point(x, y));
            }
            WlEvent::Motion { x, y } => self.drag_motion(point(x, y)),
            WlEvent::Leave => self.drag_in = None,
            WlEvent::Drop {
                paths,
                action,
                x,
                y,
                offer,
            } => {
                self.drag_in = None;
                let at = point(x, y);
                let dest = self.drop_target(at).0;
                let offer = offer.take();
                if paths.is_empty() {
                    if let Some(o) = offer {
                        o.finish(None);
                    }
                    return Task::none();
                }
                // Our own files dropped back where they are: nothing to do.
                if let Loc::Local(d) = &dest
                    && paths.iter().all(|p| p.parent() == Some(d.as_path()))
                    && self.dragging.is_some()
                {
                    if let Some(o) = offer {
                        o.finish(None);
                    }
                    return Task::none();
                }
                match action {
                    Action::Copy | Action::Move => {
                        if let Some(o) = offer {
                            o.finish(Some(action));
                        }
                        let act = if action == Action::Move {
                            DropAct::Move
                        } else {
                            DropAct::Copy
                        };
                        self.drop_into(dest, paths, act);
                    }
                    Action::Ask | Action::None => self.show_drop_menu(at, dest, paths, offer),
                }
            }
            WlEvent::DragDone { action } => {
                tracing::debug!("our drag ended: {action:?}");
                self.dragging = None;
            }
            WlEvent::ClipboardLost => {
                if self.yank.is_some() {
                    self.yank = None;
                }
            }
            WlEvent::Selection { mimes } => tracing::debug!("clipboard offers {mimes:?}"),
            WlEvent::Pasted(f) => self.on_pasted(f),
            WlEvent::Data { mime, bytes } => {
                tracing::debug!("pasting {} bytes of {mime} as a file", bytes.len());
                self.on_clipboard_data(bytes)
            }
        }
        Task::none()
    }

    /// The folder a row of a column stands for, if it is one.
    fn folder_row_loc(&self, col: Col, i: usize) -> Option<Loc> {
        let f = self.column_folder(col)?;
        let r = f.row(i)?;
        r.is_dir().then(|| f.loc.join(r.name()))
    }

    /// The folder a column shows.
    pub fn column_folder(&self, col: Col) -> Option<&Folder> {
        match col {
            Col::Current => self.current(),
            Col::Parent => self.folders.get(&self.parent_loc()?),
            Col::Preview => match &self.preview.shown {
                Shown::Folder(l) => self.folders.get(l),
                _ => None,
            },
            Col::Search => self.tab().search.as_ref().map(|s| &s.folder),
        }
    }

    fn column_offset(&self, col: Col) -> usize {
        let t = self.tab();
        match col {
            Col::Current => t.offset,
            Col::Parent => t.parent_offset,
            Col::Preview => t.preview_offset,
            Col::Search => t.search.as_ref().map_or(0, |s| s.offset),
        }
    }

    /// Where a drop at `p` goes: the folder row under it, else the column's folder, else here.
    pub fn drop_target(&self, p: Point) -> (Loc, Option<(Col, usize)>) {
        let cwd = self.tab().cwd.clone();
        for (col, r) in self.columns() {
            if !r.contains(p) {
                continue;
            }
            let col = if col == Col::Current && self.tab().search.is_some() {
                Col::Search
            } else {
                col
            };
            let i = self.column_offset(col) + ((p.y - r.y) / self.row_h).floor().max(0.) as usize;
            if col != Col::Search
                && let Some(l) = self.folder_row_loc(col, i)
            {
                return (l, Some((col, i)));
            }
            return match self.column_folder(col) {
                Some(f) if col != Col::Search => (f.loc.clone(), None),
                _ => (cwd, None),
            };
        }
        (cwd, None)
    }

    fn drag_motion(&mut self, at: Point) {
        let (_, over) = self.drop_target(at);
        if let Some(d) = &mut self.drag_in {
            d.at = at;
            let same = matches!((d.over, over), (Some((c, i, _)), Some((c2, i2))) if c == c2 && i == i2);
            if !same {
                d.over = over.map(|(c, i)| (c, i, Instant::now()));
            }
        }
    }

    // ---- the mouse ----

    fn on_list(&mut self, col: Col, m: ListMsg) -> Task<Message> {
        if self.menu.is_some() {
            if let ListMsg::Press { .. } | ListMsg::Context { .. } = m {
                self.close_menu();
            }
            return Task::none();
        }
        // A click away from a live find or filter keeps what it found, as Enter would.
        if let ListMsg::Press { .. } | ListMsg::Context { .. } = m
            && let Some(Prompt::Input {
                purpose: InputFor::Find { .. } | InputFor::Filter { .. },
                ..
            }) = &self.prompt
        {
            let _ = self.submit_input();
        }
        match (col, m) {
            (
                Col::Current | Col::Search,
                ListMsg::Press {
                    index: Some(i),
                    count,
                    mods,
                    marker,
                },
            ) => {
                if col == Col::Search {
                    self.set_cursor(i);
                    if count >= 2 {
                        return self.leave_search_to_cursor();
                    }
                    return Task::none();
                }
                let loc = self.current().and_then(|f| f.loc_of(i));
                if count >= 2 {
                    self.set_cursor(i);
                    return self.open(false);
                }
                let Some(loc) = loc else { return Task::none() };
                if marker || mods.control() {
                    self.toggle_selected(&loc);
                    self.set_cursor(i);
                } else if mods.shift() {
                    let from = self.tab().cursor;
                    self.select_range(from.min(i), from.max(i), true);
                    self.set_cursor(i);
                } else {
                    if !self.tab().selected.contains(&loc) {
                        let t = self.tab_mut();
                        t.selected.clear();
                        t.visual = None;
                    }
                    self.set_cursor(i);
                    if self.cfg.ui.single_click_open && !self.tab().selected.contains(&loc) {
                        return self.open(false);
                    }
                }
            }
            (
                Col::Current,
                ListMsg::Press {
                    index: None, mods, ..
                },
            ) => {
                if !mods.control() {
                    let t = self.tab_mut();
                    t.selected.clear();
                    t.visual = None;
                }
            }
            (Col::Current, ListMsg::Band { from, to, mods }) => {
                if !mods.control() {
                    self.tab_mut().selected.clear();
                }
                self.select_range(from.min(to), from.max(to), true);
            }
            (Col::Current | Col::Search, ListMsg::DragOut { index }) => {
                let loc = if col == Col::Search {
                    self.set_cursor(index);
                    self.cursor_loc()
                } else {
                    self.current().and_then(|f| f.loc_of(index))
                };
                let Some(loc) = loc else { return Task::none() };
                let locs = if self.tab().selected.contains(&loc) {
                    self.targets()
                } else {
                    vec![loc]
                };
                let paths: Vec<PathBuf> = locs
                    .iter()
                    .filter_map(|l| l.as_local().map(PathBuf::from))
                    .collect();
                if paths.is_empty() {
                    self.say(
                        "files inside an archive or the trash can't be dragged out yet",
                        false,
                    );
                } else if let Some(wl) = &self.wl {
                    let icons: Vec<_> = locs
                        .iter()
                        .take(3)
                        .map(|l| {
                            let folder = l.parent().and_then(|p| self.folders.get(&p));
                            let row = l.name().and_then(|n| folder?.row_by_name(&n.to_os_string()));
                            row.map_or(super::icons::Icon::Unknown, |r| r.icon)
                        })
                        .collect();
                    wl.start_drag(paths.clone(), &icons, self.mods.shift());
                    self.dragging = Some(paths);
                }
            }
            (Col::Current, ListMsg::Context { index, at }) => {
                if let Some(i) = index {
                    let loc = self.current().and_then(|f| f.loc_of(i));
                    if let Some(l) = loc
                        && !self.tab().selected.contains(&l)
                    {
                        self.tab_mut().selected.clear();
                    }
                    self.set_cursor(i);
                }
                self.context_menu(at, index.is_some());
            }
            (Col::Search, ListMsg::Context { index: Some(i), at }) => {
                self.set_cursor(i);
                self.context_menu(at, true);
            }
            (Col::Current, ListMsg::Middle { index }) => {
                if let Some(l) = self.folder_row_loc(Col::Current, index) {
                    self.new_tab(l);
                }
            }
            (Col::Current | Col::Search, ListMsg::Wheel { rows }) => {
                let c = if col == Col::Search {
                    self.tab().search.as_ref().map_or(0, |s| s.cursor)
                } else {
                    self.tab().cursor
                };
                self.set_cursor((c as i64 + rows as i64 * 3).max(0) as usize);
            }
            (Col::Current | Col::Search, ListMsg::Swipe { rows }) => self.scroll_rows(rows),
            (_, ListMsg::RowSize { bigger }) => {
                let sizes = list::ROW_SIZES;
                let at = sizes.iter().position(|s| *s == self.row_h).unwrap_or(1);
                let next = if bigger {
                    (at + 1).min(sizes.len() - 1)
                } else {
                    at.saturating_sub(1)
                };
                self.row_h = sizes[next];
            }
            (
                Col::Parent,
                ListMsg::Press {
                    index: Some(i),
                    count,
                    ..
                },
            ) => {
                let Some(parent) = self.parent_loc() else {
                    return Task::none();
                };
                let name = self
                    .folders
                    .get(&parent)
                    .and_then(|f| f.row(i))
                    .map(|r| r.name().clone());
                if let Some(n) = name {
                    self.tab_mut().cursors.insert(parent.clone(), n);
                    let t = self.tab_mut();
                    let from = t.cwd.clone();
                    t.back.push(from);
                    t.forward.clear();
                    self.go(parent);
                    if count >= 2 {
                        return self.enter();
                    }
                }
            }
            (
                Col::Preview,
                ListMsg::Press {
                    index: Some(i),
                    count,
                    ..
                },
            ) => {
                if let Shown::Folder(l) = &self.preview.shown {
                    let l = l.clone();
                    let name = self
                        .folders
                        .get(&l)
                        .and_then(|f| f.row(i))
                        .map(|r| r.name().clone());
                    if let Some(n) = name {
                        self.tab_mut().cursors.insert(l.clone(), n);
                        self.cd(l);
                        if count >= 2 {
                            return self.enter();
                        }
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn toggle_selected(&mut self, loc: &Loc) {
        let s = &mut self.tab_mut().selected;
        if !s.remove(loc) {
            s.insert(loc.clone());
        }
    }

    fn select_range(&mut self, a: usize, b: usize, on: bool) {
        let Some(f) = self.current() else { return };
        let locs: Vec<Loc> = (a..=b.min(f.len().saturating_sub(1)))
            .filter_map(|i| f.loc_of(i))
            .collect();
        let s = &mut self.tab_mut().selected;
        for l in locs {
            if on {
                s.insert(l);
            } else {
                s.remove(&l);
            }
        }
    }

    pub fn new_tab(&mut self, loc: Loc) {
        let mut t = Tab::new(self.tab().cwd.clone());
        t.cursors = self.tab().cursors.clone();
        self.tabs.insert(self.active + 1, t);
        self.active += 1;
        self.go(loc);
    }

    fn close_tab(&mut self) -> Task<Message> {
        if self.tabs.len() <= 1 {
            return self.quit(false);
        }
        self.tabs.remove(self.active);
        self.active = self.active.min(self.tabs.len() - 1);
        self.refresh_free();
        Task::none()
    }

    // ---- keys ----

    /// The keymap section the keys go to now.
    fn section(&self) -> &'static str {
        if self.help.is_some() {
            "help"
        } else if let Some(p) = &self.prompt {
            p.section()
        } else if self.task_list.is_some() {
            "tasks"
        } else if self.spot.is_some() {
            "spot"
        } else {
            "mgr"
        }
    }

    /// `repeat`: the key is held, this isn't a new press.
    pub(super) fn on_key(&mut self, k: Key, text: Option<String>, repeat: bool) -> Task<Message> {
        // the bulk rename editor takes the keys it knows; the rest stop here
        if self.bulk.is_some() && self.prompt.is_none() {
            return Task::none();
        }
        if self.menu.is_some() {
            if repeat && k.code == KeyCode::Enter {
                return Task::none();
            }
            return self.menu_key(k);
        }
        if self.help_typing {
            self.help_type(k, text);
            return Task::none();
        }
        match &self.prompt {
            Some(Prompt::Conflict { .. }) => {
                self.conflict_key(k);
                return Task::none();
            }
            // the key that asked for it, still down, isn't the mark
            Some(Prompt::MarkSet) if repeat => return Task::none(),
            Some(Prompt::MarkSet) => {
                self.prompt = None;
                if let KeyCode::Char(c) = k.code
                    && hecate_satchel::core::state::marks::is_mark_name(c)
                    && let Some(p) = self.tab().cwd.as_local().map(PathBuf::from)
                {
                    self.marks_file.set(c, &p);
                    if let Err(e) = self.marks_file.save() {
                        self.say(format!("saving marks: {e}"), true);
                    } else {
                        self.say(format!("mark {c} set: ' {c} comes back here"), false);
                    }
                }
                return Task::none();
            }
            _ => {}
        }
        // Alt+R on the connect prompt: remember the address, or not
        if k.mods.alt
            && k.code == KeyCode::Char('r')
            && let Some(Prompt::Input {
                purpose: InputFor::Connect { remember } | InputFor::ConnectPassword { remember, .. },
                ..
            }) = &mut self.prompt
        {
            *remember = !*remember;
            return Task::none();
        }
        let section = self.section();
        self.pending.push(k);
        let outcome = match self.keymap.step(section, &self.pending) {
            Outcome::Run(c) => Ok(c.run.clone()),
            Outcome::Pending(c) => Err(Some(
                c.iter()
                    .map(|c| Hint::new(c.next.to_string(), c.desc.to_string()))
                    .collect::<Vec<_>>(),
            )),
            Outcome::None => Err(None),
        };
        match outcome {
            Ok(run) => {
                self.pending.clear();
                self.hints.clear();
                let mut tasks = Vec::new();
                for a in run {
                    match Command::parse(section, &a) {
                        Ok(c) if repeat && !c.repeats() => {}
                        Ok(c) => tasks.push(self.run_command(section, c)),
                        Err(e) => self.say(format!("{a}: {e:?}"), true),
                    }
                }
                Task::batch(tasks)
            }
            Err(Some(hints)) => {
                self.hints =
                    if section == "mgr" && self.pending.len() == 1 && self.pending[0].to_string() == "g" {
                        self.goto_hints(hints)
                    } else {
                        hints
                    };
                Task::none()
            }
            Err(None) => {
                let was = std::mem::take(&mut self.pending);
                self.hints.clear();
                if section == "mgr"
                    && was.len() == 2
                    && was[0].to_string() == "g"
                    && self.goto_key(&was[1].to_string())
                {
                    return Task::none();
                }
                self.goto_keys.clear();
                if was.len() == 1
                    && section == "input"
                    && !(k.mods.ctrl || k.mods.alt || k.mods.logo)
                    && let (Some(t), Some(Prompt::Input { line, purpose, .. })) = (text, &mut self.prompt)
                {
                    if matches!(purpose, InputFor::Cd | InputFor::ExtractTo(_)) {
                        line.insert_path(&t);
                    } else {
                        line.insert(&t);
                    }
                    self.after_edit();
                }
                Task::none()
            }
        }
    }

    fn menu_key(&mut self, k: Key) -> Task<Message> {
        let Some(m) = &mut self.menu else {
            return Task::none();
        };
        match (k.code, k.mods.ctrl) {
            (KeyCode::Esc, _) | (KeyCode::Char('c'), true) | (KeyCode::Char('q'), false) => self.close_menu(),
            (KeyCode::Down, _) | (KeyCode::Char('j'), false) => m.step(1),
            (KeyCode::Up, _) | (KeyCode::Char('k'), false) => m.step(-1),
            (KeyCode::Enter, _) | (KeyCode::Char('l'), false) => {
                let i = m.cursor;
                return self.menu_pick(i);
            }
            _ => {
                if let Some(i) = m.by_key(&k.to_string()) {
                    return self.menu_pick(i);
                }
            }
        }
        Task::none()
    }

    fn conflict_key(&mut self, k: Key) {
        let Some(Prompt::Conflict { ask, apply_to_rest }) = &mut self.prompt else {
            return;
        };
        let folders = ask.conflict.is_folders();
        let choice = match k.code {
            KeyCode::Char('o') if folders => Choice::Merge,
            KeyCode::Char('o') => Choice::Overwrite,
            KeyCode::Char('m') if folders => Choice::Merge,
            KeyCode::Char('s') => Choice::Skip,
            KeyCode::Char('b') => Choice::KeepBoth,
            KeyCode::Char('c') | KeyCode::Esc => Choice::Cancel,
            KeyCode::Char('a') => {
                *apply_to_rest = !*apply_to_rest;
                return;
            }
            _ => return,
        };
        if let Some(r) = ask.reply.take() {
            r.send(Resolution {
                choice,
                apply_to_rest: *apply_to_rest,
            });
        }
        self.prompt = None;
        self.next_ask();
    }

    fn next_ask(&mut self) {
        if self.prompt.is_none() && !self.asks.is_empty() {
            let ask = self.asks.remove(0);
            self.prompt = Some(Prompt::Conflict {
                ask,
                apply_to_rest: false,
            });
        }
    }

    fn help_type(&mut self, k: Key, text: Option<String>) {
        let Some(h) = &mut self.help else {
            self.help_typing = false;
            return;
        };
        let f = h.filter.get_or_insert_with(String::new);
        match k.code {
            KeyCode::Enter => self.help_typing = false,
            KeyCode::Esc => {
                h.filter = None;
                self.help_typing = false;
            }
            KeyCode::Backspace => {
                f.pop();
            }
            _ => {
                if let Some(t) = text.filter(|_| !k.mods.ctrl && !k.mods.alt) {
                    f.push_str(&t);
                }
            }
        }
        h.cursor = 0;
    }

    /// Runs one command of a section.
    pub fn run_command(&mut self, section: &str, c: Command) -> Task<Message> {
        match section {
            "input" => self.input_command(c),
            "confirm" => {
                if let Command::Close { submit } = c
                    && let Some(Prompt::Confirm { purpose, .. }) = self.prompt.take()
                {
                    let t = if submit {
                        self.confirmed(purpose)
                    } else {
                        Task::none()
                    };
                    self.next_ask();
                    return t;
                }
                Task::none()
            }
            "pick" => self.pick_command(c),
            "help" => {
                match c {
                    Command::Escape { .. } => {
                        if let Some(h) = &mut self.help
                            && h.filter.is_some()
                        {
                            h.filter = None;
                        } else {
                            self.help = None;
                        }
                    }
                    Command::Close { .. } => self.help = None,
                    Command::Arrow(m) => {
                        let rows = self.rows();
                        if let Some(h) = &mut self.help {
                            let n = h.shown().len();
                            h.cursor = moved(h.cursor, m, n, rows);
                        }
                    }
                    Command::Filter { .. } => {
                        if let Some(h) = &mut self.help {
                            h.filter = Some(String::new());
                            self.help_typing = true;
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            "spot" => self.spot_command(c),
            "tasks" => {
                self.tasks_command(c);
                Task::none()
            }
            _ => self.mgr_command(c),
        }
    }

    fn pick_command(&mut self, c: Command) -> Task<Message> {
        let Some(Prompt::Pick { items, cursor, .. }) = &mut self.prompt else {
            return Task::none();
        };
        match c {
            Command::Arrow(m) => {
                *cursor = moved(*cursor, m, items.len(), 10);
                Task::none()
            }
            Command::Close { submit } => {
                let Some(Prompt::Pick {
                    purpose,
                    items,
                    cursor,
                    ..
                }) = self.prompt.take()
                else {
                    return Task::none();
                };
                if submit && let Some(it) = items.get(cursor) {
                    return self.picked(purpose, it.value.clone());
                }
                Task::none()
            }
            Command::Help => {
                self.open_help("pick");
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub fn open_help(&mut self, section: &str) {
        self.help = Some(Help {
            section: section.to_string(),
            entries: self.keymap.help(section),
            cursor: 0,
            filter: None,
        });
    }

    pub(super) fn input_command(&mut self, c: Command) -> Task<Message> {
        let templates = match &self.prompt {
            Some(Prompt::Input {
                purpose: InputFor::Create { .. },
                ..
            }) if c == Command::Complete => self.templates(),
            _ => Vec::new(),
        };
        let actions = match &self.prompt {
            Some(Prompt::Input {
                purpose: InputFor::Shell { .. },
                ..
            }) if c == Command::Complete => self.actions_for(&self.targets()),
            _ => Vec::new(),
        };
        let Some(Prompt::Input {
            line,
            completions,
            comp,
            note,
            purpose,
        }) = &mut self.prompt
        else {
            return Task::none();
        };
        let mut edited = true;
        let cwd = self.tabs[self.active].cwd.as_local().map(PathBuf::from);
        let home = self.dirs.home.clone();
        match c {
            Command::Escape { .. } | Command::Close { submit: false } => {
                let purpose = purpose.clone();
                self.prompt = None;
                self.input_cancelled(purpose);
                self.next_ask();
                return Task::none();
            }
            Command::Close { submit: true } => return self.submit_input(),
            Command::InputMove(m) => {
                edited = false;
                match m {
                    InputMove::By(n) => line.move_by(n),
                    InputMove::LineStart => line.home(),
                    InputMove::LineEnd => line.end(),
                }
            }
            Command::InputWord(n) => {
                edited = false;
                line.word(n);
            }
            Command::Backspace => line.backspace(),
            Command::Delete => line.delete(),
            Command::Kill(k) => line.kill(k),
            Command::InputUndo => line.undo(),
            Command::InputRedo => line.redo(),
            Command::PasteText => return clipboard::read().map(Message::PasteText),
            Command::Complete if matches!(purpose, InputFor::Connect { .. }) => {
                if completions.is_empty() {
                    *completions = self
                        .connect_saved
                        .iter()
                        .filter(|u| u.starts_with(line.text.trim()))
                        .cloned()
                        .collect();
                    *comp = None;
                }
                if !completions.is_empty() {
                    let i = comp.map_or(0, |i| (i + 1) % completions.len());
                    *comp = Some(i);
                    line.set(completions[i].clone());
                }
                return Task::none();
            }
            Command::Complete => {
                edited = false;
                if let InputFor::Create { template, .. } = purpose {
                    // the templates, by name: the new file starts as a copy of the one shown
                    if completions.is_empty() {
                        *completions = templates
                            .iter()
                            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
                            .filter(|n| n.starts_with(line.text.as_str()) || template.is_some())
                            .collect();
                        *comp = None;
                    }
                    if !completions.is_empty() {
                        let i = comp.map_or(0, |i| (i + 1) % completions.len());
                        *comp = Some(i);
                        let name = completions[i].clone();
                        *template = templates
                            .iter()
                            .find(|p| p.file_name().is_some_and(|n| *n == *name))
                            .cloned();
                        line.set(name.clone());
                        line.place(hecate_satchel::core::keys::RenameCursor::BeforeExt);
                        *note = Some(format!(
                            "from the template {name}: type the new file's name, Tab for the next template"
                        ));
                    }
                    return Task::none();
                }
                if completions.is_empty() && matches!(purpose, InputFor::Shell { .. }) {
                    let typed = line.text.to_lowercase();
                    *completions = actions;
                    completions.retain(|a| a.to_lowercase().starts_with(&typed));
                    *comp = None;
                } else if completions.is_empty() {
                    *completions = complete(&line.text, cwd.as_deref(), &home, purpose);
                    *comp = None;
                }
                if !completions.is_empty() {
                    let i = comp.map_or(0, |i| (i + 1) % completions.len());
                    *comp = Some(i);
                    line.set(completions[i].clone());
                }
            }
            _ => edited = false,
        }
        if edited {
            *note = None;
            completions.clear();
            *comp = None;
            self.after_edit();
        }
        Task::none()
    }

    /// After the prompt's text changed: find and filter act as you type.
    fn after_edit(&mut self) {
        let Some(Prompt::Input { purpose, line, .. }) = &self.prompt else {
            return;
        };
        let text = line.text.clone();
        match purpose.clone() {
            InputFor::Filter { smart, insensitive } => {
                let f = NameFilter::new(&text, smart, insensitive);
                let cwd = self.tab().cwd.clone();
                if let Some(folder) = self.folders.get_mut(&cwd) {
                    folder.set_filter(Some(f));
                }
            }
            InputFor::Find {
                previous,
                smart,
                insensitive,
            } => {
                let filter = NameFilter::new(&text, smart, insensitive);
                if let Some(f) = self.current() {
                    let len = f.len();
                    let origin = self.find_origin.min(len.saturating_sub(1));
                    let found = (0..len)
                        .map(|k| {
                            if previous {
                                (origin + len - k) % len.max(1)
                            } else {
                                (origin + k) % len.max(1)
                            }
                        })
                        .find(|&i| f.row(i).is_some_and(|r| filter.is_match(r.name())));
                    if let Some(i) = found {
                        self.set_cursor(i);
                    }
                }
                self.tab_mut().find = (!text.is_empty()).then_some(Find { filter, text });
            }
            _ => {}
        }
    }

    fn input_cancelled(&mut self, purpose: InputFor) {
        match purpose {
            InputFor::Filter { .. } => {
                let cwd = self.tab().cwd.clone();
                if let Some(f) = self.folders.get_mut(&cwd) {
                    f.set_filter(None);
                }
            }
            InputFor::Find { .. } => {
                let o = self.find_origin;
                self.tab_mut().find = None;
                self.set_cursor(o);
            }
            InputFor::Password { archive } => {
                self.after_password = None;
                self.locked.retain(|l| l.archive != archive);
                // Leave the archive we couldn't open.
                if matches!(&self.tab().cwd, Loc::Archive { archive: a, .. } if **a == archive) {
                    self.leave_archive(&archive);
                }
            }
            _ => {}
        }
    }

    fn leave_archive(&mut self, archive: &Loc) {
        if let Some(parent) = archive.parent() {
            if let Some(n) = archive.name() {
                self.tab_mut().cursors.insert(parent.clone(), n.to_os_string());
            }
            self.go(parent);
        }
    }

    fn submit_input(&mut self) -> Task<Message> {
        self.osk_entered();
        let Some(Prompt::Input { purpose, line, .. }) = self.prompt.clone() else {
            return Task::none();
        };
        let text = line.text.clone();
        self.prompt = None;
        let r: Result<(), String> = match purpose.clone() {
            InputFor::Cd => self.cd_typed(&text),
            InputFor::Create { force, template } => self.create(&text, force, template.as_deref()),
            InputFor::Rename { from, force } => self.rename(&from, &text, force),
            InputFor::Find { .. } | InputFor::Filter { .. } => Ok(()),
            InputFor::Search(via) => self.start_search(via, &text),
            InputFor::Shell { block } => {
                // the name of an `[[action]]`, as Tab completes it, or a line for the shell
                if !text.trim().is_empty() && !self.run_action(text.trim()) {
                    self.shell(&text, block);
                }
                Ok(())
            }
            InputFor::Password { archive } => {
                self.archives.set_password(&archive, text.clone());
                let under: Vec<Loc> = self
                    .folders
                    .keys()
                    .filter(|l| matches!(l, Loc::Archive { archive: a, .. } if **a == archive))
                    .cloned()
                    .collect();
                for l in under {
                    self.reload(&l);
                }
                // it answers everything that waited for it
                let (its, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.locked)
                    .into_iter()
                    .partition(|l| l.archive == archive);
                self.locked = others;
                let jobs = self
                    .after_password
                    .take()
                    .into_iter()
                    .chain(its.into_iter().filter_map(|l| l.job));
                for make in jobs {
                    let id = self.submit(make(&self.archives));
                    self.retry.insert(id, (archive.clone(), make));
                }
                Ok(())
            }
            InputFor::Chmod(paths) => spot::parse_mode(&text).map(|spec| {
                self.submit(Job::Chmod {
                    paths,
                    spec,
                    recursive: false,
                });
            }),
            InputFor::Chown(paths) => spot::parse_owner(&text).map(|(uid, gid)| {
                self.submit(Job::Chown {
                    paths,
                    uid,
                    gid,
                    recursive: false,
                });
            }),
            InputFor::Tag(p) => {
                let tags: Vec<String> = text
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                hecate_satchel::core::meta::set_tags(&p, &tags)
                    .map_err(|e| e.to_string())
                    .map(|_| self.refresh_spot())
            }
            InputFor::Note(p) => hecate_satchel::core::meta::set_comment(&p, &text)
                .map_err(|e| e.to_string())
                .map(|_| self.refresh_spot()),
            InputFor::Zoxide => self.zoxide(&text),
            InputFor::Compress(paths) => self.compress(paths, &text),
            InputFor::ExtractTo(archive) => self.extract_to(archive, &text),
            InputFor::PasteAs { dir, bytes } => self.paste_as(&dir, &text, &bytes),
            InputFor::BulkCommand => {
                let t = self.bulk_command(&text);
                self.next_ask();
                return t;
            }
            InputFor::Connect { remember } => {
                self.connect(text.clone(), remember, None);
                Ok(())
            }
            InputFor::ConnectPassword { uri, remember } => {
                self.connect(uri, remember, Some(text.clone()));
                Ok(())
            }
            InputFor::Unlock(d) => {
                self.say(format!("unlocking {}…", d.label), false);
                crate::dbus::udisks::run(crate::dbus::udisks::Op::Unlock(d, text.clone()));
                Ok(())
            }
        };
        if let Err(e) = r {
            // Keep what was typed and say what's wrong under it.
            let mut p = Prompt::input(purpose, text);
            if let Prompt::Input { note, line: l, .. } = &mut p {
                *note = Some(e);
                l.cursor = line.cursor;
            }
            self.prompt = Some(p);
        } else {
            self.next_ask();
        }
        Task::none()
    }

    fn refresh_spot(&mut self) {
        if let Some(s) = &mut self.spot
            && let Some(p) = s.path()
        {
            s.ask_meta(p);
        }
    }

    fn cd_typed(&mut self, text: &str) -> Result<(), String> {
        match text.trim() {
            "trash:///" | "trash:" | "trash://" => {
                self.cd(Loc::trash_root());
                return Ok(());
            }
            t if t.starts_with("recent:") => {
                self.open_recent();
                return Ok(());
            }
            _ => {}
        }
        let p = self.typed_path(text)?;
        match std::fs::metadata(&p) {
            Ok(m) if m.is_dir() => {
                self.cd(Loc::Local(p));
                Ok(())
            }
            Ok(_) => {
                let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
                    return Err("not a folder".into());
                };
                let dir = Loc::Local(dir.to_path_buf());
                self.tab_mut().cursors.insert(dir.clone(), name.to_os_string());
                self.cd(dir);
                Ok(())
            }
            Err(e) => Err(format!("{}: {e}", super::fmt::tilde(&p))),
        }
    }

    fn zoxide(&mut self, text: &str) -> Result<(), String> {
        use hecate_satchel::core::places::zoxide;
        let words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        let env = |k: &str| std::env::var_os(k);
        let db = zoxide::db_path(&self.dirs, &env);
        let entries = zoxide::load(&db).map_err(|e| format!("zoxide: {e}"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cwd = self.tab().cwd.as_local().map(PathBuf::from);
        let best = zoxide::query(&entries, &words, now, |p| p.is_dir())
            .into_iter()
            .find(|e| Some(&e.path) != cwd.as_ref())
            .ok_or_else(|| "zoxide knows no folder like that".to_string())?;
        self.cd(Loc::Local(best.path));
        Ok(())
    }

    fn start_search(&mut self, via: SearchVia, query: &str) -> Result<(), String> {
        let Loc::Local(root) = self.tab().cwd.clone() else {
            return Err("search runs in folders on disk".into());
        };
        if query.trim().is_empty() {
            return Err("type what to look for".into());
        }
        let show_hidden = self.current().is_some_and(|f| f.view.show_hidden);
        let opts = search::Options {
            hidden: show_hidden,
            ..search::Options::default()
        };
        let s = match via {
            SearchVia::Name => search::search_names(
                &root,
                search::NameQuery::parse(query, search::Kind::Any).map_err(|e| e.to_string())?,
                opts,
            ),
            SearchVia::Content => search::search_content(
                &root,
                search::ContentQuery::parse(query).map_err(|e| e.to_string())?,
                opts,
            ),
        };
        let s = Arc::new(std::sync::Mutex::new(s));
        self.search_generation += 1;
        let generation = self.search_generation;
        let mut view = self
            .current()
            .map(|f| f.view.clone())
            .unwrap_or_else(|| self.folder_state.view(std::path::Path::new(""), &self.cfg.mgr));
        view.show_hidden = true;
        view.sort_by = hecate_satchel::core::config::SortBy::Natural;
        view.sort_dir_first = false;
        let caps = hecate_satchel::core::vfs::Caps {
            writable: false,
            watch: hecate_satchel::core::vfs::WatchMode::None,
            remote: false,
        };
        let mut folder = Folder::new(Loc::Local(root.clone()), view, caps);
        folder.listing = Listing::Loading;
        self.tab_mut().search = Some(SearchView {
            query: query.to_string(),
            content: via == SearchVia::Content,
            folder,
            hits: Default::default(),
            run: Some(s.clone()),
            done: None,
            cursor: 0,
            offset: 0,
        });
        let mimes = self.mimes.clone();
        std::thread::Builder::new()
            .name("satchel-search".into())
            .spawn(move || {
                let mut batch: Vec<(search::Hit, Row)> = Vec::new();
                let mut last = Instant::now();
                let flush = |b: &mut Vec<(search::Hit, Row)>| {
                    if !b.is_empty() {
                        bus::send(Event::Search {
                            generation,
                            note: SearchNote::Hits(Take::new(std::mem::take(b))),
                        });
                    }
                };
                loop {
                    let ev = s.lock().unwrap().recv_timeout(Duration::from_millis(60));
                    let done = s.lock().unwrap().progress().is_done();
                    match ev {
                        Some(search::Event::Hit(h)) => {
                            if let Some(r) = hit_row(&root, &h, &mimes) {
                                batch.push((h, r));
                            }
                        }
                        Some(search::Event::Done(sum)) => {
                            flush(&mut batch);
                            bus::send(Event::Search {
                                generation,
                                note: SearchNote::Done(sum),
                            });
                            break;
                        }
                        None if done => {
                            flush(&mut batch);
                            break;
                        }
                        None => {}
                    }
                    if batch.len() >= 256 || last.elapsed() > Duration::from_millis(100) {
                        flush(&mut batch);
                        last = Instant::now();
                    }
                }
            })
            .ok();
        Ok(())
    }

    fn spot_command(&mut self, c: Command) -> Task<Message> {
        let facts = self.spot_fields();
        let Some(s) = &mut self.spot else {
            return Task::none();
        };
        let path = s.path();
        match c {
            Command::Close { .. } | Command::Escape { .. } | Command::Spot => self.spot = None,
            Command::Arrow(m) => {
                s.cursor = moved(s.cursor, m, facts.len(), 20);
            }
            Command::Swipe(n) => {
                let c = self.tab().cursor as i64 + n as i64;
                self.set_cursor(c.max(0) as usize);
                self.open_spot();
            }
            Command::Copy(_) => {
                if let Some((_, v, _)) = facts.into_iter().nth(s.cursor) {
                    self.say("copied", false);
                    return clipboard::write(v);
                }
            }
            Command::Help => self.open_help("spot"),
            _ if path.is_none() => self.say("only files on disk can be changed here", false),
            Command::Chmod => {
                let mode = s.row.entry.mode & 0o7777;
                self.prompt = Some(Prompt::input(
                    InputFor::Chmod(vec![path.unwrap()]),
                    format!("{mode:o}"),
                ));
            }
            Command::Chown => {
                let e = &s.row.entry;
                let now = format!(
                    "{}:{}",
                    super::fmt::user_name(e.uid),
                    super::fmt::group_name(e.gid)
                );
                self.prompt = Some(Prompt::input(InputFor::Chown(vec![path.unwrap()]), now));
            }
            Command::Tag => {
                let now = s.meta.as_ref().map(|m| m.tags.join(", ")).unwrap_or_default();
                self.prompt = Some(Prompt::input(InputFor::Tag(path.unwrap()), now));
            }
            Command::Note => {
                let now = s
                    .meta
                    .as_ref()
                    .and_then(|m| m.comment.clone())
                    .unwrap_or_default();
                self.prompt = Some(Prompt::input(InputFor::Note(path.unwrap()), now));
            }
            Command::Rating(n) => {
                let p = path.unwrap();
                match hecate_satchel::core::meta::set_rating(&p, hecate_satchel::core::meta::Rating::stars(n))
                {
                    Ok(()) => self.refresh_spot(),
                    Err(e) => self.say(format!("rating: {e}"), true),
                }
            }
            Command::Checksum(_) if s.row.is_dir() => self.say("checksums are for files", false),
            Command::Checksum(None) => self.ask_checksum(),
            Command::Checksum(Some(algo)) => s.checksum(algo),
            _ => {}
        }
        Task::none()
    }

    pub fn open_spot(&mut self) {
        match (self.cursor_loc(), self.cursor_row().cloned()) {
            (Some(l), Some(r)) => self.spot = Some(Spot::new(l, r)),
            _ => self.spot = None,
        }
    }

    /// The checksum of the cursor's file, in the spot.
    pub fn checksum(&mut self, algo: Algo) {
        if self.spot.is_none() {
            self.open_spot();
        }
        let _ = self.spot_command(Command::Checksum(Some(algo)));
    }

    /// The spot's lines: its own, and what the app knows about the file already.
    pub fn spot_fields(&self) -> Vec<spot::Field> {
        let Some(s) = &self.spot else {
            return Vec::new();
        };
        let path = s.path();
        let git = path.as_deref().and_then(|p| {
            let st = self.git.get(p.parent()?)?;
            Some(format!("{} on {}", st.flags(p).words(), st.branch))
        });
        let opens_in = (!s.row.is_dir())
            .then_some(self.opener.as_ref())
            .flatten()
            .and_then(|o| {
                let c = o.candidates(&s.row.mime);
                let id = c.defaults.first().or(c.others.first())?;
                Some(o.apps.get(id).map_or_else(|| id.clone(), |a| a.name.clone()))
            });
        let media = if path.is_some() && self.scry.path() == path.as_deref() {
            spot::media(&self.scry.info())
        } else {
            Vec::new()
        };
        s.fields(spot::Around { git, opens_in, media })
    }

    fn move_cursor(&mut self, m: Move) {
        let rows = self.rows();
        let (cur, len) = match &self.tab().search {
            Some(s) => (s.cursor, s.folder.len()),
            None => (self.tab().cursor, self.current().map_or(0, Folder::len)),
        };
        self.set_cursor(moved(cur, m, len, rows));
    }

    fn mgr_command(&mut self, c: Command) -> Task<Message> {
        use Command as C;
        match c {
            C::Escape {
                visual,
                select,
                find,
                search,
                filter,
            } => {
                let cwd = self.tab().cwd.clone();
                let has_filter = self.folders.get(&cwd).is_some_and(|f| f.filter.is_some());
                let t = self.tab_mut();
                if find && t.find.is_some() {
                    t.find = None;
                } else if visual && t.visual.is_some() {
                    self.end_visual();
                } else if filter && has_filter {
                    if let Some(f) = self.folders.get_mut(&cwd) {
                        f.set_filter(None);
                    }
                } else if select && !t.selected.is_empty() {
                    t.selected.clear();
                } else if search && t.search.is_some() {
                    self.cancel_search();
                }
            }
            C::Quit { .. } if self.is_chooser() => return self.chooser_cancel(),
            C::Quit { no_cwd_file } => {
                self.skip_cwd_file = no_cwd_file;
                return self.quit(false);
            }
            C::Close { .. } | C::CloseTab => return self.close_tab(),
            C::Arrow(m) => self.move_cursor(m),
            C::Leave => self.leave(),
            C::Enter => return self.enter(),
            C::Back => self.back(),
            C::Forward => self.forward(),
            C::Cd(Some(p)) => {
                if let Err(e) = self.cd_typed(&p) {
                    self.say(e, true);
                }
            }
            C::Cd(None) => {
                let now = self
                    .tab()
                    .cwd
                    .as_local()
                    .map(|p| {
                        let mut s = super::fmt::tilde(p);
                        if !s.ends_with('/') {
                            s.push('/');
                        }
                        s
                    })
                    .unwrap_or_default();
                self.prompt = Some(Prompt::input(InputFor::Cd, now));
            }
            C::Seek(n) => match &mut self.preview.shown {
                Shown::Text(ed) => ed.scroll_by(n as i64),
                Shown::Pdf(pages) => return pages.turn(n.signum()),
                _ => {}
            },
            C::Spot => {
                if self.spot.is_some() {
                    self.spot = None;
                } else {
                    self.open_spot();
                }
            }
            C::Open { interactive } => return self.open(interactive),
            C::Edit => self.edit(),
            C::Terminal => self.terminal(),
            C::Yank { cut } => self.yank(cut),
            C::Unyank => {
                self.yank = None;
                self.say("nothing yanked now", false);
            }
            C::Paste { force, .. } => self.paste(force),
            C::Link { relative, .. } => self.link(if relative {
                LinkKind::Relative
            } else {
                LinkKind::Absolute
            }),
            C::Hardlink { .. } => self.link(LinkKind::Hard),
            C::Remove { permanently, force } => self.remove(permanently, force),
            C::Create { force, .. } => {
                if self.tab().cwd.as_local().is_none() {
                    self.say("new files go in folders on disk", false);
                } else {
                    let mut p = Prompt::input(
                        InputFor::Create {
                            force,
                            template: None,
                        },
                        "",
                    );
                    if let Prompt::Input { note, .. } = &mut p
                        && !self.templates().is_empty()
                    {
                        *note = Some("Tab picks a file of ~/Templates to start from".into());
                    }
                    self.prompt = Some(p);
                }
            }
            C::Rename { .. } if self.in_trash() => self.restore(),
            C::EmptyTrash => self.empty_trash(),
            C::Rename { cursor, force } => {
                let targets = self.targets();
                if targets.len() > 1 {
                    self.open_bulk(targets);
                } else if let Some(l @ Loc::Local(_)) = targets.into_iter().next() {
                    let name = l.name().map(super::fmt::name).unwrap_or_default();
                    let mut p = Prompt::input(InputFor::Rename { from: l, force }, name);
                    if let Prompt::Input { line, .. } = &mut p {
                        line.place(cursor);
                    }
                    self.prompt = Some(p);
                } else {
                    self.say("only files on disk can be renamed here", false);
                }
            }
            C::Undo => self.undo(false),
            C::Redo => self.undo(true),
            C::Toggle(state) => {
                if let Some(l) = self.cursor_loc() {
                    let s = &mut self.tab_mut().selected;
                    let on = match state {
                        State::On => true,
                        State::Off => false,
                        State::Toggle => !s.contains(&l),
                    };
                    if on {
                        s.insert(l);
                    } else {
                        s.remove(&l);
                    }
                }
            }
            C::ToggleAll(state) => {
                let all: Vec<Loc> = self
                    .current()
                    .map(|f| (0..f.len()).filter_map(|i| f.loc_of(i)).collect())
                    .unwrap_or_default();
                let s = &mut self.tab_mut().selected;
                for l in all {
                    let on = match state {
                        State::On => true,
                        State::Off => false,
                        State::Toggle => !s.contains(&l),
                    };
                    if on {
                        s.insert(l);
                    } else {
                        s.remove(&l);
                    }
                }
            }
            C::VisualMode { unset } => {
                if self.tab().visual.is_some() {
                    self.end_visual();
                } else {
                    let c = self.tab().cursor;
                    self.tab_mut().visual = Some((c, unset));
                }
            }
            C::Copy(what) => return self.copy_text(what),
            C::Hidden(state) => {
                let cwd = self.tab().cwd.clone();
                let now = self.folders.get(&cwd).is_some_and(|f| f.view.show_hidden);
                let on = match state {
                    State::On => true,
                    State::Off => false,
                    State::Toggle => !now,
                };
                self.cfg.mgr.show_hidden = on;
                for f in self.folders.values_mut() {
                    let mut v = f.view.clone();
                    v.show_hidden = on;
                    f.set_view(v);
                }
                if let Loc::Local(p) = &cwd
                    && self.cfg.mgr.per_folder_state
                {
                    self.folder_state.update(p, |s| s.show_hidden = Some(on));
                }
            }
            C::Sort {
                by,
                reverse,
                dir_first,
            } => self.change_view(|v| {
                v.sort_by = by;
                if let Some(r) = reverse {
                    v.sort_reverse = r;
                }
                if let Some(d) = dir_first {
                    v.sort_dir_first = d;
                }
            }),
            C::Linemode(l) => self.change_view(|v| v.linemode = l),
            C::Find {
                previous,
                smart,
                insensitive,
            } => {
                self.find_origin = self.tab().cursor;
                self.prompt = Some(Prompt::input(
                    InputFor::Find {
                        previous,
                        smart,
                        insensitive,
                    },
                    "",
                ));
            }
            C::FindArrow { previous } => {
                let Some(find) = self.tab().find.clone() else {
                    self.say("find something first (/)", false);
                    return Task::none();
                };
                if let Some(f) = self.current() {
                    let i = next_match(f.len(), self.tab().cursor, !previous, |i| {
                        f.row(i).is_some_and(|r| find.filter.is_match(r.name()))
                    });
                    match i {
                        Some(i) => self.set_cursor(i),
                        None => self.say(format!("no match for {}", find.text), false),
                    }
                }
            }
            C::Filter { smart, insensitive } => {
                self.prompt = Some(Prompt::input(InputFor::Filter { smart, insensitive }, ""));
            }
            C::Search { via } => {
                self.prompt = Some(Prompt::input(InputFor::Search(via), ""));
            }
            C::SearchCancel => self.cancel_search(),
            C::Jump(JumpKind::Zoxide) => self.prompt = Some(Prompt::input(InputFor::Zoxide, "")),
            C::Jump(JumpKind::Fuzzy) => {
                self.prompt = Some(Prompt::input(InputFor::Search(SearchVia::Name), ""));
            }
            C::Shell {
                command,
                block,
                interactive,
                ..
            } => {
                if interactive {
                    let mut p = Prompt::input(InputFor::Shell { block }, command);
                    if let Prompt::Input { note, .. } = &mut p
                        && !self.actions_for(&self.targets()).is_empty()
                    {
                        *note = Some("Tab picks one of your actions".into());
                    }
                    self.prompt = Some(p);
                } else {
                    self.shell(&command, block);
                }
            }
            C::TabCreate { current } => {
                let l = if current {
                    self.tab().cwd.clone()
                } else {
                    Loc::Local(self.dirs.home.clone())
                };
                self.new_tab(l);
            }
            C::TabSwitch { index, relative } => {
                let n = self.tabs.len() as i64;
                let i = if relative {
                    self.active as i64 + index as i64
                } else {
                    index as i64
                };
                let i = if relative { i.rem_euclid(n) } else { i };
                if (0..n).contains(&i) {
                    self.active = i as usize;
                    self.refresh_free();
                }
            }
            C::TabSwap(d) => {
                let n = self.tabs.len() as i64;
                let j = (self.active as i64 + d as i64).rem_euclid(n) as usize;
                self.tabs.swap(self.active, j);
                self.active = j;
                self.refresh_free();
            }
            C::TasksShow => self.open_tasks(),
            C::Connect => {
                self.open_connect();
            }
            C::Mark { op: MarkOp::Set, .. } => self.prompt = Some(Prompt::MarkSet),
            C::Mark {
                op: MarkOp::Jump,
                letter: Some(l),
            } => match self.marks_file.get(l) {
                Some(p) => self.cd(Loc::Local(p)),
                None => self.say(format!("no mark {l}"), false),
            },
            C::Mark {
                op: MarkOp::Jump,
                letter: None,
            } => {
                let items: Vec<PickItem> = self
                    .marks_file
                    .list()
                    .into_iter()
                    .map(|(c, p)| PickItem {
                        label: c.to_string(),
                        hint: super::fmt::tilde(&p),
                        value: c.to_string(),
                    })
                    .collect();
                if items.is_empty() {
                    self.say("no marks yet (M then a letter sets one)", false);
                } else {
                    self.prompt = Some(Prompt::Pick {
                        purpose: PickFor::Mark,
                        title: "go to mark".into(),
                        items,
                        cursor: 0,
                    });
                }
            }
            C::Help => self.open_help("mgr"),
            C::Extract { to: false } => self.extract_here(),
            C::Extract { to: true } => self.ask_extract_to(),
            C::Compress => self.ask_compress(),
            C::View => self.view_in_scry(),
            C::Wallpaper => self.set_wallpaper(),
            C::Template => self.new_from_template(),
            C::Action(name) => {
                if !self.run_action(&name) {
                    self.say(format!("there is no action called {name}"), true);
                }
            }
            C::Checksum(algo) => {
                let file = self.cursor_row().is_some_and(|r| !r.is_dir());
                match algo {
                    _ if !file || self.cursor_loc().is_none_or(|l| l.as_local().is_none()) => {
                        self.say("checksums are for files on disk", false);
                    }
                    Some(a) => self.checksum(a),
                    None => self.ask_checksum(),
                }
            }
            C::Reload => {
                let cwd = self.tab().cwd.clone();
                self.reload(&cwd);
            }
            _ => {}
        }
        Task::none()
    }

    fn end_visual(&mut self) {
        let t = self.tab();
        let (Some(range), Some((_, unset))) = (t.visual_range(), t.visual) else {
            return;
        };
        let (a, b) = (*range.start(), *range.end());
        self.select_range(a, b, !unset);
        self.tab_mut().visual = None;
    }

    fn cancel_search(&mut self) {
        if let Some(s) = self.tab_mut().search.take()
            && let Some(r) = s.run
        {
            r.lock().unwrap().cancel();
        }
    }

    fn change_view(&mut self, f: impl Fn(&mut hecate_satchel::core::state::folders::ViewSettings)) {
        let cwd = self.tab().cwd.clone();
        let Some(folder) = self.folders.get_mut(&cwd) else {
            return;
        };
        let mut v = folder.view.clone();
        f(&mut v);
        folder.set_view(v.clone());
        if let Loc::Local(p) = &cwd
            && self.cfg.mgr.per_folder_state
        {
            self.folder_state.update(p, |s| {
                s.sort_by = Some(v.sort_by);
                s.sort_reverse = Some(v.sort_reverse);
                s.sort_dir_first = Some(v.sort_dir_first);
                s.linemode = Some(v.linemode);
            });
        }
    }

    fn copy_text(&mut self, what: CopyWhat) -> Task<Message> {
        let display = |l: &Loc| hecate_satchel::core::archive::display(l);
        let targets = self.targets();
        let text = match what {
            CopyWhat::Path => targets
                .iter()
                .map(|l| display(l).display().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            CopyWhat::Dirname => display(&self.tab().cwd).display().to_string(),
            CopyWhat::Filename => targets
                .iter()
                .filter_map(|l| l.name().map(|n| n.to_string_lossy().into_owned()))
                .collect::<Vec<_>>()
                .join("\n"),
            CopyWhat::NameWithoutExt => targets
                .iter()
                .filter_map(|l| {
                    std::path::Path::new(l.name()?)
                        .file_stem()
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .collect::<Vec<_>>()
                .join("\n"),
            CopyWhat::Cell => {
                let at = self.spot.as_ref().map_or(0, |s| s.cursor);
                let cell = self.spot_fields().into_iter().nth(at);
                cell.map(|(_, v, _)| v).unwrap_or_default()
            }
        };
        if text.is_empty() {
            return Task::none();
        }
        self.say(
            format!("copied {}", super::fmt::fit(&text.replace('\n', ", "), 60)),
            false,
        );
        clipboard::write(text)
    }
}

/// A cursor after a move over `len` rows, `page` rows to a screen.
pub fn moved(cur: usize, m: Move, len: usize, page: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    let to = match m {
        Move::Top => 0,
        Move::Bottom => last as i64,
        Move::By(n) => cur as i64 + n as i64,
        Move::Page(pct) => cur as i64 + (page as i64 * pct as i64) / 100,
    };
    to.clamp(0, last as i64) as usize
}

/// A search hit as a row named by its path under the root (and line, for content hits).
fn hit_row(
    root: &std::path::Path,
    h: &search::Hit,
    mimes: &hecate_satchel::core::mime::Mimes,
) -> Option<Row> {
    let mut e = Entry::from_path(&h.path).ok()?;
    let rel = h.path.strip_prefix(root).unwrap_or(&h.path).to_path_buf();
    let mut shown = super::fmt::name(rel.as_os_str());
    let name: OsString = match &h.kind {
        search::HitKind::Name { .. } => rel.into_os_string(),
        search::HitKind::Line { line, text, .. } => {
            shown = format!("{shown}:{line}: {}", text.trim());
            let mut n = rel.into_os_string();
            n.push(format!(":{line}"));
            n
        }
    };
    e.name = name;
    let mut r = Row::new(e, mimes);
    r.shown = shown;
    Some(r)
}

/// Completions for a typed path: the folders under what's typed.
fn complete(
    text: &str,
    cwd: Option<&std::path::Path>,
    home: &std::path::Path,
    purpose: &InputFor,
) -> Vec<String> {
    if !matches!(purpose, InputFor::Cd | InputFor::ExtractTo(_)) {
        return Vec::new();
    }
    let (dir_text, prefix) = match text.rfind('/') {
        Some(i) => (&text[..=i], &text[i + 1..]),
        None => ("", text),
    };
    let dir = if let Some(rest) = dir_text.strip_prefix("~/") {
        home.join(rest)
    } else if dir_text == "~" {
        home.to_path_buf()
    } else if dir_text.starts_with('/') {
        PathBuf::from(dir_text)
    } else {
        match cwd {
            Some(c) => c.join(dir_text),
            None => return Vec::new(),
        }
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(prefix) && (prefix.starts_with('.') || !n.starts_with('.')))
        .map(|n| format!("{dir_text}{n}/"))
        .collect();
    out.sort();
    out.truncate(200);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_moves_clamp_to_the_list() {
        assert_eq!(moved(5, Move::By(-10), 20, 10), 0);
        assert_eq!(moved(5, Move::By(100), 20, 10), 19);
        assert_eq!(moved(5, Move::Page(50), 20, 10), 10);
        assert_eq!(moved(5, Move::Page(-100), 20, 10), 0);
        assert_eq!(moved(5, Move::Bottom, 20, 10), 19);
        assert_eq!(moved(5, Move::Top, 0, 10), 0);
    }

    #[test]
    fn completion_lists_folders_under_what_is_typed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("alpha")).unwrap();
        std::fs::create_dir(d.path().join("also")).unwrap();
        std::fs::create_dir(d.path().join(".hidden")).unwrap();
        std::fs::write(d.path().join("alone"), "").unwrap();
        let typed = format!("{}/al", d.path().display());
        let got = complete(&typed, None, d.path(), &InputFor::Cd);
        assert_eq!(
            got,
            [
                format!("{}/alpha/", d.path().display()),
                format!("{}/also/", d.path().display())
            ]
        );
        assert_eq!(complete("~/.h", None, d.path(), &InputFor::Cd), ["~/.hidden/"]);
        assert!(
            complete(
                "x",
                None,
                d.path(),
                &InputFor::Create {
                    force: false,
                    template: None
                }
            )
            .is_empty()
        );
    }
}
