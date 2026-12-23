//! The whole provider program: what its first argument asks for, the registration calls, the server and the exit code
//! (0 done, 1 refused or failed, 2 usage, 3 not supported by this Windows build). The binary is a GUI-subsystem program,
//! so the commands a person runs report in a message box. The app passes its names, its engine and every word.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::process::ExitCode;

use super::ffi::show_notice;
use super::register::{register, status, unregister};
use super::server::{serve, ServerOptions};
use crate::plugin::engine::{Engine, EngineFailure};
use crate::plugin::host::{PluginState, ProviderCommand, RegisterError};

const EXIT_FAILED: u8 = 1;
const EXIT_USAGE: u8 = 2;

/// What one app's provider program is.
pub struct Provider<'a> {
    /// The class id and how the server runs.
    pub server: ServerOptions,
    /// The name shown in Settings and in the passkey chooser.
    pub display_name: &'a str,
    /// The connection to the signing service, made only when the OS activates the server.
    pub engine: &'a dyn Fn() -> Result<Box<dyn Engine>, EngineFailure>,
    /// The title of every message box.
    pub title: &'a str,
    /// What to say when registering, removing or reading the plugin failed.
    pub failed: &'a dyn Fn(RegisterError) -> String,
    /// What to say about whether the person switched the provider on.
    pub state: &'a dyn Fn(PluginState) -> String,
    /// What to say once the registration is removed.
    pub unregistered: &'a str,
    /// What to say for an argument it does not know.
    pub usage: &'a str,
}

fn failure(provider: &Provider<'_>, error: RegisterError) -> ExitCode {
    show_notice(provider.title, &(provider.failed)(error), true);
    ExitCode::from(error.exit_code())
}

fn report_status(provider: &Provider<'_>) -> ExitCode {
    match status(provider.server.clsid) {
        Ok(state) => {
            show_notice(provider.title, &(provider.state)(state), false);
            ExitCode::SUCCESS
        }
        Err(error) => failure(provider, error),
    }
}

/// Runs the COM server to its idle exit.
fn activated(provider: &Provider<'_>) -> ExitCode {
    match (provider.engine)() {
        Ok(engine) => match serve(&provider.server, engine) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(EXIT_FAILED),
        },
        Err(_) => ExitCode::from(EXIT_FAILED),
    }
}

/// Does what the first of `args`, the words after the program name, asks for.
pub fn run_provider(
    provider: &Provider<'_>,
    args: impl IntoIterator<Item = OsString>,
) -> ExitCode {
    // Lossy: `args` panics on an argument that is not valid Unicode, and such a word is unknown anyway.
    let first = args
        .into_iter()
        .next()
        .map(|arg| arg.to_string_lossy().into_owned());
    match ProviderCommand::from_argument(first.as_deref()) {
        ProviderCommand::Activate => activated(provider),
        ProviderCommand::Register => {
            match register(provider.server.clsid, provider.display_name) {
                Ok(_) => report_status(provider),
                Err(error) => failure(provider, error),
            }
        }
        ProviderCommand::Unregister => match unregister(provider.server.clsid) {
            Ok(()) => {
                show_notice(provider.title, provider.unregistered, false);
                ExitCode::SUCCESS
            }
            Err(error) => failure(provider, error),
        },
        ProviderCommand::Status => report_status(provider),
        ProviderCommand::Unknown => {
            show_notice(provider.title, provider.usage, true);
            ExitCode::from(EXIT_USAGE)
        }
    }
}
