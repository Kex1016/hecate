//! What is open and what closes it, the ranking, the history, and what is typed for a row that is
//! taken.
//!
//! One [`Model`] for each tab. The shell's side calls it as a [`Listener`], the window gives it the keys
//! ([`Model::key`]), what was done with the mouse ([`Model::act`]) and the settings, and draws
//! [`Model::popover`]. What happens by itself is told to the closure the model was made with, as an
//! [`Event`].
//!
//! - **A row stands for the line it is drawn for.** When the line changes, the rows that are there are
//!   cut to what still fits until the shell's answer comes, so the list doesn't blink.
//! - **Moving in the list holds it still.** What comes later goes to the end, and nothing goes away.
//!   Typing on ends that at once, before the shell has told the new line.
//! - **What is typed for a row fits the line that the shell has.** If a key is still on its way to the
//!   shell, the row waits until the line was told again.
//! - **Of a program's argument, the folder's files come last.** All that the shell knows of a program is which files
//!   there are, and `git checkout Cargo.toml` throws work away. Tab doesn't take one while something better is looked up.
//! - **Asking is for one line.** The next [`Look`] that may run programs needs another Tab.

mod history;
mod rank;
mod state;
pub(super) mod words;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{Act, Hello, List, Listener, Place, Popover, Reply, Settings, Told};
use state::State;

/// What the model does by itself. It is told on the thread it happens on, which is the socket's or the
/// window's, while no lock is held. The shell waits for it: pass it on and return.
#[derive(Clone, Debug)]
pub enum Event {
    /// [`Model::popover`] is another one.
    Changed,
    /// To be sent to the shell.
    Type(Vec<u8>),
    /// To be looked up on a thread of its own, with [`quiet::look`](super::quiet::look). The answer goes
    /// to [`Listener::list`].
    Look(Lookup),
    /// Somebody opened or folded the details, which is to be kept as `suggestion_details`.
    Details(bool),
}

/// What [`quiet::look`](super::quiet::look) is called with.
#[derive(Clone, Debug)]
pub struct Lookup {
    pub number: u64,
    pub told: Told,
    pub place: Place,
    /// Set once the line has changed.
    pub stop: Arc<AtomicBool>,
}

/// A key as the model sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    Up,
    Down,
    /// Also A on the gamepad.
    Enter,
    /// Also B on the gamepad.
    Escape,
    /// Ctrl+Space.
    Ask,
    /// Any other that goes to the shell, and a paste too. Not a modifier by itself.
    Other,
}

/// What is to be done with a key or a click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Did {
    /// It isn't for the list: it goes on to the shell, as if there were no list.
    Pass,
    /// It was for the list, and that's all.
    Keep,
    /// It was for the list, and this is to be sent to the shell.
    Type(Vec<u8>),
}

/// The suggestions of one tab.
pub struct Model {
    state: Mutex<State>,
    tell: Box<dyn Fn(Event) + Send + Sync>,
}

impl Model {
    pub fn new(settings: Settings, tell: impl Fn(Event) + Send + Sync + 'static) -> Model {
        Model {
            state: Mutex::new(State::new(settings)),
            tell: Box::new(tell),
        }
    }

    /// What is to be drawn now.
    pub fn popover(&self) -> Option<Arc<Popover>> {
        self.lock().popover()
    }

    /// A key that was pressed while this tab has the keyboard. Every key goes through here before it
    /// goes to the shell.
    pub fn key(&self, key: Key) -> Did {
        self.with(|state| state.key(key))
    }

    /// What was done in the popover. It never answers [`Did::Pass`].
    pub fn act(&self, act: Act) -> Did {
        self.with(|state| state.act(act))
    }

    /// The list may not be seen now (the window lost the keyboard or changed its size, a mode or a
    /// question came up). It stays closed until the line is changed again.
    pub fn hide(&self) {
        self.with(State::hide);
    }

    /// The command that ran last is over, by the marks around its output. `status` is its exit code.
    pub fn ended(&self, took: Duration, status: Option<i32>) {
        self.lock().ended(took, status);
    }

    /// The settings changed.
    pub fn set(&self, settings: Settings) {
        self.with(|state| state.set(settings));
    }

    /// The lock is held only to work with what is in memory.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.lock();
        let out = work(&mut state);
        let events = state.events();
        drop(state);
        events.into_iter().for_each(&self.tell);
        out
    }
}

impl Listener for Model {
    fn hello(&self, hello: Hello) {
        self.with(|state| state.hello(hello));
    }

    fn told(&self, told: Told) -> Reply {
        self.with(|state| state.told(told))
    }

    fn list(&self, list: List) {
        self.with(|state| state.list(list));
    }

    fn ran(&self, line: Option<String>) {
        self.with(|state| state.ran(line));
    }
}

#[cfg(test)]
mod tests;
