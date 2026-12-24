//! What a key of Seance's can do here, by the names the keymap file has for it.

use hecate_keys::Action;

use super::reader::{Along, Kind, Step};

/// Something to do in the tab in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// `scroll`: single keys move through what was printed.
    Scroll,
    /// `back`: one mode back, to the prompt in the end.
    Back,
    /// `move line 1`, `move page -1`, `move top`, `move bottom`, and `command 1` or `command -1` to the
    /// next one or the one before. From the prompt they begin scroll mode, and `scroll page -1` is the
    /// same as `move page -1`.
    Step(Step),
    /// `move char 1`, `move word -1`, `move start`, `move end`: along the line.
    Along(Along),
    /// `find`: asks for what to find.
    Find,
    /// `match -1` is older, `match 1` newer: to the next place it was found.
    Go { older: bool },
    /// `keep`: leaves the find line, and what was found stays lit.
    Keep,
    /// `find regex`, `find case`, `find word`.
    Toggle(Chip),
    /// `find selection`.
    FindSelection,
    /// `select`, `select lines`, `select block`.
    Select(Kind),
    /// `output`: selects what this command printed.
    SelectOutput,
    /// `copy output`: what this command printed, or at the prompt what the last one did.
    CopyOutput,
    /// `edit`: opens it in Scribe.
    EditOutput,
    /// `copy`, `copy joined`: as one line.
    Copy { one_line: bool },
    /// `paste`, `paste primary`: what is selected somewhere.
    Paste { selection: bool },
    /// `links`.
    Links,
    /// `forget`: throws away the lines above the screen.
    Forget,
    /// `reset`.
    Reset,
}

/// How to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Regex,
    Case,
    Word,
}

/// Why a line of the keymap is no [`Command`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// No command here has this name.
    Unknown,
    /// One has, but not with these words after it. This says what is wrong with them.
    Invalid(String),
}

/// The names [`Command::parse`] knows.
pub const NAMES: [&str; 16] = [
    "scroll", "back", "move", "command", "find", "match", "keep", "select", "output", "edit", "copy",
    "paste", "links", "forget", "reset", "escape",
];

impl Command {
    /// The command of a line in the keymap.
    pub fn parse(action: &Action) -> Result<Command, Wrong> {
        let arg = action.arg(0);
        let invalid = |why: String| Err(Wrong::Invalid(why));
        let other = |of: &str| {
            let what = arg.unwrap_or_default();
            invalid(format!("{} takes {of}, not \"{what}\"", action.name))
        };
        let number = |at: usize| match action.arg(at).map(|n| n.trim_start_matches('+').parse::<i32>()) {
            None => Ok(1),
            Some(Ok(n)) if n != 0 && n.abs() <= 10_000 => Ok(n),
            Some(_) => {
                let what = action.arg(at).unwrap_or_default();
                Err(Wrong::Invalid(format!("\"{what}\" is no number to go by")))
            }
        };
        let alone = |command| match arg {
            None => Ok(command),
            Some(_) => other("nothing"),
        };
        let name = action.name.as_str();
        match name {
            "scroll" if arg.is_none() => Ok(Command::Scroll),
            "scroll" | "move" => {
                let along = |on, back| {
                    let on = if number(1)? > 0 { on } else { back };
                    Ok(Command::Along(on))
                };
                match arg {
                    Some("line") => number(1).map(|n| Command::Step(Step::Lines(n))),
                    Some("page") => number(1).map(|n| Command::Step(Step::Pages(n))),
                    Some("top") => Ok(Command::Step(Step::Oldest)),
                    Some("bottom") => Ok(Command::Step(Step::Newest)),
                    Some("char") => along(Along::Right, Along::Left),
                    Some("word") => along(Along::WordOn, Along::WordBack),
                    Some("start") => Ok(Command::Along(Along::Start)),
                    Some("end") => Ok(Command::Along(Along::End)),
                    _ => other("line, page, top, bottom, char, word, start or end"),
                }
            }
            "command" => number(0).map(|n| Command::Step(Step::Commands(n))),
            "match" => number(0).map(|n| Command::Go { older: n < 0 }),
            "find" => match arg {
                None => Ok(Command::Find),
                Some("regex") => Ok(Command::Toggle(Chip::Regex)),
                Some("case") => Ok(Command::Toggle(Chip::Case)),
                Some("word") => Ok(Command::Toggle(Chip::Word)),
                Some("selection") => Ok(Command::FindSelection),
                Some(_) => other("regex, case, word or selection"),
            },
            "select" => match arg {
                None => Ok(Command::Select(Kind::Letters)),
                Some("lines") => Ok(Command::Select(Kind::Lines)),
                Some("block") => Ok(Command::Select(Kind::Block)),
                Some(_) => other("lines or block"),
            },
            "copy" => match arg {
                None => Ok(Command::Copy { one_line: false }),
                Some("joined") => Ok(Command::Copy { one_line: true }),
                Some("output") => Ok(Command::CopyOutput),
                Some(_) => other("joined or output"),
            },
            "paste" => match arg {
                None => Ok(Command::Paste { selection: false }),
                Some("primary") => Ok(Command::Paste { selection: true }),
                Some(_) => other("primary"),
            },
            "back" | "escape" => alone(Command::Back),
            "keep" => alone(Command::Keep),
            "output" => alone(Command::SelectOutput),
            "edit" => alone(Command::EditOutput),
            "links" => alone(Command::Links),
            "forget" => alone(Command::Forget),
            "reset" => alone(Command::Reset),
            _ => Err(Wrong::Unknown),
        }
    }

    /// A key that is held down goes on doing it.
    pub fn repeats(&self) -> bool {
        match self {
            Command::Step(step) => !matches!(step, Step::Oldest | Step::Newest),
            Command::Along(along) => !matches!(along, Along::Start | Along::End),
            Command::Go { .. } => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, Wrong> {
        Command::parse(&Action::parse(line).unwrap())
    }

    #[test]
    fn every_name_is_a_command() {
        for name in NAMES {
            let line = if name == "move" { "move line" } else { name };
            assert!(parse(line).is_ok(), "{name}");
        }
        for (line, command) in [
            ("move line -1", Command::Step(Step::Lines(-1))),
            ("move bottom", Command::Step(Step::Newest)),
            ("scroll page -1", Command::Step(Step::Pages(-1))),
            ("command -1", Command::Step(Step::Commands(-1))),
            ("match -1", Command::Go { older: true }),
            ("find word", Command::Toggle(Chip::Word)),
            ("select block", Command::Select(Kind::Block)),
            ("copy joined", Command::Copy { one_line: true }),
            ("paste primary", Command::Paste { selection: true }),
            ("move word -1", Command::Along(Along::WordBack)),
        ] {
            assert_eq!(parse(line), Ok(command));
        }
    }

    #[test]
    fn a_wrong_line_says_what_is_wrong() {
        assert_eq!(parse("tab_new"), Err(Wrong::Unknown));
        for line in [
            "move",
            "move line x",
            "command 0",
            "select words",
            "back 2",
            "move word 99999999",
        ] {
            assert!(matches!(parse(line), Err(Wrong::Invalid(_))), "{line}");
        }
        assert_eq!(
            parse("select words"),
            Err(Wrong::Invalid(
                "select takes lines or block, not \"words\"".into()
            ))
        );
    }

    #[test]
    fn only_moving_repeats() {
        assert!(parse("move line 1").unwrap().repeats());
        assert!(parse("match 1").unwrap().repeats());
        for line in ["paste", "move top", "select", "copy", "edit"] {
            assert!(!parse(line).unwrap().repeats(), "{line}");
        }
    }
}
