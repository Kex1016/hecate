//! The shell's on-screen keyboard for what is typed with the pad: prompts that take text, and
//! the file chooser's save name. In gamepad mode it opens with the field and closes with it.
//!
//! It is a panel of the shell (`hecate-shell msg osk open`), which types into the focused window
//! like any keyboard. Its View button puts it away and its Menu button is Enter and puts it away
//! too; the shell doesn't say so, but it keeps the pad for itself while the keyboard is up, so
//! a pad command that gets here means it is gone. Y brings it back.

#[cfg(not(test))]
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::mpsc;

use haiiro_iced::pad::{Actions, keyboard};

use super::App;
use super::nav::HEADER;
use super::prompt::Prompt;
use crate::pad;
use crate::portal::Focus;

/// The room it takes at the bottom of the screen: the keys, the panel's padding, its gap below.
const HEIGHT: f32 = keyboard::HEIGHT + 2. * 16. + 24.;
/// Rows of the list that stay in sight above it.
const KEEP_ROWS: f32 = 3.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// Nothing to type with the pad.
    #[default]
    Off,
    Up,
    /// Enter was pressed, so the keyboard may have put itself away.
    Entered,
    /// Something to type, and the keyboard was put away.
    Away,
}

#[derive(Default)]
pub struct Osk {
    state: State,
    /// What the shell was asked, for the tests.
    #[cfg(test)]
    pub asked: Vec<&'static str>,
}

impl Osk {
    fn set(&mut self, state: State) {
        if state == State::Up {
            self.ask("open");
        } else if state == State::Off && matches!(self.state, State::Up | State::Entered) {
            self.ask("close");
        }
        self.state = state;
    }

    #[cfg(test)]
    fn ask(&mut self, what: &'static str) {
        self.asked.push(what);
    }

    /// Asks the shell, one thing after the other.
    #[cfg(not(test))]
    fn ask(&mut self, what: &'static str) {
        static SHELL: OnceLock<mpsc::Sender<&'static str>> = OnceLock::new();
        let shell = SHELL.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            let work = move || {
                for what in rx {
                    let mut c = std::process::Command::new("hecate-shell");
                    c.args(["msg", "osk", what])
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null());
                    match c.status() {
                        Ok(s) if s.success() => {}
                        Ok(s) => tracing::warn!("the on-screen keyboard: {s}"),
                        Err(e) => tracing::warn!("the on-screen keyboard: hecate-shell: {e}"),
                    }
                }
            };
            let _ = std::thread::Builder::new().name("satchel-osk".into()).spawn(work);
            tx
        });
        let _ = shell.send(what);
    }
}

/// A window that closes takes its keyboard with it.
#[cfg(not(test))]
impl Drop for Osk {
    fn drop(&mut self) {
        if matches!(self.state, State::Up | State::Entered) {
            let mut c = std::process::Command::new("hecate-shell");
            let _ = c.args(["msg", "osk", "close"]).spawn();
        }
    }
}

impl App {
    /// Whether the pad needs a keyboard now.
    fn types_with_pad(&self) -> bool {
        self.pad.is_some()
            && match (&self.prompt, &self.chooser) {
                (Some(Prompt::Input { purpose, .. }), _) => pad::types(purpose),
                (Some(_), _) => false,
                (None, Some(c)) => {
                    self.menu.is_none()
                        && !c.done
                        && c.ask.kind == crate::portal::Kind::Save
                        && c.focus == Focus::Name
                }
                (None, None) => false,
            }
    }

    /// Opens or closes the keyboard, as what there is to type comes and goes.
    pub fn settle_osk(&mut self) {
        match (self.types_with_pad(), self.osk.state) {
            (true, State::Off | State::Entered) => self.osk.set(State::Up),
            (true, State::Up | State::Away) | (false, State::Off) => {}
            (false, _) => self.osk.set(State::Off),
        }
    }

    /// Enter was pressed: the keyboard's own Enter puts it away, so it opens again if there is
    /// still something to type (a name that is taken, a password after an address).
    pub fn osk_entered(&mut self) {
        if self.osk.state == State::Up {
            self.osk.state = State::Entered;
        }
    }

    /// A pad command got here: the shell's keyboard no longer takes the pad.
    pub fn osk_gone(&mut self) {
        if self.osk.state == State::Up {
            self.osk.state = State::Away;
        }
    }

    /// Y: brings the keyboard back. False when there is nothing to type.
    pub fn osk_again(&mut self) -> bool {
        let types = self.types_with_pad();
        if types {
            self.osk.set(State::Up);
        }
        types
    }

    /// The room left free for it at the bottom of the window, under the `bottom` lines. Where
    /// the window is on the screen isn't known: this is right for one that reaches down to its
    /// edge, and too much for one that floats higher.
    pub fn osk_room(&self, bottom: f32) -> f32 {
        if self.osk.state != State::Up {
            return 0.;
        }
        let spare = self.size.height - HEADER - bottom - KEEP_ROWS * self.row_h;
        HEIGHT.min(spare).max(0.)
    }

    /// The pad's hints beside something to type, while the keyboard is away.
    pub fn osk_hints(&self) -> Option<Actions> {
        (self.osk.state == State::Away && self.prompt.is_some())
            .then(|| Actions::new().a("done").b("cancel").y("keyboard"))
    }
}

#[cfg(test)]
mod tests {
    use haiiro_iced::pad::route::Routed;
    use haiiro_iced::pad::{Cmd, Kind};

    use super::super::Message;
    use super::super::rig::Rig;
    use super::*;

    fn pad(rig: &mut Rig, r: Routed) {
        let _ = rig.app.update(Message::Route(r));
    }

    /// Enter, as the on-screen keyboard's Menu button types it.
    fn enter(rig: &mut Rig) {
        let _ = rig.app.update(Message::Key {
            key: iced_key(),
            modified: iced_key(),
            mods: Default::default(),
            text: None,
            repeat: false,
        });
    }

    fn iced_key() -> haiiro_iced::iced::keyboard::Key {
        haiiro_iced::iced::keyboard::Key::Named(haiiro_iced::iced::keyboard::key::Named::Enter)
    }

    fn files() -> Rig {
        Rig::new(|d| {
            std::fs::write(d.join("a.txt"), "a").unwrap();
            std::fs::write(d.join("b.txt"), "b").unwrap();
        })
    }

    #[test]
    fn the_keyboard_comes_with_a_prompt_and_goes_with_it() {
        let mut rig = files();
        rig.app.row_h = 24.;
        let _ = rig
            .app
            .update(Message::Resized(haiiro_iced::iced::Size::new(1280., 800.)));
        // with a keyboard in hand there is none
        rig.on("a.txt");
        rig.keys("r");
        rig.app.settle_osk();
        assert!(rig.asked().is_some() && rig.app.osk.asked.is_empty());
        rig.keys("<Esc> <Esc>");

        pad(&mut rig, Routed::On(Kind::One));
        assert!(rig.app.osk.asked.is_empty());
        let rows = rig.app.rows();
        // View is find
        pad(&mut rig, Routed::View);
        assert!(rig.asked().is_some());
        assert_eq!(rig.app.osk.asked, ["open"]);
        assert!(rig.app.rows() < rows && rig.app.rows() >= 3);
        // put away on the keyboard itself: the next command tells, and Y brings it back
        pad(&mut rig, Routed::Cmd(Cmd::Move(haiiro_iced::pad::Dir::Down)));
        assert_eq!(rig.app.osk.asked, ["open"]);
        assert!(rig.app.osk_hints().is_some() && rig.app.osk_room(0.) == 0.);
        pad(&mut rig, Routed::Cmd(Cmd::Y));
        assert_eq!(rig.app.osk.asked, ["open", "open"]);
        // B ends the prompt
        pad(&mut rig, Routed::Cmd(Cmd::B));
        if rig.app.prompt.is_some() {
            pad(&mut rig, Routed::Cmd(Cmd::B));
        }
        assert!(rig.app.prompt.is_none());
        assert_eq!(rig.app.osk.state, State::Off);
        assert_eq!(rig.app.rows(), rows);
    }

    #[test]
    fn a_name_that_is_taken_opens_the_keyboard_again() {
        let mut rig = files();
        rig.on("a.txt");
        pad(&mut rig, Routed::On(Kind::One));
        rig.keys("r");
        rig.app.settle_osk();
        match &mut rig.app.prompt {
            Some(Prompt::Input { line, .. }) => line.set("b.txt".into()),
            p => panic!("{p:?}"),
        }
        enter(&mut rig);
        assert!(rig.asked().is_some(), "it still asks: {}", rig.notice());
        assert_eq!(rig.app.osk.asked, ["open", "open"]);
        match &mut rig.app.prompt {
            Some(Prompt::Input { line, .. }) => line.set("c.txt".into()),
            p => panic!("{p:?}"),
        }
        enter(&mut rig);
        assert!(rig.asked().is_none());
        assert_eq!(rig.app.osk.asked, ["open", "open", "close"]);
        rig.idle();
        assert!(rig.at("c.txt").exists());
    }

    #[test]
    fn the_save_name_can_be_typed_with_the_pad() {
        let mut rig = files();
        let ask = r#"{"version":1,"kind":"save","app_id":"app.zen","app_name":"Zen","parent_window":"",
            "title":"Save","accept_label":"","modal":true,"multiple":false,"directory":false,
            "filters":[],"choices":[],"folder":"","name":"plan.pdf","file":"","files":[]}"#;
        let ask = crate::portal::Ask::read(ask.as_bytes()).unwrap();
        rig.app.chooser = Some(crate::portal::Chooser::new(ask, Vec::new()));
        pad(&mut rig, Routed::On(Kind::One));
        assert_eq!(rig.app.osk.asked, ["open"]);
        // the list can be walked with it away, and Y is the keyboard, not the menu
        pad(&mut rig, Routed::Cmd(Cmd::Move(haiiro_iced::pad::Dir::Down)));
        assert_eq!(rig.app.tab().cursor, 1);
        pad(&mut rig, Routed::Cmd(Cmd::Y));
        assert!(rig.app.menu.is_none());
        assert_eq!(rig.app.osk.asked, ["open", "open"]);
        // done choosing: it goes
        rig.app.chooser.as_mut().unwrap().done = true;
        rig.app.settle_osk();
        assert_eq!(rig.app.osk.asked, ["open", "open", "close"]);
    }

    #[test]
    fn leaving_gamepad_mode_closes_it() {
        let mut rig = files();
        pad(&mut rig, Routed::On(Kind::One));
        pad(&mut rig, Routed::View);
        pad(&mut rig, Routed::Off);
        assert_eq!(rig.app.osk.asked, ["open", "close"]);
        assert!(rig.asked().is_some(), "the prompt stays for the keyboard");
    }
}
