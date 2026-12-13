//! `hecate-wisp`: the process monitor's window. `--overlay` toggles the Game Mode view, which the
//! shell draws (it owns the pad).

use std::process::ExitCode;

use hecate_wisp::config::Page;
use hecate_wisp::table::Mode;
use hecate_wisp::ui::{self, Start};

const USAGE: &str = "usage: hecate-wisp [--page overview|processes] [--list|--tree|--by-unit] [--filter TEXT]
       hecate-wisp --overlay

Wisp lists what the machine is doing and every process on it, and can end, pause or reprioritise
them (other users' and root's after a password). Keys follow yazi's: ~ lists them.
  --overlay   show or hide the Game Mode view over the focused window (needs hecate-shell)
Settings: ~/.config/hecate-wisp/config.toml, keys: ~/.config/hecate-wisp/keymap.toml.";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_wisp=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let mut start = Start::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("hecate-wisp {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--overlay" => return overlay(),
            "--page" => match args.next().as_deref() {
                Some("overview") | Some("1") => start.page = Some(Page::Overview),
                Some("processes") | Some("2") => start.page = Some(Page::Processes),
                _ => return usage("--page takes overview or processes"),
            },
            "--list" => start.mode = Some(Mode::List),
            "--tree" => start.mode = Some(Mode::Parent),
            "--by-unit" => start.mode = Some(Mode::Unit),
            "--filter" => match args.next() {
                Some(f) => {
                    start.filter = Some(f);
                    start.page.get_or_insert(Page::Processes);
                }
                None => return usage("--filter takes a text"),
            },
            other => return usage(&format!("unknown option {other}")),
        }
    }
    match ui::run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-wisp: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage(why: &str) -> ExitCode {
    eprintln!("hecate-wisp: {why}\n\n{USAGE}");
    ExitCode::from(2)
}

/// The Game Mode view is a panel of the shell (the shell owns the pad); this asks it.
fn overlay() -> ExitCode {
    match std::process::Command::new("hecate-shell")
        .args(["msg", "wisp", "toggle"])
        .status()
    {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => {
            eprintln!("hecate-wisp: hecate-shell answered {s}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("hecate-wisp: the game overlay needs hecate-shell: {e}");
            ExitCode::FAILURE
        }
    }
}
