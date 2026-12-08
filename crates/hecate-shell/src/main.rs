//! `hecate-shell`: run the native shell, or talk to it.
//!
//! ```text
//! hecate-shell                         run the shell
//! hecate-shell msg <target> <fn> [args...]
//!                                      call the shell (native first, then the QML shell)
//! hecate-shell msg --targets           list the old IPC targets and their functions
//! hecate-shell msg --native            list the targets the running native shell answers
//! hecate-shell panels                  list the names `nativeShell.panels` takes
//! hecate-shell greeter                 hecate-greetd's login screen (hecate-greetd starts it)
//! hecate-shell config path|check [file]|schema|get <key>|set <key> <value>
//! ```

use std::process::ExitCode;

use hecate_shell::config::{self, Store};
use hecate_shell::core::{self, panels};
use hecate_shell::ipc::{self, Call, Request, Response, client, targets};

const USAGE: &str = "usage:
  hecate-shell                           run the shell
  hecate-shell msg <target> <function> [args...]
  hecate-shell msg --targets | --native
  hecate-shell panels
  hecate-shell greeter                   hecate-greetd's login screen (hecate-greetd ui starts it)
  hecate-shell config path | check [file] | schema | get <key> | set <key> <value>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["run"] => run(core::Options::default()),
        ["greeter"] => run(core::Options {
            // Its own socket: `hecate-greetd preview` runs it next to the session's shell.
            socket: ipc::socket_path().with_file_name("hecate-shell-greeter.sock"),
            panels: Some(vec![hecate_shell::panels::lock::greeter::NAME.to_owned()]),
            ..core::Options::default()
        }),
        ["msg", "--targets"] => {
            for t in targets::TARGETS {
                let panel = t
                    .panel
                    .map_or_else(|| "service".to_owned(), |p| format!("panel {p}"));
                println!("target {} ({panel})", t.name);
                for f in t.functions {
                    println!("  {f}");
                }
            }
            ExitCode::SUCCESS
        }
        ["msg", "--native"] => match client::request(&Request::Targets) {
            Some(Ok(Response::Targets(names))) => {
                for n in names {
                    println!("{n}");
                }
                ExitCode::SUCCESS
            }
            Some(Ok(other)) => fail(&format!("unexpected answer {other:?}")),
            Some(Err(e)) => fail(&e),
            None => fail(&format!("no native shell at {}", ipc::socket_path().display())),
        },
        ["msg", target, function, rest @ ..] => {
            let call = Call::new(target, function, rest);
            ExitCode::from(client::msg(call).clamp(0, 255) as u8)
        }
        ["msg", ..] => fail(USAGE),
        ["panels"] => {
            for p in panels::PANELS.iter().chain(panels::NATIVE_ONLY) {
                println!("{:<18} {:<8} {}", p.name, p.task, p.qml);
            }
            ExitCode::SUCCESS
        }
        ["config", rest @ ..] => config_cmd(rest),
        // The lock's PAM conversation, in a process of its own (panels/lock/pam.rs).
        [hecate_shell::panels::lock::pam::HELPER_ARG, rest @ ..] => {
            hecate_shell::panels::lock::pam::helper_main(rest)
        }
        ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["--version" | "-V"] => {
            println!("hecate-shell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => fail(USAGE),
    }
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("hecate-shell: {msg}");
    ExitCode::FAILURE
}

fn run(options: core::Options) -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("HECATE_SHELL_LOG")
                .unwrap_or_else(|_| "hecate_shell=info,warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    match core::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e.to_string()),
    }
}

fn config_cmd(args: &[&str]) -> ExitCode {
    match args {
        ["path"] => {
            println!("{}", config::path().display());
            ExitCode::SUCCESS
        }
        ["schema"] => {
            println!(
                "{}",
                serde_json::to_string_pretty(&config::json_schema()).unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        ["check", rest @ ..] => {
            let path = rest
                .first()
                .map(std::path::PathBuf::from)
                .unwrap_or_else(config::path);
            match Store::load(&path) {
                Err(e) => fail(&e.to_string()),
                Ok(store) if store.warnings().is_empty() => {
                    println!("{}: ok", path.display());
                    ExitCode::SUCCESS
                }
                Ok(store) => {
                    for w in store.warnings() {
                        eprintln!("{}: {w}", path.display());
                    }
                    ExitCode::FAILURE
                }
            }
        }
        ["get", key] => match Store::load(&config::path()) {
            Err(e) => fail(&e.to_string()),
            Ok(store) => match store.get(key) {
                Some(v) => {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                    ExitCode::SUCCESS
                }
                None => fail(&format!("no key {key}")),
            },
        },
        ["set", key, value] => {
            let path = config::path();
            let mut store = match Store::load(&path) {
                Ok(s) => s,
                Err(e) => return fail(&e.to_string()),
            };
            // JSON if it parses (lists, objects, quoted strings), else the text itself.
            let value = serde_json::from_str(value)
                .unwrap_or_else(|_| serde_json::Value::String((*value).to_owned()));
            match store.set(key, value) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e.to_string()),
            }
        }
        _ => fail(USAGE),
    }
}
