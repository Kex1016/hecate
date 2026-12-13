use std::str::FromStr;

use hecate_keys::Action;

use crate::core::config::{Linemode, Linemode as LineMode, SortBy};

/// Why a command didn't parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// Satchel has no command of that name in that section.
    Unknown,
    /// A command yazi has and Satchel can't run yet (plugins other than the built-in ones).
    Unsupported,
    /// The name is right and the arguments are not.
    Invalid(String),
}

/// A cursor step: `arrow 1`, `arrow -50%`, `arrow top`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Top,
    Bottom,
    /// Rows, negative is up.
    By(i32),
    /// A share of the visible page in percent, negative is up (`-50%` is half a page up).
    Page(i32),
}

/// `--state=on|off|none` of `toggle` (`none` toggles).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Toggle,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyWhat {
    Path,
    Dirname,
    Filename,
    NameWithoutExt,
    /// In the spot: the highlighted row.
    Cell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameCursor {
    BeforeExt,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchVia {
    /// `fd`'s rules: names, globs or regexes.
    Name,
    /// `rg`'s rules: file contents.
    Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpKind {
    /// zoxide's database, read directly.
    Zoxide,
    /// Fuzzy over the folders and files below here.
    Fuzzy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkOp {
    Set,
    Jump,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMove {
    By(i32),
    LineStart,
    LineEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillKind {
    LineStart,
    LineEnd,
    WordBackward,
    WordForward,
}

/// Everything a chord can run, in every section. The section decides which are valid: `arrow`
/// moves the cursor in `mgr`, the task list's selection in `tasks`, and so on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    // Shared by several sections.
    Escape {
        visual: bool,
        select: bool,
        find: bool,
        search: bool,
        filter: bool,
    },
    /// Closes the thing on top; `submit` accepts it (prompt, confirm, picker).
    Close {
        submit: bool,
    },
    Arrow(Move),
    Help,
    Filter {
        smart: bool,
        insensitive: bool,
    },

    // mgr
    Quit {
        no_cwd_file: bool,
    },
    CloseTab,
    Reload,
    Leave,
    Enter,
    Back,
    Forward,
    /// `cd <path>` (`~` and `trash:///` allowed) or, with no path, ask for one.
    Cd(Option<String>),
    /// Scroll the preview.
    Seek(i32),
    Spot,
    Open {
        interactive: bool,
    },
    Edit,
    Terminal,
    Yank {
        cut: bool,
    },
    Unyank,
    Paste {
        force: bool,
        follow: bool,
    },
    Link {
        relative: bool,
        force: bool,
    },
    Hardlink {
        force: bool,
    },
    Remove {
        permanently: bool,
        force: bool,
    },
    Create {
        dir: bool,
        force: bool,
    },
    Rename {
        cursor: RenameCursor,
        force: bool,
    },
    Undo,
    Redo,
    Toggle(State),
    ToggleAll(State),
    VisualMode {
        unset: bool,
    },
    Copy(CopyWhat),
    Hidden(State),
    Sort {
        by: SortBy,
        reverse: Option<bool>,
        dir_first: Option<bool>,
    },
    Linemode(Linemode),
    Find {
        previous: bool,
        smart: bool,
        insensitive: bool,
    },
    FindArrow {
        previous: bool,
    },
    Search {
        via: SearchVia,
    },
    SearchCancel,
    Jump(JumpKind),
    Shell {
        command: String,
        block: bool,
        orphan: bool,
        interactive: bool,
    },
    TabCreate {
        current: bool,
    },
    TabSwitch {
        index: i32,
        relative: bool,
    },
    TabSwap(i32),
    TasksShow,
    /// `mark set` / `mark jump`, with the letter if the chord names one; without it the UI
    /// waits for the next key.
    Mark {
        op: MarkOp,
        letter: Option<char>,
    },
    /// Connect to a server (`sftp://`, `smb://`, `davs://`...).
    Connect,
    /// Empty every trash (asks first).
    EmptyTrash,

    // tasks
    Inspect,
    Cancel,
    /// Pause or resume.
    Pause,

    // spot
    Swipe(i32),
    Chmod,
    Chown,
    Tag,
    Note,
    Rating(u8),
    Checksum,

    // input
    InputMove(InputMove),
    InputWord(i32),
    Backspace,
    Delete,
    Kill(KillKind),
    PasteText,
    Complete,
    InputUndo,
    InputRedo,
}

type Res<T> = Result<T, CommandError>;

fn invalid<T>(s: impl Into<String>) -> Res<T> {
    Err(CommandError::Invalid(s.into()))
}

/// A flag that is on when written (`--reverse`), off with `=no`, absent otherwise.
fn tri(a: &Action, name: &str) -> Res<Option<bool>> {
    if !a.flag(name) {
        return Ok(None);
    }
    match a.value(name) {
        None | Some("yes" | "true" | "on") => Ok(Some(true)),
        Some("no" | "false" | "off") => Ok(Some(false)),
        Some(v) => invalid(format!("`--{name}={v}` is not yes or no")),
    }
}

fn on(a: &Action, name: &str) -> Res<bool> {
    Ok(tri(a, name)?.unwrap_or(false))
}

/// Rejects flags and arguments the command doesn't take.
fn only(a: &Action, flags: &[&str], max_args: usize) -> Res<()> {
    if let Some((f, _)) = a.flags.iter().find(|(f, _)| !flags.contains(&f.as_str())) {
        return invalid(format!("`{}` takes no `--{f}`", a.name));
    }
    if a.args.len() > max_args {
        return invalid(format!("`{}` takes at most {max_args} argument(s)", a.name));
    }
    Ok(())
}

fn state(a: &Action) -> Res<State> {
    match a.value("state") {
        None | Some("none" | "toggle") => Ok(State::Toggle),
        Some("on") => Ok(State::On),
        Some("off") => Ok(State::Off),
        Some(v) => invalid(format!("`--state={v}` is not on, off or none")),
    }
}

fn int(a: &Action, i: usize) -> Res<i32> {
    let s = a
        .arg(i)
        .ok_or_else(|| CommandError::Invalid(format!("`{}` needs a number", a.name)))?;
    s.parse::<i32>()
        .map_err(|_| CommandError::Invalid(format!("`{s}` is not a whole number")))
}

fn parse_move(a: &Action) -> Res<Move> {
    only(a, &[], 1)?;
    match a.arg(0) {
        Some("top") => Ok(Move::Top),
        Some("bot" | "bottom") => Ok(Move::Bottom),
        Some(s) => match s.strip_suffix('%') {
            Some(n) => n
                .parse::<i32>()
                .map(Move::Page)
                .or_else(|_| invalid(format!("`{s}` is not a percentage"))),
            None => s
                .parse::<i32>()
                .map(Move::By)
                .or_else(|_| invalid(format!("`{s}` is not top, bot, a number or a percentage"))),
        },
        None => invalid("`arrow` needs top, bot, a number or a percentage"),
    }
}

fn close(a: &Action) -> Res<Command> {
    only(a, &["submit"], 0)?;
    Ok(Command::Close {
        submit: on(a, "submit")?,
    })
}

impl Command {
    /// Parses a `run` entry for a section.
    pub fn parse(section: &str, a: &Action) -> Result<Command, CommandError> {
        match section {
            "mgr" => Command::mgr(a),
            "tasks" => Command::tasks(a),
            "spot" => Command::spot(a),
            "pick" | "confirm" | "cmp" => Command::menu(a),
            "input" => Command::input(a),
            "help" => Command::help(a),
            _ => Err(CommandError::Unknown),
        }
    }

    fn mgr(a: &Action) -> Res<Command> {
        use Command::*;
        let c = match a.name.as_str() {
            "escape" => {
                only(a, &["visual", "select", "find", "search", "filter"], 0)?;
                let any = ["visual", "select", "find", "search", "filter"]
                    .iter()
                    .any(|f| a.flag(f));
                // With no flag it clears everything, as yazi's does.
                let all = !any;
                Escape {
                    visual: all || on(a, "visual")?,
                    select: all || on(a, "select")?,
                    find: all || on(a, "find")?,
                    search: all || on(a, "search")?,
                    filter: all || on(a, "filter")?,
                }
            }
            "quit" => {
                only(a, &["no-cwd-file", "no_cwd_file"], 0)?;
                Quit {
                    no_cwd_file: on(a, "no-cwd-file")? || on(a, "no_cwd_file")?,
                }
            }
            "close" => {
                only(a, &[], 0)?;
                CloseTab
            }
            "reload" => {
                only(a, &[], 0)?;
                Reload
            }
            "arrow" => Arrow(parse_move(a)?),
            "leave" => no_args(a, Leave)?,
            "enter" => no_args(a, Enter)?,
            "back" => no_args(a, Back)?,
            "forward" => no_args(a, Forward)?,
            "cd" => {
                only(a, &["interactive"], 1)?;
                match (a.arg(0), on(a, "interactive")?) {
                    (Some(p), _) => Cd(Some(p.to_string())),
                    (None, true) => Cd(None),
                    (None, false) => return invalid("`cd` needs a path or --interactive"),
                }
            }
            "seek" => {
                only(a, &[], 1)?;
                Seek(int(a, 0)?)
            }
            "spot" => no_args(a, Spot)?,
            "open" => {
                only(a, &["interactive", "hovered"], 0)?;
                Open {
                    interactive: on(a, "interactive")?,
                }
            }
            "edit" => no_args(a, Edit)?,
            "terminal" => no_args(a, Terminal)?,
            "yank" => {
                only(a, &["cut"], 0)?;
                Yank { cut: on(a, "cut")? }
            }
            "unyank" => no_args(a, Unyank)?,
            "paste" => {
                only(a, &["force", "follow"], 0)?;
                Paste {
                    force: on(a, "force")?,
                    follow: on(a, "follow")?,
                }
            }
            "link" => {
                only(a, &["relative", "force"], 0)?;
                Link {
                    relative: on(a, "relative")?,
                    force: on(a, "force")?,
                }
            }
            "hardlink" => {
                only(a, &["force"], 0)?;
                Hardlink {
                    force: on(a, "force")?,
                }
            }
            "remove" => {
                only(a, &["permanently", "force", "hovered"], 0)?;
                Remove {
                    permanently: on(a, "permanently")?,
                    force: on(a, "force")?,
                }
            }
            "create" => {
                only(a, &["dir", "force"], 0)?;
                Create {
                    dir: on(a, "dir")?,
                    force: on(a, "force")?,
                }
            }
            "rename" => {
                only(a, &["cursor", "force", "empty", "hovered"], 0)?;
                let cursor = match a.value("cursor") {
                    None | Some("before_ext") => RenameCursor::BeforeExt,
                    Some("start") => RenameCursor::Start,
                    Some("end") => RenameCursor::End,
                    Some(v) => return invalid(format!("`--cursor={v}` is not start, end or before_ext")),
                };
                Rename {
                    cursor,
                    force: on(a, "force")?,
                }
            }
            "undo" => no_args(a, Undo)?,
            "redo" => no_args(a, Redo)?,
            "toggle" => {
                only(a, &["state"], 0)?;
                Toggle(state(a)?)
            }
            "toggle_all" => {
                only(a, &["state"], 0)?;
                ToggleAll(state(a)?)
            }
            "visual_mode" => {
                only(a, &["unset"], 0)?;
                VisualMode {
                    unset: on(a, "unset")?,
                }
            }
            "copy" => {
                only(a, &["separator", "hovered"], 1)?;
                Copy(match a.arg(0) {
                    Some("path") => CopyWhat::Path,
                    Some("dirname") => CopyWhat::Dirname,
                    Some("filename") => CopyWhat::Filename,
                    Some("name_without_ext") => CopyWhat::NameWithoutExt,
                    Some(v) => {
                        return invalid(format!(
                            "`copy {v}` is not path, dirname, filename or name_without_ext"
                        ));
                    }
                    None => return invalid("`copy` needs path, dirname, filename or name_without_ext"),
                })
            }
            "hidden" => {
                only(a, &[], 1)?;
                Hidden(match a.arg(0) {
                    None | Some("toggle") => State::Toggle,
                    Some("show") => State::On,
                    Some("hide") => State::Off,
                    Some(v) => return invalid(format!("`hidden {v}` is not show, hide or toggle")),
                })
            }
            "sort" => {
                only(
                    a,
                    &["reverse", "dir-first", "dir_first", "sensitive", "translit"],
                    1,
                )?;
                let by = a
                    .arg(0)
                    .ok_or_else(|| CommandError::Invalid("`sort` needs a column".into()))?;
                let by = SortBy::from_str(by).map_err(CommandError::Invalid)?;
                Sort {
                    by,
                    reverse: tri(a, "reverse")?,
                    dir_first: match tri(a, "dir-first")? {
                        None => tri(a, "dir_first")?,
                        some => some,
                    },
                }
            }
            "linemode" => {
                only(a, &[], 1)?;
                let m = a
                    .arg(0)
                    .ok_or_else(|| CommandError::Invalid("`linemode` needs a name".into()))?;
                Linemode(LineMode::from_str(m).map_err(CommandError::Invalid)?)
            }
            "find" => {
                only(a, &["previous", "smart", "insensitive"], 0)?;
                Find {
                    previous: on(a, "previous")?,
                    smart: on(a, "smart")?,
                    insensitive: on(a, "insensitive")?,
                }
            }
            "find_arrow" => {
                only(a, &["previous"], 0)?;
                FindArrow {
                    previous: on(a, "previous")?,
                }
            }
            "filter" => Command::filter(a)?,
            "search" => {
                only(a, &["via", "cancel"], 0)?;
                if on(a, "cancel")? {
                    SearchCancel
                } else {
                    Search {
                        via: match a.value("via") {
                            None | Some("fd") => SearchVia::Name,
                            Some("rg") => SearchVia::Content,
                            Some(v) => return invalid(format!("`--via={v}` is not fd or rg")),
                        },
                    }
                }
            }
            "jump" => {
                only(a, &[], 1)?;
                match a.arg(0) {
                    Some("zoxide") => Jump(JumpKind::Zoxide),
                    Some("fuzzy" | "fzf") => Jump(JumpKind::Fuzzy),
                    Some(v) => return invalid(format!("`jump {v}` is not zoxide or fuzzy")),
                    None => return invalid("`jump` needs zoxide or fuzzy"),
                }
            }
            // yazi's own spelling of the same two, so a user's keymap works unchanged.
            "plugin" => match a.arg(0) {
                Some("zoxide") => Jump(JumpKind::Zoxide),
                Some("fzf") => Jump(JumpKind::Fuzzy),
                _ => return Err(CommandError::Unsupported),
            },
            "shell" => {
                only(
                    a,
                    &["block", "orphan", "interactive", "confirm", "cursor", "hovered"],
                    1,
                )?;
                let interactive = on(a, "interactive")?;
                let command = match a.arg(0) {
                    Some(c) => c.to_string(),
                    None if interactive => String::new(),
                    None => return invalid("`shell` needs a command or --interactive"),
                };
                Shell {
                    command,
                    block: on(a, "block")?,
                    orphan: on(a, "orphan")?,
                    interactive,
                }
            }
            "tab_create" => {
                only(a, &["current"], 1)?;
                TabCreate {
                    current: on(a, "current")?,
                }
            }
            "tab_close" => {
                only(a, &[], 1)?;
                CloseTab
            }
            "tab_switch" => {
                only(a, &["relative"], 1)?;
                TabSwitch {
                    index: int(a, 0)?,
                    relative: on(a, "relative")?,
                }
            }
            "tab_swap" => {
                only(a, &[], 1)?;
                TabSwap(int(a, 0)?)
            }
            "tasks_show" => no_args(a, TasksShow)?,
            "help" => no_args(a, Help)?,
            "mark" => {
                only(a, &[], 2)?;
                let op = match a.arg(0) {
                    Some("set") => MarkOp::Set,
                    Some("jump") => MarkOp::Jump,
                    _ => return invalid("`mark` needs set or jump"),
                };
                let letter = match a.arg(1) {
                    None => None,
                    Some(l) => {
                        let mut it = l.chars();
                        match (it.next(), it.next()) {
                            (Some(c), None) if c.is_alphanumeric() => Some(c),
                            _ => return invalid(format!("`{l}` is not a single letter or digit")),
                        }
                    }
                };
                Mark { op, letter }
            }
            "connect" => no_args(a, Connect)?,
            "empty_trash" => no_args(a, EmptyTrash)?,
            _ => return Err(CommandError::Unknown),
        };
        Ok(c)
    }

    fn filter(a: &Action) -> Res<Command> {
        only(a, &["smart", "insensitive", "sensitive"], 0)?;
        Ok(Command::Filter {
            smart: on(a, "smart")?,
            insensitive: on(a, "insensitive")?,
        })
    }

    fn tasks(a: &Action) -> Res<Command> {
        Ok(match a.name.as_str() {
            "close" => close(a)?,
            "arrow" => Command::Arrow(parse_move(a)?),
            "inspect" => no_args(a, Command::Inspect)?,
            "cancel" => no_args(a, Command::Cancel)?,
            "pause" => no_args(a, Command::Pause)?,
            "help" => no_args(a, Command::Help)?,
            _ => return Err(CommandError::Unknown),
        })
    }

    fn spot(a: &Action) -> Res<Command> {
        Ok(match a.name.as_str() {
            "close" => close(a)?,
            "arrow" => Command::Arrow(parse_move(a)?),
            "swipe" => {
                only(a, &[], 1)?;
                Command::Swipe(int(a, 0)?)
            }
            "copy" => {
                only(a, &[], 1)?;
                match a.arg(0) {
                    Some("cell") => Command::Copy(CopyWhat::Cell),
                    _ => return invalid("`copy` in the spot takes `cell`"),
                }
            }
            "chmod" => no_args(a, Command::Chmod)?,
            "chown" => no_args(a, Command::Chown)?,
            "tag" => no_args(a, Command::Tag)?,
            "note" => no_args(a, Command::Note)?,
            "rating" => {
                only(a, &[], 1)?;
                match int(a, 0)? {
                    n @ 0..=5 => Command::Rating(n as u8),
                    n => return invalid(format!("a rating is 0 to 5, not {n}")),
                }
            }
            "checksum" => no_args(a, Command::Checksum)?,
            "help" => no_args(a, Command::Help)?,
            _ => return Err(CommandError::Unknown),
        })
    }

    /// `pick`, `confirm` and `cmp`: a list you move in and accept or cancel.
    fn menu(a: &Action) -> Res<Command> {
        Ok(match a.name.as_str() {
            "close" => close(a)?,
            "arrow" => Command::Arrow(parse_move(a)?),
            "help" => no_args(a, Command::Help)?,
            _ => return Err(CommandError::Unknown),
        })
    }

    fn help(a: &Action) -> Res<Command> {
        Ok(match a.name.as_str() {
            "close" => close(a)?,
            "arrow" => Command::Arrow(parse_move(a)?),
            "escape" => {
                only(a, &[], 0)?;
                Command::Escape {
                    visual: false,
                    select: false,
                    find: false,
                    search: false,
                    filter: true,
                }
            }
            "filter" => Command::filter(a)?,
            _ => return Err(CommandError::Unknown),
        })
    }

    fn input(a: &Action) -> Res<Command> {
        use Command::*;
        Ok(match a.name.as_str() {
            "close" => close(a)?,
            "escape" => {
                only(a, &[], 0)?;
                Escape {
                    visual: false,
                    select: false,
                    find: false,
                    search: false,
                    filter: false,
                }
            }
            "move" => {
                only(a, &[], 1)?;
                InputMove(match a.arg(0) {
                    Some("bol") => self::InputMove::LineStart,
                    Some("eol") => self::InputMove::LineEnd,
                    Some(_) => self::InputMove::By(int(a, 0)?),
                    None => return invalid("`move` needs bol, eol or a number"),
                })
            }
            "backward" => no_args(a, InputWord(-1))?,
            "forward" => no_args(a, InputWord(1))?,
            "backspace" => no_args(a, Backspace)?,
            "delete" => no_args(a, Delete)?,
            "kill" => {
                only(a, &[], 1)?;
                Kill(match a.arg(0) {
                    Some("bol") => KillKind::LineStart,
                    Some("eol") => KillKind::LineEnd,
                    Some("backward") => KillKind::WordBackward,
                    Some("forward") => KillKind::WordForward,
                    Some(v) => return invalid(format!("`kill {v}` is not bol, eol, backward or forward")),
                    None => return invalid("`kill` needs bol, eol, backward or forward"),
                })
            }
            "paste" => no_args(a, PasteText)?,
            "complete" => no_args(a, Complete)?,
            "undo" => no_args(a, InputUndo)?,
            "redo" => no_args(a, InputRedo)?,
            _ => return Err(CommandError::Unknown),
        })
    }
}

fn no_args(a: &Action, c: Command) -> Res<Command> {
    only(a, &[], 0)?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(section: &str, s: &str) -> Result<Command, CommandError> {
        Command::parse(section, &Action::parse(s).unwrap())
    }

    fn mgr(s: &str) -> Command {
        p("mgr", s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    #[test]
    fn moves() {
        assert_eq!(mgr("arrow -1"), Command::Arrow(Move::By(-1)));
        assert_eq!(mgr("arrow 50%"), Command::Arrow(Move::Page(50)));
        assert_eq!(mgr("arrow -100%"), Command::Arrow(Move::Page(-100)));
        assert_eq!(mgr("arrow top"), Command::Arrow(Move::Top));
        assert_eq!(mgr("arrow bot"), Command::Arrow(Move::Bottom));
        assert!(matches!(
            p("mgr", "arrow sideways"),
            Err(CommandError::Invalid(_))
        ));
        assert!(matches!(p("mgr", "arrow"), Err(CommandError::Invalid(_))));
    }

    #[test]
    fn operations_and_flags() {
        assert_eq!(mgr("yank --cut"), Command::Yank { cut: true });
        assert_eq!(mgr("yank"), Command::Yank { cut: false });
        assert_eq!(
            mgr("paste --force"),
            Command::Paste {
                force: true,
                follow: false
            }
        );
        assert_eq!(
            mgr("remove --permanently"),
            Command::Remove {
                permanently: true,
                force: false
            }
        );
        assert_eq!(
            mgr("rename --cursor=start").clone(),
            Command::Rename {
                cursor: RenameCursor::Start,
                force: false
            }
        );
        assert_eq!(mgr("toggle --state=none"), Command::Toggle(State::Toggle));
        assert_eq!(mgr("toggle_all --state=on"), Command::ToggleAll(State::On));
        assert_eq!(mgr("hidden toggle"), Command::Hidden(State::Toggle));
        assert_eq!(mgr("hidden show"), Command::Hidden(State::On));
        assert_eq!(
            mgr("copy name_without_ext"),
            Command::Copy(CopyWhat::NameWithoutExt)
        );
    }

    #[test]
    fn sort_and_linemode() {
        assert_eq!(
            mgr("sort mtime --reverse"),
            Command::Sort {
                by: SortBy::Mtime,
                reverse: Some(true),
                dir_first: None
            }
        );
        assert_eq!(
            mgr("sort size --reverse=no --dir-first"),
            Command::Sort {
                by: SortBy::Size,
                reverse: Some(false),
                dir_first: Some(true)
            }
        );
        assert_eq!(
            mgr("linemode permissions"),
            Command::Linemode(Linemode::Permissions)
        );
        assert!(matches!(p("mgr", "sort sparkle"), Err(CommandError::Invalid(_))));
        assert!(matches!(
            p("mgr", "sort size --reverse=maybe"),
            Err(CommandError::Invalid(_))
        ));
    }

    #[test]
    fn unknown_flags_are_invalid_not_ignored() {
        assert!(matches!(p("mgr", "yank --paste"), Err(CommandError::Invalid(_))));
        assert!(matches!(p("mgr", "quit now"), Err(CommandError::Invalid(_))));
    }

    #[test]
    fn escape_without_flags_clears_everything() {
        assert_eq!(
            mgr("escape"),
            Command::Escape {
                visual: true,
                select: true,
                find: true,
                search: true,
                filter: true
            }
        );
        assert_eq!(
            mgr("escape --visual"),
            Command::Escape {
                visual: true,
                select: false,
                find: false,
                search: false,
                filter: false
            }
        );
    }

    #[test]
    fn cd_wants_a_path_or_interactive() {
        assert_eq!(mgr("cd ~/Downloads"), Command::Cd(Some("~/Downloads".into())));
        assert_eq!(mgr("cd --interactive"), Command::Cd(None));
        assert_eq!(mgr("cd trash:///"), Command::Cd(Some("trash:///".into())));
        assert!(matches!(p("mgr", "cd"), Err(CommandError::Invalid(_))));
    }

    #[test]
    fn search_and_jump() {
        assert_eq!(mgr("search --via=fd"), Command::Search { via: SearchVia::Name });
        assert_eq!(
            mgr("search --via=rg"),
            Command::Search {
                via: SearchVia::Content
            }
        );
        assert_eq!(mgr("search --cancel"), Command::SearchCancel);
        assert_eq!(mgr("jump zoxide"), Command::Jump(JumpKind::Zoxide));
    }

    #[test]
    fn yazi_plugin_names_map_to_builtins() {
        assert_eq!(mgr("plugin zoxide"), Command::Jump(JumpKind::Zoxide));
        assert_eq!(mgr("plugin fzf"), Command::Jump(JumpKind::Fuzzy));
        assert_eq!(p("mgr", "plugin jump-to-char"), Err(CommandError::Unsupported));
        assert_eq!(p("mgr", "plugin"), Err(CommandError::Unsupported));
    }

    #[test]
    fn shell_and_tabs_and_marks() {
        assert_eq!(
            mgr(r#"shell "kitty -d ." --orphan"#),
            Command::Shell {
                command: "kitty -d .".into(),
                block: false,
                orphan: true,
                interactive: false
            }
        );
        assert_eq!(
            mgr("shell --interactive"),
            Command::Shell {
                command: String::new(),
                block: false,
                orphan: false,
                interactive: true
            }
        );
        assert_eq!(
            mgr("tab_switch -1 --relative"),
            Command::TabSwitch {
                index: -1,
                relative: true
            }
        );
        assert_eq!(
            mgr("tab_switch 3"),
            Command::TabSwitch {
                index: 3,
                relative: false
            }
        );
        assert_eq!(mgr("tab_create --current"), Command::TabCreate { current: true });
        assert_eq!(
            mgr("mark set"),
            Command::Mark {
                op: MarkOp::Set,
                letter: None
            }
        );
        assert_eq!(
            mgr("mark jump a"),
            Command::Mark {
                op: MarkOp::Jump,
                letter: Some('a')
            }
        );
        assert!(matches!(p("mgr", "mark jump ab"), Err(CommandError::Invalid(_))));
    }

    #[test]
    fn unknown_commands() {
        assert_eq!(p("mgr", "frobnicate"), Err(CommandError::Unknown));
        assert_eq!(p("tasks", "yank"), Err(CommandError::Unknown));
        assert_eq!(p("nonsense", "quit"), Err(CommandError::Unknown));
    }

    #[test]
    fn other_sections() {
        assert_eq!(p("tasks", "pause").unwrap(), Command::Pause);
        assert_eq!(p("spot", "rating 4").unwrap(), Command::Rating(4));
        assert!(matches!(p("spot", "rating 9"), Err(CommandError::Invalid(_))));
        assert_eq!(p("spot", "copy cell").unwrap(), Command::Copy(CopyWhat::Cell));
        assert_eq!(
            p("pick", "close --submit").unwrap(),
            Command::Close { submit: true }
        );
        assert_eq!(p("confirm", "arrow 1").unwrap(), Command::Arrow(Move::By(1)));
        assert_eq!(
            p("input", "move bol").unwrap(),
            Command::InputMove(InputMove::LineStart)
        );
        assert_eq!(
            p("input", "move -1").unwrap(),
            Command::InputMove(InputMove::By(-1))
        );
        assert_eq!(
            p("input", "kill backward").unwrap(),
            Command::Kill(KillKind::WordBackward)
        );
        assert_eq!(
            p("help", "filter").unwrap(),
            Command::Filter {
                smart: false,
                insensitive: false
            }
        );
    }
}
