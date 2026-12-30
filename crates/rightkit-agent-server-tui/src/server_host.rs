//! What the terminal UI takes from the server that starts it, and the module paths under which the
//! screen code reaches it.

use std::path::Path;
use std::sync::OnceLock;

use rightkit_terminal_ui::nav::ModelChoice;

/// A `git` command that changes the repository: folder, arguments, standard input.
pub type GitWrite = fn(&Path, &[&str], Option<&[u8]>) -> Result<(), String>;

/// The server's side of the terminal UI. [`crate::tui_host::drive`] takes it and keeps it for the
/// rest of the process.
pub struct ServerHost {
    /// The app name of the host identity.
    pub app: &'static str,
    /// The app version of the host identity.
    pub version: &'static str,
    /// The file that receives raw stderr while the viewport is up.
    pub open_stderr_sink: fn() -> Option<std::fs::File>,
    /// Whether this launch asked never to start in the alternate screen.
    pub no_alt_screen_requested: fn() -> bool,
    /// The catalogue narrowed to the model cycling scope; `None` when there is no scope.
    pub scoped_cycle_models: fn(&[ModelChoice]) -> Option<Vec<ModelChoice>>,
    /// Whether the providers screen shows this provider.
    pub is_screen_provider: fn(&str) -> bool,
    /// `(name, summary)` rows of the custom slash commands.
    pub custom_command_rows: fn() -> Vec<(String, String)>,
    /// Pins or unpins a session; true when it is pinned afterwards.
    pub toggle_pin: fn(&str) -> bool,
    /// Runs a reading `git` command in a session folder.
    pub git_read: fn(&Path, &[&str]) -> Result<Vec<u8>, String>,
    /// [`ServerHost::git_read`] as text, without the line feed at its end.
    pub git_read_text: fn(&Path, &[&str]) -> Result<String, String>,
    /// Runs a `git` command that changes the repository, with its standard input.
    pub git_write: GitWrite,
    /// The stored GitHub access token, when signed in.
    pub resolve_github_token: fn() -> Result<Option<String>, String>,
}

static SERVER: OnceLock<ServerHost> = OnceLock::new();

pub(crate) fn install(host: ServerHost) {
    if SERVER.set(host).is_err() {
        tracing::debug!("the terminal UI already has its server host");
    }
}

fn server() -> &'static ServerHost {
    SERVER
        .get()
        .expect("`tui_host::drive` installs the server host before the screen uses it")
}

pub(crate) mod api_sessions {
    pub(crate) use rightkit_agent_server_contract::rewind;
}

pub(crate) mod cli {
    pub(crate) mod command_registry {
        pub(crate) use rightkit_agent_skills::commands::entries_for_surface;
    }
}

pub(crate) mod cli_log {
    pub(crate) fn open_stderr_sink() -> Option<std::fs::File> {
        (super::server().open_stderr_sink)()
    }
}

pub(crate) mod custom_commands {
    pub(crate) fn popup_rows() -> Vec<(String, String)> {
        (super::server().custom_command_rows)()
    }
}

pub(crate) mod git_workspace {
    use std::path::Path;

    pub(crate) fn read(folder: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        (super::server().git_read)(folder, args)
    }

    pub(crate) fn read_text(folder: &Path, args: &[&str]) -> Result<String, String> {
        (super::server().git_read_text)(folder, args)
    }

    pub(crate) fn write(folder: &Path, args: &[&str], input: Option<&[u8]>) -> Result<(), String> {
        (super::server().git_write)(folder, args, input)
    }
}

pub(crate) mod github_signin {
    pub(crate) fn resolve_access_token() -> Result<Option<String>, String> {
        (super::server().resolve_github_token)()
    }
}

pub(crate) mod host_identity {
    pub(crate) fn app() -> &'static str {
        super::server().app
    }

    pub(crate) fn version() -> &'static str {
        super::server().version
    }

    pub(crate) fn schema(name: &str) -> String {
        format!("{}.{name}", app())
    }

    pub(crate) fn prefixed(name: &str) -> String {
        format!("{}-{name}", app())
    }

    pub(crate) fn command(args: &str) -> String {
        format!("{} {args}", app())
    }
}

pub(crate) mod main_runtime {
    use rightkit_terminal_ui::nav::ModelChoice;

    pub(crate) fn no_alt_screen_requested() -> bool {
        (super::server().no_alt_screen_requested)()
    }

    pub(crate) fn scoped_cycle_models(catalog: &[ModelChoice]) -> Option<Vec<ModelChoice>> {
        (super::server().scoped_cycle_models)(catalog)
    }

    pub(crate) mod provider_setup {
        /// `Some` when the providers screen shows `id`.
        pub(crate) fn screen_provider(id: &str) -> Option<()> {
            (super::super::server().is_screen_provider)(id).then_some(())
        }
    }
}

pub(crate) mod session_seen {
    pub(crate) fn toggle_pin(id: &str) -> bool {
        (super::server().toggle_pin)(id)
    }
}
