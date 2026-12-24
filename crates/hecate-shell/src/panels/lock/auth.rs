//! The lock's authentication, apart from what checks the password: a state machine fed by the
//! keyboard and by an authenticator's conversation ([`Event`]), saying what to do next
//! ([`Effect`]). The lock runs it on PAM ([`super::pam`]); hecate-greetd's greeter runs the same
//! machine and view on greetd's IPC, which has the same shape: prompts (secret or not), info
//! and error lines, then success or failure.
//!
//! The rules, from `LockContext.qml`:
//! - Enter starts a conversation with what was typed; the first secret prompt is answered with
//!   it at once. A later prompt (a one-time code, a new password) waits for a new answer.
//! - An expired password makes such prompts too ([`Ask`]): the old password, a new one, the new one
//!   again. Esc at any of them ends the conversation, and nothing was changed.
//! - While a conversation runs, typing and Enter do nothing, but for the new password's second line:
//!   it is on screen with the first, so what is typed while that one is checked is kept for it.
//! - A failure clears the field and says so until the next keystroke.
//! - Ten seconds after the last keystroke the field and the armed power action clear.
//! - Only the authenticator's success for the conversation in flight unlocks. Nothing else in
//!   this module produces [`Effect::Unlocked`].

use std::pin::Pin;

use futures::Stream;

use super::secret::Secret;

/// What the authenticator says during a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// It asks for an answer; `secret` hides what is typed (PAM's echo off).
    Prompt { text: String, secret: bool },
    /// A line to show (PAM's text info, "place your finger on the reader").
    Info(String),
    /// An error line to show (PAM's error message).
    Error(String),
    /// The conversation is over.
    Done(Outcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Success,
    /// Why, as the authenticator put it (shown only when the view asks for it).
    Failure(String),
}

/// One conversation with an authenticator: its events, and where answers go. Dropping it
/// ends the conversation (the PAM helper is killed).
pub struct Conversation {
    pub events: Pin<Box<dyn Stream<Item = Event> + Send>>,
    pub answers: futures::channel::mpsc::UnboundedSender<Option<Secret>>,
}

/// What checks a password: PAM in-session, greetd for the greeter, a fake in tests.
pub trait Backend: Send + Sync {
    /// Start a conversation for `user`.
    fn start(&self, user: &str) -> Conversation;
}

/// What the lock does after unlocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Target {
    #[default]
    Unlock,
    Poweroff,
    Reboot,
}

/// Where a conversation is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Nothing in flight; the field takes keys.
    Idle,
    /// Waiting on the authenticator.
    Checking,
    /// The authenticator asked again (not the first secret prompt): the field takes the answer.
    Asked { text: String, secret: bool },
}

/// What a question that is not the first password is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ask {
    /// The password that expired, again.
    Old,
    New,
    /// The new one a second time.
    Again,
    /// Anything else: a one-time code.
    Other,
}

impl Ask {
    /// From PAM's words, `pam_unix`'s and `pam_pwquality`'s among them ("New password: ",
    /// "Retype new password: ", "Current password: ").
    fn of(prompt: &str) -> Ask {
        let prompt = prompt.to_lowercase();
        // whose it is comes after "for", and any word can be a name
        let what = prompt.split(" for ").next().unwrap_or_default();
        let words: Vec<_> = what.split(|c: char| !c.is_alphanumeric() && c != '-').collect();
        let has = |any: &[&str]| words.iter().any(|w| any.contains(w));
        if !has(&["password"]) {
            Ask::Other
        } else if has(&["retype", "again", "repeat", "re-enter", "reenter", "confirm"]) {
            Ask::Again
        } else if has(&["current", "old"]) {
            Ask::Old
        } else if has(&["new"]) {
            Ask::New
        } else {
            Ask::Other
        }
    }

    /// Part of changing the password.
    pub fn changes(self) -> bool {
        self != Ask::Other
    }
}

/// What to do after a step.
#[derive(Debug)]
pub enum Effect {
    None,
    /// Start conversation number `serial`.
    Start(u64),
    /// Send this answer to the conversation in flight.
    Answer(Secret),
    /// End the conversation in flight without an answer.
    Cancel,
    /// Authenticated: do `target`. `password` is the answer that passed, kept only when asked
    /// for (the keyring), to be zeroed once used.
    Unlocked {
        target: Target,
        keep_awake: bool,
        password: Option<Secret>,
    },
}

/// The machine.
#[derive(Debug)]
pub struct Auth {
    /// What is typed now.
    pub typed: Secret,
    pub phase: Phase,
    /// The armed power action (reboot, shutdown), or unlock.
    pub target: Target,
    /// Ctrl was held on Enter: keep the screen awake after unlocking.
    pub keep_awake: bool,
    /// The last attempt failed; cleared by the next keystroke.
    pub failed: bool,
    /// The authenticator's reason for the last failure.
    pub failure: Option<String>,
    /// The last info or error line of the conversation in flight.
    pub info: Option<String>,
    /// That line is an error (PAM's error message).
    pub info_is_error: bool,
    /// What the conversation asked last beyond the first password; it stays while the answer is
    /// checked.
    pub ask: Option<Ask>,
    /// The login that just passed changed the password on the way.
    pub renewed: bool,
    /// Failed attempts since the lock came up.
    pub failures: u32,
    serial: u64,
    /// What Enter sent, until the first secret prompt takes it.
    pending: Option<Secret>,
    /// Enter was pressed on the new password's second line before it was asked for.
    sent_ahead: bool,
    /// The answer that went out, until the outcome; kept only with [`Auth::keep_password`].
    held: Option<Secret>,
    /// Hand the password over on success (`lock.security.unlockKeyring`).
    pub keep_password: bool,
}

impl Default for Auth {
    fn default() -> Self {
        Auth {
            typed: Secret::new(),
            phase: Phase::Idle,
            target: Target::Unlock,
            keep_awake: false,
            failed: false,
            failure: None,
            info: None,
            info_is_error: false,
            ask: None,
            renewed: false,
            failures: 0,
            serial: 0,
            pending: None,
            sent_ahead: false,
            held: None,
            keep_password: false,
        }
    }
}

impl Auth {
    /// The conversation in flight, if any.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Typing goes nowhere while the authenticator works, but for [`Auth::goes_on`].
    pub fn busy(&self) -> bool {
        self.phase == Phase::Checking
    }

    /// The new password is on its way and its second line, on screen with the first, will be
    /// asked for next: what is typed meanwhile is that line's.
    fn goes_on(&self) -> bool {
        self.busy() && self.ask == Some(Ask::New)
    }

    /// What is typed belongs to the second line, though it hasn't been asked for.
    pub fn ahead(&self) -> bool {
        self.goes_on() && !self.typed.is_empty()
    }

    fn takes_keys(&self) -> bool {
        !self.busy() || self.goes_on() && !self.sent_ahead
    }

    fn forget_typed(&mut self) {
        self.typed.clear();
        self.sent_ahead = false;
    }

    /// The prompt the field shows: the authenticator's question when it asked one, else
    /// `password`. Secret unless the authenticator said otherwise.
    pub fn prompt(&self) -> (String, bool) {
        match &self.phase {
            Phase::Asked { text, secret } => (clean_prompt(text), *secret),
            _ => ("password".into(), true),
        }
    }

    pub fn type_text(&mut self, text: &str) {
        if !self.takes_keys() || text.chars().any(char::is_control) {
            return;
        }
        if self.typed.push_str(text) {
            self.failed = false;
        }
    }

    pub fn backspace(&mut self) {
        if self.takes_keys() {
            self.typed.pop();
        }
    }

    /// Esc: clear the field (`LockSurface`'s Esc).
    pub fn clear(&mut self) {
        if !self.busy() || self.goes_on() {
            self.forget_typed();
        }
    }

    /// The ten-second timer: forget what was typed and the armed action.
    pub fn expire(&mut self) {
        if !self.busy() || self.goes_on() {
            self.forget_typed();
            self.target = Target::Unlock;
        }
    }

    /// Arm a power action, or disarm it when it is armed already.
    pub fn arm(&mut self, target: Target) {
        self.target = if self.target == target {
            Target::Unlock
        } else {
            target
        };
    }

    /// Enter. `ctrl`: keep the screen awake after unlocking.
    pub fn submit(&mut self, ctrl: bool) -> Effect {
        match &self.phase {
            Phase::Checking => {
                self.sent_ahead |= self.ahead();
                Effect::None
            }
            Phase::Idle => {
                self.serial += 1;
                self.keep_awake = ctrl;
                self.failed = false;
                self.failure = None;
                self.info = None;
                self.info_is_error = false;
                self.renewed = false;
                self.pending = Some(self.typed.take());
                self.phase = Phase::Checking;
                Effect::Start(self.serial)
            }
            Phase::Asked { .. } => {
                self.phase = Phase::Checking;
                if self.info_is_error {
                    // answered: it was about the last answer
                    self.info = None;
                    self.info_is_error = false;
                }
                let typed = self.typed.take();
                self.answer(typed)
            }
        }
    }

    fn answer(&mut self, answer: Secret) -> Effect {
        let out = answer.duplicate();
        if self.keep_password {
            self.held = Some(answer);
        }
        Effect::Answer(out)
    }

    /// An event of conversation `serial`. Events of any other conversation are dropped.
    pub fn event(&mut self, serial: u64, event: Event) -> Effect {
        if serial != self.serial || self.phase == Phase::Idle {
            return Effect::None;
        }
        match event {
            Event::Prompt { text, secret } => match self.pending.take() {
                // The first secret prompt takes what Enter sent.
                Some(typed) if secret => {
                    self.phase = Phase::Checking;
                    self.answer(typed)
                }
                // A visible prompt first (a user name, a code): ask, keep nothing typed.
                Some(mut typed) => {
                    typed.clear();
                    self.ask = Some(Ask::of(&text));
                    self.phase = Phase::Asked { text, secret };
                    Effect::None
                }
                None => {
                    let ask = Ask::of(&text);
                    let ahead = self.ahead() && ask == Ask::Again && secret;
                    let sent = std::mem::take(&mut self.sent_ahead);
                    if !ahead {
                        self.typed.clear();
                    }
                    self.ask = Some(ask);
                    self.phase = Phase::Asked { text, secret };
                    if ahead && sent {
                        self.submit(false)
                    } else {
                        Effect::None
                    }
                }
            },
            Event::Info(text) => {
                self.info = Some(text);
                self.info_is_error = false;
                Effect::None
            }
            Event::Error(text) => {
                self.info = Some(text);
                self.info_is_error = true;
                Effect::None
            }
            Event::Done(Outcome::Success) => {
                let password = self.held.take();
                let target = self.target;
                let keep_awake = self.keep_awake;
                let renewed = self.ask.is_some_and(Ask::changes);
                self.reset();
                self.renewed = renewed;
                Effect::Unlocked {
                    target,
                    keep_awake,
                    password,
                }
            }
            Event::Done(Outcome::Failure(why)) => {
                self.reset();
                self.failed = true;
                self.failures += 1;
                self.failure = Some(why).filter(|w| !w.is_empty());
                Effect::None
            }
        }
    }

    /// End the conversation in flight (the lock went away, or it is aborted).
    pub fn cancel(&mut self) -> Effect {
        if self.phase == Phase::Idle {
            return Effect::None;
        }
        self.reset();
        Effect::Cancel
    }

    /// Back to an empty field with no conversation; the failure note stays.
    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        self.forget_typed();
        self.pending = None;
        self.held = None;
        self.info = None;
        self.info_is_error = false;
        self.ask = None;
        self.renewed = false;
        self.keep_awake = false;
        self.target = Target::Unlock;
        // A late event of the old conversation must not count.
        self.serial += 1;
    }
}

/// A prompt as the field shows it: lower case, without its colon (`Password: ` → `password`).
pub fn clean_prompt(text: &str) -> String {
    let t = text.trim();
    let t = t.strip_suffix(':').unwrap_or(t).trim();
    if t.is_empty() {
        "password".into()
    } else {
        t.to_lowercase()
    }
}
