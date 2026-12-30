//! The whole MCP server program: its command line, which host it serves through and the exit code. The app passes its
//! names, and its `main` calls [`run_program`].
//!
//! ```text
//!   <program> --principal <id> [--harness <name>] [--key <file>] [--broker <state-dir>]
//! ```
//!
//! `--key` names the agent's key file (`rightkit_vault_agent::wire::AgentKey`); every request after `hello` is then
//! signed with it.
//!
//! It serves typed tools over stdio (stdout carries only the MCP protocol). The one thing it reads from the environment
//! is the pairing's capability token, in [`TOKEN_ENV`], which it removes at once; a token on the command line is refused.
//! The host is the desktop engine installed beside the program. With the `broker` feature and a broker program named,
//! `--broker` takes the state directory of a workload machine's broker, and the host is that broker instead. Either way
//! the OS must identify the executable installed beside the program before any byte is sent.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use rightkit_daemon::{executable_name, HostExpectation, Suite};
use rightkit_vault_agent::wire::AgentKey;

use zeroize::Zeroizing;

use crate::{
    serve_stdio, AgentServerConfig, DaemonEngine, EngineOptions, SessionDeclaration, TOKEN_ENV,
};

/// What one app's MCP server program is.
pub struct Program<'a> {
    /// The program's name, in the usage text and before an error.
    pub name: &'a str,
    /// The MCP server name reported in `initialize`.
    pub server_name: &'a str,
    /// The engine's local service name.
    pub service: &'a str,
    /// The `hello` label of the agent endpoint.
    pub app: &'a str,
    /// The engine's program name, installed beside this one.
    pub engine: &'a str,
    /// The workload broker's program name, installed beside this one on a workload machine. `--broker` is refused
    /// without it, and without the `broker` feature.
    pub broker: Option<&'a str>,
    /// The suite the engine serves in, or what to say when it cannot be resolved. Not asked with `--broker`.
    pub suite: &'a dyn Fn() -> Result<Suite, String>,
}

/// The broker program `--broker` may choose in this build.
fn broker_of<'a>(program: &Program<'a>) -> Option<&'a str> {
    program.broker.filter(|_| cfg!(feature = "broker"))
}

fn usage(program: &Program<'_>) -> String {
    let broker = match broker_of(program) {
        Some(_) => " [--broker <state-dir>]",
        None => "",
    };
    format!(
        "usage: {} --principal <id> [--harness <name>] [--key <file>]{broker}",
        program.name
    )
}

#[cfg(feature = "broker")]
fn broker_suite(state_dir: &str) -> Option<Suite> {
    let state = rightkit_vault_workload::broker::StateDir::new(state_dir).ok()?;
    Suite::at(state.suite_dir()).ok()
}

#[cfg(not(feature = "broker"))]
fn broker_suite(_state_dir: &str) -> Option<Suite> {
    None
}

/// The suite the host serves in and the file name of its executable.
fn host(program: &Program<'_>, state_dir: Option<&str>) -> Result<(Suite, String), String> {
    let Some(state_dir) = state_dir else {
        return Ok(((program.suite)()?, executable_name(program.engine)));
    };
    let broker = broker_of(program).ok_or_else(|| usage(program))?;
    let suite = broker_suite(state_dir)
        .ok_or_else(|| format!("--broker must be the absolute state directory of {broker}"))?;
    Ok((suite, executable_name(broker)))
}

/// Whether `arg` is an attempt to pass the capability token on the command line.
fn carries_token(arg: &str) -> bool {
    arg.starts_with("--token") || arg.starts_with("--principal-token") || arg.starts_with("at_")
}

fn serve(
    program: &Program<'_>,
    args: impl IntoIterator<Item = OsString>,
    token: Option<Zeroizing<String>>,
) -> Result<(), String> {
    let mut args = args
        .into_iter()
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| usage(program))?;
    if args.iter().any(|arg| carries_token(arg)) {
        return Err(format!(
            "the capability token is read from {TOKEN_ENV}, never from the command line"
        ));
    }
    let state_dir =
        SessionDeclaration::take_flag(&mut args, "--broker").map_err(|_| usage(program))?;
    let key_file = SessionDeclaration::take_flag(&mut args, "--key").map_err(|_| usage(program))?;
    let mut declaration = SessionDeclaration::from_args(&args).map_err(|_| usage(program))?;
    if let Some(token) = token {
        declaration = declaration.with_token(&token);
        declaration
            .check()
            .map_err(|_| format!("{TOKEN_ENV} is not a capability token"))?;
    }
    let (suite, host_file) = host(program, state_dir.as_deref())?;
    let expect = HostExpectation::sibling_executable(host_file)
        .map_err(|_| "the host executable could not be located".to_string())?;
    let options = EngineOptions::new(program.service, program.app, expect).suite(suite);
    let engine = Arc::new(DaemonEngine::new(options));
    let mut config = AgentServerConfig::new(program.server_name, engine, declaration);
    if let Some(key_file) = key_file {
        config = config.with_key(Arc::new(load_key(&key_file)?));
    }
    serve_stdio(config).map_err(|_| "the MCP server stopped with an error".to_string())
}

/// The agent's key. The message names neither the path nor anything the file holds.
fn load_key(path: &str) -> Result<AgentKey, String> {
    AgentKey::load(Path::new(path))
        .map_err(|_| "--key must name an agent key file that only this user can read".to_string())
}

/// Runs the server until its input ends, `args` being the words after the program name. Exits 0, or 2 with one line on
/// stderr.
pub fn run_program(program: &Program<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    // Read before anything else runs, and removed so nothing this process starts inherits it.
    let token = std::env::var(TOKEN_ENV).ok().map(Zeroizing::new);
    std::env::remove_var(TOKEN_ENV);
    match serve(program, args, token) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // stderr only: stdout belongs to the MCP protocol.
            eprintln!("{}: {message}", program.name);
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unresolved() -> Result<Suite, String> {
        Err("no suite".to_string())
    }

    fn program(broker: Option<&'static str>) -> Program<'static> {
        Program {
            name: "tv-mcp",
            server_name: "tv-vault-mcp",
            service: "tv-vault",
            app: "tv-agent",
            engine: "tv-engine",
            broker,
            suite: &unresolved,
        }
    }

    #[test]
    fn the_engine_host_is_in_the_apps_suite() {
        assert_eq!(
            host(&program(None), None).err(),
            Some("no suite".to_string())
        );
    }

    #[test]
    fn a_broker_is_refused_by_a_program_that_names_none() {
        assert_eq!(
            host(&program(None), Some("/state")).err(),
            Some("usage: tv-mcp --principal <id> [--harness <name>] [--key <file>]".to_string())
        );
    }

    #[cfg(feature = "broker")]
    #[test]
    fn a_broker_host_is_chosen_from_its_state_directory() -> Result<(), String> {
        let broker = program(Some("tv-broker"));
        assert_eq!(
            host(&broker, Some("relative")).err(),
            Some("--broker must be the absolute state directory of tv-broker".to_string())
        );
        let state = std::env::temp_dir().join("rk-vault-mcp-broker-state");
        let state = state.to_str().ok_or("the temp path is not text")?;
        let (_suite, host_file) = host(&broker, Some(state))?;
        assert_eq!(host_file, executable_name("tv-broker"));
        Ok(())
    }

    #[test]
    fn a_token_on_the_command_line_is_refused() {
        for line in [
            "--principal p --token at_00",
            "--principal p --token=at_00",
            "--principal p --principal-token at_00",
            "--principal p --harness at_00",
        ] {
            let args = line.split_whitespace().map(OsString::from);
            let refused = serve(&program(None), args, None).err().unwrap_or_default();
            assert!(refused.contains(TOKEN_ENV), "{line}: {refused}");
            assert!(!refused.contains("at_00"), "the refusal echoes the token");
        }
    }

    #[test]
    fn a_command_line_without_a_principal_is_the_usage() {
        assert_eq!(
            serve(&program(None), Vec::new(), None),
            Err("usage: tv-mcp --principal <id> [--harness <name>] [--key <file>]".to_string())
        );
    }

    #[test]
    fn a_key_that_cannot_be_read_is_refused_without_its_path() {
        assert_eq!(
            load_key("/nonexistent/agent.key").err(),
            Some("--key must name an agent key file that only this user can read".to_string())
        );
    }
}
