//! The account service as one program. Settings come from the environment; see the README.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use rightkit_account_service::server::{serve, ServerConfig};

async fn asked_to_stop() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> ExitCode {
    let config = match ServerConfig::from_lookup(|name| std::env::var(name).ok()) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("account-service: {error}");
            return ExitCode::FAILURE;
        }
    };
    let running = match serve(config, asked_to_stop()).await {
        Ok(running) => running,
        Err(error) => {
            eprintln!("account-service: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("account-service: listening on {}", running.address);
    match running.stopped().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("account-service: {error}");
            ExitCode::FAILURE
        }
    }
}
