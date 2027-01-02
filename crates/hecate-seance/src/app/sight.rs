//! What is in sight, and what may be answered because of it.
//!
//! A yes is only one when what it is for was seen first. So whatever takes one, a question of the terminal
//! or the keys of a tab that is over, begins its wait again each time it comes into sight: its tab comes to
//! the front, the window gets the keys, or what lay over it is gone. That is looked at in one place, after
//! every message, and not wherever something is shown or closed.

use std::time::Duration;

use haiiro_iced::iced::widget::sensor;
use haiiro_iced::iced::{Task, window};

use super::view::El;
use super::{App, Message, Win, after, hand};
use crate::tabs::Tab;

/// The shell's keyboard is asked to go, and says nothing when it has. It is gone after this for sure.
const KEYS_GONE: Duration = Duration::from_millis(700);

/// The question or the link that A is held for, and its tab.
pub type Held = (u64, (u64, (usize, usize)));

impl App {
    /// Tells the tabs who is in sight now.
    pub(super) fn settle(&mut self) -> Task<Message> {
        // A question is on top of everything. The shell's keyboard goes for a tab that is over, too: there is
        // nothing to type into, and it lies over the reason.
        let mut keys = false;
        for (id, win) in &mut self.windows {
            let front = self.front == Some(*id);
            if win.tab().and_then(Tab::hand).is_some_and(hand::Hand::asks) {
                win.help = false;
                if front {
                    self.pad.menu = None;
                }
                keys |= front;
            }
            keys |= front && win.tab().is_some_and(Tab::is_over);
        }
        // the menu goes with the tab it came up over
        let front = self.front.and_then(|id| self.windows.get(&id)?.tab());
        if front.map(|tab| tab.id) != Some(self.pad.over) {
            self.pad.menu = None;
        }
        // the question about closing stays up: it was asked for, and has the keys and the pad
        keys |= self.front.is_some_and(|id| self.asks_close(id));
        if keys {
            self.put_keys_away();
        }
        self.close_sight();
        for (id, win) in &mut self.windows {
            let covered = win.help || win.closing.is_some() || self.front == Some(*id) && self.pad.covers();
            let typed = win.arm.last();
            for (at, tab) in win.tabs.iter_mut().enumerate() {
                let seen = win.focused && !covered && at == win.at;
                if tab.in_sight != seen {
                    tab.in_sight = seen;
                    if let Some((_, hand)) = tab.open() {
                        if seen {
                            hand.comes_back(typed);
                        } else {
                            hand.hides();
                        }
                    }
                }
            }
            if let Some((term, hand)) = win.tab_mut().and_then(Tab::open) {
                hand.settles(term);
            }
            let over = win.tab().filter(|t| t.in_sight && t.is_over()).map(|t| t.id);
            if win.over.map(|(tab, _)| tab) != over {
                self.ids += 1;
                win.over = over.map(|tab| (tab, self.ids));
                win.arm.asked();
            }
        }
        let held = self.front.and_then(|id| self.held_for(id));
        self.pad.only(held);
        match self.pad.leaving() {
            Some(ticket) => after(KEYS_GONE, Message::KeysGone(ticket)),
            None => Task::none(),
        }
    }

    /// What a yes by gamepad would be for now.
    pub(super) fn held_for(&self, id: window::Id) -> Option<Held> {
        if self.asks_close(id) {
            return self.close_held(id);
        }
        let tab = self.windows.get(&id).and_then(Win::tab).filter(|t| t.in_sight)?;
        Some((tab.id, tab.hand()?.holds_for()?))
    }

    /// The keys of a tab that is over, or that never began, were drawn.
    pub(super) fn over_seen(&mut self, id: window::Id, ticket: u64) {
        if let Some(win) = self.windows.get_mut(&id)
            && win.over.is_some_and(|(_, n)| n == ticket)
        {
            win.arm.drawn();
        }
    }
}

impl Win {
    /// Whether the keys of a tab that is over count yet. When they don't, somebody types on, and the wait
    /// begins again.
    pub(super) fn over_counts(&mut self) -> bool {
        let counts = self.over.is_some() && self.arm.waited();
        if !counts {
            self.arm.again();
        }
        counts
    }

    /// Says when `keys`, those of a tab that is over, are on the screen.
    pub(super) fn when_seen<'a>(&self, id: window::Id, keys: El<'a>) -> El<'a> {
        let Some((_, ticket)) = self.over else { return keys };
        sensor(keys)
            .key(ticket)
            .on_show(move |_| Message::OverSeen(id, ticket))
            .into()
    }
}
