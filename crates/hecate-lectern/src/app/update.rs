//! What happens: messages, keys and commands.

use std::time::Duration;

use haiiro_iced::Ink;
use haiiro_iced::iced::{self, Task, clipboard, widget::operation, window};
use haiiro_iced::pad::{Cmd, Dir, route::Routed};
use hecate_keys::{Key, KeyCode, Outcome};
use hecate_lectern::engine::{Error, FieldKind, Fill, Target};
use hecate_lectern::viewer::{Colour, Event, Fit, Mark, Selection};
use hecate_lectern::{Options, Spot, Viewer};
use zeroize::Zeroizing;

use super::keys::{Command, Goto, Tab, To};
use super::pad::{self, Pane};
use super::state::{Change, Known, Note, now};
use super::{
    App, Doc, Message, Mode, NoteFor, Press, Prompt, Unwritten, after, chapter, files, is_start, notes, watch,
};

pub const FIELD: &str = "prompt";
/// The most a note, or a field of a form, takes.
const MAX_WORDS: usize = 30_000;
/// A key scrolls this far.
const LINE: f32 = 48.;
/// How long a lone `1` waits for more digits.
const LONE: Duration = Duration::from_millis(600);
/// A reader who only turns pages has their place kept this often.
const KEEP: Duration = Duration::from_secs(30);

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        let settled = self.settle();
        Task::batch([task, settled])
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Key(press) => self.pressed(press),
            Message::KeyUp(physical) => {
                haiiro_iced::held::released(&physical);
                Task::none()
            }
            Message::Waited(ticket) if ticket == self.ticket => self.after_wait(),
            Message::Resized(size) => {
                self.size = size;
                Task::none()
            }
            Message::Scale(scale) => {
                self.scale = scale;
                Task::none()
            }
            Message::CloseRequested => self.quit(),
            Message::Dropped(path) => {
                let at = self.add(path);
                self.show(at)
            }

            Message::Viewer(id, message) => self.on_viewer(id, |v| v.update(message)),
            Message::Known(id, known) => self.known(id, known),
            Message::Recent(entries) => {
                self.recent = entries;
                Task::none()
            }
            Message::Notes(id, result) => self.notes_written(id, result),
            Message::Placed(id, notes) => self.placed(id, notes),
            Message::Touched(path) => {
                let touched = self
                    .docs
                    .iter_mut()
                    .filter(|d| d.path == path && d.viewer.is_some());
                Task::batch(touched.map(|doc| {
                    doc.touched += 1;
                    after(Duration::from_millis(300), Message::Settled(doc.id, doc.touched))
                }))
            }
            Message::Settled(id, touched) => match self.docs.iter().find(|d| d.id == id) {
                Some(doc) if doc.touched == touched => {
                    let path = doc.path.clone();
                    Task::perform(files::beside(move || look(&path)), move |r| {
                        Message::Changed(id, r)
                    })
                }
                _ => Task::none(),
            },
            Message::Changed(id, Ok((stamp, fingerprint))) => self.changed(id, stamp, fingerprint),
            // it was taken away: what is open stays open
            Message::Changed(_, Err(_)) => Task::none(),

            Message::Run(command) => self.run(command),
            Message::ShowDoc(id) => match self.docs.iter().position(|d| d.id == id) {
                Some(at) => self.show(at),
                None => Task::none(),
            },
            Message::ShowTab(tab) => self.show_tab(tab, true),
            Message::RailGo(at) => {
                self.set_rail_cursor(at);
                self.rail_go(false)
            }
            Message::RailFold(at) => {
                self.fold(at);
                Task::none()
            }
            Message::RailScrolled(offset, height) => {
                if let Some(doc) = self.doc_mut() {
                    (doc.rail.offset, doc.rail.height) = (offset, height);
                }
                self.want_thumbs()
            }
            Message::OpenRecent(at) => {
                self.recent_at = at;
                self.open_recent()
            }
            Message::Line(at, first) => self.with_viewer(|v| {
                let place = at * v.page_count() as f32;
                let page = (place as u32).min(v.page_count().saturating_sub(1));
                let spot = Spot {
                    page,
                    down: (place - page as f32).min(0.95),
                };
                if first {
                    v.jump_to_spot(spot)
                } else {
                    v.go_to_spot(spot)
                }
            }),
            Message::NoteColour(colour) => self.colour(colour),

            Message::Typed(text) => self.typed(text),
            Message::Submit => self.submit(),
            Message::Picked(at) => {
                if let Some(Prompt::Pick { at: now, .. }) = &mut self.prompt {
                    *now = at;
                }
                self.pick()
            }
            Message::Answer(yes) => {
                let key = Key::named(if yes { KeyCode::Enter } else { KeyCode::Esc });
                self.prompt_key(&key, true).unwrap_or_else(Task::none)
            }
            Message::Field(page, id) => self.press_field(page, id),
            Message::Case => self.run(Command::FindCase),
            Message::Word => self.run(Command::FindWord),
            // something else was asked for meanwhile
            Message::SaveName(_) if self.prompt.is_some() => Task::none(),
            Message::SaveName(name) => {
                self.prompt = Some(Prompt::Save {
                    name,
                    error: None,
                    saving: false,
                });
                self.focus_field()
            }
            Message::Saved(id, fills, result) => self.saved(id, fills, result),
            Message::Did(Ok(())) => Task::none(),
            Message::Did(Err(why)) => self.tell(why, Ink::Love),
            Message::NoticeGone(ticket) => {
                if ticket == self.ticket {
                    self.notice = None;
                }
                Task::none()
            }
            Message::Keep(id) => {
                self.keeping = false;
                self.keep(id)
            }
            Message::Left => {
                self.places_kept = true;
                self.go()
            }

            Message::Pad(routed) => self.pad(routed),
            Message::PadTick => match self.pad.tick() {
                Some((x, y)) => self.with_viewer(|v| v.scroll_by(x, y)),
                None => Task::none(),
            },
            Message::PadAct(at) => {
                self.pad.pane = Some(Pane::Actions(at));
                self.pad_act()
            }
            Message::Waited(_) | Message::Done => Task::none(),
        }
    }

    /// After every message: what the viewers have to say, and what follows from another page.
    fn settle(&mut self) -> Task<Message> {
        let density = self.density();
        let mut tasks = vec![];
        for at in 0..self.docs.len() {
            let doc = &mut self.docs[at];
            let id = doc.id;
            let Some(viewer) = &mut doc.viewer else { continue };
            tasks.push(viewer.set_density(density).map(move |m| Message::Viewer(id, m)));
            for event in viewer.events() {
                tasks.push(self.event(at, event));
            }
        }
        tasks.push(self.follow_page());
        Task::batch(tasks)
    }

    /// The reader is on another page: the list goes along, and hints that were for the page before
    /// go away.
    fn follow_page(&mut self) -> Task<Message> {
        let (in_rail, keeping) = (self.mode == Mode::Rail, self.keeping);
        let Some(doc) = self.doc_mut() else {
            return Task::none();
        };
        let Some(viewer) = doc.open() else {
            return Task::none();
        };
        let page = viewer.page();
        let now = chapter(viewer.outline(), page);
        let turned = page != doc.page;
        if !turned && now == doc.chapter {
            return Task::none();
        }
        (doc.page, doc.chapter) = (page, now);
        if turned {
            doc.resumed = None;
            doc.scan = None;
            doc.warned = false;
        }
        let id = doc.id;
        let mut tasks = vec![];
        if !in_rail {
            doc.rail.page = page;
            doc.rail.contents = now.unwrap_or(doc.rail.contents);
            if matches!(doc.rail.tab, Tab::Contents | Tab::Pages) {
                tasks.push(self.reveal_row());
            }
        }
        if turned && !keeping {
            self.keeping = true;
            tasks.push(after(KEEP, Message::Keep(id)));
        }
        Task::batch(tasks)
    }

    // ---- files ----

    /// Brings a file to the front, and opens it when it isn't yet.
    pub(super) fn show(&mut self, at: usize) -> Task<Message> {
        let left = match self.doc() {
            Some(doc) if at != self.at => self.keep(doc.id),
            _ => Task::none(),
        };
        self.at = at.min(self.docs.len().saturating_sub(1));
        self.mode = Mode::Read;
        self.prompt = None;
        self.letter = None;
        self.count.clear();
        self.pending.clear();
        self.pad.pane = None;
        let Some(doc) = self.docs.get_mut(self.at) else {
            return left;
        };
        if let Some(viewer) = &mut doc.viewer {
            viewer.hide_hints();
            viewer.stop_filling();
        }
        if doc.viewer.is_some() || doc.looking {
            let focus = if self.is_locked() {
                self.focus_field()
            } else {
                Task::none()
            };
            return Task::batch([left, focus, self.reveal_row()]);
        }
        doc.looking = true;
        doc.missing = None;
        let (id, path, store) = (doc.id, doc.path.clone(), self.store.clone());
        let look_up = files::beside(move || store.look_up(&path).map_err(|e| Error::from(e).to_string()));
        Task::batch([left, Task::perform(look_up, move |r| Message::Known(id, r))])
    }

    fn known(&mut self, id: u64, known: Result<Known, String>) -> Task<Message> {
        let (density, remember, look) = (self.density(), self.config.remember, self.config.look);
        let Some(doc) = self.docs.iter_mut().find(|d| d.id == id) else {
            return Task::none();
        };
        doc.looking = false;
        let known = match known {
            Ok(known) => known,
            Err(why) => {
                doc.missing = Some(why);
                return Task::none();
            }
        };
        doc.stamp = watch::stamp(&doc.path).ok();
        doc.fingerprint = known.fingerprint;
        doc.bytes = known.size;
        doc.misplaced = !known.same;
        doc.notes = known.notes;
        doc.from_before = true;
        (doc.real, doc.fresh) = (known.path, known.fresh);
        doc.entry = doc.fresh.clone();
        doc.placed_in = doc.fingerprint.clone();
        let mut options = Options {
            look,
            density: Some(density),
            ..Options::default()
        };
        if let Some(entry) = known.entry {
            if remember {
                let spot = Spot::from(entry.place);
                doc.resumed = (!is_start(spot)).then_some(entry.read);
                options.at = Some(spot);
                options.look = entry.look.map_or(look, Into::into);
                doc.marks = entry.marks;
            }
            doc.entry = entry.id;
            doc.placed_in = entry.fingerprint;
            doc.page = options.at.map_or(0, |s| s.page);
        }
        let (viewer, task) = Viewer::open(&doc.path, options);
        doc.viewer = Some(viewer);
        task.map(move |m| Message::Viewer(id, m))
    }

    /// Opens a locked file with what was typed.
    fn unlock(&mut self) -> Task<Message> {
        let density = self.density();
        let Some(doc) = self.docs.get_mut(self.at) else {
            return Task::none();
        };
        let id = doc.id;
        let password = std::mem::take(&mut doc.password);
        let Some(old) = &doc.viewer else {
            return Task::none();
        };
        if password.is_empty() {
            return Task::none();
        }
        doc.secret = true;
        let options = Options {
            password: Some(password),
            at: old.starts_at(),
            look: old.look(),
            density: Some(density),
            ..Options::default()
        };
        let (viewer, task) = Viewer::open(&doc.path, options);
        doc.viewer = Some(viewer);
        task.map(move |m| Message::Viewer(id, m))
    }

    fn changed(&mut self, id: u64, stamp: watch::Stamp, fingerprint: String) -> Task<Message> {
        let Some(doc) = self.docs.iter_mut().find(|d| d.id == id) else {
            return Task::none();
        };
        if doc.stamp == Some(stamp) {
            return Task::none();
        }
        doc.stamp = Some(stamp);
        doc.misplaced |= doc.fingerprint != fingerprint;
        doc.fingerprint = fingerprint;
        if doc.unsaved {
            doc.stale = true;
            return Task::none();
        }
        self.on_viewer(id, Viewer::reload)
    }

    fn read_again(&mut self) -> Task<Message> {
        if let Some(doc) = self.doc_mut() {
            doc.stale = false;
            doc.unsaved = false;
        }
        if self.mode == Mode::Form {
            self.mode = Mode::Read;
        }
        self.prompt = None;
        self.with_viewer(|v| {
            v.stop_filling();
            v.reload()
        })
    }

    fn close(&mut self) -> Task<Message> {
        if let Some(warned) = self.warn(self.at) {
            return warned;
        }
        let Some(id) = self.doc().map(|d| d.id) else {
            return self.quit();
        };
        if self.docs.len() == 1 {
            return self.leave();
        }
        let keep = self.keep(id);
        self.docs.remove(self.at);
        // the one that took its place, or the last
        let at = self.at.min(self.docs.len() - 1);
        self.at = at;
        Task::batch([keep, self.show(at)])
    }

    /// What was filled in is in no file yet: says so once, instead of closing.
    fn warn(&mut self, at: usize) -> Option<Task<Message>> {
        let doc = self.docs.get_mut(at)?;
        if !doc.unsaved || doc.warned {
            return None;
        }
        doc.warned = true;
        let name = doc.file_name();
        let says = format!("what you filled in in {name} is in no file yet: s saves a copy, again closes it");
        Some(self.tell(says, Ink::Gold))
    }

    fn quit(&mut self) -> Task<Message> {
        for at in 0..self.docs.len() {
            if let Some(warned) = self.warn(at) {
                return warned;
            }
        }
        self.leave()
    }

    /// Goes once everything is kept.
    fn leave(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.leaving, true) {
            // asked again: a disk that doesn't answer keeps no window open
            return iced::exit();
        }
        self.places_kept = false;
        let ids: Vec<u64> = self.docs.iter().map(|d| d.id).collect();
        let kept = Task::batch(ids.into_iter().map(|id| self.keep(id)).collect::<Vec<_>>());
        kept.chain(Task::done(Message::Left))
    }

    /// Closes the window if that was asked for and nothing is left to write.
    fn go(&self) -> Task<Message> {
        if self.leaving && self.places_kept && self.unwritten.is_empty() {
            iced::exit()
        } else {
            Task::none()
        }
    }

    /// Writes down where the reader is in a file, when that changed.
    fn keep(&self, id: u64) -> Task<Message> {
        let Some(doc) = self.docs.iter().find(|d| d.id == id) else {
            return Task::none();
        };
        if !self.config.remember {
            return Task::none();
        }
        if doc.open().is_none() {
            return Task::none();
        }
        let entry = doc.entry(now());
        let store = self.store.clone();
        let turn = store.turn();
        let write = files::beside(move || store.remember(entry, turn).map_err(|e| e.to_string()));
        Task::perform(write, |r| {
            if let Err(e) = r {
                tracing::warn!("the place in the file isn't kept: {e}");
            }
            Message::Done
        })
    }

    pub(super) fn open_recent(&mut self) -> Task<Message> {
        let Some(entry) = self.recent.get(self.recent_at) else {
            return Task::none();
        };
        let at = self.add(entry.path.clone());
        self.show(at)
    }

    // ---- the viewer ----

    /// Does something with a file's viewer and hands on what it asks for.
    fn on_viewer(
        &mut self,
        id: u64,
        does: impl FnOnce(&mut Viewer) -> Task<hecate_lectern::Message>,
    ) -> Task<Message> {
        let doc = self.docs.iter_mut().find(|d| d.id == id);
        match doc.and_then(|d| d.viewer.as_mut()) {
            Some(viewer) => does(viewer).map(move |m| Message::Viewer(id, m)),
            None => Task::none(),
        }
    }

    /// The same with the one in front, once its pages are there.
    pub(super) fn with_viewer(
        &mut self,
        does: impl FnOnce(&mut Viewer) -> Task<hecate_lectern::Message>,
    ) -> Task<Message> {
        match self.doc() {
            Some(doc) if doc.open().is_some() => self.on_viewer(doc.id, does),
            _ => Task::none(),
        }
    }

    fn event(&mut self, at: usize, event: Event) -> Task<Message> {
        let front = at == self.at;
        match event {
            Event::Opened => self.opened(at),
            Event::Locked { wrong } => {
                self.docs[at].wrong = wrong;
                if front { self.focus_field() } else { Task::none() }
            }
            // the page area says it
            Event::Failed(_) => Task::none(),
            Event::Link(Target::Web(address)) => {
                self.mode = Mode::Read;
                self.pad.pane = None;
                self.prompt = Some(Prompt::Address(address));
                Task::none()
            }
            Event::Link(target) => {
                let why = match target {
                    Target::Refused(to) => format!("not opened, it leaves the file: {to}"),
                    _ => "this link leads nowhere".to_owned(),
                };
                self.tell(why, Ink::Love)
            }
            Event::Copied(text) => {
                let count = text.chars().count();
                if self.mode == Mode::Select {
                    self.leave_select();
                }
                let s = if count == 1 { "" } else { "s" };
                Task::batch([
                    clipboard::write(text),
                    self.tell(format!("copied {count} character{s}"), Ink::Foam),
                ])
            }
            Event::Mark(id) => {
                self.mode = Mode::Note(id);
                self.set_note_cursor(id);
                Task::none()
            }
            Event::Field(page, id) => self.press_field(page, id),
            // not from under someone who walks the list
            Event::Found if self.mode == Mode::Rail => Task::none(),
            Event::Found => {
                follow_hit(&mut self.docs[at]);
                self.reveal_row()
            }
            Event::Filled => {
                let doc = &mut self.docs[at];
                (doc.unsaved, doc.warned) = (true, false);
                doc.fills += 1;
                Task::none()
            }
            Event::NotFilled(e) => self.tell(format!("not filled in: {e}"), Ink::Love),
        }
    }

    /// The pages are there, for the first time or because the file changed.
    fn opened(&mut self, at: usize) -> Task<Message> {
        let doc = &mut self.docs[at];
        doc.wrong = false;
        doc.stale = false;
        doc.unsaved = false;
        let id = doc.id;
        let Some(viewer) = &mut doc.viewer else {
            return Task::none();
        };
        doc.page = viewer.page();
        doc.chapter = None;
        let mut task = Task::none();
        if std::mem::take(&mut doc.misplaced) && !doc.notes.is_empty() {
            viewer.set_marks(vec![]);
            if let Some(document) = viewer.document().cloned() {
                let old = doc.notes.clone();
                let place = files::beside(move || Ok(notes::place_again(&document, old)));
                task = Task::perform(place, move |r| {
                    r.map_or(Message::Done, |notes| Message::Placed(id, notes))
                });
            }
        } else {
            doc.placed_in = doc.fingerprint.clone();
            viewer.set_marks(notes::marks(&doc.notes));
        }
        if at != self.at {
            return task;
        }
        Task::batch([task, self.want_thumbs()])
    }

    // ---- notes ----

    fn placed(&mut self, id: u64, found: Vec<Note>) -> Task<Message> {
        let Some(at) = self.docs.iter().position(|d| d.id == id) else {
            return Task::none();
        };
        let doc = &mut self.docs[at];
        let (all, lost) = (found.len(), found.iter().filter(|n| n.lost).count());
        let from_before = std::mem::take(&mut doc.from_before);
        if !doc.misplaced {
            doc.placed_in = doc.fingerprint.clone();
        }
        if lost == all && from_before && doc.entry != doc.fresh {
            // nothing of it is here: another file has taken the path, and the notes stay with the
            // one they were made in
            doc.entry = doc.fresh.clone();
            doc.notes = vec![];
            return self.tell(
                "another file is here than last time, so its notes were left with the old one",
                Ink::Gold,
            );
        }
        let by_words = found.iter().any(|n| !n.quote.is_empty());
        let task = self.change_notes(at, Change::Found(found));
        if lost == 0 && !by_words {
            let says = "the file changed. Its words aren't kept, for it has a password, so look whether \
                        your highlights are still in the right place";
            return Task::batch([task, self.tell(says, Ink::Gold)]);
        }
        if lost == 0 {
            return task;
        }
        let of = if lost == 1 {
            "a note's words aren't"
        } else {
            "the words of some notes aren't"
        };
        let says = format!("the file changed, and {of} in it any more: a lists them ({lost} of {all})");
        Task::batch([task, self.tell(says, Ink::Gold)])
    }

    /// Changes the notes here at once, and on disk after the changes before.
    pub(super) fn change_notes(&mut self, at: usize, mut change: Change) -> Task<Message> {
        let doc = &mut self.docs[at];
        if let Change::Put(note) = &mut change
            && doc.secret
        {
            note.quote.clear();
        }
        match &change {
            Change::Put(note) => match doc.notes.iter_mut().find(|n| n.id == note.id) {
                Some(old) => *old = (**note).clone(),
                None => doc.notes.push((**note).clone()),
            },
            Change::Remove(id) => doc.notes.retain(|n| n.id != *id),
            Change::Found(found) => doc.notes = found.clone(),
        }
        let (id, entry) = (doc.id, doc.entry(now()));
        let unwritten = self.unwritten.entry(id).or_insert_with(|| Unwritten {
            entry: entry.clone(),
            changes: vec![],
            writing: false,
        });
        unwritten.entry = entry;
        unwritten.changes.push(change);
        self.arrange_notes(at);
        self.write_notes(id)
    }

    fn arrange_notes(&mut self, at: usize) {
        let doc = &mut self.docs[at];
        doc.notes.sort_by_key(|n| (n.page, n.from, n.id));
        doc.rail.note = doc.rail.note.min(doc.notes.len().saturating_sub(1));
        let marks: Vec<Mark> = notes::marks(&doc.notes);
        if let Some(viewer) = &mut doc.viewer {
            viewer.set_marks(marks);
        }
    }

    fn write_notes(&mut self, id: u64) -> Task<Message> {
        let Some(unwritten) = self.unwritten.get_mut(&id).filter(|u| !u.writing) else {
            return Task::none();
        };
        unwritten.writing = true;
        let (entry, changes) = (unwritten.entry.clone(), std::mem::take(&mut unwritten.changes));
        let store = self.store.clone();
        let write = files::beside(move || store.change_notes(&entry, changes).map_err(|e| e.to_string()));
        Task::perform(write, move |r| Message::Notes(id, r))
    }

    fn notes_written(&mut self, id: u64, result: Result<Vec<Note>, String>) -> Task<Message> {
        let mut more = false;
        if let Some(unwritten) = self.unwritten.get_mut(&id) {
            unwritten.writing = false;
            more = !unwritten.changes.is_empty();
        }
        let next = if more {
            self.write_notes(id)
        } else {
            self.unwritten.remove(&id);
            Task::none()
        };
        match result {
            // with more to write, what is on disk is behind what is here
            Ok(notes) => {
                let at = self.docs.iter().position(|d| d.id == id).filter(|_| !more);
                if let Some(at) = at {
                    self.docs[at].notes = notes;
                    self.arrange_notes(at);
                }
                Task::batch([next, self.go()])
            }
            Err(e) => {
                // the window stays, to say so
                (self.leaving, self.places_kept) = (false, false);
                Task::batch([next, self.tell(format!("the note isn't kept: {e}"), Ink::Love)])
            }
        }
    }

    fn highlight(&mut self) -> Task<Message> {
        let parts = match self.viewer().and_then(Viewer::selected_parts) {
            Some(parts) if !parts.is_empty() => parts,
            _ => return self.nothing_marked(),
        };
        let time = now();
        let at = self.at;
        self.leave_select();
        let made = parts.into_iter().map(|p| notes::made(p, Colour::Gold, "", time));
        let tasks: Vec<_> = made
            .map(|note| self.change_notes(at, Change::Put(Box::new(note))))
            .collect();
        Task::batch(tasks)
    }

    fn nothing_marked(&mut self) -> Task<Message> {
        let says = match self.viewer().and_then(Viewer::is_scan) {
            Some(true) => "these pages are pictures of pages: there is no text to mark",
            _ => "nothing is marked: v begins, or the mouse",
        };
        self.tell(says, Ink::Gold)
    }

    /// The words of a note: of the marked text's new one, or of the open one.
    fn write_note(&mut self) -> Task<Message> {
        let (on, words) = match self.mode {
            Mode::Note(id) => {
                let words = self.doc().and_then(|d| d.note(id)).map(|n| n.note.clone());
                (NoteFor::Kept(id), words.unwrap_or_default())
            }
            _ => match self.viewer().and_then(Viewer::selected_parts) {
                Some(parts) if !parts.is_empty() => (NoteFor::Marked(parts), String::new()),
                _ => return self.nothing_marked(),
            },
        };
        self.prompt = Some(Prompt::Note { on, words });
        self.focus_field()
    }

    fn colour(&mut self, colour: Colour) -> Task<Message> {
        let Mode::Note(id) = self.mode else {
            return Task::none();
        };
        match self.doc().and_then(|d| d.note(id)).cloned() {
            Some(note) => {
                let colour = colour.into();
                self.change_notes(self.at, Change::Put(Box::new(Note { colour, ..note })))
            }
            None => Task::none(),
        }
    }

    fn remove(&mut self) -> Task<Message> {
        let id = match self.mode {
            Mode::Note(id) => id,
            Mode::Rail => {
                let note = self.doc().filter(|d| d.rail.tab == Tab::Notes);
                match note.and_then(|d| d.notes.get(d.rail.note)) {
                    Some(note) => note.id,
                    None => return Task::none(),
                }
            }
            _ => return Task::none(),
        };
        if matches!(self.mode, Mode::Note(_)) {
            self.mode = Mode::Read;
        }
        let gone = self.change_notes(self.at, Change::Remove(id));
        Task::batch([gone, self.tell("the note is gone", Ink::Foam)])
    }

    /// The next or the previous note, opened.
    fn step_note(&mut self, id: u64, way: i32) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        let there: Vec<&Note> = doc.notes.iter().filter(|n| !n.lost).collect();
        let Some(at) = there.iter().position(|n| n.id == id) else {
            return Task::none();
        };
        let next = (at as i32 + way).rem_euclid(there.len() as i32) as usize;
        self.open_note(there[next].id)
    }

    pub(super) fn open_note(&mut self, id: u64) -> Task<Message> {
        let Some(note) = self.doc().and_then(|d| d.note(id)) else {
            return Task::none();
        };
        if note.lost {
            return self.tell("its words aren't in the file any more", Ink::Gold);
        }
        let (page, rect) = (note.page, note.rects.first().copied());
        self.mode = Mode::Note(id);
        self.set_note_cursor(id);
        let bring = self.with_viewer(|v| {
            if !v.shown_pages().contains(&page) {
                v.remember();
            }
            v.bring_in(page, rect)
        });
        Task::batch([bring, self.reveal_row()])
    }

    // ---- keys ----

    fn pressed(&mut self, press: Press) -> Task<Message> {
        let fresh = haiiro_iced::held::fresh(&press.physical, press.repeat);
        let Some(key) = press.key else {
            return Task::none();
        };
        if self.pad.on.is_some() {
            // the pad's window is not for keys: a key brings the desktop's back
            self.pad.pane = None;
        }
        if self.help {
            if fresh {
                self.help = false;
            }
            return Task::none();
        }
        if let Some(task) = self.prompt_key(&key, fresh) {
            return task;
        }
        if let Some(sets) = self.letter {
            return if fresh {
                self.mark_letter(sets, &key)
            } else {
                Task::none()
            };
        }
        if self.mode == Mode::Link
            && let KeyCode::Char(c) = key.code
            && c.is_ascii_lowercase()
            && !key.mods.ctrl
            && !key.mods.alt
        {
            return if fresh { self.link_letter(c) } else { Task::none() };
        }
        if let Some(task) = self.digit(&key, fresh) {
            return task;
        }
        self.chord(key, fresh)
    }

    fn chord(&mut self, key: Key, fresh: bool) -> Task<Message> {
        let section = self.section();
        self.pending.push(key);
        let run = match self.keymap.step(section, &self.pending) {
            Outcome::Run(chord) => chord.run.clone(),
            Outcome::Pending(_) => {
                self.ticket += 1;
                return after(Duration::from_secs(1), Message::Waited(self.ticket));
            }
            Outcome::None => {
                let was = std::mem::take(&mut self.pending);
                // a chord that broke off: the key alone
                return if was.len() > 1 {
                    self.chord(key, fresh)
                } else {
                    Task::none()
                };
            }
        };
        self.pending.clear();
        self.run_all(&run, fresh)
    }

    fn run_all(&mut self, run: &[hecate_keys::Action], fresh: bool) -> Task<Message> {
        let commands = run.iter().filter_map(|a| Command::parse(a).ok());
        let mut tasks = vec![];
        for command in commands.filter(|c| fresh || c.repeats()).collect::<Vec<_>>() {
            tasks.push(self.run(command));
        }
        Task::batch(tasks)
    }

    /// Nothing more was typed after a `1`, or after a chord that could go on.
    fn after_wait(&mut self) -> Task<Message> {
        if self.count == "1" {
            self.count.clear();
            return self.chord(Key::char('1'), true);
        }
        let section = self.section();
        let run = self
            .keymap
            .resolve_pending(section, &self.pending)
            .map(|c| c.run.clone());
        self.pending.clear();
        run.map_or_else(Task::none, |run| self.run_all(&run, true))
    }

    /// A number before `G` or `enter`, or alt and a number for an open file. `None` when the key
    /// is something else.
    fn digit(&mut self, key: &Key, fresh: bool) -> Option<Task<Message>> {
        if self.section() != "read" || !self.pending.is_empty() {
            return None;
        }
        let typed = match key.code {
            KeyCode::Char(c) if c.is_ascii_digit() && !key.mods.ctrl && !key.mods.logo => Some(c),
            _ => None,
        };
        match typed {
            Some(c) if key.mods.alt => {
                let at = (c as usize).checked_sub('1' as usize)?;
                (at < self.docs.len()).then(|| self.show(at))
            }
            Some('0') if self.count.is_empty() => None,
            Some(c) => {
                if fresh && self.count.len() < 9 {
                    self.count.push(c);
                }
                self.ticket += 1;
                let lone = self.count == "1";
                Some(if lone {
                    after(LONE, Message::Waited(self.ticket))
                } else {
                    Task::none()
                })
            }
            None if self.count.is_empty() => None,
            None => match key.code {
                KeyCode::Enter | KeyCode::Char('G') => Some(self.run(Command::Goto(Goto::Typed))),
                KeyCode::Backspace => {
                    self.count.pop();
                    Some(Task::none())
                }
                KeyCode::Esc => {
                    self.count.clear();
                    Some(Task::none())
                }
                _ if self.count == "1" => {
                    // it was the key `1` after all
                    let one = self.after_wait();
                    let then = self.chord(*key, fresh);
                    Some(Task::batch([one, then]))
                }
                _ => {
                    self.count.clear();
                    None
                }
            },
        }
    }

    fn mark_letter(&mut self, sets: bool, key: &Key) -> Task<Message> {
        self.letter = None;
        let KeyCode::Char(c) = key.code else {
            return Task::none();
        };
        if !c.is_alphanumeric() {
            return Task::none();
        }
        let Some(spot) = self.viewer().map(Viewer::spot) else {
            return Task::none();
        };
        let Some(doc) = self.doc_mut() else {
            return Task::none();
        };
        if sets {
            doc.marks.insert(c, spot.into());
            let id = doc.id;
            let says = if self.config.remember {
                format!("mark {c} is here: ' {c} comes back")
            } else {
                format!("mark {c} is here, until the file is closed")
            };
            return Task::batch([self.keep(id), self.tell(says, Ink::Foam)]);
        }
        match doc.marks.get(&c).copied() {
            Some(place) => self.with_viewer(|v| v.jump_to_spot(place.into())),
            None => self.tell(format!("there is no mark {c}: M {c} sets it"), Ink::Gold),
        }
    }

    fn link_letter(&mut self, c: char) -> Task<Message> {
        self.typed.push(c);
        let Some(viewer) = self.viewer() else {
            return Task::none();
        };
        let hints = viewer.hints();
        if let Some(hint) = hints.iter().find(|h| h.label == self.typed) {
            let target = hint.target.clone();
            return self.follow(target);
        }
        if !hints.iter().any(|h| h.label.starts_with(&self.typed)) {
            self.typed.clear();
        }
        Task::none()
    }

    pub(super) fn follow(&mut self, target: Target) -> Task<Message> {
        self.end_links();
        self.with_viewer(|v| v.follow(target))
    }

    fn end_links(&mut self) {
        self.typed.clear();
        if self.mode == Mode::Link {
            self.mode = Mode::Read;
        }
        if matches!(self.pad.pane, Some(Pane::Links(_))) {
            self.pad.pane = None;
        }
        if let Some(viewer) = self.doc_mut().and_then(|d| d.viewer.as_mut()) {
            viewer.hide_hints();
        }
    }

    // ---- what is asked at the bottom ----

    /// A key while something is asked. `None` when nothing is.
    fn prompt_key(&mut self, key: &Key, fresh: bool) -> Option<Task<Message>> {
        let esc = key.code == KeyCode::Esc;
        let enter = key.code == KeyCode::Enter;
        if self.is_locked() && self.prompt.is_none() {
            return Some(match key.code {
                KeyCode::Esc if fresh => self.close(),
                KeyCode::Tab if fresh && self.docs.len() > 1 => {
                    self.run(Command::File(if key.mods.shift { -1 } else { 1 }))
                }
                _ => self.type_on(key),
            });
        }
        match self.prompt.as_mut()? {
            // its keys are in the keymap
            Prompt::Find(_) => {
                let bound = !matches!(self.keymap.step("find", &[*key]), Outcome::None);
                if bound {
                    return None;
                }
                Some(self.type_on(key))
            }
            Prompt::Address(address) => {
                let address = address.clone();
                Some(match key.code {
                    _ if !fresh => Task::none(),
                    KeyCode::Enter => {
                        self.prompt = None;
                        let open = files::beside(move || files::open_address(&address));
                        Task::perform(open, Message::Did)
                    }
                    KeyCode::Char('y') => {
                        self.prompt = None;
                        Task::batch([
                            clipboard::write(address),
                            self.tell("copied the address", Ink::Foam),
                        ])
                    }
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.prompt = None;
                        Task::none()
                    }
                    _ => Task::none(),
                })
            }
            Prompt::Pick { at, options, .. } => {
                let last = options.len().saturating_sub(1);
                let to = match key.code {
                    KeyCode::Down | KeyCode::Char('j') => at.saturating_add(1),
                    KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char('J') => at.saturating_add(10),
                    KeyCode::PageUp | KeyCode::Char('K') => at.saturating_sub(10),
                    KeyCode::Home | KeyCode::Char('g') => 0,
                    KeyCode::End | KeyCode::Char('G') => last,
                    KeyCode::Enter | KeyCode::Char(' ') if fresh => return Some(self.pick()),
                    KeyCode::Esc | KeyCode::Char('q') if fresh => {
                        self.prompt = None;
                        return Some(Task::none());
                    }
                    _ => return Some(Task::none()),
                };
                *at = to.min(last);
                Some(Task::none())
            }
            Prompt::Field { page, id, .. } => {
                let was = (*page, *id);
                Some(match key.code {
                    _ if !fresh => Task::none(),
                    KeyCode::Tab => {
                        let filled = self.submit();
                        let way = if key.mods.shift { -1 } else { 1 };
                        let next = self.run(Command::Field(way));
                        // on to typing in the next one
                        let types = self.viewer().and_then(Viewer::field).is_some_and(|(p, f)| {
                            (p, f.id) != was && matches!(f.kind, FieldKind::Text { .. })
                        });
                        let open = if types {
                            self.run(Command::Pick)
                        } else {
                            Task::none()
                        };
                        Task::batch([filled, next, open])
                    }
                    _ if esc => self.cancel(),
                    _ => self.type_on(key),
                })
            }
            Prompt::Save { .. } | Prompt::Note { .. } => Some(match key.code {
                _ if esc && fresh => self.cancel(),
                _ if enter && fresh => self.submit(),
                _ if esc || enter => Task::none(),
                _ => self.type_on(key),
            }),
        }
    }

    fn cancel(&mut self) -> Task<Message> {
        self.prompt = None;
        self.keyboard(false)
    }

    /// Puts the keys into the field at the bottom.
    fn focus_field(&self) -> Task<Message> {
        Task::batch([operation::focus(FIELD), self.keyboard(true)])
    }

    /// A letter that came while the field didn't have the keys yet: it takes them only with the
    /// next frame, and who types fast is ahead of that.
    fn type_on(&mut self, key: &Key) -> Task<Message> {
        let KeyCode::Char(letter) = key.code else {
            return self.focus_field();
        };
        let has = match &self.prompt {
            None => self.doc().map(|d| d.password.as_str()),
            Some(Prompt::Find(words) | Prompt::Note { words, .. }) => Some(words.as_str()),
            Some(Prompt::Save { name, .. }) => Some(name.as_str()),
            Some(Prompt::Field { value, longest, .. }) => {
                let room = longest.is_none_or(|most| value.chars().count() < most);
                room.then_some(value.as_str())
            }
            Some(Prompt::Pick { .. } | Prompt::Address(_)) => None,
        };
        let Some(has) = has.filter(|_| !key.mods.ctrl && !key.mods.alt) else {
            return self.focus_field();
        };
        let mut text = Zeroizing::new(String::with_capacity(has.len() + letter.len_utf8()));
        text.push_str(has);
        text.push(letter);
        // the field may have the keys by now, with its cursor where the text ended before
        let end = operation::move_cursor_to_end(FIELD);
        Task::batch([self.typed(text), self.focus_field(), end])
    }

    /// The on-screen keyboard, for the pad.
    fn keyboard(&self, open: bool) -> Task<Message> {
        if self.pad.on.is_none() {
            return Task::none();
        }
        let ask = files::beside(move || {
            files::on_screen_keyboard(open);
            Ok(())
        });
        Task::perform(ask, |_| Message::Done)
    }

    fn typed(&mut self, text: Zeroizing<String>) -> Task<Message> {
        match &mut self.prompt {
            None => {
                if let Some(doc) = self.doc_mut() {
                    doc.password = text;
                    doc.wrong = false;
                }
                Task::none()
            }
            Some(Prompt::Find(words)) => {
                *words = text.to_string();
                self.search()
            }
            Some(Prompt::Save { name, error, .. }) => {
                *name = text.to_string();
                *error = None;
                Task::none()
            }
            Some(Prompt::Note { words, .. }) => {
                *words = text.to_string();
                Task::none()
            }
            Some(Prompt::Field { value, .. }) => {
                *value = text;
                Task::none()
            }
            Some(Prompt::Pick { .. } | Prompt::Address(_)) => Task::none(),
        }
    }

    fn submit(&mut self) -> Task<Message> {
        let Some(prompt) = self.prompt.take() else {
            return if self.is_locked() {
                self.unlock()
            } else {
                Task::none()
            };
        };
        let away = self.keyboard(false);
        let does = match prompt {
            Prompt::Find(words) => {
                if words.trim().is_empty() {
                    self.end_find();
                }
                Task::none()
            }
            Prompt::Save {
                name,
                error,
                saving: false,
            } => {
                self.prompt = Some(Prompt::Save {
                    name,
                    error,
                    saving: false,
                });
                self.save()
            }
            Prompt::Note { on, words } => self.keep_note(on, words),
            Prompt::Field { page, id, value, .. } => {
                let there = self.viewer().and_then(Viewer::field);
                let same = there.is_some_and(|(p, f)| {
                    (p, f.id) == (page, id) && matches!(&f.kind, FieldKind::Text { value: v, .. } | FieldKind::Choice { value: v, .. } if *v == *value)
                });
                if same {
                    Task::none()
                } else {
                    self.with_viewer(|v| {
                        let go = v.go_to_field(page, id);
                        Task::batch([go, v.fill(Fill::Text(value.to_string()))])
                    })
                }
            }
            other @ (Prompt::Save { .. } | Prompt::Pick { .. } | Prompt::Address(_)) => {
                self.prompt = Some(other);
                return Task::none();
            }
        };
        Task::batch([away, does])
    }

    fn keep_note(&mut self, on: NoteFor, words: String) -> Task<Message> {
        let words: String = words.trim().chars().take(MAX_WORDS).collect();
        let at = self.at;
        match on {
            NoteFor::Kept(id) => match self.doc().and_then(|d| d.note(id)).cloned() {
                Some(note) => self.change_notes(at, Change::Put(Box::new(Note { note: words, ..note }))),
                None => Task::none(),
            },
            NoteFor::Marked(parts) => {
                self.leave_select();
                let time = now();
                let mut tasks = vec![];
                // over several pages it is a highlight on each, and the words go to the first
                for (i, part) in parts.into_iter().enumerate() {
                    let words = if i == 0 { words.as_str() } else { "" };
                    let note = notes::made(part, Colour::Gold, words, time);
                    tasks.push(self.change_notes(at, Change::Put(Box::new(note))));
                }
                Task::batch(tasks)
            }
        }
    }

    // ---- saving, printing ----

    fn ask_save(&mut self) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        let Some(viewer) = doc.open() else {
            return Task::none();
        };
        let filled = viewer.document().is_some_and(|d| d.is_filled());
        let what = match (filled, doc.notes.iter().any(|n| !n.lost)) {
            (true, _) => "filled",
            (false, true) => "notes",
            (false, false) => "copy",
        };
        let path = doc.path.clone();
        Task::perform(files::beside(move || Ok(files::free_name(&path, what))), |r| {
            Message::SaveName(r.unwrap_or_default())
        })
    }

    fn save(&mut self) -> Task<Message> {
        let home = self.dirs.home.clone();
        let Some(doc) = self.docs.get(self.at) else {
            return Task::none();
        };
        let Some(document) = doc.open().and_then(Viewer::document).cloned() else {
            return Task::none();
        };
        let Some(Prompt::Save { name, error, saving }) = &mut self.prompt else {
            return Task::none();
        };
        let folder = doc.path.parent().unwrap_or(std::path::Path::new("/"));
        let Some(to) = files::typed_path(name, folder, &home) else {
            *error = Some("a name for the copy".into());
            return Task::none();
        };
        *saving = true;
        let (id, fills, original) = (doc.id, doc.fills, doc.path.clone());
        let marks = notes::highlights(&doc.notes);
        let write = files::beside(move || files::save_copy(&document, marks, &original, &to).map(|()| to));
        Task::perform(write, move |r| Message::Saved(id, fills, r))
    }

    fn saved(&mut self, id: u64, fills: u64, result: Result<std::path::PathBuf, String>) -> Task<Message> {
        match result {
            Ok(path) => {
                if matches!(self.prompt, Some(Prompt::Save { .. })) {
                    self.prompt = None;
                }
                // what was filled in meanwhile isn't in it
                if let Some(doc) = self.docs.iter_mut().find(|d| d.id == id && d.fills == fills) {
                    doc.unsaved = false;
                }
                let shown = files::home_relative(&path, &self.dirs.home);
                self.tell(format!("saved {shown}"), Ink::Foam)
            }
            Err(why) => {
                if let Some(Prompt::Save { error, saving, .. }) = &mut self.prompt {
                    (*error, *saving) = (Some(why), false);
                    return self.focus_field();
                }
                self.tell(format!("not saved: {why}"), Ink::Love)
            }
        }
    }

    fn print(&mut self) -> Task<Message> {
        let Some(doc) = self.doc() else {
            return Task::none();
        };
        let Some(document) = doc.open().and_then(Viewer::document).cloned() else {
            return Task::none();
        };
        let (path, title) = (doc.path.clone(), doc.file_name());
        let print = files::beside(move || {
            let filled = document.is_filled().then_some(&document);
            files::print(&path, &title, filled)
        });
        Task::perform(print, Message::Did)
    }

    // ---- find ----

    fn start_find(&mut self, words: Option<String>) -> Task<Message> {
        let Some(viewer) = self.viewer() else {
            return Task::none();
        };
        if viewer.is_scan() == Some(true) {
            return self.tell(
                "no text in this file: its pages are pictures of pages, and there is nothing to find",
                Ink::Gold,
            );
        }
        let before = viewer.find().map(|f| f.text.clone());
        let given = words.is_some();
        let words = words.or(before).unwrap_or_default();
        self.mode = Mode::Read;
        self.prompt = Some(Prompt::Find(words));
        let search = if given { self.search() } else { Task::none() };
        Task::batch([search, self.focus_field()])
    }

    fn search(&mut self) -> Task<Message> {
        let Some(Prompt::Find(words)) = &self.prompt else {
            return Task::none();
        };
        let (words, options) = (words.clone(), self.options);
        if words.trim().is_empty() {
            self.end_find();
            return Task::none();
        }
        let first = !self.is_finding();
        let task = self.with_viewer(|v| {
            if first {
                v.remember();
            }
            v.search(&words, options)
        });
        if let Some(doc) = self.doc_mut() {
            if doc.rail.tab != Tab::Found {
                doc.rail.before_found = Some(doc.rail.tab);
            }
            doc.rail.tab = Tab::Found;
            doc.rail.found = 0;
        }
        Task::batch([task, self.reveal_row()])
    }

    fn end_find(&mut self) {
        let Some(doc) = self.doc_mut() else { return };
        if let Some(viewer) = &mut doc.viewer {
            viewer.end_search();
        }
        if doc.rail.tab == Tab::Found {
            doc.rail.tab = doc.rail.before_found.take().unwrap_or(Tab::Contents);
        }
    }

    fn next_hit(&mut self, way: i32) -> Task<Message> {
        if !self.is_finding() {
            return self.tell("nothing is looked for: / finds", Ink::Gold);
        }
        let go = self.with_viewer(|v| v.next_hit(way > 0));
        if let Some(doc) = self.doc_mut() {
            follow_hit(doc);
        }
        Task::batch([go, self.reveal_row()])
    }

    // ---- marking text ----

    fn start_select(&mut self) -> Task<Message> {
        let marked = self
            .viewer()
            .is_some_and(|v| v.selection().is_some_and(|s| !s.is_empty()));
        let Some(viewer) = self.docs.get_mut(self.at).and_then(|d| d.viewer.as_mut()) else {
            return Task::none();
        };
        if !viewer.start_caret() {
            return self.nothing_to_mark();
        }
        self.anchored = marked;
        self.mode = Mode::Select;
        Task::none()
    }

    fn nothing_to_mark(&mut self) -> Task<Message> {
        let says = match self.viewer().and_then(Viewer::is_scan) {
            Some(true) => "these pages are pictures of pages: there is no text to select",
            _ => "there is no text on this page",
        };
        self.tell(says, Ink::Gold)
    }

    fn leave_select(&mut self) {
        if self.mode == Mode::Select {
            self.mode = Mode::Read;
        }
        self.anchored = false;
        if let Some(viewer) = self.doc_mut().and_then(|d| d.viewer.as_mut()) {
            viewer.clear_selection();
        }
    }

    // ---- the form ----

    fn start_form(&mut self) -> Task<Message> {
        if !self.viewer().is_some_and(Viewer::has_form) {
            return Task::none();
        }
        let mut found = false;
        let go = self.with_viewer(|v| {
            let (there, task) = v.start_filling();
            found = there;
            task
        });
        if !found {
            return self.tell("nothing on this form can be filled in", Ink::Gold);
        }
        self.mode = Mode::Form;
        go
    }

    /// A field was pressed: what is being written goes into its field first.
    fn press_field(&mut self, page: u32, id: u32) -> Task<Message> {
        let before = match self.prompt {
            Some(Prompt::Field { .. }) => self.submit(),
            _ => Task::none(),
        };
        self.prompt = None;
        self.mode = Mode::Form;
        let go = self.with_viewer(|v| v.go_to_field(page, id));
        let pick = self.pick_field();
        Task::batch([before, go, pick])
    }

    /// Enter on a field: ticks it, or opens what it is filled in with.
    fn pick_field(&mut self) -> Task<Message> {
        let Some((page, field)) = self.viewer().and_then(Viewer::field) else {
            return Task::none();
        };
        let id = field.id;
        let write = |value: &String, secret, lines, longest: Option<u32>| Prompt::Field {
            page,
            id,
            value: Zeroizing::new(value.clone()),
            secret,
            lines,
            longest: longest.map(|n| n as usize),
        };
        let prompt = match &field.kind {
            FieldKind::Check { .. } | FieldKind::Radio { .. } => return self.tick(),
            FieldKind::Text {
                value,
                lines,
                secret,
                longest,
            } => write(value, *secret, *lines, *longest),
            FieldKind::Choice {
                value,
                writable: true,
                ..
            } => write(value, false, false, None),
            FieldKind::Choice { value, options, .. } => Prompt::Pick {
                at: options.iter().position(|o| o == value).unwrap_or(0),
                options: options.clone(),
                many: false,
            },
            FieldKind::List {
                options,
                chosen,
                many,
            } => Prompt::Pick {
                at: chosen.first().map_or(0, |c| *c as usize),
                options: options.clone(),
                many: *many,
            },
            FieldKind::Button | FieldKind::Signature => return Task::none(),
        };
        let types = matches!(prompt, Prompt::Field { .. });
        self.prompt = Some(prompt);
        if types { self.focus_field() } else { Task::none() }
    }

    fn tick(&mut self) -> Task<Message> {
        let on = match self.viewer().and_then(Viewer::field) {
            Some((_, field)) => match field.kind {
                FieldKind::Check { on } => !on,
                FieldKind::Radio { on: false, .. } => true,
                FieldKind::Radio { on: true, .. } | FieldKind::Choice { .. } => {
                    return self.with_viewer(|v| v.step_choice(true));
                }
                _ => return self.pick_field(),
            },
            None => return Task::none(),
        };
        self.with_viewer(|v| v.fill(Fill::On(on)))
    }

    /// Takes the line of the open list. One that takes several stays open.
    fn pick(&mut self) -> Task<Message> {
        let Some(Prompt::Pick { at, many, .. }) = &self.prompt else {
            return Task::none();
        };
        let (at, many) = (*at as u32, *many);
        let mut chosen = vec![at];
        if many {
            if let Some((_, field)) = self.viewer().and_then(Viewer::field)
                && let FieldKind::List { chosen: before, .. } = &field.kind
            {
                chosen = before.clone();
                match chosen.iter().position(|c| *c == at) {
                    Some(i) => {
                        chosen.remove(i);
                    }
                    None => chosen.push(at),
                }
            }
        } else {
            self.prompt = None;
        }
        self.with_viewer(|v| v.fill(Fill::Chosen(chosen)))
    }

    // ---- commands ----

    pub(super) fn run(&mut self, command: Command) -> Task<Message> {
        use Command as C;
        if self.docs.is_empty() {
            return match command {
                C::Close | C::Quit | C::Escape => self.quit(),
                C::Arrow(by) => {
                    self.recent_at = super::rail::moved(self.recent_at, by, 1, self.recent.len());
                    Task::none()
                }
                C::Go { .. } => self.open_recent(),
                _ => Task::none(),
            };
        }
        let count = std::mem::take(&mut self.count);
        match command {
            C::Close => self.close(),
            C::Quit => self.quit(),
            C::Escape => self.escape(),
            C::Help => {
                self.help = true;
                Task::none()
            }
            C::Scroll(lines) => self.with_viewer(|v| v.scroll_by(0., lines * LINE)),
            C::Screen(by) => self.with_viewer(|v| v.scroll_screens(by)),
            C::Pan(by) => self.with_viewer(|v| v.pan_or_turn(by * LINE)),
            C::Turn(by) => self.with_viewer(|v| v.turn(by)),
            C::Goto(to) => self.goto(to, &count),
            C::Back | C::Forward => {
                self.end_links();
                let mut went = false;
                let go = self.with_viewer(|v| {
                    let (there, task) = if command == C::Back {
                        v.go_back()
                    } else {
                        v.go_forward()
                    };
                    went = there;
                    task
                });
                if went {
                    return go;
                }
                let says = if command == C::Back {
                    "nowhere to go back to"
                } else {
                    "nowhere further on"
                };
                self.tell(says, Ink::Subtle)
            }
            C::SetMark | C::JumpMark => {
                self.letter = Some(command == C::SetMark);
                Task::none()
            }
            C::Zoom(by) => self.with_viewer(|v| v.zoom_by(1.25f32.powi(by), None)),
            C::Fit(to) => self.with_look(|look| {
                look.fit = match to {
                    To::Page => Fit::Page,
                    To::Width => Fit::Width,
                    To::Actual => Fit::Zoom(1.),
                }
            }),
            C::Continuous => self.with_look(|look| look.continuous = !look.continuous),
            C::Pairs => self.with_look(|look| look.pairs = !look.pairs),
            C::Rotate(by) => {
                let broken = self.viewer().is_some_and(|v| v.broken(v.page()).is_some());
                if self.doc().is_some_and(|d| d.stale) {
                    return self.read_again();
                }
                if broken {
                    return self.with_viewer(|v| {
                        let page = v.page();
                        v.try_again(page)
                    });
                }
                self.with_look(|look| {
                    for _ in 0..by.rem_euclid(4) {
                        look.rotation = look.rotation.clockwise();
                    }
                })
            }
            C::Dark => self.with_look(|look| look.dark = !look.dark),
            C::Fullscreen => self.full(!self.fullscreen),
            C::Facts => {
                self.facts = !self.facts;
                Task::none()
            }
            C::Rail(tab) => self.toggle_tab(tab),
            C::Find => self.start_find(None),
            C::FindSelection => {
                let parts = self.viewer().and_then(Viewer::selected_parts);
                let words = parts.and_then(|p| Some(p.into_iter().next()?.text));
                self.leave_select();
                self.start_find(words.map(|w| w.split_whitespace().collect::<Vec<_>>().join(" ")))
            }
            C::FindCase | C::FindWord => {
                let o = &mut self.options;
                let which = if command == C::FindCase {
                    &mut o.match_case
                } else {
                    &mut o.whole_words
                };
                *which = !*which;
                let search = self.search();
                Task::batch([search, self.focus_field()])
            }
            C::Next(way) => match self.mode {
                Mode::Note(id) => self.step_note(id, way),
                _ => self.next_hit(way),
            },
            C::Select => self.start_select(),
            C::SelectAll => {
                if let Some(viewer) = self.doc_mut().and_then(|d| d.viewer.as_mut()) {
                    viewer.select_page();
                }
                if self.viewer().is_some_and(|v| v.selection().is_none()) {
                    return self.nothing_to_mark();
                }
                Task::none()
            }
            C::Extend(by) => {
                let anchored = self.anchored;
                self.with_viewer(|v| v.move_caret(by, anchored))
            }
            C::Anchor => {
                self.anchored = !self.anchored;
                if !self.anchored
                    && let Some(viewer) = self.doc_mut().and_then(|d| d.viewer.as_mut())
                    && let Some(caret) = viewer.caret()
                {
                    viewer.select(Selection::between(caret, caret));
                }
                Task::none()
            }
            C::Copy => self.copy(),
            C::Highlight => self.highlight(),
            C::Note => self.write_note(),
            C::Colour(colour) => self.colour(colour),
            C::Remove => self.remove(),
            C::Links => self.start_links(),
            C::Fill => {
                if self.viewer().is_some_and(Viewer::has_form) {
                    return self.start_form();
                }
                // enter opens a note that is on the page
                let page = self.viewer().map(Viewer::shown_pages);
                let note = self.doc().zip(page).and_then(|(d, shown)| {
                    let on = d.notes.iter().find(|n| !n.lost && shown.contains(&n.page));
                    on.map(|n| n.id)
                });
                note.map_or_else(Task::none, |id| self.open_note(id))
            }
            C::Field(way) => self.with_viewer(|v| v.step_field(way > 0)),
            C::Tick => self.tick(),
            C::Pick => self.pick_field(),
            C::Print => self.print(),
            C::Save => self.ask_save(),
            C::Reveal => self.with_path(files::reveal),
            C::OpenWith => self.with_path(files::open_with),
            C::File(way) => {
                let count = self.docs.len() as i32;
                self.show((self.at as i32 + way).rem_euclid(count) as usize)
            }
            C::Arrow(by) => self.rail_arrow(by),
            C::Unfold(open) => self.rail_unfold(open),
            C::Go { stay } => self.rail_go(stay),
        }
    }

    fn with_path(&mut self, does: fn(&std::path::Path) -> Result<(), String>) -> Task<Message> {
        let Some(path) = self.doc().map(|d| d.path.clone()) else {
            return Task::none();
        };
        Task::perform(files::beside(move || does(&path)), Message::Did)
    }

    fn with_look(&mut self, change: impl FnOnce(&mut hecate_lectern::Look)) -> Task<Message> {
        self.with_viewer(|v| {
            let mut look = v.look();
            change(&mut look);
            v.set_look(look)
        })
    }

    fn full(&mut self, on: bool) -> Task<Message> {
        self.fullscreen = on;
        let mode = if on {
            window::Mode::Fullscreen
        } else {
            window::Mode::Windowed
        };
        window::latest().and_then(move |id| window::set_mode(id, mode))
    }

    fn goto(&mut self, to: Goto, count: &str) -> Task<Message> {
        let Some(viewer) = self.viewer() else {
            return Task::none();
        };
        let last = viewer.page_count().saturating_sub(1);
        let page = match to {
            Goto::First => 0,
            Goto::Last => last,
            Goto::Typed if count.is_empty() => last,
            Goto::Typed => match viewer.page_named(count) {
                Some(page) => page,
                None => {
                    let says = format!("there is no page {count}: the last is {}", last + 1);
                    return self.tell(says, Ink::Gold);
                }
            },
        };
        self.with_viewer(|v| v.jump_to_page(page))
    }

    fn copy(&mut self) -> Task<Message> {
        if let Mode::Note(id) = self.mode {
            let quote = self.doc().and_then(|d| Some(d.quote(d.note(id)?)));
            return match quote {
                Some(quote) if !quote.is_empty() => Task::batch([
                    clipboard::write(quote),
                    self.tell("copied what is highlighted", Ink::Foam),
                ]),
                _ => Task::none(),
            };
        }
        let marked = self
            .viewer()
            .is_some_and(|v| v.selection().is_some_and(|s| !s.is_empty()));
        if !marked {
            return self.nothing_marked();
        }
        self.with_viewer(|v| v.copy())
    }

    fn start_links(&mut self) -> Task<Message> {
        self.typed.clear();
        let found = self
            .doc_mut()
            .and_then(|d| d.viewer.as_mut())
            .is_some_and(Viewer::show_hints);
        if !found {
            return self.tell("no links on this page", Ink::Subtle);
        }
        self.mode = Mode::Link;
        Task::none()
    }

    /// One step back out of whatever is going on.
    fn escape(&mut self) -> Task<Message> {
        if matches!(self.prompt, Some(Prompt::Find(_))) {
            self.prompt = None;
            self.end_find();
            return self.keyboard(false);
        }
        match self.mode {
            Mode::Select => self.leave_select(),
            Mode::Link => self.end_links(),
            Mode::Form => {
                self.mode = Mode::Read;
                if let Some(viewer) = self.doc_mut().and_then(|d| d.viewer.as_mut()) {
                    viewer.stop_filling();
                }
            }
            Mode::Rail | Mode::Note(_) => self.mode = Mode::Read,
            Mode::Read if self.fullscreen => return self.full(false),
            Mode::Read if self.is_finding() => self.end_find(),
            Mode::Read => {
                self.facts = false;
                self.leave_select();
            }
        }
        Task::none()
    }

    // ---- the pad ----

    fn pad(&mut self, routed: Routed) -> Task<Message> {
        match routed {
            Routed::On(kind) => {
                self.pad.on = Some(kind);
                self.pad.touched();
                Task::none()
            }
            Routed::Off => {
                self.pad.off();
                if self.mode == Mode::Link {
                    self.end_links();
                }
                Task::none()
            }
            Routed::Stick(x, y) => {
                self.pad.stick(x, y);
                Task::none()
            }
            Routed::View => {
                self.pad.touched();
                self.pad.pane = None;
                self.start_find(None)
            }
            Routed::Cmd(cmd) => {
                self.pad.touched();
                self.pad_cmd(&cmd)
            }
            // nothing here is held down
            Routed::LetGo => Task::none(),
        }
    }

    fn pad_cmd(&mut self, cmd: &Cmd) -> Task<Message> {
        if self.help {
            self.help = false;
            return Task::none();
        }
        if self.is_locked() {
            return match cmd {
                Cmd::A => self.submit(),
                Cmd::B => self.close(),
                _ => self.focus_field(),
            };
        }
        if self.docs.is_empty() {
            return match cmd {
                Cmd::B => self.quit(),
                _ => pad::in_contents(cmd).map_or_else(Task::none, |c| self.run(c)),
            };
        }
        if self.prompt.is_some() {
            let key = |code| Key::named(code);
            let as_key = match cmd {
                Cmd::A if !matches!(self.prompt, Some(Prompt::Address(_) | Prompt::Pick { .. })) => {
                    return self.submit();
                }
                Cmd::A => key(KeyCode::Enter),
                Cmd::B if matches!(self.prompt, Some(Prompt::Find(_))) => return self.escape(),
                Cmd::B => key(KeyCode::Esc),
                Cmd::Move(Dir::Up) => key(KeyCode::Up),
                Cmd::Move(Dir::Down) => key(KeyCode::Down),
                _ => return Task::none(),
            };
            return self.prompt_key(&as_key, true).unwrap_or_else(Task::none);
        }
        match self.pad.pane.clone() {
            Some(Pane::Contents) => self.pad_contents(cmd),
            Some(Pane::Actions(at)) => {
                let count = self.pad_actions().len();
                let acts = self.pad_actions();
                match cmd {
                    Cmd::Move(Dir::Up) => self.pad.pane = Some(Pane::Actions((at + count - 1) % count)),
                    Cmd::Move(Dir::Down) => self.pad.pane = Some(Pane::Actions((at + 1) % count)),
                    Cmd::Move(_) if acts.get(at).is_some_and(|a| a.0.stays()) => return self.pad_act(),
                    Cmd::A => return self.pad_act(),
                    Cmd::B | Cmd::Y => self.pad.pane = None,
                    _ => {}
                }
                Task::none()
            }
            Some(Pane::Digits(digits, at)) => self.pad_digits(cmd, digits, at),
            Some(Pane::Links(at)) => {
                let hints = self.viewer().map_or(&[][..], Viewer::hints);
                let (count, target) = (hints.len().max(1), hints.get(at).map(|h| h.target.clone()));
                match (cmd, target) {
                    (Cmd::Move(Dir::Up | Dir::Left), _) => {
                        self.pad.pane = Some(Pane::Links((at + count - 1) % count));
                    }
                    (Cmd::Move(_), _) => self.pad.pane = Some(Pane::Links((at + 1) % count)),
                    (Cmd::A, Some(target)) => return self.follow(target),
                    _ => self.end_links(),
                }
                Task::none()
            }
            None => self.pad_page(cmd),
        }
    }

    fn pad_page(&mut self, cmd: &Cmd) -> Task<Message> {
        match (self.mode, cmd) {
            (Mode::Form, _) => {
                return pad::in_form(cmd).map_or_else(Task::none, |c| self.run(c));
            }
            (Mode::Note(_), Cmd::B) => return self.escape(),
            (Mode::Note(_), Cmd::A) => return self.write_note(),
            _ => {}
        }
        match cmd {
            Cmd::A => {
                let task = self.start_links();
                if self.mode == Mode::Link {
                    self.pad.pane = Some(Pane::Links(0));
                }
                task
            }
            Cmd::X => {
                self.pad.pane = Some(Pane::Contents);
                self.reveal_row()
            }
            Cmd::Y => {
                self.pad.pane = Some(Pane::Actions(0));
                Task::none()
            }
            _ => pad::on_page(cmd).map_or_else(Task::none, |c| self.run(c)),
        }
    }

    fn pad_contents(&mut self, cmd: &Cmd) -> Task<Message> {
        match cmd {
            Cmd::B | Cmd::X => {
                self.pad.pane = None;
                Task::none()
            }
            Cmd::Y => {
                self.pad.pane = Some(Pane::Actions(0));
                Task::none()
            }
            Cmd::Tab(way) => {
                let found = self.is_finding();
                let Some(doc) = self.doc_mut() else {
                    return Task::none();
                };
                doc.rail.tab = pad::next_tab(doc.rail.tab, *way, found);
                Task::batch([self.want_thumbs(), self.reveal_row()])
            }
            Cmd::A => {
                self.pad.pane = None;
                self.rail_go(false)
            }
            _ => pad::in_contents(cmd).map_or_else(Task::none, |c| self.run(c)),
        }
    }

    fn pad_digits(&mut self, cmd: &Cmd, mut digits: Vec<u8>, at: usize) -> Task<Message> {
        let count = self.viewer().map_or(1, Viewer::page_count);
        let to = match cmd {
            Cmd::Move(Dir::Up) => {
                digits[at] = (digits[at] + 1) % 10;
                at
            }
            Cmd::Move(Dir::Down) => {
                digits[at] = (digits[at] + 9) % 10;
                at
            }
            Cmd::Move(Dir::Left) => at.saturating_sub(1),
            Cmd::Move(Dir::Right) => (at + 1).min(digits.len() - 1),
            Cmd::A => {
                let Some(page) = pad::named(&digits, count) else {
                    return self.tell(format!("the last page is {count}"), Ink::Gold);
                };
                self.pad.pane = None;
                return self.with_viewer(|v| v.jump_to_page(page - 1));
            }
            Cmd::B => {
                self.pad.pane = None;
                return Task::none();
            }
            _ => at,
        };
        self.pad.pane = Some(Pane::Digits(digits, to));
        Task::none()
    }

    /// Does the line of the actions menu the pad is on.
    fn pad_act(&mut self) -> Task<Message> {
        let Some(Pane::Actions(at)) = self.pad.pane else {
            return Task::none();
        };
        let Some((act, _)) = self.pad_actions().into_iter().nth(at) else {
            return Task::none();
        };
        let (page, count, width) = self.viewer().map_or((0, 1, true), |v| {
            (v.page(), v.page_count(), v.look().fit == Fit::Width)
        });
        if !act.stays() {
            self.pad.pane = None;
        }
        match act.command(width) {
            Some(command) => self.run(command),
            None => {
                let digits = pad::digits(page + 1, count);
                let last = digits.len() - 1;
                self.pad.pane = Some(Pane::Digits(digits, last));
                Task::none()
            }
        }
    }

    /// The actions menu: what it can do now, and what is said beside it.
    pub(super) fn pad_actions(&self) -> Vec<(pad::Act, String)> {
        use pad::Act;
        let Some(viewer) = self.viewer() else {
            return vec![];
        };
        let look = viewer.look();
        let on = |on: bool| if on { "on" } else { "off" }.to_owned();
        let mut all = vec![
            (
                Act::Page,
                format!("{} of {}", viewer.page() + 1, viewer.page_count()),
            ),
            (Act::Find, "opens the keyboard".into()),
            (Act::Pairs, on(look.pairs)),
            (
                Act::Fit,
                match look.fit {
                    Fit::Width => "width".into(),
                    Fit::Page => "page".into(),
                    Fit::Zoom(_) => format!("{:.0}%", viewer.zoom() * 100.),
                },
            ),
            (Act::Dark, on(look.dark)),
            (Act::Turn, String::new()),
        ];
        if viewer.has_form() {
            all.push((Act::Fill, String::new()));
        }
        all.push((Act::Save, "opens the keyboard".into()));
        all.push((Act::Print, "asks first".into()));
        if self.docs.len() > 1 {
            all.push((Act::Next, String::new()));
        }
        all.push((Act::Facts, String::new()));
        all
    }

    /// The caller's document in front, for tests and the view.
    pub(super) fn front(&self) -> Option<(&Doc, &Viewer)> {
        let doc = self.doc()?;
        Some((doc, doc.open()?))
    }
}

fn look(path: &std::path::Path) -> Result<(watch::Stamp, String), String> {
    let stamp = watch::stamp(path).map_err(|e| e.to_string())?;
    let (fingerprint, _) = super::state::fingerprint(path).map_err(|e| e.to_string())?;
    Ok((stamp, fingerprint))
}

/// The list's cursor goes to the match the page is on.
fn follow_hit(doc: &mut Doc) {
    if let Some(find) = doc.viewer.as_ref().and_then(Viewer::find)
        && let Some(row) = find.at().and_then(|hit| find.row_of(hit))
    {
        doc.rail.found = row;
    }
}
