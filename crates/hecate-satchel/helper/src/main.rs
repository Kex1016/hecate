//! The helper daemon, started by the bus on the first call (`dist/`) and gone half a minute
//! after the last.

use std::sync::Arc;
use std::time::Duration;

use hecate_satchel_helper::{Idle, serve};

const IDLE_EXIT: Duration = Duration::from_secs(30);

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc_geteuid() } != 0 {
        tracing::warn!("not running as root: only what the caller could do anyway will work");
    }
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
    tracing::info!("serving org.hecate.SatchelHelper");
    while !idle.expired(IDLE_EXIT) {
        std::thread::sleep(Duration::from_secs(1));
    }
    tracing::info!("idle, leaving");
    drop(conn);
    std::process::ExitCode::SUCCESS
}

unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}
