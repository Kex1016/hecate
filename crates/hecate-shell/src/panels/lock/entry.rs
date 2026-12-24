//! How somebody without a keyboard gets in: by touch or with a pad, on the lock and the login
//! screen alike.
//!
//! Both end in the kit's two-stick keyboard ([`keyboard`]). A finger on the password line opens it
//! with every key a tap; A on the password opens it for the sticks. The pad's D-pad (or left
//! stick) walks the [`Spot`]s: the users, the password, the session, the power buttons. A key on a
//! real keyboard puts it all away.
//!
//! Steam's desktop layout turns a pad into a keyboard and a mouse as well, so each press also comes
//! as a key or a click. Those within [`ECHO`] of a pad's button are that press again, not a hand.
//!
//! [`Entry`] only says what was meant ([`Do`]); the screen does it with the same code its keys
//! run, so nothing logs in or unlocks another way.

use std::time::Instant;

use haiiro_iced::iced::keyboard::key::Physical;
use haiiro_iced::pad::{self, Cmd, Dir, Input, Kind, keyboard};

pub use crate::services::gamepad::mode::ECHO;

/// What the person has their hands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Way {
    #[default]
    Keys,
    Touch,
    Pad,
}

/// Where the pad is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Spot {
    User(usize),
    #[default]
    Password,
    Session,
    /// sleep, reboot, shut down
    Power(usize),
}

/// How many power buttons there are.
pub const POWER: usize = 3;

/// What the screen has for the pad to walk over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reach {
    /// The user tiles (none on the lock), and the one in use.
    pub users: usize,
    pub user: usize,
    /// There is a choice of sessions.
    pub sessions: bool,
}

/// What to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Type(String),
    Backspace,
    Submit,
    /// B with nothing open: Esc.
    Back,
    User(usize),
    /// The session before (-1) or after (1).
    Session(isize),
    Power(usize),
}

#[derive(Debug, Default)]
pub struct Entry {
    pub way: Way,
    pub spot: Spot,
    keyboard: keyboard::Keyboard,
    nav: pad::Pad,
    /// When a pad's button last went down or up.
    heard: Option<Instant>,
    /// The key that came with it, until it goes up: Backspace repeats for as long as it is held.
    echo: Option<Physical>,
}

impl Entry {
    pub fn keyboard(&self) -> &keyboard::Keyboard {
        &self.keyboard
    }

    /// Which pad, for the glyphs.
    pub fn kind(&self) -> Kind {
        self.nav.kind()
    }

    pub fn set_kind(&mut self, kind: Kind) {
        self.nav.set_kind(kind);
    }

    /// Everything that decides what is drawn, for the stamp.
    pub fn drawn(&self) -> (Way, Spot, bool, keyboard::Layer, [u32; 4], Kind) {
        (
            self.way,
            self.spot,
            self.keyboard.is_open(),
            self.keyboard.model().layer(),
            self.keyboard.sticks().map(f32::to_bits),
            self.nav.kind(),
        )
    }

    /// A key was pressed on a real keyboard.
    pub fn typed(&mut self) {
        self.away();
        self.way = Way::Keys;
    }

    /// A pad's input, before anything else is made of it. A stick doesn't count: one that drifts
    /// would keep the keyboard out.
    pub fn hears(&mut self, input: Input, at: Instant) {
        if matches!(input, Input::Pressed(_) | Input::Released(_)) {
            self.heard = Some(at);
        }
    }

    /// Whether a click now is a pad's press again.
    pub fn echoes(&self) -> bool {
        self.heard.is_some_and(|at| at.elapsed() < ECHO)
    }

    /// Whether this key is.
    pub fn echoes_key(&mut self, key: &Physical) -> bool {
        if self.echoes() {
            self.echo = Some(*key);
        }
        self.echo == Some(*key)
    }

    pub fn key_up(&mut self, key: &Physical) {
        self.echo.take_if(|k| k == key);
    }

    /// The keys that are down go up elsewhere.
    pub fn keys_left(&mut self) {
        self.echo = None;
    }

    /// Tests: pretend the pad was last heard `ago`.
    #[cfg(test)]
    pub fn pad_was(&mut self, ago: std::time::Duration) {
        self.heard = Instant::now().checked_sub(ago);
    }

    /// The keyboard goes and the pad is back on the password (another user, a new lock).
    pub fn away(&mut self) {
        self.keyboard.close();
        self.nav.release_all();
        self.spot = Spot::Password;
    }

    /// The screen wants another answer: whoever is at it without keys goes on typing.
    pub fn again(&mut self) {
        if self.way != Way::Keys {
            self.spot = Spot::Password;
            self.keyboard.open();
        }
    }

    /// A finger on the password line.
    pub fn touched(&mut self) {
        self.away();
        self.way = Way::Touch;
        self.keyboard.open();
    }

    pub fn tap(&mut self, tap: keyboard::Tap) -> Option<Do> {
        self.keyboard.tap(tap).and_then(done)
    }

    pub fn pad(&mut self, input: Input, now: Instant, reach: Reach) -> Vec<Do> {
        if self.way != Way::Pad {
            // Picking the pad up shows its layout and does nothing else.
            if matches!(input, Input::Pressed(_)) {
                self.away();
                self.way = Way::Pad;
            }
            return Vec::new();
        }
        if self.keyboard.is_open() {
            return self.keyboard.input(input).into_iter().filter_map(done).collect();
        }
        self.nav
            .input(input, now)
            .into_iter()
            .filter_map(|cmd| self.command(cmd, reach))
            .collect()
    }

    fn command(&mut self, cmd: Cmd, reach: Reach) -> Option<Do> {
        match (cmd, self.spot) {
            (Cmd::Move(dir), at) => {
                if let (Spot::Session, Dir::Left | Dir::Right) = (at, dir) {
                    return Some(Do::Session(if dir == Dir::Left { -1 } else { 1 }));
                }
                self.spot = go(at, dir, reach);
                None
            }
            (Cmd::Menu, _) => Some(Do::Submit),
            (Cmd::A, Spot::Password) => {
                self.keyboard.open();
                // A comes up on the keyboard
                self.nav.release_all();
                None
            }
            (Cmd::A, Spot::User(i)) => {
                self.spot = Spot::Password;
                Some(Do::User(i))
            }
            (Cmd::A, Spot::Session) => Some(Do::Session(1)),
            (Cmd::A, Spot::Power(i)) => {
                // some of them ask for the password first
                self.spot = Spot::Password;
                Some(Do::Power(i))
            }
            (Cmd::B, _) => {
                self.spot = Spot::Password;
                Some(Do::Back)
            }
            _ => None,
        }
    }
}

/// One step of the D-pad: rows from the users down to the power buttons.
fn go(at: Spot, dir: Dir, reach: Reach) -> Spot {
    let last = |n: usize| n.saturating_sub(1);
    match (at, dir) {
        (Spot::User(i), Dir::Left) => Spot::User(i.saturating_sub(1)),
        (Spot::User(i), Dir::Right) => Spot::User((i + 1).min(last(reach.users))),
        (Spot::User(_), Dir::Down) => Spot::Password,
        (Spot::Password, Dir::Up) if reach.users > 0 => Spot::User(reach.user.min(last(reach.users))),
        (Spot::Password, Dir::Down) if reach.sessions => Spot::Session,
        (Spot::Password | Spot::Session, Dir::Down) => Spot::Power(0),
        (Spot::Session, Dir::Up) => Spot::Password,
        (Spot::Power(i), Dir::Left) => Spot::Power(i.saturating_sub(1)),
        (Spot::Power(i), Dir::Right) => Spot::Power((i + 1).min(last(POWER))),
        (Spot::Power(_), Dir::Up) if reach.sessions => Spot::Session,
        (Spot::Power(_), Dir::Up) => Spot::Password,
        _ => at,
    }
}

/// What a key of the keyboard means here: a password has no caret to move.
fn done(key: keyboard::Key) -> Option<Do> {
    match key {
        keyboard::Key::Text(t) => Some(Do::Type(t)),
        keyboard::Key::Backspace => Some(Do::Backspace),
        keyboard::Key::Enter => Some(Do::Submit),
        keyboard::Key::Close
        | keyboard::Key::Caret(_)
        | keyboard::Key::Control(_)
        | keyboard::Key::Named(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use haiiro_iced::pad::keyboard::{Half, Tap};
    use haiiro_iced::pad::{Axis, Button};

    use super::*;

    const THREE: Reach = Reach {
        users: 3,
        user: 1,
        sessions: true,
    };

    fn push(e: &mut Entry, b: Button, reach: Reach) -> Vec<Do> {
        let now = Instant::now();
        let mut out = e.pad(Input::Pressed(b), now, reach);
        out.extend(e.pad(Input::Released(b), now, reach));
        out
    }

    #[test]
    fn the_first_press_only_shows_the_pad_s_layout() {
        let mut e = Entry::default();
        assert_eq!(push(&mut e, Button::Menu, THREE), []);
        assert_eq!(e.way, Way::Pad);
        assert_eq!(push(&mut e, Button::Menu, THREE), [Do::Submit]);
        e.typed();
        assert_eq!(e.way, Way::Keys);
        let _ = e.pad(Input::Axis(Axis::LeftX, 0.4), Instant::now(), THREE);
        assert_eq!(e.way, Way::Keys, "a stick that drifts is not a hand");
    }

    #[test]
    fn the_d_pad_walks_users_password_session_and_power() {
        let mut e = Entry {
            way: Way::Pad,
            ..Entry::default()
        };
        for (b, spot) in [
            (Button::Up, Spot::User(1)),
            (Button::Right, Spot::User(2)),
            (Button::Right, Spot::User(2)),
            (Button::Down, Spot::Password),
            (Button::Down, Spot::Session),
            (Button::Down, Spot::Power(0)),
            (Button::Right, Spot::Power(1)),
            (Button::Up, Spot::Session),
        ] {
            assert_eq!(push(&mut e, b, THREE), [], "{b:?}");
            assert_eq!(e.spot, spot, "{b:?}");
        }
        assert_eq!(push(&mut e, Button::Right, THREE), [Do::Session(1)]);
        e.spot = Spot::User(2);
        assert_eq!(push(&mut e, Button::A, THREE), [Do::User(2)]);
        assert_eq!(e.spot, Spot::Password);
        // the lock: no users, no sessions
        let lock = Reach::default();
        push(&mut e, Button::Up, lock);
        assert_eq!(e.spot, Spot::Password);
        push(&mut e, Button::Down, lock);
        assert_eq!(e.spot, Spot::Power(0));
        assert_eq!(push(&mut e, Button::B, lock), [Do::Back]);
        assert_eq!(e.spot, Spot::Password);
    }

    #[test]
    fn a_on_the_password_opens_the_keyboard_and_menu_submits() {
        let mut e = Entry {
            way: Way::Pad,
            ..Entry::default()
        };
        assert_eq!(push(&mut e, Button::A, THREE), [], "it opens, it types nothing");
        assert!(e.keyboard().is_open());
        // at rest the sticks are on d and k
        assert_eq!(push(&mut e, Button::LB, THREE), [Do::Type("d".into())]);
        assert_eq!(push(&mut e, Button::A, THREE), [Do::Type("k".into())]);
        assert_eq!(push(&mut e, Button::B, THREE), [Do::Backspace]);
        assert_eq!(push(&mut e, Button::Left, THREE), [], "no caret in a password");
        assert_eq!(push(&mut e, Button::Menu, THREE), [Do::Submit]);
        assert!(!e.keyboard().is_open());
        assert_eq!(push(&mut e, Button::Menu, THREE), [Do::Submit], "closed too");
        e.again();
        assert!(e.keyboard().is_open(), "the next question goes on with the pad");
        assert_eq!(push(&mut e, Button::View, THREE), []);
        assert!(!e.keyboard().is_open());
        push(&mut e, Button::A, THREE);
        assert!(e.keyboard().is_open(), "again");
    }

    #[test]
    fn a_finger_opens_it_and_a_real_key_puts_it_away() {
        let mut e = Entry::default();
        assert_eq!(e.tap(Tap::Space), None, "closed");
        e.again();
        assert!(!e.keyboard().is_open(), "somebody with a keyboard never sees it");
        e.touched();
        assert_eq!(e.tap(Tap::Key(Half::Left, 0)), Some(Do::Type("q".into())));
        assert_eq!(e.tap(Tap::Backspace), Some(Do::Backspace));
        assert_eq!(e.tap(Tap::Close), None);
        assert_eq!(e.way, Way::Touch);
        e.touched();
        e.typed();
        assert!(!e.keyboard().is_open());
    }
}
