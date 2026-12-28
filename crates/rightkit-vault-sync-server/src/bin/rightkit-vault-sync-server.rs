//! Native single-binary self-host entry point for `rightkit-vault-sync-server`.
//!
//! Reads configuration from the process environment (`SELFHOST_DATA_DIR`, `SELFHOST_PUBLIC_ORIGIN`,
//! `SYNC_JWT_SECRET`, `ALLOWED_APPS`, plus optional `SELFHOST_HOST`, `SELFHOST_PORT`,
//! `SELFHOST_COMPACT_HOURS`, `SELFHOST_CLIENT_IP_HEADER`, `DEPLOYMENT_MODE`, `WEB_ORIGINS`, etc.),
//! opens `${SELFHOST_DATA_DIR}/shard-0.sqlite` and `${SELFHOST_DATA_DIR}/blobs`, binds the HTTP
//! server, prints a structured JSON ready line to stdout, and shuts down gracefully on
//! `SIGINT`/`SIGTERM`.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

use std::io::Write;
use std::process::ExitCode;

use rightkit_vault_sync_server::selfhost::{serve, SelfHostConfig};

async fn wait_for_os_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let config = match SelfHostConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("rightkit-vault-sync-server refused to start: {err}");
            return ExitCode::FAILURE;
        }
    };

    let running = match serve(config).await {
        Ok(server) => server,
        Err(err) => {
            // Nothing has been served yet, so the text holds only settings and paths of this computer.
            eprintln!("rightkit-vault-sync-server failed to start: {err}");
            return ExitCode::FAILURE;
        }
    };

    let ready = serde_json::json!({
        "event": "sync.selfhost.listening",
        "host": running.host(),
        "port": running.port(),
    });
    println!("{ready}");
    let _ = std::io::stdout().flush();

    wait_for_os_signal().await;

    match running.shutdown().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!(
                "rightkit-vault-sync-server shutdown error: {}",
                err.log_class()
            );
            ExitCode::FAILURE
        }
    }
}
