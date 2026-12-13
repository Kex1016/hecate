//! `hecate-scribe-helper`: Scribe's save-as-root helper, started by the system bus on the first
//! call (`dist/`) and gone half a minute after the last. See `hecate_scribe::helper`.

use std::sync::Arc;
use std::time::Duration;

use hecate_scribe::helper::service::{Idle, serve};

const IDLE_EXIT: Duration = Duration::from_secs(30);

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("hecate-scribe-helper: must run as root (the system bus starts it)");
        return std::process::ExitCode::FAILURE;
    }
    // Files the helper creates get exactly the mode it sets.
    // SAFETY: umask has no preconditions.
    unsafe { libc::umask(0o022) };
    let idle = Arc::new(Idle::new());
    let conn = match zbus::block_on(async {
        let b = zbus::connection::Builder::system()?;
        serve(b, idle.clone()).await
    }) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("cannot serve on the system bus: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    tracing::info!("serving {}", hecate_scribe::helper::BUS_NAME);
    while !idle.expired(IDLE_EXIT) {
        std::thread::sleep(Duration::from_secs(1));
    }
    tracing::info!("idle, leaving");
    drop(conn);
    std::process::ExitCode::SUCCESS
}
