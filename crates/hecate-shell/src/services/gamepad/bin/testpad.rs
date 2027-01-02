//! `hecate-testpad`: test pads and stand-in games for the gamepad tests (see
//! `hecate_shell::services::gamepad::testpad`).
//!
//! ```text
//! hecate-testpad pad [--steam|--dinput]  make a pad, print its event node, run steps from stdin
//!                                   (press a | release a | tap a [ms] | axis lx 0.8 | sleep ms)
//!                                   until EOF; the pad goes away on exit
//! hecate-testpad hold <node>... [--app-id <id>] -- <command>...
//!                                   hold the nodes open and run the command as the "game"
//! hecate-testpad rumble <node> [ms]  rumble a pad as the shell does (120 ms)
//! ```

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use hecate_shell::services::gamepad::testpad::{self, Model, TestPad};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("pad") => pad(&args[1..]),
        Some("hold") => hold(&args[1..]),
        Some("rumble") => rumble(&args[1..]),
        _ => {
            eprintln!(
                "usage: hecate-testpad pad [--steam|--dinput] | hold <node>... [--app-id <id>] -- <command>... | rumble <node> [ms]"
            );
            ExitCode::from(2)
        }
    }
}

fn pad(args: &[String]) -> ExitCode {
    let model = if args.iter().any(|a| a == "--steam") {
        Model::SteamVirtual
    } else if args.iter().any(|a| a == "--dinput") {
        Model::DInput
    } else {
        Model::X360
    };
    let mut pad = match TestPad::new(model) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("hecate-testpad: can't make a uinput pad: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}", pad.node().display());
    let _ = std::io::stdout().flush();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match testpad::parse_step(&line) {
            Ok(Some(step)) => {
                if let Err(e) = pad.run(&step) {
                    eprintln!("hecate-testpad: {line}: {e}");
                    return ExitCode::FAILURE;
                }
            }
            Ok(None) => {}
            Err(e) => eprintln!("hecate-testpad: {e}"),
        }
    }
    ExitCode::SUCCESS
}

fn rumble(args: &[String]) -> ExitCode {
    let ms = args.get(1).map_or(Ok(120), |s| s.parse());
    let (Some(node), Ok(ms)) = (args.first(), ms) else {
        eprintln!("hecate-testpad rumble: <node> [ms]");
        return ExitCode::from(2);
    };
    match testpad::rumble(node.as_ref(), ms) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-testpad rumble: {node}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn hold(args: &[String]) -> ExitCode {
    let Some(sep) = args.iter().position(|a| a == "--") else {
        eprintln!("hecate-testpad hold: missing -- <command>");
        return ExitCode::from(2);
    };
    let (opts, command) = (&args[..sep], &args[sep + 1..]);
    let mut nodes = Vec::new();
    let mut app_id = None;
    let mut it = opts.iter();
    while let Some(a) = it.next() {
        if a == "--app-id" {
            app_id = it.next().cloned();
        } else {
            nodes.push(PathBuf::from(a));
        }
    }
    let e = testpad::hold_and_exec(&nodes, app_id.as_deref(), command);
    eprintln!("hecate-testpad hold: {e}");
    ExitCode::FAILURE
}
