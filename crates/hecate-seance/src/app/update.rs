//! What messages and keys do.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use haiiro_iced::iced::keyboard::key::Named;
use haiiro_iced::iced::keyboard::{Key, Modifiers};
use haiiro_iced::iced::{self, Point, Rectangle, Task, window};
use haiiro_iced::{Ink, access};
use hecate_keys::{Key as Chord, Outcome};
use hecate_seance::widget::{self, Action, Event, Input, KeyPress, Size, Zoom};

use super::close::What;
use super::keys::Command;
use super::single::{Client, Request, var};
use super::{
    App, Ask, LOOK, Message, Open, Over, SIZE_SHOWN, STATUS, Win, after, cli, hand, keys, settings, view,
};
use crate::config::{Bell, TabLine};
use crate::tabs::{Body, Mark, Start, Tab};

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.does(message);
        Task::batch([task, self.settle()])
    }

    fn does(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Asked(asked) => {
                let client = asked.1.lock().ok().and_then(|mut c| c.take());
                self.asked(&asked.0, client)
            }
            Message::Window(id, event) => self.window(id, event),
            Message::Key(id, key) => self.key(id, key),
            Message::Scale(id, scale) => {
                if let Some(win) = self.windows.get_mut(&id) {
                    win.scale = scale;
                }
                Task::none()
            }
            Message::Term(tab, event) => self.term(tab, event),
            Message::Hand(tab, message) => self.handed(tab, message),
            Message::Show(id, tab) => {
                let at = self
                    .windows
                    .get(&id)
                    .and_then(|w| w.tabs.iter().position(|t| t.id == tab));
                at.map_or_else(Task::none, |at| self.show(id, at))
            }
            Message::CloseTab(tab) => self.close_tab(tab),
            // a click, which can have been on its way to something else, too
            Message::Over(tab, over) => {
                let ready = |w: &Win| w.over.is_some_and(|(t, _)| t == tab) && w.arm.ready();
                let ready = self.find(tab).is_some_and(|(id, _)| ready(&self.windows[&id]));
                if ready { self.over(tab, over) } else { Task::none() }
            }
            Message::OverSeen(id, ticket) => {
                self.over_seen(id, ticket);
                Task::none()
            }
            Message::KeysGone(ticket) => {
                self.pad.gone(ticket);
                Task::none()
            }
            Message::Look(tab) => {
                if let Some((window, _)) = self.find(tab) {
                    if let Some(tab) = self.tab_mut(tab) {
                        tab.look();
                    }
                    self.recheck(window);
                }
                Task::none()
            }
            Message::Sized(id, ticket) => {
                if let Some(win) = self.windows.get_mut(&id)
                    && win.sized == Some(ticket)
                {
                    win.sized = None;
                }
                Task::none()
            }
            Message::NoticeGone(id) => {
                if let Some(win) = self.windows.get_mut(&id) {
                    win.notice = None;
                }
                Task::none()
            }
            Message::Changed => self.changed(),
            Message::Access(access) => {
                access::set(access);
                Task::none()
            }
            Message::Idle if self.windows.is_empty() => self.finish(),
            Message::Pad(routed) => self.routed(routed),
            Message::PadTick => self.pad_tick(),
            Message::PadAct(at) => self.pad_act(at),
            Message::Toasted(tab) => self.show_tab(tab),
            Message::Raised(window, mark) => {
                if let Some(win) = self.windows.get_mut(&window)
                    && win.raising == Some(mark)
                {
                    win.raising = None;
                }
                Task::none()
            }
            Message::Closing(id, msg) => self.closing(id, msg),
            Message::Idle => Task::none(),
        }
    }

    // ---- windows ----

    /// Another start of Seance, or this one's own.
    fn asked(&mut self, request: &Request, client: Option<Client>) -> Task<Message> {
        // It was read there already, so this only fails when the two aren't the same.
        let Ok(Ask::Open(open)) = cli::parse(&request.args, &request.cwd) else {
            return Task::none();
        };
        if let Some(client) = &client {
            client.opened();
        }
        let env = Arc::new(request.env.clone());
        self.open(open, env, client.map(Arc::new))
    }

    fn open(&mut self, open: Open, env: crate::tabs::Env, client: Option<Arc<Client>>) -> Task<Message> {
        let (id, opened) = window::open(settings(open.class.as_deref()));
        let start = Start {
            command: open.command,
            folder: Some(open.folder),
            env,
            hold: open.hold,
        };
        let tab = Tab::new(self.id(), start, client);
        self.windows.insert(
            id,
            Win {
                tabs: vec![tab],
                at: 0,
                title: open.title.map(|t| widget::plain(&t, 200)),
                size: super::FIRST,
                zoom: self.config.zoom,
                scale: 1.,
                focused: false,
                ready: false,
                help: false,
                sized: None,
                pending: vec![],
                ours: vec![],
                notice: None,
                raising: None,
                closing: None,
                arm: hand::Arm::default(),
                over: None,
            },
        );
        let scale = window::scale_factor(id).map(move |scale| Message::Scale(id, scale));
        opened.discard().chain(scale)
    }

    fn window(&mut self, id: window::Id, event: window::Event) -> Task<Message> {
        let ticket = self.id();
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        match event {
            window::Event::Opened { size, .. } => {
                win.size = size;
                win.ready = true;
                self.start_waiting(id)
            }
            window::Event::Resized(size) => {
                let before = std::mem::replace(&mut win.size, size);
                if before != size
                    && let Some((_, hand)) = win.tab_mut().and_then(Tab::open)
                {
                    hand.resized();
                }
                if before != size && win.closing.is_some() {
                    self.rearm(id);
                }
                let Some(win) = self.windows.get_mut(&id) else {
                    return Task::none();
                };
                // the first sizes are the window finding its place, not the user changing it
                let settled = win.tab().and_then(Tab::term).is_some_and(|t| t.frame().seq > 0);
                if before == size || !settled {
                    return Task::none();
                }
                win.sized = Some(ticket);
                after(SIZE_SHOWN, Message::Sized(id, ticket))
            }
            window::Event::Rescaled(scale) => {
                win.scale = scale;
                Task::none()
            }
            window::Event::Focused => {
                win.focused = true;
                self.front = Some(id);
                self.seen(id)
            }
            window::Event::Unfocused => {
                win.focused = false;
                let front = self.front == Some(id);
                // the releases of what is held go to another window
                win.ours.clear();
                win.pending.clear();
                win.arm.left_window();
                for tab in &mut win.tabs {
                    if let Some((_, hand)) = tab.open() {
                        hand.left_window();
                    }
                }
                if front {
                    self.put_keys_away();
                    // another window of this process says nothing of the pad's: a yes was for this one
                    self.pad.let_go();
                }
                Task::none()
            }
            window::Event::CloseRequested => self.close_asked(id),
            window::Event::Closed => self.gone(id),
            _ => Task::none(),
        }
    }

    /// The room of the grid, from the size of the window.
    fn grid(&self, win: &Win) -> Size {
        let chrome = view::chrome(self, win);
        let area = Rectangle::new(Point::ORIGIN, win.size).size();
        Size::fits(
            iced::Size::new(
                area.width - 2. * view::EDGE,
                area.height - 2. * view::EDGE - chrome,
            ),
            win.zoom,
        )
    }

    /// Starts what waits for the window to be there.
    fn start_waiting(&mut self, id: window::Id) -> Task<Message> {
        let Some(win) = self.windows.get(&id).filter(|w| w.ready) else {
            return Task::none();
        };
        let waiting = win.tabs.iter().filter(|t| matches!(t.body, Body::Waiting));
        let waiting: Vec<u64> = waiting.map(|t| t.id).collect();
        Task::batch(waiting.into_iter().map(|tab| self.start(tab)))
    }

    fn start(&mut self, id: u64) -> Task<Message> {
        let Some((window, at)) = self.find(id) else {
            return Task::none();
        };
        let size = self.grid(&self.windows[&window]);
        let config = self.config.clone();
        let Some(tab) = self.windows.get_mut(&window).and_then(|w| w.tabs.get_mut(at)) else {
            return Task::none();
        };
        match tab.run(&config, size) {
            Some(events) => {
                tab.looking = true;
                Task::batch([
                    Task::run(events, move |event| Message::Term(id, event)),
                    after(LOOK, Message::Look(id)),
                ])
            }
            None => Task::none(),
        }
    }

    pub(super) fn close_window(&mut self, id: window::Id) -> Task<Message> {
        self.gone(id).chain(window::close(id))
    }

    /// A window is closed: its programs are told that their terminal is gone.
    fn gone(&mut self, id: window::Id) -> Task<Message> {
        let Some(win) = self.windows.remove(&id) else {
            return Task::none();
        };
        for tab in win.tabs {
            STATUS.store(tab.result(), Ordering::Relaxed);
            tab.close();
        }
        if self.front == Some(id) {
            self.front = None;
            self.put_keys_away();
        }
        if self.windows.is_empty() {
            return self.finish();
        }
        Task::none()
    }

    /// The last window is closed. Whoever asks for one from now on gets another process.
    fn finish(&mut self) -> Task<Message> {
        if let Some(place) = self.place.take() {
            super::single::remove(&place);
        }
        iced::exit()
    }

    // ---- tabs ----

    /// Shows a tab, which counts as looking at it.
    pub(super) fn show(&mut self, id: window::Id, at: usize) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        win.at = at.min(win.tabs.len().saturating_sub(1));
        win.pending.clear();
        win.help = false;
        // a tab's question only stands in its own tab
        let front = win.tabs.get(win.at).map(|t| What::Tab(t.id));
        let other = win
            .closing
            .as_ref()
            .is_some_and(|c| c.what != What::Window && Some(c.what) != front);
        if other {
            self.unask(id);
        }
        self.seen(id)
    }

    fn seen(&mut self, id: window::Id) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id).filter(|w| w.focused) else {
            return Task::none();
        };
        let Some(tab) = win.tab_mut() else {
            return Task::none();
        };
        tab.mark = None;
        if !tab.is_live() || std::mem::replace(&mut tab.looking, true) {
            return Task::none();
        }
        after(LOOK, Message::Look(tab.id))
    }

    /// A tab beside the one in front.
    pub(super) fn add(
        &mut self,
        id: window::Id,
        command: Vec<std::ffi::OsString>,
        folder: Option<PathBuf>,
    ) -> Task<Message> {
        let tab = self.id();
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        let env = win.tab().map(|t| t.start.env.clone()).unwrap_or_default();
        let start = Start {
            command,
            folder,
            env,
            hold: false,
        };
        let at = (win.at + 1).min(win.tabs.len());
        win.tabs.insert(at, Tab::new(tab, start, None));
        let shown = self.show(id, at);
        Task::batch([shown, self.start_waiting(id)])
    }

    /// Where a new tab begins.
    fn new_folder(&self, id: window::Id) -> Option<PathBuf> {
        let same = self.config.same_folder;
        let tab = self.windows.get(&id)?.tab().filter(|_| same);
        tab.and_then(Tab::folder).or_else(|| Some(self.dirs.home.clone()))
    }

    /// Takes a tab away, whatever runs in it.
    pub(super) fn drop_tab(&mut self, tab: u64) -> Task<Message> {
        let Some((id, at)) = self.find(tab) else {
            return Task::none();
        };
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        if win.tabs.len() == 1 {
            return self.close_window(id);
        }
        win.tabs.remove(at).close();
        if win.at > at || win.at == win.tabs.len() {
            win.at -= 1;
        }
        // its question goes with it
        if win.closing.as_ref().is_some_and(|c| c.what == What::Tab(tab)) {
            self.unask(id);
        }
        self.recheck(id);
        self.seen(id)
    }

    pub(super) fn over(&mut self, id: u64, over: Over) -> Task<Message> {
        if let Some((window, _)) = self.find(id)
            && let Some(win) = self.windows.get_mut(&window)
        {
            // a program that ends at once waits for itself again
            win.over = None;
        }
        match over {
            Over::Close => return self.close_tab(id),
            Over::Again => {}
            Over::Shell => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.start.command.clear();
                }
            }
        }
        // a program that runs is never started over
        match self.tab_mut(id) {
            Some(tab) if !tab.is_live() => self.start(id),
            _ => Task::none(),
        }
    }

    // ---- what a program says ----

    fn term(&mut self, id: u64, event: Event) -> Task<Message> {
        let sees = self.sees(id);
        let bell = self.config.bell;
        let Some((window, _)) = self.find(id) else {
            return Task::none();
        };
        let focused = self.windows[&window].focused;
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let mut tasks = vec![];
        if !(matches!(event, Event::Bell) && bell == Bell::Nothing) {
            tab.hear(&event, sees);
        }
        self.notify(id, &event);
        self.recheck(window);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        if matches!(event, Event::Bell) && bell == Bell::Sound {
            super::bell::ring();
        }
        if let Some((term, hand)) = tab.open() {
            tasks.push(hand.event(term, &event, sees).map(move |m| Message::Hand(id, m)));
            if hand.asks() && !sees {
                tab.mark = Some(Mark::Bell);
            }
        }
        match event {
            Event::Bell if bell != Bell::Nothing && !focused => {
                // the window counts as wanting you in the bar's window list
                let how = Some(window::UserAttention::Informational);
                tasks.push(window::request_user_attention(window, how));
            }
            Event::Exit(_) => {
                let (command, hold) = (tab.is_command(), tab.start.hold);
                if tab.ended.is_some_and(|e| e.closes(command, hold)) {
                    tasks.push(self.drop_tab(id));
                    return Task::batch(tasks);
                }
            }
            // which program is in front can only have changed when something happened
            Event::Frame | Event::Title(_) | Event::Command(_) if tab.is_live() && !tab.looking => {
                tab.looking = true;
                tasks.push(after(LOOK, Message::Look(id)));
            }
            _ => {}
        }
        Task::batch(tasks)
    }

    fn handed(&mut self, id: u64, message: hand::Message) -> Task<Message> {
        let Some((window, _)) = self.find(id) else {
            return Task::none();
        };
        match message {
            // a key is looked at here first: it may be one of the app's
            hand::Message::Input(Input::Key(key)) => return self.key(window, key),
            // nothing typed reaches a program from behind a question
            hand::Message::Input(Input::Text(_)) if self.asks_close(window) => return Task::none(),
            hand::Message::Host(hand::Host::Edit { path, line, column }) => {
                return self.edit(window, &path, line, column);
            }
            _ => {}
        }
        let Some((term, hand)) = self.tab_mut(id).and_then(Tab::open) else {
            return Task::none();
        };
        hand.update(term, message).map(move |m| Message::Hand(id, m))
    }

    /// Something for the terminal in front.
    pub(super) fn input(&mut self, id: window::Id, input: Input) -> Task<Message> {
        let Some(tab) = self.windows.get_mut(&id).and_then(Win::tab_mut) else {
            return Task::none();
        };
        let tab_id = tab.id;
        let Some((term, hand)) = tab.open() else {
            return Task::none();
        };
        hand.input(term, input).map(move |m| Message::Hand(tab_id, m))
    }

    fn hand(&mut self, id: window::Id, command: hand::Command) -> Task<Message> {
        let Some(tab) = self.windows.get_mut(&id).and_then(Win::tab_mut) else {
            return Task::none();
        };
        let tab_id = tab.id;
        let Some((term, hand)) = tab.open() else {
            return Task::none();
        };
        hand.run(term, command).map(move |m| Message::Hand(tab_id, m))
    }

    // ---- the settings ----

    fn changed(&mut self) -> Task<Message> {
        let before = self.config.clone();
        let wrong = self.read_settings();
        let config = &self.config;
        for win in self.windows.values_mut() {
            // a window whose text was made larger by hand keeps it
            if win.zoom == before.zoom {
                win.zoom = config.zoom;
            }
            for tab in &mut win.tabs {
                let Some((term, hand)) = tab.open() else {
                    continue;
                };
                hand.set(config.hand());
                hand.set_suggestions(config.suggestions);
                let (cursor, limits) = (config.cursor, config.limits());
                term.with(move |core| {
                    if let Err(e) = core.set_cursor(cursor).and_then(|()| core.set_limits(limits)) {
                        tracing::warn!("a terminal didn't take the new settings: {e}");
                    }
                });
            }
        }
        match (wrong.first(), self.front) {
            (Some(wrong), Some(front)) => self.tell(front, wrong, Ink::Gold),
            _ => Task::none(),
        }
    }

    /// Says something at the foot for a while.
    pub(super) fn tell(&mut self, id: window::Id, words: &str, ink: Ink) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        win.notice = Some((widget::plain(words, 300), ink));
        after(std::time::Duration::from_secs(5), Message::NoticeGone(id))
    }

    // ---- keys ----

    /// Every key comes here before the program gets it.
    pub(super) fn key(&mut self, id: window::Id, key: KeyPress) -> Task<Message> {
        // no key meets something that came into sight unnoticed
        let settled = self.settle();
        Task::batch([settled, self.pressed(id, key)])
    }

    fn pressed(&mut self, id: window::Id, key: KeyPress) -> Task<Message> {
        let keymap = &self.keymap;
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        if key.action == Action::Release {
            win.arm.release(&key.physical);
            if let Some(at) = win.ours.iter().position(|k| *k == key.physical) {
                win.ours.swap_remove(at);
                // it sees every key, so that one that is held never counts as pressed anew
                if let Some((_, hand)) = win.tab_mut().and_then(Tab::open) {
                    hand.takes(&key);
                }
                return Task::none();
            }
            return self.input(id, Input::Key(key));
        }
        let fresh = win.arm.press(&key.physical, key.action == Action::Repeat);
        let first = fresh && key.action == Action::Press;
        if first {
            // its release never came
            win.ours.retain(|k| *k != key.physical);
        }
        if win.closing.is_some() {
            return self.close_key(id, key, fresh);
        }
        let plain = !key.is_modifier();
        // The sheet has the keys: the one that opened it, or esc, closes it, and a command it shows runs.
        if win.help {
            if !plain || !first {
                return Task::none();
            }
            win.mine(key.physical);
            win.help = false;
            return match keys::at_prompt(keymap, &key) {
                Some(Command::Help) | None => Task::none(),
                Some(command) => self.run(id, command),
            };
        }
        let Some(tab) = win.tab() else {
            return Task::none();
        };
        let tab_id = tab.id;
        if let Body::Failed(_) = tab.body {
            let over = over_key(&key).filter(|_| first);
            if let Some(over) = over.filter(|o| *o != Over::Again) {
                win.mine(key.physical);
                return if win.over_counts() {
                    self.over(tab_id, over)
                } else {
                    Task::none()
                };
            }
            if plain {
                win.arm.again();
            }
        }
        let Some(tab) = win.tab_mut() else {
            return Task::none();
        };
        // What the terminal's side has open comes first: a question, a menu, a field.
        if let Some((_, hand)) = tab.open()
            && hand.takes(&key)
        {
            return self.input(id, Input::Key(key));
        }
        let ended = tab.ended.is_some();
        let section = tab.hand().and_then(hand::Hand::section);
        if let Some(command) = keys::at_prompt(keymap, &key).filter(|_| plain) {
            win.mine(key.physical);
            win.pending.clear();
            if !first && !command.repeats() {
                return Task::none();
            }
            return self.run(id, command);
        }
        if let Some(section) = section.filter(|_| plain) {
            return self.chord(id, section, key);
        }
        if ended {
            // every key that goes down is typing, also one that means nothing here
            return match over_key(&key).filter(|o| first && *o != Over::Shell) {
                Some(over) => {
                    win.mine(key.physical);
                    if win.over_counts() {
                        self.over(tab_id, over)
                    } else {
                        Task::none()
                    }
                }
                None => {
                    if plain {
                        win.arm.again();
                    }
                    Task::none()
                }
            };
        }
        self.input(id, Input::Key(key))
    }

    /// A key in one of the terminal's modes, which may be a part of a chord.
    fn chord(&mut self, id: window::Id, section: &str, key: KeyPress) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        let repeat = key.action == Action::Repeat;
        win.pending.push(key.clone());
        let chords: Option<Vec<Chord>> = win.pending.iter().map(keys::plain).collect();
        let outcome = chords.map(|chords| match self.keymap.step(section, &chords) {
            Outcome::Run(chord) => Some(chord.run.iter().filter_map(|a| Command::parse(a).ok()).collect()),
            Outcome::Pending(_) => Some(vec![]),
            Outcome::None => None,
        });
        match outcome.flatten() {
            Some(commands) if commands.is_empty() => {
                win.mine(key.physical);
                Task::none()
            }
            Some(commands) => {
                win.mine(key.physical);
                win.pending.clear();
                let commands: Vec<Command> = commands;
                let commands = commands.into_iter().filter(|c| !repeat || c.repeats());
                Task::batch(commands.map(|command| self.run(id, command)))
            }
            None => {
                let keys = std::mem::take(&mut win.pending);
                Task::batch(keys.into_iter().map(|key| self.input(id, Input::Key(key))))
            }
        }
    }

    pub(super) fn run(&mut self, id: window::Id, command: Command) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        let count = win.tabs.len();
        match command {
            Command::Hand(command) => self.hand(id, command),
            Command::TabNew => {
                let folder = self.new_folder(id);
                self.add(id, vec![], folder)
            }
            Command::WindowNew => {
                let env = win.tab().map(|t| t.start.env.clone()).unwrap_or_default();
                let open = Open {
                    folder: self.new_folder(id).unwrap_or_else(|| self.dirs.home.clone()),
                    ..Open::default()
                };
                self.open(open, env, None)
            }
            Command::Close => match win.tab().map(|t| t.id) {
                Some(tab) => self.close_tab(tab),
                None => Task::none(),
            },
            Command::Tab(way) => {
                let at = (win.at as i64 + i64::from(way)).rem_euclid(count.max(1) as i64);
                self.show(id, at as usize)
            }
            Command::TabAt(n) if n <= count => self.show(id, n - 1),
            Command::TabAt(_) => Task::none(),
            Command::TabMove(way) => {
                let to = win.at.saturating_add_signed(way as isize).min(count - 1);
                let tab = win.tabs.remove(win.at);
                win.tabs.insert(to, tab);
                win.at = to;
                Task::none()
            }
            Command::Size(way) => {
                win.zoom = match way {
                    0 => self.config.zoom,
                    1.. => win.zoom.larger(),
                    _ => win.zoom.smaller(),
                };
                Task::none()
            }
            Command::Help => {
                win.help = !win.help;
                Task::none()
            }
        }
    }

    /// A file in the user's editor, in a tab of its own.
    pub(super) fn edit(
        &mut self,
        id: window::Id,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Task<Message> {
        let env = self
            .windows
            .get(&id)
            .and_then(Win::tab)
            .map(|t| t.start.env.clone());
        let env = env.unwrap_or_default();
        let folder = path.parent().map(Path::to_owned);
        self.add(id, editor(&env, path, line, column), folder)
    }

    /// Whether a window has a tab line.
    pub fn has_tab_line(&self, win: &Win) -> bool {
        match self.config.tab_line {
            TabLine::Two => win.tabs.len() > 1,
            TabLine::Always => true,
            TabLine::Never => false,
        }
    }
}

/// What a key means to a tab that is over.
fn over_key(key: &KeyPress) -> Option<Over> {
    if !(key.mods - Modifiers::SHIFT).is_empty() {
        return None;
    }
    match key.key.as_ref() {
        Key::Named(Named::Enter | Named::Escape) => Some(Over::Close),
        Key::Character("r") => Some(Over::Again),
        Key::Character("s") => Some(Over::Shell),
        _ => None,
    }
}

/// The user's editor on a file, at a line where it is known how to say one.
fn editor(
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Vec<std::ffi::OsString> {
    let set = ["VISUAL", "EDITOR"].iter().find_map(|name| {
        let words: Vec<String> = var(env, name)?
            .to_str()?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        (!words.is_empty()).then_some(words)
    });
    let mut words = set.unwrap_or_else(|| vec!["nvim".into()]);
    let program = words[0].rsplit('/').next().unwrap_or_default().to_owned();
    // a path that starts with a dash is no option
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        Path::new("./").join(path)
    };
    let mut last = path.into_os_string();
    if let Some(line) = line {
        match program.as_str() {
            "vi" | "vim" | "nvim" => match column {
                Some(column) => words.push(format!("+call cursor({line},{column})")),
                None => words.push(format!("+{line}")),
            },
            "nano" | "emacs" | "kak" | "micro" | "less" => words.push(format!("+{line}")),
            "hx" | "helix" | "hecate-scribe" => last.push(format!(":{line}:{}", column.unwrap_or(1))),
            _ => {}
        }
    }
    words.into_iter().map(Into::into).chain([last]).collect()
}

/// The next size of the text and back to the first: by gamepad there are two triggers, and a menu.
pub(super) fn next_zoom(zoom: Zoom) -> Zoom {
    if zoom == Zoom::Three {
        Zoom::One
    } else {
        zoom.larger()
    }
}

#[cfg(test)]
pub mod editors {
    use super::*;

    #[test]
    fn an_editor_gets_the_line_its_own_way() {
        let of = |editor_: &str, path: &str, line, column| -> Vec<String> {
            let env = [("EDITOR".into(), editor_.into())];
            let words = editor(&env, Path::new(path), line, column);
            words.into_iter().map(|w| w.into_string().unwrap()).collect()
        };
        assert_eq!(
            of("nvim", "/a b.rs", Some(7), Some(3)),
            ["nvim", "+call cursor(7,3)", "/a b.rs"]
        );
        assert_eq!(
            of("/bin/hx --vsplit", "/a", Some(7), None),
            ["/bin/hx", "--vsplit", "/a:7:1"]
        );
        assert_eq!(of("ed", "/a", Some(7), None), ["ed", "/a"]);
        assert_eq!(of("", "-rf", None, None), ["nvim", "./-rf"]);
    }
}
