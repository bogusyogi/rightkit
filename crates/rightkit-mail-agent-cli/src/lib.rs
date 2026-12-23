//! Command-line client of a running mail app's agent service.
//!
//! One request, one JSON document on stdout. It opens no database and holds no mail account
//! token; its only secret is the pairing key in the OS credential store. Success exits 0, a
//! refusal exits 1, bad usage exits 2.

mod cli;
mod contract;
mod doctor;
mod envelope;
mod execute;
mod keystore;
mod link;

use cli::{Command, Parsed};
pub use contract::{contract, ContractApp, ContractWording};
use keystore::KeySource;
use link::Link;
use rightkit_roots::mode;
use serde_json::Value;
use std::ffi::OsString;
use std::io::Read;

/// What the host app supplies.
#[derive(Debug, Clone, Copy)]
pub struct AgentCliConfig {
    /// The app identity: its folder holds the crash reports.
    pub app: mode::AppId,
    /// The name shown in messages and crash reports.
    pub product_name: &'static str,
    /// The client binary's name, used by `--help`, `--version` and `doctor`.
    pub binary_name: &'static str,
    /// The host's `env!("CARGO_PKG_VERSION")`.
    pub version: &'static str,
    /// The agent service the app hosts.
    pub service: &'static str,
    /// The caller label. It is a claim only; the pairing key is the identity.
    pub caller: &'static str,
    /// File names, without suffix, of the executables allowed to host the service.
    pub host_stems: &'static [&'static str],
    /// Keychain service of the pairing key.
    pub keychain_service: &'static str,
    /// Item name of the pairing key (the account name everywhere but Windows).
    pub key_item: &'static str,
    /// Account name of the pairing key on Windows.
    pub key_windows_account: &'static str,
    /// Prefix of the Windows credential target.
    pub windows_prefix: &'static str,
}

/// What `run` prints.
enum Reply {
    /// Help or version text: stderr, exit 0.
    Info(String),
    /// One JSON document on stdout.
    Json { body: Value, code: i32 },
}

impl Reply {
    fn refusal(e: envelope::EngineError) -> Self {
        Reply::Json {
            body: e.to_json(),
            code: e.exit_code(),
        }
    }
}

/// The whole program: the read-only `contract` declaration, or one request with [`run`]. Returns
/// the exit code. `contract` is answered before anything reads a folder, a credential or the app.
pub fn run_app(config: AgentCliConfig, app: &ContractApp<'_>) -> i32 {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let answered = rightkit_agent_tools::contract_entry::handle_read_only_entry(
        &args,
        || Ok(contract(&config, app)),
        &mut std::io::stdout().lock(),
    );
    match answered {
        Some(code) => code.unwrap_or(1),
        None => run(config, std::env::args_os()),
    }
}

/// Run one request and return the exit code. `args` starts with the program name, as
/// `std::env::args_os()` does. It installs the process crash hook, so call it from `main`.
/// Stdin is read only for a command that takes JSON and has no `--json`.
pub fn run(config: AgentCliConfig, args: impl Iterator<Item = OsString>) -> i32 {
    use std::io::IsTerminal;
    install_crash_hook(&config);
    let keys = keystore::OsKeys { config: &config };
    let link = link::ServiceLink { config: &config };
    let stdin = std::io::stdin();
    // An interactive terminal is not input.
    let reply = if stdin.is_terminal() {
        respond(&config, args, &mut std::io::empty(), &keys, &link)
    } else {
        respond(&config, args, &mut stdin.lock(), &keys, &link)
    };
    match reply {
        Reply::Info(text) => {
            eprintln!("{text}");
            0
        }
        Reply::Json { body, code } => {
            println!("{body}");
            code
        }
    }
}

fn respond(
    config: &AgentCliConfig,
    args: impl Iterator<Item = OsString>,
    input: &mut dyn Read,
    keys: &dyn KeySource,
    link: &dyn Link,
) -> Reply {
    let cli = match cli::parse(config, args) {
        Parsed::Run(cli) => cli,
        Parsed::Info(text) => return Reply::Info(text),
        Parsed::Usage(e) => return Reply::refusal(e),
    };
    if cli.command == Command::Doctor {
        let report = doctor::report(config, keys, link, cli.dry_run);
        let code = if doctor::is_ready(&report) { 0 } else { 1 };
        return Reply::Json { body: report, code };
    }
    let result = execute::fill_stdin(cli.command, input)
        .and_then(|c| execute::execute(&c, cli.dry_run, keys, link, config.product_name));
    match result {
        Ok(body) => Reply::Json { body, code: 0 },
        Err(e) => Reply::refusal(e),
    }
}

/// Panic capture. The client opens no database, so reports go to `<app folder>/logs`, the folder
/// the app itself uses.
fn install_crash_hook(config: &AgentCliConfig) {
    let dir = mode::roots(&config.app, &mode::Mode::Release)
        .ok()
        .map(|r| r.app_dir.join("logs"))
        .unwrap_or_else(|| rightkit_crash::fallback_crash_dir(config.binary_name));
    let crash = rightkit_crash::CrashConfig::new(config.product_name, config.version, dir);
    rightkit_crash::install_process_hook(rightkit_crash::ProcessKind::Helper, crash);
}

#[cfg(test)]
mod tests;
