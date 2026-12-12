//! `hecate-crossroads`: hecate's xdg-desktop-portal backend. Started by D-Bus (through its
//! systemd user unit) when the portal frontend first asks for
//! `org.freedesktop.impl.portal.desktop.hecate`.

use tracing_subscriber::EnvFilter;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("hecate-crossroads {}", env!("CARGO_PKG_VERSION"));
                return std::process::ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!(
                    "hecate-crossroads: hecate's xdg-desktop-portal backend\n\n\
                     Serves org.freedesktop.impl.portal.desktop.hecate on the session bus.\n\
                     Normally started by D-Bus; RUST_LOG=debug for more."
                );
                return std::process::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("hecate-crossroads: unknown argument {other:?} (try --help)");
                return std::process::ExitCode::from(2);
            }
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("hecate-crossroads: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    runtime.block_on(async {
        let conn = match hecate_crossroads::connect_session().await {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("session bus: {e}");
                return std::process::ExitCode::FAILURE;
            }
        };
        let _services = match hecate_crossroads::serve(&conn).await {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("{e:#}");
                return std::process::ExitCode::FAILURE;
            }
        };
        tracing::info!("serving {}", hecate_crossroads::BUS_NAME);
        std::future::pending::<()>().await;
        std::process::ExitCode::SUCCESS
    })
}
