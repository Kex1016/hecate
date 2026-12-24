//! `hecate-seance`: hecate's terminal. See `USAGE` in `app/cli.rs` for how to start it.

mod app;
mod config;
mod shell;
mod tabs;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use app::cli::{self, Ask};
use app::{Begin, single};
use config::{Config, Dirs};

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("warn,cosmic_text=error,wgpu_hal=error,wgpu_core=error,naga=error")
    });
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == single::SERVE) {
        return match single::given() {
            Ok((listener, place)) => run(Begin::Serve(listener, place)),
            Err(e) => {
                tracing::error!("no socket to serve windows on: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let open = match cli::parse(&args, &cwd) {
        Ok(Ask::Help) => {
            print!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Ask::Version) => {
            println!("hecate-seance {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Ask::Open(open)) => open,
        Err(wrong) => {
            eprintln!("hecate-seance: {wrong}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    let request = single::Request::here(args);
    if !open.alone
        && Config::load(&Dirs::from_env()).0.one_process
        && let Some(status) = single::ask(&request)
    {
        return code(status);
    }
    run(Begin::Alone(request))
}

fn run(begin: Begin) -> ExitCode {
    with_tools();
    match app::run(begin) {
        Ok(status) => code(status),
        Err(e) => {
            tracing::error!("no window: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Has the package's own tools at the end of the search path, for Seance itself. The programs in the
/// terminal get the environment of whoever opened it ([`single::Request`]).
fn with_tools() {
    let Some(tools) = option_env!("HECATE_SEANCE_TOOLS") else {
        return;
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let all = std::env::split_paths(&path).chain(std::env::split_paths(tools));
    if let Ok(path) = std::env::join_paths(all) {
        // SAFETY: no other thread runs yet: this is before the window and its threads.
        unsafe { std::env::set_var("PATH", path) };
    }
}

fn code(status: i32) -> ExitCode {
    ExitCode::from(u8::try_from(status).unwrap_or(1))
}
