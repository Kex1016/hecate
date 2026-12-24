//! The question before a tab or a window closes over a program that still runs (the SeanceClose
//! board). It stands at the foot, and by gamepad in a window of its own. A tab at a prompt, one
//! that has ended and one that never started close without a word.

use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::Key;
use haiiro_iced::iced::keyboard::key::{Code, Named, Physical};
use haiiro_iced::iced::widget::{Column, Row, container, row, sensor, space};
use haiiro_iced::iced::{Alignment, Length, Task, window};
use haiiro_iced::text::cells;
use haiiro_iced::{Ink, Role, seg, text};
use hecate_seance::widget::{Action, KeyPress};

use super::keys::{self, Command};
use super::sight::Held;
use super::view::{EDGE, El, TABS, root};
use super::{App, LOOK, Message, Win, after};
use crate::tabs::{Name, Tab};
use hecate_seance::foot::{self, Answer, Question, Status};

/// The line under a sleeping yes is drawn this often.
const TICK: Duration = Duration::from_millis(40);
/// The most busy tabs that are listed by name.
const LISTED: usize = 8;
const CELL: f32 = 8.;
/// What closing a terminal does to what runs in it, said at the foot.
const HANGUP: &str = "ending a program sends it a hangup, as closing any terminal does";

/// What was asked to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Tab(u64),
    Window,
}

/// A window's question, while it has one.
#[derive(Debug)]
pub struct Closing {
    pub what: What,
    /// Its number. It changes with what is asked, and the wait for a yes begins again.
    pub serial: u64,
    /// The number it came up with, which stays its own.
    first: u64,
    /// The tabs that had something running when it was last looked.
    busy: Vec<u64>,
    /// What each tab was last seen to run: one for a tab, whatever its program says.
    last: Vec<Runs>,
    /// How often new words have made it wait anew, and when that last was.
    anew: (u32, Instant),
    /// The line under the yes is being drawn.
    ticking: bool,
    /// The window had the keys, with the question in it, when it was last looked.
    seen: bool,
}

/// What a tab runs, as far as the question says it: its id, the line its shell was given, and
/// the program in front. A title isn't part of it: one that spins would never let a yes count.
type Runs = (u64, Option<String>, Option<String>);

fn runs(tab: &Tab) -> Runs {
    let front = tab.said.front.as_ref().filter(|f| !f.first);
    (tab.id, tab.said.running.clone(), front.map(|f| f.name.clone()))
}

/// New words make the question wait anew. After this many times, only once in [`STEADY`]: a
/// program can always say something new, and mustn't be able to hold the yes off for ever.
const FEW: u32 = 3;
pub(super) const STEADY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Keep,
    /// To the question with this number. The kit lets a held button answer only while what it
    /// sends stays the same, so a yes names what it was a yes to.
    Yes(u64),
    /// To one of the busy tabs.
    Go(u64),
    /// The question with this number is on the screen.
    Drawn(u64),
    Tick(u64),
    /// Time to look again at what runs under the question that came up with this number.
    Look(u64),
}

/// How much of the question fits the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fit {
    /// Busy tabs listed by name.
    rows: usize,
    /// Why, and what the others do.
    note: bool,
    /// The buttons that go to a busy tab.
    goto: bool,
    /// Without the whole question on the screen there is no yes to it.
    yes: bool,
}

/// What a busy tab is doing and for how long.
struct Busy {
    number: usize,
    tab: u64,
    name: Name,
    doing: String,
}

impl App {
    /// Closes a tab, asking first when something runs in it.
    pub(super) fn close_tab(&mut self, tab: u64) -> Task<Message> {
        let Some((id, at)) = self.find(tab) else {
            return Task::none();
        };
        if let Some(tab) = self.tab_mut(tab) {
            tab.look();
        }
        if self.busy_tabs(id, What::Tab(tab)).is_empty() {
            return self.drop_tab(tab);
        }
        // a question only stands in the tab it is about
        let shown = self.show(id, at);
        let looks = self.ask_close(id, What::Tab(tab));
        Task::batch([shown, looks])
    }

    /// The compositor's close key, or whatever else asks a window to close.
    pub(super) fn close_asked(&mut self, id: window::Id) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        for tab in &mut win.tabs {
            tab.look();
        }
        if self.busy_tabs(id, What::Window).is_empty() {
            return self.close_window(id);
        }
        self.ask_close(id, What::Window)
    }

    /// Puts the question up. The same one asked again stays as it is, with its wait.
    fn ask_close(&mut self, id: window::Id, what: What) -> Task<Message> {
        let busy = self.busy_tabs(id, what);
        let last = self.run_in(id, &busy);
        let serial = self.id();
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        if win.closing.as_ref().is_some_and(|c| c.what == what) {
            return Task::none();
        }
        win.help = false;
        win.pending.clear();
        win.arm.ask();
        win.closing = Some(Closing {
            what,
            serial,
            first: serial,
            busy,
            last,
            anew: (0, Instant::now()),
            ticking: false,
            seen: win.focused,
        });
        if self.front == Some(id) {
            self.pad.menu = None;
            self.pad.let_go();
        }
        look_later(id, serial)
    }

    /// The tabs a question of this kind is about.
    fn busy_tabs(&self, id: window::Id, what: What) -> Vec<u64> {
        let Some(win) = self.windows.get(&id) else {
            return vec![];
        };
        let asked = |tab: &&Tab| what == What::Window || what == What::Tab(tab.id);
        win.tabs
            .iter()
            .filter(asked)
            .filter(|tab| self.busy(tab))
            .map(|tab| tab.id)
            .collect()
    }

    fn run_in(&self, id: window::Id, busy: &[u64]) -> Vec<Runs> {
        let Some(win) = self.windows.get(&id) else {
            return vec![];
        };
        win.tabs
            .iter()
            .filter(|t| busy.contains(&t.id))
            .map(runs)
            .collect()
    }

    /// A program can take over without a word, so what is in front is read again.
    fn look_again(&mut self, id: window::Id) {
        let Some(win) = self.windows.get_mut(&id) else {
            return;
        };
        for tab in &mut win.tabs {
            // the look that output has asked for still comes
            let looking = tab.looking;
            tab.look();
            tab.looking = looking;
        }
        self.recheck(id);
    }

    /// Something may have started or ended: a question that says something else waits anew.
    /// What stops running is nothing new, so a tab seen between two programs changes nothing.
    pub(super) fn recheck(&mut self, id: window::Id) {
        let Some(what) = self.windows.get(&id).and_then(|w| Some(w.closing.as_ref()?.what)) else {
            return;
        };
        let busy = self.busy_tabs(id, what);
        let now = self.run_in(id, &busy);
        let Some(win) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(closing) = &mut win.closing else {
            return;
        };
        // a tab it has listed is closed: no program can bring one back, so these waits end
        let listed = closing.last.len();
        closing
            .last
            .retain(|last| win.tabs.iter().any(|tab| tab.id == last.0));
        let gone = closing.last.len() != listed;
        let mut new = false;
        for runs in now {
            match closing.last.iter_mut().find(|last| last.0 == runs.0) {
                // the same, or the same line with its shell in front for a moment
                Some(last) if last.1 == runs.1 && (runs.2.is_none() || last.2 == runs.2) => {}
                Some(last) => {
                    *last = runs;
                    new = true;
                }
                None => {
                    closing.last.push(runs);
                    new = true;
                }
            }
        }
        closing.busy = busy;
        let (times, at) = closing.anew;
        let due = new && (times < FEW || at.elapsed() >= STEADY);
        if due {
            closing.anew = (times.saturating_add(1), Instant::now());
        }
        if due || gone {
            self.rearm(id);
        }
    }

    /// The question comes into sight, again or changed: its wait begins with that, and a hold
    /// of the gamepad's A from before is no part of it.
    pub(super) fn rearm(&mut self, id: window::Id) {
        let serial = self.id();
        let Some(win) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(closing) = &mut win.closing else {
            return;
        };
        closing.serial = serial;
        closing.ticking = false;
        win.arm.ask();
    }

    /// A question that comes back into sight, with the window's keys, waits anew.
    pub(super) fn close_sight(&mut self) {
        let mut back = vec![];
        for (id, win) in &mut self.windows {
            if let Some(closing) = &mut win.closing
                && std::mem::replace(&mut closing.seen, win.focused) != win.focused
                && win.focused
            {
                back.push(*id);
            }
        }
        for id in back {
            self.rearm(id);
        }
    }

    /// What a yes by gamepad would be for while the question is up.
    pub(super) fn close_held(&self, id: window::Id) -> Option<Held> {
        let win = self.windows.get(&id)?;
        let closing = win.closing.as_ref()?;
        // no tab has this number
        (win.focused && self.close_holds(id)).then_some((u64::MAX, (closing.serial, (0, 0))))
    }

    /// Takes the question down.
    pub(super) fn unask(&mut self, id: window::Id) -> Option<Closing> {
        self.windows.get_mut(&id)?.closing.take()
    }

    pub(super) fn closing(&mut self, id: window::Id, msg: Msg) -> Task<Message> {
        let ready = self.windows.get(&id).is_some_and(|w| w.arm.ready());
        let yes = self.fit(id).is_some_and(|f| f.yes);
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        let Some(closing) = &mut win.closing else {
            return Task::none();
        };
        match msg {
            Msg::Keep => {
                self.unask(id);
            }
            Msg::Yes(serial) if serial == closing.serial && ready && yes => return self.close_answered(id),
            Msg::Yes(_) => {}
            Msg::Go(tab) => return self.go_to(id, tab),
            Msg::Drawn(serial) if serial == closing.serial => {
                // a question without a yes on it starts no wait
                if yes {
                    win.arm.drawn();
                }
                return self.close_tick(id);
            }
            Msg::Tick(serial) if serial == closing.serial => {
                closing.ticking = false;
                return self.close_tick(id);
            }
            Msg::Look(first) if first == closing.first => {
                self.look_again(id);
                return look_later(id, first);
            }
            Msg::Drawn(_) | Msg::Tick(_) | Msg::Look(_) => {}
        }
        Task::none()
    }

    /// Draws the line under the yes until the wait is over.
    fn close_tick(&mut self, id: window::Id) -> Task<Message> {
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        let waiting = win.arm.left().is_some() && !win.arm.waited();
        match &mut win.closing {
            Some(closing) if waiting && !closing.ticking => {
                closing.ticking = true;
                let tick = Message::Closing(id, Msg::Tick(closing.serial));
                after(TICK, tick)
            }
            _ => Task::none(),
        }
    }

    fn go_to(&mut self, id: window::Id, tab: u64) -> Task<Message> {
        match self.find(tab) {
            Some((window, at)) if window == id => {
                self.unask(id);
                self.show(id, at)
            }
            _ => Task::none(),
        }
    }

    /// The yes was given: what was asked about closes.
    pub(super) fn close_answered(&mut self, id: window::Id) -> Task<Message> {
        // what is about to end is read once more: a question that says something else now
        // has not been answered
        let serial = |app: &Self| Some(app.windows.get(&id)?.closing.as_ref()?.serial);
        let answered = serial(self);
        self.look_again(id);
        if serial(self) != answered {
            return Task::none();
        }
        let Some(closing) = self.unask(id) else {
            return Task::none();
        };
        match closing.what {
            What::Tab(tab) => self.drop_tab(tab),
            What::Window => self.close_window(id),
        }
    }

    /// A key while the question is up. None of them reaches the program.
    pub(super) fn close_key(&mut self, id: window::Id, key: KeyPress, fresh: bool) -> Task<Message> {
        let yes = self.fit(id).is_some_and(|f| f.yes);
        let keymap = &self.keymap;
        let Some(win) = self.windows.get_mut(&id) else {
            return Task::none();
        };
        win.mine(key.physical);
        // it sees every key, so that one that is held never counts as pressed anew
        if let Some((_, hand)) = win.tab_mut().and_then(Tab::open) {
            hand.takes(&key);
        }
        if key.is_modifier() {
            return Task::none();
        }
        let first = key.action == Action::Press;
        if key.mods.control() || key.mods.alt() || key.mods.logo() {
            match keys::at_prompt(keymap, &key) {
                // the chord that asked is no answer to it
                Some(Command::Close) | None => {}
                Some(command @ Command::Size(_)) if first || command.repeats() => {
                    win.arm.again();
                    let run = self.run(id, command);
                    return Task::batch([run, self.close_tick(id)]);
                }
                Some(command) if first && fresh => {
                    self.unask(id);
                    return self.run(id, command);
                }
                Some(_) => {}
            }
        } else if fresh {
            match key.key {
                Key::Named(Named::Escape) => {
                    self.unask(id);
                    return Task::none();
                }
                Key::Named(Named::Enter) if !key.mods.shift() && yes && win.arm.waited() => {
                    return self.close_answered(id);
                }
                _ => {}
            }
            let closing = win.closing.as_ref();
            let goes = closing
                .filter(|c| c.what == What::Window && win.tabs.len() > 1)
                .zip(digit(&key))
                .and_then(|(c, n)| {
                    let tab = win.tabs.get(n - 1)?.id;
                    c.busy.contains(&tab).then_some(tab)
                });
            if let Some(tab) = goes {
                return self.go_to(id, tab);
            }
        }
        win.arm.again();
        self.close_tick(id)
    }

    /// The words of the question, and the lines under it.
    fn close_words(&self, win: &Win, closing: &Closing) -> (String, String, Vec<Busy>) {
        let busy: Vec<Busy> = win
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| closing.busy.contains(&tab.id))
            .map(|(at, tab)| Busy {
                number: at + 1,
                tab: tab.id,
                name: tab.name(&self.dirs.home),
                doing: doing(tab),
            })
            .collect();
        let (all, some) = (win.tabs.len(), busy.len());
        let ran = |one: bool| {
            if some > 0 {
                "something still runs in it"
            } else if one {
                "nothing runs in it any more"
            } else {
                "nothing runs in any of its tabs any more"
            }
        };
        let words = match closing.what {
            What::Tab(tab) => {
                let number = win.tabs.iter().position(|t| t.id == tab).map_or(1, |at| at + 1);
                match all {
                    1 => format!("the window? {}", ran(true)),
                    _ => format!("tab {number}? {}", ran(true)),
                }
            }
            What::Window if all == 1 => format!("the window? {}", ran(true)),
            What::Window if some == 0 => format!("the window? {}", ran(false)),
            What::Window if some == all => {
                format!("the window? all {all} of its tabs are in the middle of something")
            }
            What::Window => {
                let are = if some == 1 { "is" } else { "are" };
                format!("the window? {some} of its {all} tabs {are} in the middle of something")
            }
        };
        // the live ones with nothing running
        let idle: Vec<usize> = (win.tabs.iter().enumerate())
            .filter(|(_, t)| t.is_live() && !closing.busy.contains(&t.id))
            .map(|(at, _)| at + 1)
            .collect();
        let note = match (closing.what, idle.as_slice()) {
            (What::Tab(_), _) | (_, []) => String::new(),
            (_, [one]) => format!("tab {one} is at a prompt"),
            (_, [most @ .., last]) => {
                let most: Vec<String> = most.iter().map(usize::to_string).collect();
                format!("tabs {} and {last} are at a prompt", most.join(", "))
            }
        };
        (words, note, busy)
    }

    /// How much of the question the window has room for.
    fn fit(&self, id: window::Id) -> Option<Fit> {
        let win = self.windows.get(&id)?;
        let closing = win.closing.as_ref()?;
        let (words, note, busy) = self.close_words(win, closing);
        if self.pad.on.is_some() && self.front == Some(id) {
            // a window of its own over the whole screen
            let rows = busy.len().min(LISTED);
            let need = 260. + rows as f32 * 22.;
            let (note, goto) = (true, true);
            let yes = win.size.height >= need && win.size.width >= 480.;
            return Some(Fit {
                rows,
                note,
                goto,
                yes,
            });
        }
        let tabs = if self.has_tab_line(win) { TABS } else { 0. };
        let height = win.size.height - 2. * EDGE - tabs;
        let width = win.size.width - 2. * EDGE - 20.;
        let lines = |n: usize| (n as f32 * CELL / width.max(CELL)).ceil().max(1.);
        // the yes is never wider than this
        let need = |rows: usize, note_: bool, goto: bool| {
            let extra = if note_ { cells(&note) + 2 } else { 0 };
            let asked = lines(cells("close ") + cells(&words) + extra) * 20.;
            let listed = rows + usize::from(rows < busy.len());
            let box_ = listed as f32 * 22. + 14.;
            let goes = if goto && closing.what == What::Window && win.tabs.len() > 1 {
                busy.len()
            } else {
                0
            };
            let buttons = cells("keep it open esc close and end all 99 enter") + 8 + goes * 17;
            let buttons = lines(buttons + 6) * 30.;
            3. + 8. + asked + 6. + box_ + buttons + 8. + foot::STATUS
        };
        let most = busy.len().min(LISTED);
        for rows in (1.min(most)..=most).rev() {
            for (note_, goto) in [(true, true), (true, false), (false, false)] {
                if need(rows, note_, goto) <= height {
                    let note = note_;
                    return Some(Fit {
                        rows,
                        note,
                        goto,
                        yes: true,
                    });
                }
            }
        }
        Some(Fit {
            rows: 0,
            note: false,
            goto: false,
            yes: false,
        })
    }

    /// The question as data, for the foot or the gamepad's window.
    fn close_question<'a>(
        &'a self,
        id: window::Id,
        win: &'a Win,
        awake: f32,
    ) -> Option<Question<'a, Message>> {
        let closing = win.closing.as_ref()?;
        let fit = self.fit(id)?;
        let (words, note, busy) = self.close_words(win, closing);
        let say = |msg| Message::Closing(id, msg);
        let mut question = Question::new("close", [seg(words, Ink::Text)]).love();
        if fit.note {
            question = question.note(note);
        }
        if fit.rows > 0 {
            question = question.body(foot::sunken(listed(&busy, fit.rows)));
        }
        question = question.answer(Answer::safe("keep it open", "esc", say(Msg::Keep)));
        if fit.yes {
            let words = match busy.len() {
                0 => "close it".to_owned(),
                1 => "close and end it".to_owned(),
                2 => "close and end both".to_owned(),
                n => format!("close and end all {n}"),
            };
            let yes = Answer::yes(words, "enter", say(Msg::Yes(closing.serial)));
            question = question.answer(yes.ink(Ink::Love).awake(awake));
        }
        if fit.goto && closing.what == What::Window && win.tabs.len() > 1 {
            for one in busy.iter().filter(|b| b.number <= 9) {
                let words = format!("go to tab {}", one.number);
                let go = Answer::other(words, one.number.to_string(), say(Msg::Go(one.tab)));
                question = question.answer(go);
            }
        }
        if !fit.yes {
            question = question.aside("make the window larger to close it from here");
        }
        Some(question)
    }

    /// At the foot: the question, and the window's line under it.
    pub(super) fn close_foot<'a>(&'a self, id: window::Id, win: &'a Win) -> Option<El<'a>> {
        let closing = win.closing.as_ref()?;
        let serial = closing.serial;
        let question = self.close_question(id, win, win.arm.part())?;
        let question = sensor(question.view())
            .key(serial)
            .on_show(move |_| Message::Closing(id, Msg::Drawn(serial)));
        let all = win.tabs.len();
        let line = Status::new("CLOSE")
            .left(
                format!("{all} {}", if all == 1 { "tab" } else { "tabs" }),
                Ink::Text,
            )
            .left(format!("{} busy", closing.busy.len()), Ink::Subtle)
            .note(HANGUP, Ink::Subtle);
        Some(foot::foot([question.into(), line.view()]))
    }

    /// The same by gamepad.
    pub(super) fn close_pad<'a>(
        &'a self,
        id: window::Id,
        win: &'a Win,
        kind: haiiro_iced::pad::Kind,
    ) -> Option<El<'a>> {
        let question = self.close_question(id, win, self.pad.held())?;
        Some(question.by_pad(kind))
    }

    /// Whether the gamepad's next A is a yes that is held for.
    pub(super) fn close_holds(&self, id: window::Id) -> bool {
        self.fit(id).is_some_and(|f| f.yes)
    }

    /// The busy tab a gamepad's X or Y goes to.
    pub(super) fn close_goes(&self, id: window::Id, which: usize) -> Option<Msg> {
        let win = self.windows.get(&id)?;
        let closing = win.closing.as_ref()?;
        if closing.what != What::Window || win.tabs.len() == 1 {
            return None;
        }
        let mut busy = (win.tabs.iter()).filter(|t| closing.busy.contains(&t.id));
        busy.nth(which).map(|t| Msg::Go(t.id))
    }
}

fn look_later(id: window::Id, first: u64) -> Task<Message> {
    after(LOOK, Message::Closing(id, Msg::Look(first)))
}

/// The busy tabs by their numbers.
fn listed<'a>(busy: &[Busy], rows: usize) -> El<'a> {
    let lines = busy.iter().take(rows).map(|one| {
        let mut name = Row::new()
            .push(text(Role::Body, one.name.long.clone()).truncate())
            .spacing(CELL)
            .align_y(Alignment::Center);
        if one.name.root {
            name = name.push(root());
        }
        row![
            container(text(Role::Body, one.number.to_string()).ink(Ink::Muted))
                .width(2. * CELL)
                .align_right(2. * CELL),
            container(name).width(30. * CELL).clip(true),
            container(text(Role::Body, one.doing.clone()).ink(Ink::Subtle))
                .width(Length::Fill)
                .clip(true),
        ]
        .spacing(2. * CELL)
        .height(20)
        .into()
    });
    let mut all = Column::with_children(lines).spacing(2);
    if busy.len() > rows {
        let more = format!("and {} more", busy.len() - rows);
        let more = text(Role::Body, more).ink(Ink::Subtle);
        all = all.push(row![space().width(4. * CELL), more]);
    }
    all.into()
}

/// The tab number a key stands for, with a layout that has them with shift too.
fn digit(key: &KeyPress) -> Option<usize> {
    const ROW: [Code; 9] = [
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];
    if let Key::Character(c) = &key.key
        && let Ok(n @ 1..=9) = c.parse::<usize>()
    {
        return Some(n);
    }
    ROW.iter()
        .position(|code| key.physical == Physical::Code(*code))
        .map(|at| at + 1)
}

/// What a busy tab does, and since when.
fn doing(tab: &Tab) -> String {
    /// Programs that are open rather than running.
    const OPEN: [&str; 14] = [
        "nvim", "vim", "vi", "nano", "hx", "helix", "emacs", "less", "man", "yazi", "htop", "btop", "tmux",
        "ssh",
    ];
    let front = tab.said.front.as_ref();
    // a shell that runs one of its own commands is in front itself
    let program = front.filter(|f| !f.first || tab.is_command());
    let verb = if program.is_some_and(|f| OPEN.contains(&f.name.as_str())) {
        "open"
    } else {
        "running"
    };
    match program.and_then(|f| ran_for(f.pid)) {
        Some(time) => format!("{verb} for {}", about(time)),
        None => verb.to_owned(),
    }
}

/// How long a process has been there.
fn ran_for(pid: i32) -> Option<Duration> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // the name before it can hold anything, a bracket too
    let after = &stat[stat.rfind(')')? + 1..];
    let start: u64 = after.split_ascii_whitespace().nth(19)?.parse().ok()?;
    let ticks = rustix::param::clock_ticks_per_second();
    let up = std::fs::read_to_string("/proc/uptime").ok()?;
    let up: f64 = up.split_ascii_whitespace().next()?.parse().ok()?;
    let since = up - start as f64 / ticks as f64;
    Some(Duration::from_secs(since.max(0.) as u64))
}

fn about(time: Duration) -> String {
    let secs = time.as_secs();
    let (n, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        3600..86_400 => (secs / 3600, "hour"),
        _ => (secs / 86_400, "day"),
    };
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{s}")
}

impl App {
    /// Whether a window is asking before it closes something.
    pub(super) fn asks_close(&self, id: window::Id) -> bool {
        self.windows.get(&id).is_some_and(|w| w.closing.is_some())
    }
}
