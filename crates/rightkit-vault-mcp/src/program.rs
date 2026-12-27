//! The whole MCP server program: its command line, which host it serves through and the exit code. The app passes its
//! names, and its `main` calls [`run_program`].
//!
//! ```text
//!   <program> --principal <id> [--harness <name>] [--broker <state-dir>]
//! ```
//!
//! It serves typed tools over stdio (stdout carries only the MCP protocol) and reads nothing from the environment. The
//! host is the desktop engine installed beside the program. With the `broker` feature and a broker program named,
//! `--broker` takes the state directory of a workload machine's broker, and the host is that broker instead. Either way
//! the OS must identify the executable installed beside the program before any byte is sent.

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;

use rightkit_daemon::{executable_name, HostExpectation, Suite};

use crate::{serve_stdio, AgentServerConfig, DaemonEngine, EngineOptions, SessionDeclaration};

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
        "usage: {} --principal <id> [--harness <name>]{broker}",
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

fn serve(program: &Program<'_>, args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let mut args = args
        .into_iter()
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| usage(program))?;
    let state_dir =
        SessionDeclaration::take_flag(&mut args, "--broker").map_err(|_| usage(program))?;
    let declaration = SessionDeclaration::from_args(&args).map_err(|_| usage(program))?;
    let (suite, host_file) = host(program, state_dir.as_deref())?;
    let expect = HostExpectation::sibling_executable(host_file)
        .map_err(|_| "the host executable could not be located".to_string())?;
    let options = EngineOptions::new(program.service, program.app, expect).suite(suite);
    let engine = Arc::new(DaemonEngine::new(options));
    serve_stdio(AgentServerConfig::new(
        program.server_name,
        engine,
        declaration,
    ))
    .map_err(|_| "the MCP server stopped with an error".to_string())
}

/// Runs the server until its input ends, `args` being the words after the program name. Exits 0, or 2 with one line on
/// stderr.
pub fn run_program(program: &Program<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    match serve(program, args) {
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
            Some("usage: tv-mcp --principal <id> [--harness <name>]".to_string())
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
    fn a_command_line_without_a_principal_is_the_usage() {
        assert_eq!(
            serve(&program(None), Vec::new()),
            Err("usage: tv-mcp --principal <id> [--harness <name>]".to_string())
        );
    }
}
