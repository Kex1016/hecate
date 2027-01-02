//! Command line interface.

use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use crate::backend::{Backend, Headless, Tty, Winit};
use crate::state::State;

#[derive(Debug, Parser)]
#[command(name = "hecate", version = version(), about = "A stacking Wayland compositor")]
pub struct Cli {
    /// Config file (default: $XDG_CONFIG_HOME/hecate/config.toml)
    #[arg(short, long, global = true)]
    pub config: Option<PathBuf>,
    /// Backend to use (default: winit when nested, udev otherwise)
    #[arg(long)]
    pub backend: Option<BackendKind>,
    /// Command to run once the compositor is up (e.g. a session script)
    #[arg(short = 's', long)]
    pub session_command: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum BackendKind {
    Udev,
    Winit,
    Headless,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check a config file without starting the compositor
    Validate { path: Option<PathBuf> },
    /// Print the config JSON Schema
    Schema,
    /// Print the default config as TOML
    PrintDefaultConfig,
    /// Diagnose the environment: GPU, outputs, session, tools, config
    Check,
    /// Talk to the running compositor (windows, workspaces, actions, pick, …)
    Msg(crate::ipc::client::MsgArgs),
    /// Generate shell completions
    Completions { shell: clap_complete::Shell },
}

fn version() -> String {
    let rev = option_env!("HECATE_GIT_REV").unwrap_or("dev");
    format!("{} ({rev})", env!("CARGO_PKG_VERSION"))
}

pub fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Some(Command::Validate { path }) => validate(path.or(cli.config)),
        Some(Command::Schema) => {
            let schema = schemars::schema_for!(crate::config::Config);
            println!("{}", serde_json::to_string_pretty(&schema)?);
            Ok(())
        }
        Some(Command::PrintDefaultConfig) => {
            let mut config = crate::config::Config::default();
            config.binds = crate::config::defaults::base_binds().clone();
            config.mouse_binds = crate::config::defaults::base_mouse_binds().clone();
            config.gesture_binds = crate::config::defaults::base_gesture_binds().clone();
            print!("{}", toml::to_string_pretty(&config)?);
            Ok(())
        }
        Some(Command::Msg(args)) => crate::ipc::client::run(args),
        Some(Command::Check) => {
            let findings = crate::check::run(cli.config);
            if !crate::check::print(&findings) {
                std::process::exit(1);
            }
            Ok(())
        }
        Some(Command::Completions { shell }) => {
            clap_complete::generate(shell, &mut Cli::command(), "hecate", &mut std::io::stdout());
            Ok(())
        }
        None => run_compositor(cli.config, cli.backend, cli.session_command),
    }
}

fn validate(path: Option<PathBuf>) -> anyhow::Result<()> {
    let path = path.or_else(crate::config::load::default_path);
    let Some(path) = path else {
        anyhow::bail!("no config path given and no default location");
    };
    match crate::config::load_file(&path) {
        Ok(_) => {
            println!("{}: ok", path.display());
            Ok(())
        }
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            std::process::exit(1);
        }
    }
}

type LogFilter =
    tracing_subscriber::reload::Handle<tracing_subscriber::EnvFilter, tracing_subscriber::Registry>;

/// The filter of the running compositor's log.
static LOG_FILTER: std::sync::OnceLock<LogFilter> = std::sync::OnceLock::new();

/// Log hecate at `level` from now on. Returns the whole filter.
pub fn set_log_filter(level: &str) -> Result<String, String> {
    let handle = LOG_FILTER.get().ok_or("this hecate has no log to change")?;
    change_filter(handle, level)
}

fn change_filter(handle: &LogFilter, level: &str) -> Result<String, String> {
    let level: tracing::level_filters::LevelFilter = level
        .parse()
        .map_err(|_| format!("{level:?} is not a log level (error, warn, info, debug, trace or off)"))?;
    // As at the start: the level is hecate's own, its libraries only warn.
    let filter = format!("hecate={level},smithay=warn");
    handle
        .reload(tracing_subscriber::EnvFilter::new(&filter))
        .map_err(|e| e.to_string())?;
    Ok(filter)
}

/// Logs go to stderr and, where there is one, the systemd journal (`journalctl -t hecate`).
/// Under greetd stderr is the session's VT, which nobody sees: the journal is where the login
/// screen's and the session's startup lines (first frame, splash, modeset) can be read back.
///
/// `hecate msg log-level` changes the filter while it runs ([`set_log_filter`]).
fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let filter = std::env::var("HECATE_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .unwrap_or_else(|_| "hecate=info,smithay=warn".into());
    let journal = tracing_journald::layer()
        .ok()
        .map(|l| l.with_syslog_identifier("hecate".into()));
    let (filter, handle) = tracing_subscriber::reload::Layer::new(tracing_subscriber::EnvFilter::new(filter));
    let _ = LOG_FILTER.set(handle);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(journal)
        .try_init();
}

/// Write a panic to the log as well, with its backtrace. On its own it goes to stderr only, and one
/// in a `destroyed` handler ends the session with a core dump that shows the second panic ("cannot
/// unwind") and not where the first one was.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!("{info}\n{backtrace}");
    }));
}

fn run_compositor(
    config_path: Option<PathBuf>,
    backend: Option<BackendKind>,
    session_command: Option<String>,
) -> anyhow::Result<()> {
    init_logging();
    log_panics();
    let res = run_session(config_path, backend, session_command);
    if let Err(err) = &res {
        tracing::error!("the session ended with an error: {err:#}");
    }
    res
}

fn run_session(
    config_path: Option<PathBuf>,
    backend: Option<BackendKind>,
    session_command: Option<String>,
) -> anyhow::Result<()> {
    let crate::config::Loaded {
        config,
        path: config_path,
        error: config_error,
    } = crate::config::load(config_path.as_deref());
    if let Some(err) = &config_error {
        tracing::error!("config error, starting without the broken part: {err}");
    }

    let mut event_loop: EventLoop<State> = EventLoop::try_new()?;
    // SIGHUP reloads the config; SIGTERM and SIGINT end the session the way `hecate msg exit`
    // does (snapshots saved, the session's units stopped, the last frame left on screen)
    // instead of killing the process, which drops its framebuffers and leaves the screen
    // dark. greetd sends SIGTERM to a login screen that's still up 5 s after the login, and
    // systemd to a session at shutdown. Before any thread starts, so they all inherit the
    // mask that routes these signals here.
    {
        use smithay::reexports::calloop::signals::{Signal, Signals};
        match Signals::new(&[Signal::SIGHUP, Signal::SIGTERM, Signal::SIGINT]) {
            Ok(signals) => {
                let _ = event_loop
                    .handle()
                    .insert_source(signals, |event, _, state| match event.signal() {
                        Signal::SIGHUP => state.reload_config(),
                        signal => {
                            tracing::info!("{signal:?}: ending the session");
                            state.hecate.stop_signal.stop();
                        }
                    });
            }
            Err(err) => tracing::warn!("not handling signals: {err}"),
        }
    }
    let display: Display<State> = Display::new()?;
    let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    let kind = backend.unwrap_or(if nested {
        BackendKind::Winit
    } else {
        BackendKind::Udev
    });
    let backend = match kind {
        BackendKind::Winit => Backend::Winit(Winit::new(event_loop.handle())?),
        BackendKind::Udev => Backend::Tty(Tty::new(event_loop.handle())?),
        BackendKind::Headless => Backend::Headless(Headless::new()),
    };

    let mut state = State::new(
        config,
        config_path,
        event_loop.handle(),
        event_loop.get_signal(),
        display,
        backend,
    )?;
    state.hecate.last_config_error = config_error;
    if let State {
        backend: Backend::Headless(h),
        hecate,
    } = &mut state
    {
        h.add_output(hecate, "headless-1", (1920, 1080));
    }

    if let Err(err) = crate::ipc::IpcServer::start(&mut state) {
        tracing::warn!("IPC disabled: {err}");
    }
    // A nested hecate is a try-out beside the session, whose memory this is.
    if !matches!(kind, BackendKind::Winit)
        && let Some(path) = crate::wm::placement::memory::default_path()
    {
        state.hecate.window_memory.open(&path);
    }
    let socket = state.hecate.socket_name.clone().unwrap_or_default();
    tracing::info!("listening on WAYLAND_DISPLAY={socket}");
    // SAFETY: set before spawning any threads that read the environment.
    unsafe {
        std::env::set_var("WAYLAND_DISPLAY", &socket);
        std::env::set_var("XDG_CURRENT_DESKTOP", "hecate");
        std::env::set_var("XDG_SESSION_TYPE", "wayland");
        std::env::remove_var("DISPLAY");
    }
    crate::utils::set_child_env("WAYLAND_DISPLAY", Some(&socket));
    crate::utils::set_child_env("XDG_CURRENT_DESKTOP", Some("hecate"));
    crate::utils::set_child_env("XDG_SESSION_TYPE", Some("wayland"));
    for (k, v) in state.hecate.config.environment.clone() {
        crate::utils::set_child_env(&k, Some(&v));
    }
    // Sets DISPLAY for children when X11 is available.
    state.setup_xwayland();

    if let Some(path) = state.hecate.config_path.clone() {
        match crate::config::watch::watch(&path, &state.hecate.event_loop) {
            Ok(w) => state.hecate.config_watcher = Some(w),
            Err(err) => tracing::warn!("not watching the config for changes: {err}"),
        }
    }
    state.start_session();
    state.hecate.start_splash_timeout();
    for argv in state.hecate.config.autostart.clone() {
        state.hecate.spawn(&argv);
    }
    state.hecate.run_error_command();
    if let Some(cmd) = session_command {
        state.hecate.spawn(&["sh".into(), "-c".into(), cmd]);
    }

    event_loop.run(None, &mut state, |state| state.refresh_and_flush_clients())?;
    state.save_windows();
    state.hecate.save_blobs();
    let snapshots = state
        .backend
        .with_renderer(|r| state.hecate.save_snapshots(r))
        .unwrap_or_default();
    for handle in snapshots {
        let _ = handle.join();
    }
    state.end_session();
    state.backend.leave_on_screen();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt as _;

    /// The level a request names is the level hecate logs at from then on (CB4).
    #[test]
    fn a_log_level_takes_effect_while_it_runs() {
        let (filter, handle) =
            tracing_subscriber::reload::Layer::new(tracing_subscriber::EnvFilter::new("hecate=info"));
        let subscriber = tracing_subscriber::registry().with(filter);
        tracing::subscriber::with_default(subscriber, || {
            let debug = || tracing::enabled!(target: "hecate", tracing::Level::DEBUG);
            assert!(!debug());
            change_filter(&handle, "debug").unwrap();
            assert!(debug());
            assert!(!tracing::enabled!(target: "smithay", tracing::Level::INFO));
            change_filter(&handle, "warn").unwrap();
            assert!(!tracing::enabled!(target: "hecate", tracing::Level::INFO));
            assert!(change_filter(&handle, "loud").is_err());
        });
    }
}
