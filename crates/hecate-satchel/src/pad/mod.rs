//! Satchel's pad layout (the SatchelPad board): what each pad command does, as the commands the
//! keymap runs, and the hint strip that says so.
//!
//! A opens, B goes up a folder, X selects, Y opens the actions (the context menu, every entry
//! one press), Menu the places list (goto), View finds, LB/RB switch tabs, LT/RT page, the
//! right stick scrolls the preview. Rename and find type on the kit's two-stick keyboard
//! ([`haiiro_iced::pad::Keyboard`]).
//!
//! **No input source yet.** Nothing routes a pad's input to a normal app window: the shell
//! keeps the pad for itself (plan gap raised by E2; David is choosing the route, recommended:
//! the shell forwards pad events to the focused app over IPC). Until then this is the mapping
//! and the hints alone, tested, and the app runs nothing from it.

#![cfg_attr(not(test), allow(dead_code))]

use haiiro_iced::pad::{Actions, Cmd, Dir};

use hecate_keys::Action;
use hecate_satchel::core::keys::Command;

/// What a pad command does in the file list.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// The same as a key's command (`run` as the keymap writes it).
    Run(&'static str),
    /// Y: the actions (the context menu on the cursor's row).
    Actions,
    /// Menu: the places (goto's list, as a menu to move through).
    Places,
    /// The right stick: scroll the preview by this many pixels.
    Scroll(f32),
}

/// The pad's View button (the kit leaves it to the app): find, on the keyboard.
pub const VIEW: Act = Act::Run("find --smart");

/// What `cmd` does while the file list has the focus.
pub fn act(cmd: &Cmd) -> Option<Act> {
    Some(match cmd {
        Cmd::Move(Dir::Up) => Act::Run("arrow -1"),
        Cmd::Move(Dir::Down) => Act::Run("arrow 1"),
        // two columns: left is the folder above, right walks in
        Cmd::Move(Dir::Left) => Act::Run("leave"),
        Cmd::Move(Dir::Right) => Act::Run("enter"),
        Cmd::A => Act::Run("open"),
        Cmd::B => Act::Run("leave"),
        Cmd::X => Act::Run("toggle"),
        Cmd::Y => Act::Actions,
        Cmd::Menu => Act::Places,
        Cmd::Tab(-1) => Act::Run("tab_switch -1 --relative"),
        Cmd::Tab(_) => Act::Run("tab_switch 1 --relative"),
        Cmd::Step(-1) => Act::Run("arrow -100%"),
        Cmd::Step(_) => Act::Run("arrow 100%"),
        Cmd::Scroll(px) => Act::Scroll(*px),
        Cmd::HoldDone(_) => return None,
    })
}

/// The keymap command an [`Act::Run`] is.
pub fn command(run: &str) -> Option<Command> {
    let a = Action::parse(run).ok()?;
    Command::parse("mgr", &a).ok()
}

/// The hint strip under the file list, as the board has it.
pub fn hints() -> Actions {
    Actions::new()
        .a("open")
        .b("up a folder")
        .x("select")
        .y("actions")
        .menu("go to")
        .tabs("tabs")
        .triggers("page")
}

/// The hint strip while a menu (actions, places) is open.
pub fn menu_hints() -> Actions {
    Actions::new().moves("move").a("choose").b("close")
}

/// Whether a prompt takes typed text, so the pad opens the keyboard for it (rename, find,
/// create, go to a path, connect). Yes/no and pick prompts are answered with A and B.
pub fn types(purpose: &crate::ui::prompt::InputFor) -> bool {
    use crate::ui::prompt::InputFor;
    !matches!(purpose, InputFor::BulkCommand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::pad::Id;

    #[test]
    fn every_pad_command_is_a_command_satchel_has() {
        let cmds = [
            Cmd::Move(Dir::Up),
            Cmd::Move(Dir::Down),
            Cmd::Move(Dir::Left),
            Cmd::Move(Dir::Right),
            Cmd::A,
            Cmd::B,
            Cmd::X,
            Cmd::Tab(-1),
            Cmd::Tab(1),
            Cmd::Step(-1),
            Cmd::Step(1),
        ];
        for c in cmds {
            let Some(Act::Run(run)) = act(&c) else {
                panic!("{c:?} runs no command");
            };
            assert!(command(run).is_some(), "{c:?}: {run} doesn't parse");
        }
        let Act::Run(find) = VIEW else { unreachable!() };
        assert!(matches!(command(find), Some(Command::Find { .. })));
    }

    #[test]
    fn the_board_layout() {
        assert_eq!(act(&Cmd::A), Some(Act::Run("open")));
        assert_eq!(act(&Cmd::B), Some(Act::Run("leave")));
        assert_eq!(act(&Cmd::Y), Some(Act::Actions));
        assert_eq!(act(&Cmd::Menu), Some(Act::Places));
        assert_eq!(act(&Cmd::Scroll(40.)), Some(Act::Scroll(40.)));
        assert_eq!(act(&Cmd::HoldDone(Id::new("x"))), None);
        assert!(matches!(
            command("tab_switch 1 --relative"),
            Some(Command::TabSwitch {
                index: 1,
                relative: true
            })
        ));
        let strip = hints();
        let list = strip.list(haiiro_iced::pad::Kind::One);
        let words: Vec<&str> = list.iter().map(|(_, w)| *w).collect();
        for w in ["open", "up a folder", "select", "actions", "go to", "page"] {
            assert!(words.contains(&w), "{w} missing from {words:?}");
        }
    }

    #[test]
    fn menus_and_text_prompts_have_their_own_hints() {
        use crate::ui::prompt::InputFor;
        let strip = menu_hints();
        assert_eq!(strip.list(haiiro_iced::pad::Kind::One).len(), 3);
        assert!(types(&InputFor::Cd));
        assert!(types(&InputFor::Connect { remember: true }));
        assert!(!types(&InputFor::BulkCommand));
    }
}
