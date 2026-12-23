//! `hecate-lectern-helper`: started by `hecate-lectern-engine` with a socket as its standard
//! input, one for each document and at most two. It takes no arguments.

use std::io::IsTerminal;
use std::os::fd::AsFd;
use std::process::ExitCode;

fn main() -> ExitCode {
    let stdin = std::io::stdin();
    if stdin.is_terminal() || std::env::args_os().len() > 1 {
        eprintln!("hecate-lectern-helper reads PDF files for Lectern and Satchel, which start it themselves");
        return ExitCode::FAILURE;
    }
    hecate_lectern_helper::sandbox::leave_the_parent();
    match stdin
        .as_fd()
        .try_clone_to_owned()
        .and_then(hecate_lectern_helper::serve::serve)
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-lectern-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
