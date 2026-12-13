//! The pad reading layout (ScribePad board): reading works with the pad alone. The right stick
//! and the left stick scroll, X goes to the next match, Menu opens find, Y
//! selects the line and copies it, A puts the caret on the line to edit there (the two-stick
//! keyboard, W2's, types), LB/RB switch tabs, B closes the tab.
//!
//! The board's find button is Menu here: the kit's pad layer hands View to the shell.
//!
//! Pure: pad commands in, [`Action`]s out. Nothing feeds it pad input yet: no route takes pad
//! events from the shell to an app window (asked of David with E2's hand-back), so the app keeps
//! the mapping and the hint strip ready and draws them only when [`PadView::on`].

use haiiro_iced::pad::{Actions, Cmd, Dir};

/// What a pad command does in Scribe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Rows to scroll (negative is up).
    Scroll(i64),
    NextMatch,
    Find,
    /// Select the line and copy it.
    CopyLine,
    /// The caret on this line, insert mode (the pad keyboard opens on its own).
    EditHere,
    /// Previous (-1) or next (+1) tab.
    Tab(i32),
    Close,
}

/// Rows a stick step or d-pad press scrolls.
const STEP: i64 = 3;

/// Maps one pad command.
pub fn action(cmd: &Cmd) -> Option<Action> {
    Some(match cmd {
        Cmd::Move(Dir::Up) => Action::Scroll(-STEP),
        Cmd::Move(Dir::Down) => Action::Scroll(STEP),
        // The right stick: logical pixels, a row is 20.
        Cmd::Scroll(px) if px.abs() >= 1.0 => Action::Scroll((*px / 20.0).round().clamp(-50.0, 50.0) as i64),
        Cmd::X => Action::NextMatch,
        Cmd::Menu => Action::Find,
        Cmd::Y => Action::CopyLine,
        Cmd::A => Action::EditHere,
        Cmd::Tab(-1) => Action::Tab(-1),
        Cmd::Tab(1) => Action::Tab(1),
        Cmd::B => Action::Close,
        _ => return None,
    })
}

/// The hint strip under the text (the header draws LB/RB beside the tabs).
pub fn hints() -> Actions {
    Actions::new()
        .moves("scroll")
        .x("next match")
        .y("select and copy")
        .a("edit here")
        .menu("find")
        .b("close")
}

/// Whether the pad layout is drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct PadView {
    pub on: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_keys() {
        assert_eq!(action(&Cmd::Scroll(60.0)), Some(Action::Scroll(3)));
        assert_eq!(action(&Cmd::Scroll(0.2)), None);
        assert_eq!(action(&Cmd::Move(Dir::Down)), Some(Action::Scroll(STEP)));
        assert_eq!(action(&Cmd::Move(Dir::Up)), Some(Action::Scroll(-STEP)));
        assert_eq!(action(&Cmd::X), Some(Action::NextMatch));
        assert_eq!(action(&Cmd::Tab(1)), Some(Action::Tab(1)));
        assert_eq!(action(&Cmd::B), Some(Action::Close));
        assert_eq!(action(&Cmd::Move(Dir::Left)), None);
    }
}
