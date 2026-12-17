//! Wisp by pad: the processes page with the pad alone. The pad comes from the shell's pad route
//! (`haiiro_iced::pad::route`, portal plan J1): in gamepad mode, with Wisp's window focused, the
//! shell forwards the kit's commands; Wisp never opens the pads.
//!
//! The d-pad and the left stick move the cursor (left and right close and open a unit, as `h`
//! and `l`), the right stick scrolls, A opens or closes the unit, X lists the signals, Y steps
//! list / tree / by unit, Menu is priority, LB/RB switch the page, LT/RT the sort column, B
//! clears the marks and the filter. In the signal menu and the prompts the pad is the arrows,
//! Enter (A) and Esc (B); the second question takes A as yes and B as no. Pure: commands in, [`PadAct`]s out.

use std::time::Duration;

use haiiro_iced::pad::{Actions, Cmd, Dir};

use crate::keys::{Command, Sort, Step};

/// What is on top, for the mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctx {
    Main,
    /// The overview page: only the page switch does anything there.
    Overview,
    /// The signal or priority menu, or a prompt (nice value, filter).
    Asking,
    /// The second question ("asks twice"): A answers yes, B no.
    Confirm,
    /// The key list.
    Help,
}

/// How long the second question ignores A, so the A that picked the signal (or a held one)
/// does not answer it as well.
pub const ARM: Duration = Duration::from_millis(400);

/// Whether the second question, shown for `since`, takes A yet.
pub fn armed(since: Duration) -> bool {
    since >= ARM
}

/// What a pad command does in Wisp.
#[derive(Clone, Debug, PartialEq)]
pub enum PadAct {
    Run(Command),
    /// A key, as if typed (menus and prompts).
    Key(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    /// The letter `y`: yes to the second question.
    Yes,
}

/// Logical pixels of right stick scroll per row.
const ROW_PX: f32 = 30.;

/// Maps one pad command.
pub fn map(ctx: Ctx, cmd: &Cmd) -> Option<PadAct> {
    use PadAct::{Key as K, Run};
    Some(match ctx {
        Ctx::Overview => match cmd {
            Cmd::Tab(_) => Run(Command::Tab(None)),
            _ => return None,
        },
        Ctx::Help => match cmd {
            Cmd::B | Cmd::A => K(Key::Escape),
            _ => return None,
        },
        Ctx::Confirm => match cmd {
            Cmd::A => K(Key::Yes),
            Cmd::B => K(Key::Escape),
            _ => return None,
        },
        Ctx::Asking => match cmd {
            Cmd::Move(Dir::Up) | Cmd::Step(-1) => K(Key::Up),
            Cmd::Move(Dir::Down) | Cmd::Step(1) => K(Key::Down),
            Cmd::A => K(Key::Enter),
            Cmd::B => K(Key::Escape),
            _ => return None,
        },
        Ctx::Main => match cmd {
            Cmd::Move(Dir::Up) => Run(Command::Arrow(Step::Rows(-1))),
            Cmd::Move(Dir::Down) => Run(Command::Arrow(Step::Rows(1))),
            Cmd::Move(Dir::Left) => Run(Command::Close),
            Cmd::Move(Dir::Right) => Run(Command::Open { toggle: false }),
            Cmd::Scroll(px) => {
                let rows = (*px / ROW_PX).round().clamp(-50., 50.) as isize;
                if rows == 0 {
                    return None;
                }
                Run(Command::Arrow(Step::Rows(rows)))
            }
            Cmd::A => Run(Command::Open { toggle: true }),
            Cmd::B => Run(Command::Escape),
            Cmd::X => Run(Command::Signal(None)),
            Cmd::Y => Run(Command::Mode(None)),
            Cmd::Menu => Run(Command::Priority),
            Cmd::Tab(_) => Run(Command::Tab(None)),
            Cmd::Step(s) if *s < 0 => Run(Command::Sort(Sort::Prev)),
            Cmd::Step(_) => Run(Command::Sort(Sort::Next)),
            Cmd::HoldDone(_) => return None,
        },
    })
}

/// The hint strip in the status line, in place of the key hints.
pub fn hints(ctx: Ctx) -> Actions {
    match ctx {
        Ctx::Main => Actions::new()
            .moves("move")
            .a("open unit")
            .x("signal")
            .y("list / tree")
            .menu("priority")
            .triggers("sort")
            .b("clear"),
        Ctx::Overview => Actions::new().tabs("processes"),
        Ctx::Asking => Actions::new().moves("choose").a("pick").b("cancel"),
        Ctx::Confirm => Actions::new().a("yes").b("no"),
        Ctx::Help => Actions::new().b("close"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_by_pad() {
        let m = |c| map(Ctx::Main, &c);
        assert_eq!(
            m(Cmd::Move(Dir::Down)),
            Some(PadAct::Run(Command::Arrow(Step::Rows(1))))
        );
        assert_eq!(
            m(Cmd::Move(Dir::Right)),
            Some(PadAct::Run(Command::Open { toggle: false }))
        );
        assert_eq!(
            m(Cmd::Scroll(95.)),
            Some(PadAct::Run(Command::Arrow(Step::Rows(3))))
        );
        assert_eq!(m(Cmd::Scroll(4.)), None);
        assert_eq!(m(Cmd::X), Some(PadAct::Run(Command::Signal(None))));
        assert_eq!(m(Cmd::Step(-1)), Some(PadAct::Run(Command::Sort(Sort::Prev))));
        assert_eq!(m(Cmd::Tab(1)), Some(PadAct::Run(Command::Tab(None))));
    }

    #[test]
    fn menus_and_prompts_take_arrows_enter_and_esc() {
        let m = |c| map(Ctx::Asking, &c);
        assert_eq!(m(Cmd::Move(Dir::Down)), Some(PadAct::Key(Key::Down)));
        assert_eq!(m(Cmd::A), Some(PadAct::Key(Key::Enter)));
        assert_eq!(m(Cmd::B), Some(PadAct::Key(Key::Escape)));
        // nothing runs a command behind an open menu
        assert_eq!(m(Cmd::X), None);
        assert_eq!(map(Ctx::Help, &Cmd::B), Some(PadAct::Key(Key::Escape)));
    }

    #[test]
    fn the_second_question_is_answered_with_a_and_b() {
        // A is yes (it used to arrive as Enter, which closes the question: X4 #6)
        assert_eq!(map(Ctx::Confirm, &Cmd::A), Some(PadAct::Key(Key::Yes)));
        assert_eq!(map(Ctx::Confirm, &Cmd::B), Some(PadAct::Key(Key::Escape)));
        assert_eq!(map(Ctx::Confirm, &Cmd::X), None);
        assert_eq!(map(Ctx::Confirm, &Cmd::Move(Dir::Down)), None);
        // the hint strip names what the buttons do
        let h = format!("{:?}", hints(Ctx::Confirm));
        assert!(h.contains("yes") && h.contains("no"), "{h}");
        assert!(!h.contains("pick"), "{h}");
    }

    #[test]
    fn the_question_waits_before_it_takes_a() {
        // the A that picked the signal must not also answer the question it opened
        assert!(!armed(Duration::from_millis(0)));
        assert!(!armed(Duration::from_millis(399)));
        assert!(armed(Duration::from_millis(400)));
        assert_eq!(map(Ctx::Help, &Cmd::X), None);
        assert_eq!(
            map(Ctx::Overview, &Cmd::Tab(1)),
            Some(PadAct::Run(Command::Tab(None)))
        );
        assert_eq!(map(Ctx::Overview, &Cmd::X), None);
    }
}
