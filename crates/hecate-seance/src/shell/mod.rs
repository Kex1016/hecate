//! Seance's everyday parts around the shell: the marks it sets up, and the word it sends when a
//! command or a program has something to say and nobody is looking.

pub mod notify;
pub mod suggest;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::Path;

use hecate_seance::widget::Program;

/// Run by nushell before its first prompt, on top of the user's own files.
const MARKS: &str = include_str!("seance.nu");

/// With marks off, nushell still says which folder it is in: new tabs open there.
const NO_MARKS: &str = "\
$env.config.shell_integration.osc133 = false
$env.config.shell_integration.osc7 = true
";

/// The program a tab starts, with Seance's marks set up where it is nushell. `env` is the tab's
/// own, as [`Program::Shell`] will read it.
pub fn set_up(program: Program, env: &[(OsString, OsString)], marks: bool) -> Program {
    with_script(program, env, || marks_script(marks))
}

/// The same with the suggestions. The socket is there if the program is nushell: it has to be served
/// ([`suggest::Socket::serve`]) as soon as the program runs, since a shell that says something waits for an
/// answer. Where there can be none, nushell keeps its own menu.
///
/// Not for [`When::Never`](hecate_seance::suggest::When::Never): that is [`set_up`]. A shell that was set up by
/// this has given up its menu for good, so if the setting changes to "never" later, the socket is served on and
/// the list opens when it is asked for.
pub fn set_up_suggesting(
    program: Program,
    env: &[(OsString, OsString)],
    marks: bool,
) -> (Program, Option<suggest::Socket>) {
    set_up_with(program, env, marks, suggest::Socket::open)
}

fn set_up_with(
    program: Program,
    env: &[(OsString, OsString)],
    marks: bool,
    open: impl FnOnce() -> std::io::Result<suggest::Socket>,
) -> (Program, Option<suggest::Socket>) {
    let mut socket = None;
    let program = with_script(program, env, || {
        let mut script = marks_script(marks);
        match open().and_then(|s| Ok((s.script()?, s))) {
            Ok((more, s)) => {
                script += &more;
                socket = Some(s);
            }
            Err(e) => tracing::warn!("no suggestions in this tab: {e}"),
        }
        script
    });
    (program, socket)
}

fn marks_script(marks: bool) -> String {
    if marks { MARKS } else { NO_MARKS }.to_owned()
}

/// Nushell with what `script` gives, if `program` is a shell and that is nushell.
fn with_script(program: Program, env: &[(OsString, OsString)], script: impl FnOnce() -> String) -> Program {
    if !matches!(program, Program::Shell) {
        return program;
    }
    let given = env.iter().rev().find(|(name, _)| name == "SHELL");
    let shell = given
        .map(|(_, shell)| shell.clone())
        .or_else(|| std::env::var_os("SHELL"));
    match shell {
        Some(shell) if Path::new(&shell).file_name().is_some_and(|n| n == "nu") => Program::Command {
            program: shell,
            args: vec!["-e".into(), script().into()],
        },
        _ => program,
    }
}
