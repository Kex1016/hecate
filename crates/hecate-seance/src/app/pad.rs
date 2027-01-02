//! Seance by gamepad (the SeancePad boards): the grid is the screen, with text at 32. The buttons a
//! program can use are the program's: the d-pad is the arrow keys, A is enter and B is esc. X opens the
//! shell's keyboard with the layer a terminal needs, and the rest is a menu on Y.

use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::key::{Named, NativeCode, Physical};
use haiiro_iced::iced::keyboard::{Key, Location, Modifiers};
use haiiro_iced::iced::widget::{Row, column, container, opaque, pin, row, space, stack};
use haiiro_iced::iced::{Alignment, Border, Length, Task, padding, window};
use haiiro_iced::pad::route::Routed;
use haiiro_iced::pad::{Actions, Cmd, Dir, Kind, Look, hints, item, keyboard};
use haiiro_iced::{Ink, Role, card, pixel_art, text, veil};
use hecate_keys::Action as Named_;
use hecate_seance::suggest;
use hecate_seance::widget::{Action, Input, KeyPress, Mouse, MouseAct, Spot, Zoom};

use super::close::Msg;
use super::keys::Command;
use super::sight::Held;
use super::update::next_zoom;
use super::view::{EDGE, El, bottom, failed, tint};
use super::{App, Message, Over, Win, hand};
use crate::tabs::{Body, Tab};

/// The hints hide after this long without a button.
const HINTS: Duration = Duration::from_secs(3);
/// How long A is held for a yes.
const HOLD: Duration = Duration::from_millis(500);
/// How often a hold grows.
const TICK: Duration = Duration::from_millis(50);
/// A shell that doesn't say when A is let go: A again is the yes, not sooner and not later than this.
const AGAIN: std::ops::Range<Duration> = Duration::from_millis(300)..Duration::from_secs(4);
/// The room of the hints at the bottom.
const STRIP: f32 = 73.;
/// The room the shell's keyboard takes at the bottom of the screen: the keys, the panel's padding, and
/// the gap below it.
const KEYS: f32 = keyboard::HEIGHT + 2. * 16. + 24.;
/// Pixels of the right stick for a row.
const ROW: f32 = 32.;

/// A is down on a question. It counts its own ticks and not the clock: a window that stood still knows
/// nothing of what the hand did meanwhile.
#[derive(Debug, Clone, Copy)]
struct Hold {
    /// What the yes is for.
    of: Held,
    since: Instant,
    tick: Instant,
    grown: Duration,
}

pub struct PadState {
    /// The gamepad is in use, and these are its glyphs.
    pub on: Option<Kind>,
    pub zoom: Zoom,
    /// The entry of the menu that has the focus.
    pub menu: Option<usize>,
    /// The tab the menu came up over.
    pub(super) over: u64,
    /// The menu's rows as they were then: what runs can change under it, and a press does
    /// what was on the screen.
    listed: Vec<Entry>,
    /// Since when the hints are shown.
    hints: Option<Instant>,
    hold: Option<Hold>,
    /// The shell says when A is let go.
    lets_go: bool,
    /// The shell's keyboard is up, as far as is known: it doesn't say when it is put away.
    pub(super) keys: bool,
    /// It was asked to go. The number is to hear when it has, and `true` once that is asked for.
    leaving: Option<(u64, bool)>,
    /// What the right stick moved and no row came of yet.
    rest: f32,
}

impl Default for PadState {
    fn default() -> Self {
        PadState {
            on: None,
            zoom: Zoom::Two,
            menu: None,
            over: 0,
            listed: vec![],
            hints: None,
            hold: None,
            lets_go: false,
            keys: false,
            leaving: None,
            rest: 0.,
        }
    }
}

impl PadState {
    pub fn ticking(&self) -> Option<Duration> {
        if self.hold.is_some() {
            return Some(TICK);
        }
        self.hints.map(|_| Duration::from_millis(250))
    }

    /// A went down where a yes is held for. Gives whether this was the yes already.
    pub fn press(&mut self, of: Held) -> bool {
        let now = Instant::now();
        let again = |h: &Hold| !self.lets_go && h.of == of && AGAIN.contains(&now.duration_since(h.since));
        if self.hold.as_ref().is_some_and(again) {
            self.hold = None;
            return true;
        }
        self.hold = Some(Hold {
            of,
            since: now,
            tick: now,
            grown: Duration::ZERO,
        });
        false
    }

    pub fn let_go(&mut self) {
        self.hold = None;
    }

    /// What a yes would be for now. A hold for anything else ends.
    pub(super) fn only(&mut self, of: Option<Held>) {
        self.hold.take_if(|h| Some(h.of) != of);
    }

    /// Something of Seance's or the shell's lies over the terminal.
    pub(super) fn covers(&self) -> bool {
        self.menu.is_some() || self.leaving.is_some()
    }

    /// The keyboard was asked to go, and nobody waits for that yet.
    pub(super) fn leaving(&mut self) -> Option<u64> {
        let (ticket, asked) = self.leaving.as_mut()?;
        (!std::mem::replace(asked, true)).then_some(*ticket)
    }

    pub(super) fn gone(&mut self, ticket: u64) {
        self.leaving.take_if(|(n, _)| *n == ticket);
    }

    /// Time went by, up to `now`. Gives whether A was held for long enough.
    pub fn grow(&mut self, now: Instant) -> bool {
        let Some(hold) = &mut self.hold else {
            return false;
        };
        let took = now.saturating_duration_since(hold.tick);
        hold.tick = now;
        if !self.lets_go {
            if now.saturating_duration_since(hold.since) > AGAIN.end {
                self.hold = None;
            }
            return false;
        }
        // after a stall what came meanwhile is heard first: A may have been let go
        if took < 3 * TICK {
            hold.grown += took.min(TICK);
        }
        hold.grown >= HOLD
    }

    /// How much of the hold is done, 0 to 1.
    pub fn held(&self) -> f32 {
        let grown = self.hold.map_or(Duration::ZERO, |h| h.grown);
        (grown.as_secs_f32() / HOLD.as_secs_f32()).min(1.)
    }
}

/// An entry of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Stop,
    Paste,
    Output,
    Find,
    Links,
    Size,
    New,
    Close,
}

impl Entry {
    fn words(self) -> &'static str {
        match self {
            Entry::Stop => "stop it",
            Entry::Paste => "paste",
            Entry::Output => "copy the last command's output",
            Entry::Find => "find",
            Entry::Links => "links",
            Entry::Size => "text size",
            Entry::New => "new tab",
            Entry::Close => "close this tab",
        }
    }
}

/// A key that no keyboard pressed.
fn made(key: Key, mods: Modifiers) -> [KeyPress; 2] {
    let down = KeyPress {
        action: Action::Press,
        modified: key.clone(),
        key,
        mods,
        physical: Physical::Unidentified(NativeCode::Unidentified),
        location: Location::Standard,
        text: None,
    };
    let up = KeyPress {
        action: Action::Release,
        ..down.clone()
    };
    [down, up]
}

impl App {
    /// The size of the text in a window now.
    pub fn zoom_of(&self, id: window::Id, win: &Win) -> Zoom {
        if self.pad.on.is_some() && self.front == Some(id) {
            self.pad.zoom
        } else {
            win.zoom
        }
    }

    pub fn routed(&mut self, routed: Routed) -> Task<Message> {
        match routed {
            Routed::On(kind) => {
                let was = self.pad.on.replace(kind);
                self.pad.hints = Some(Instant::now());
                // the question moves between the foot and a window of its own
                if was.is_none()
                    && let Some(id) = self.front
                {
                    self.rearm(id);
                }
            }
            Routed::Off => {
                self.put_keys_away();
                self.pad = PadState {
                    zoom: self.pad.zoom,
                    lets_go: self.pad.lets_go,
                    leaving: self.pad.leaving,
                    ..PadState::default()
                };
                if let Some(id) = self.front {
                    self.rearm(id);
                }
            }
            Routed::Cmd(cmd) => {
                let Some(id) = self.front.filter(|_| self.pad.on.is_some()) else {
                    return Task::none();
                };
                self.pad.hints = Some(Instant::now());
                // the shell keeps the pad while its keyboard is up
                self.pad.keys = false;
                return self.pad_command(id, cmd);
            }
            Routed::LetGo => {
                self.pad.lets_go = true;
                self.pad.let_go();
            }
            Routed::Stick(..) | Routed::View => {}
        }
        Task::none()
    }

    pub fn pad_tick(&mut self) -> Task<Message> {
        if self.pad.hints.is_some_and(|at| at.elapsed() > HINTS) {
            self.pad.hints = None;
        }
        match self.front {
            Some(id) if self.pad.grow(Instant::now()) => {
                self.pad.let_go();
                self.answer(id, hand::Answered::Yes)
            }
            _ => Task::none(),
        }
    }

    fn asks(&self, id: window::Id) -> bool {
        let tab = self.windows.get(&id).and_then(Win::tab);
        tab.and_then(Tab::hand).is_some_and(hand::Hand::asks)
    }

    /// The next A is a yes that has to be held: to a question, or to a link that isn't what it says.
    fn holds(&self, id: window::Id) -> bool {
        let tab = self.windows.get(&id).and_then(Win::tab);
        tab.and_then(Tab::hand).is_some_and(hand::Hand::holds)
    }

    fn pad_command(&mut self, id: window::Id, cmd: Cmd) -> Task<Message> {
        if self.asks_close(id) {
            return self.close_cmd(id, cmd);
        }
        // the menu has the buttons while it is there, and a question closes it
        if self.pad.menu.is_some() {
            return self.menu(cmd);
        }
        if self.asks(id) || (matches!(cmd, Cmd::A | Cmd::B | Cmd::X) && self.holds(id)) {
            return self.question(id, cmd);
        }
        self.pad.let_go();
        let Some(tab) = self.windows.get(&id).and_then(Win::tab) else {
            return Task::none();
        };
        let (tab_id, cannot, ended) = (tab.id, matches!(tab.body, Body::Failed(_)), tab.ended.is_some());
        match cmd {
            Cmd::A | Cmd::B | Cmd::X if cannot || ended => {
                if !self.windows.get_mut(&id).is_some_and(Win::over_counts) {
                    return Task::none();
                }
                let over = match cmd {
                    Cmd::X if cannot => Over::Shell,
                    Cmd::X => Over::Again,
                    _ => Over::Close,
                };
                self.over(tab_id, over)
            }
            Cmd::Move(dir) => self.pad_key(id, arrow(dir), Modifiers::empty()),
            Cmd::A => self.pad_key(id, Named::Enter, Modifiers::empty()),
            Cmd::B => self.pad_key(id, Named::Escape, Modifiers::empty()),
            Cmd::X => {
                self.keyboard();
                Task::none()
            }
            Cmd::Y => {
                if let Some(win) = self.windows.get(&id)
                    && let Some(tab) = win.tab()
                {
                    self.pad.over = tab.id;
                    self.pad.listed = self.entries(win);
                    self.pad.menu = Some(0);
                }
                Task::none()
            }
            Cmd::Tab(way) => self.run(id, Command::Tab(way.into())),
            Cmd::Step(way) => {
                self.pad.zoom = if way > 0 {
                    self.pad.zoom.larger()
                } else {
                    self.pad.zoom.smaller()
                };
                Task::none()
            }
            Cmd::Scroll(by) => self.pad_scroll(id, by),
            Cmd::Menu | Cmd::HoldDone(_) => Task::none(),
        }
    }

    fn pad_key(&mut self, id: window::Id, key: Named, mods: Modifiers) -> Task<Message> {
        let keys = made(Key::Named(key), mods);
        Task::batch(keys.map(|key| self.key(id, key)))
    }

    /// The right stick turns the wheel, so it scrolls in a pager too.
    fn pad_scroll(&mut self, id: window::Id, by: f32) -> Task<Message> {
        self.pad.rest += by;
        let rows = (self.pad.rest / ROW) as i32;
        if rows == 0 {
            return Task::none();
        }
        self.pad.rest -= rows as f32 * ROW;
        let term = self.windows.get(&id).and_then(Win::tab).and_then(Tab::term);
        let size = term.map(|t| t.frame().size).unwrap_or_default();
        // a cell is half as wide as it is high
        let h = f32::from(self.pad.zoom.text());
        let w = h / 2.;
        let (col, row) = (size.cols / 2, size.rows / 2);
        let wheel = Mouse {
            act: MouseAct::Wheel { rows, cols: 0 },
            spot: Spot {
                col,
                row,
                x: f32::from(col) * w,
                y: f32::from(row) * h,
                beyond: 0,
            },
            mods: Modifiers::empty(),
            held: None,
        };
        self.input(id, Input::Mouse(wheel))
    }

    // ---- a question ----

    /// B is always the safe answer, and A has to be held.
    pub(super) fn question(&mut self, id: window::Id, cmd: Cmd) -> Task<Message> {
        let answered = match cmd {
            Cmd::B => hand::Answered::Safe,
            Cmd::X => hand::Answered::Other(0),
            Cmd::Y => hand::Answered::Other(1),
            Cmd::A if self.holds(id) => {
                // what isn't in sight yet takes no yes
                return match self.held_for(id) {
                    Some(of) if self.pad.press(of) => self.answer(id, hand::Answered::Yes),
                    _ => Task::none(),
                };
            }
            // there is more of the question to see first
            Cmd::A => return self.pad_key(id, Named::Enter, Modifiers::empty()),
            _ => return Task::none(),
        };
        self.pad.let_go();
        self.answer(id, answered)
    }

    /// A button while the question about closing is up. The yes is held for.
    fn close_cmd(&mut self, id: window::Id, cmd: Cmd) -> Task<Message> {
        let msg = match cmd {
            Cmd::B => Some(Msg::Keep),
            Cmd::X => self.close_goes(id, 0),
            Cmd::Y => self.close_goes(id, 1),
            Cmd::A => {
                return match self.held_for(id) {
                    Some(of) if self.pad.press(of) => self.answer(id, hand::Answered::Yes),
                    _ => Task::none(),
                };
            }
            _ => None,
        };
        let Some(msg) = msg else { return Task::none() };
        self.pad.let_go();
        self.closing(id, msg)
    }

    fn answer(&mut self, id: window::Id, answered: hand::Answered) -> Task<Message> {
        if self.asks_close(id) {
            // only the held A comes this way
            if self.close_holds(id) {
                return self.close_answered(id);
            }
            return Task::none();
        }
        let Some(tab) = self.windows.get_mut(&id).and_then(Win::tab_mut) else {
            return Task::none();
        };
        let tab_id = tab.id;
        let Some((term, hand)) = tab.open() else {
            return Task::none();
        };
        hand.pad(term, answered).map(move |m| Message::Hand(tab_id, m))
    }

    // ---- the menu ----

    fn entries(&self, win: &Win) -> Vec<Entry> {
        let Some(tab) = win.tab() else { return vec![] };
        let mut out = vec![];
        if tab.is_live() {
            if self.busy(tab) {
                out.push(Entry::Stop);
            }
            out.push(Entry::Paste);
        }
        if tab.term().is_some() {
            if tab.term().is_some_and(|t| !t.frame().marks.is_empty()) {
                out.push(Entry::Output);
            }
            out.extend([Entry::Find, Entry::Links]);
        }
        out.extend([Entry::Size, Entry::New, Entry::Close]);
        out
    }

    /// Something other than the shell at its prompt has the terminal.
    pub fn busy(&self, tab: &Tab) -> bool {
        tab.is_live()
            && (tab.is_command()
                || tab.said.running.is_some()
                || tab.said.front.as_ref().is_some_and(|f| !f.first))
    }

    fn menu(&mut self, cmd: Cmd) -> Task<Message> {
        let entries = &self.pad.listed;
        let count = entries.len().max(1);
        let at = self.pad.menu.unwrap_or(0).min(count - 1);
        match cmd {
            Cmd::Move(Dir::Up) => self.pad.menu = Some((at + count - 1) % count),
            Cmd::Move(Dir::Down) => self.pad.menu = Some((at + 1) % count),
            Cmd::Move(dir @ (Dir::Left | Dir::Right)) if entries.get(at) == Some(&Entry::Size) => {
                self.pad.zoom = if dir == Dir::Right {
                    self.pad.zoom.larger()
                } else {
                    self.pad.zoom.smaller()
                };
            }
            Cmd::A => return self.pad_act(at),
            Cmd::B | Cmd::Y => self.pad.menu = None,
            _ => {}
        }
        Task::none()
    }

    pub fn pad_act(&mut self, at: usize) -> Task<Message> {
        let Some(id) = self.front else { return Task::none() };
        // a tap can be on its way when the menu goes
        let listed = self.pad.menu.and(self.pad.listed.get(at));
        let Some(&entry) = listed else {
            return Task::none();
        };
        if entry == Entry::Size {
            self.pad.zoom = next_zoom(self.pad.zoom);
            return Task::none();
        }
        self.pad.menu = None;
        let hands = |run: &str| {
            let action = Named_::parse(run).ok();
            action.and_then(|a| Command::parse(&a).ok())
        };
        let command = match entry {
            Entry::Stop => {
                // what it was to stop has ended: a ctrl c now would only take the line that is typed
                let tab = self.windows.get(&id).and_then(Win::tab);
                if !tab.is_some_and(|tab| self.busy(tab)) {
                    return Task::none();
                }
                let keys = made(Key::Character("c".into()), Modifiers::CTRL);
                return Task::batch(keys.map(|key| self.input(id, Input::Key(key))));
            }
            Entry::Paste => hands("paste"),
            Entry::Output => hands("copy output"),
            Entry::Links => hands("links"),
            Entry::Find => {
                self.keyboard();
                hands("find")
            }
            Entry::New => Some(Command::TabNew),
            Entry::Close => Some(Command::Close),
            Entry::Size => None,
        };
        command.map_or_else(Task::none, |command| self.run(id, command))
    }

    // ---- the keyboard ----

    /// Asks the shell for its keyboard, with the layer a terminal needs.
    fn keyboard(&mut self) {
        self.pad.keys = true;
        self.pad.leaving = None;
        ask_shell("terminal");
    }

    /// The shell doesn't know which window its keyboard is for, so it is put away with the window.
    pub(super) fn put_keys_away(&mut self) {
        if std::mem::take(&mut self.pad.keys) {
            self.ids += 1;
            self.pad.leaving = Some((self.ids, false));
            ask_shell("close");
        }
    }

    // ---- what is drawn ----

    pub(super) fn pad_view<'a>(&'a self, id: window::Id, win: &'a Win) -> El<'a> {
        let (Some(kind), Some(tab)) = (self.pad.on, win.tab()) else {
            return space().into();
        };
        let asks = self.asks(id) || win.closing.is_some();
        let strip = self.pad.hints.is_some() || self.pad.menu.is_some() || asks || !tab.is_live();
        // a question stands in the middle of the window, whatever the grid does
        let covered = if asks {
            0.
        } else if self.pad.keys {
            KEYS
        } else if strip {
            STRIP
        } else {
            0.
        };
        // The grid keeps its size, and moves up until the row of the cursor is in sight.
        let height = win.size.height - 2. * EDGE;
        let row = tab.term().and_then(|t| t.frame().cursor.as_ref().map(|c| c.row));
        let below = row.map_or(0., |r| f32::from(r + 1) * f32::from(self.pad.zoom.text()));
        let lift = (below - (height - covered)).clamp(0., height);
        let grid = container(self.grid_view(win, tab, self.pad.zoom))
            .width(win.size.width - 2. * EDGE)
            .height(height);
        let grid = container(pin(grid).y(-lift))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true);
        let list = self.list_view(tab, self.pad.zoom, lift, covered, true);
        let mut layers = stack![grid, list];
        if let Some(question) = self.close_pad(id, win, kind) {
            layers = layers.push(opaque(veil(true))).push(question);
        } else if let Some(at) = self.pad.menu {
            layers = layers.push(veil(true)).push(self.menu_view(win, tab, at));
        } else if let Body::Failed(error) = &tab.body {
            let failed = failed(tab, error).by_pad(kind);
            layers = layers.push(veil(true)).push(win.when_seen(id, failed));
        }
        if strip && !self.pad.keys && !asks {
            let strip = self.strip(win, tab, kind);
            let ended = tab.ended.is_some();
            layers = layers.push(bottom(if ended { win.when_seen(id, strip) } else { strip }));
        }
        container(layers)
            .padding(EDGE)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| tint(Ink::Surface))
            .into()
    }

    fn strip<'a>(&self, win: &Win, tab: &Tab, kind: Kind) -> El<'a> {
        let words = |words: String, ink: Ink| text(Role::Body, words).size(24.).ink(ink);
        let name = tab.name(&self.dirs.home);
        let front = tab.said.front.as_ref().map_or(name.short, |f| f.name.clone());
        let list = tab.hand().and_then(hand::Hand::suggested);
        let list = list.filter(|_| self.pad.menu.is_none());
        let (mode, tone) = if list.is_some() {
            (suggest::view::MODE, Ink::Pine)
        } else if tab.ended.is_some() {
            ("HELD", Ink::Love)
        } else {
            ("TERM", Ink::Pine)
        };
        let mode = container(words(mode.into(), tone.on()))
            .padding([0., 14.])
            .style(move |_| tint(tone));
        let mut left = row![mode].spacing(24);
        if win.tabs.len() > 1 {
            left = left.push(words(format!("{} of {}", win.at + 1, win.tabs.len()), Ink::Muted));
        }
        left = left.push(words(front.clone(), Ink::Text));
        if let Some(ended) = tab.ended {
            left = left.push(words(ended.words(), Ink::Love));
        }
        if name.long != front {
            left = left.push(words(name.long, Ink::Subtle));
        }
        let actions = if self.pad.menu.is_some() {
            Actions::new()
                .moves("move, and change the size")
                .a("choose")
                .b("back to the grid")
        } else if let Some(shown) = list {
            suggest::view::actions(&shown.list, self.config.suggestions.enter)
        } else if matches!(tab.body, Body::Failed(_)) {
            Actions::new().b("close")
        } else if tab.ended.is_some() {
            Actions::new().b("close").x("again").y("actions").tabs("tabs")
        } else {
            Actions::new()
                .moves("arrows")
                .a("enter")
                .b("esc")
                .x("type")
                .y("actions")
                .tabs("tabs")
                .triggers("text size")
        };
        let line = row![
            container(left).width(Length::Fill).clip(true),
            hints(&actions, kind)
        ]
        .spacing(40)
        .align_y(Alignment::Center);
        column![
            container(space().width(Length::Fill).height(3)).style(|_| tint(Ink::Overlay)),
            container(line)
                .padding(padding::top(18).right(40).bottom(20).left(40))
                .height(STRIP - 3.)
                .style(|_| tint(Ink::Surface)),
        ]
        .into()
    }

    fn menu_view<'a>(&'a self, win: &'a Win, tab: &'a Tab, at: usize) -> El<'a> {
        let rows = self.pad.listed.iter().copied().enumerate().map(|(i, entry)| {
            let note = match entry {
                Entry::Stop => "ctrl c".to_owned(),
                Entry::Find => "opens the keyboard".to_owned(),
                Entry::Links => "pick with the d-pad".to_owned(),
                Entry::Size => self.pad.zoom.text().to_string(),
                Entry::New if self.config.same_folder => "same folder".to_owned(),
                Entry::Close if self.busy(tab) => "something runs".to_owned(),
                _ => String::new(),
            };
            let art: El<'a> = match entry {
                Entry::Paste => pixel_art(COPY).cell(2.).shadow(false).into(),
                Entry::Find => pixel_art(SEARCH).cell(2.).shadow(false).into(),
                _ => space().into(),
            };
            let line: Row<'a, Message> = row![
                container(art).width(32),
                text(Role::Body, entry.words()).size(32.),
                space().width(Length::Fill),
                text(Role::Body, note).ink(Ink::Subtle),
            ]
            .spacing(16)
            .align_y(Alignment::Center);
            let line = container(line)
                .padding([0., 24.])
                .height(64)
                .align_y(Alignment::Center);
            let line = card(("entry", i as u64), line).on_press(Message::PadAct(i));
            item(entry.words(), line).look(Look::Row).focused(i == at).into()
        });
        let menu = container(column(rows))
            .padding([8., 0.])
            .width(700)
            .style(|_| container::Style {
                border: Border {
                    color: Ink::HighlightHigh.color(),
                    width: 1.,
                    radius: 0.into(),
                },
                ..tint(Ink::Overlay)
            });
        container(opaque(menu))
            .center_y(Length::Fill)
            .padding(padding::left(((win.size.width - 720.) / 2.).clamp(0., 150.)).bottom(STRIP))
            .into()
    }
}

fn arrow(dir: Dir) -> Named {
    match dir {
        Dir::Up => Named::ArrowUp,
        Dir::Down => Named::ArrowDown,
        Dir::Left => Named::ArrowLeft,
        Dir::Right => Named::ArrowRight,
    }
}

/// Asks the shell for something about its keyboard. It is asked before this returns, so it hears of it
/// when Seance ends right after. A shell that doesn't know a terminal's keyboard gives the usual one.
#[cfg(not(test))]
fn ask_shell(what: &'static str) {
    use std::process::{Command, Stdio};
    let ask = |what: &str| {
        let mut shell = Command::new("hecate-shell");
        shell.args(["msg", "osk", what]).stdin(Stdio::null());
        shell.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    };
    let asked = ask(what);
    std::thread::spawn(move || {
        let done = |asked: std::io::Result<std::process::Child>| {
            let status = asked.and_then(|mut child| child.wait());
            status.is_ok_and(|s| s.success())
        };
        if !done(asked) && !(what == "terminal" && done(ask("open"))) {
            tracing::warn!("the shell's keyboard: no answer to {what}");
        }
    });
}

#[cfg(test)]
fn ask_shell(_: &'static str) {}

const COPY: [&str; 16] = [
    "                ",
    " #########      ",
    " #       #      ",
    " #       #      ",
    " #   ########## ",
    " #   #        # ",
    " #   #        # ",
    " #   #        # ",
    " #   #        # ",
    " #####        # ",
    "     #        # ",
    "     #        # ",
    "     #        # ",
    "     ########## ",
    "                ",
    "                ",
];

const SEARCH: [&str; 16] = [
    "                ",
    "    #####       ",
    "   #     #      ",
    "  #       #     ",
    "  #       #     ",
    "  #       #     ",
    "  #       #     ",
    "  #       #     ",
    "   #     #      ",
    "    ######      ",
    "         ##     ",
    "          ##    ",
    "           ##   ",
    "            ##  ",
    "                ",
    "                ",
];
