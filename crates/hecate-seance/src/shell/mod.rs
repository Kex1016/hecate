//! Seance's everyday parts around the shell: the marks it sets up, and the word it sends when a
//! command or a program has something to say and nobody is looking.

pub mod notify;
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
    if !matches!(program, Program::Shell) {
        return program;
    }
    let given = env.iter().rev().find(|(name, _)| name == "SHELL");
    let shell = given
        .map(|(_, shell)| shell.clone())
        .or_else(|| std::env::var_os("SHELL"));
    match shell {
        Some(shell) if Path::new(&shell).file_name().is_some_and(|n| n == "nu") => {
            let script = if marks { MARKS } else { NO_MARKS };
            Program::Command {
                program: shell,
                args: vec!["-e".into(), script.into()],
            }
        }
        _ => program,
    }
}
