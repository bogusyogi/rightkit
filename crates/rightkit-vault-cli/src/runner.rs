//! The whole command program (feature `client`): the command line, the engine connection, each command and the exit
//! code. The program passes its names, its commands and its waiting message, and its `main` calls [`run_cli`].
//!
//! `status`, `lock`, `list`, `match` and `generate` print exactly one JSON object on stdout, the CLI output contract
//! (`rightkit_password_vault::client::Outcome`), and exit with that outcome's code. `read`, `totp`, `run` and `inject`
//! use stored secrets, and each run waits until the owner approves it in the app window. Their stdout is the value, the
//! filled text or the program's own output; a failure is the same JSON object on stderr with the same exit codes.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use rightkit_daemon::{executable_name, HostExpectation, Suite};
use rightkit_password_vault::client::{ClientOptions, Outcome, Status, VaultClient};

use crate::client::{inject_failure, owner_failure, run_failure, Failure};
use crate::completions::{completions, Command};
use crate::grammar::{parse, Invocation};
use crate::inject::{inject, InjectError, Output};
use crate::owner::{pause, read_one, Engine, OwnerError};
use crate::reference::Reference;
use crate::run::run_profile;

/// What one app's command program is.
pub struct Cli<'a> {
    /// The program's name, which is also its `hello` label at the engine.
    pub app: &'a str,
    /// The scheme of a secret reference: `scheme://item/field`.
    pub scheme: &'a str,
    /// The commands offered, in the order shell completions list them. Any other word is refused.
    pub commands: &'a [Command],
    /// The engine's program name, installed beside this one. The OS must identify it before any byte is sent.
    pub engine: &'a str,
    /// The engine's local service name.
    pub service: &'a str,
    /// The suite the vault lives in; `None` when it cannot be resolved. Asked only when a command connects.
    pub suite: &'a dyn Fn() -> Option<Suite>,
    /// Said on stderr while the owner is asked.
    pub waiting: &'a str,
}

/// A command that did not finish: the outcome to print on stderr. Its exit code is the outcome's.
struct Refusal(Box<Outcome>);

/// A refusal with a fixed code, decided here.
fn refusal(status: Status, code: &str) -> Refusal {
    Refusal(Box::new(Outcome::local(status, code)))
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Refusal {
        refusal(failure.status, &failure.code)
    }
}

impl From<OwnerError> for Refusal {
    fn from(error: OwnerError) -> Refusal {
        owner_failure(&error).into()
    }
}

/// Nothing sets it: Ctrl-C ends the program, and the engine drops a request nobody asks after.
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Runs one command line, `args` being the words after the program name. An argument that is not Unicode, an unknown
/// command or a malformed one is `invalid_request`.
pub fn run_cli(cli: &Cli<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let command = args
        .into_iter()
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
        .and_then(|args| parse(&args, cli.scheme, cli.commands));
    let Some(command) = command else {
        return emit(&Outcome::local(Status::InvalidRequest, "invalid"));
    };
    let done = match command {
        Invocation::Status => return emit(&answer(cli, VaultClient::status)),
        Invocation::Lock => return emit(&answer(cli, VaultClient::lock)),
        Invocation::List { query } => {
            return emit(&answer(cli, |client| match query.as_deref() {
                Some(text) => client.list_query(text),
                None => client.list(),
            }))
        }
        Invocation::Match { target } => {
            return emit(&answer(cli, |client| client.matches(&target)))
        }
        Invocation::Generate { options } => {
            return emit(&answer(cli, |client| client.generate(options)))
        }
        Invocation::Read { reference } => read(cli, reference),
        Invocation::Run {
            profile,
            program,
            args,
        } => run(cli, profile.as_deref(), &program, &args),
        Invocation::Inject {
            template,
            out,
            overwrite,
        } => fill(cli, &template, out.as_deref(), overwrite),
        Invocation::Completions { shell } => {
            print(completions(shell, cli.app, cli.commands).as_bytes())
        }
    };
    match done {
        Ok(code) => code,
        Err(Refusal(outcome)) => {
            if let Some(line) = outcome.to_json() {
                eprintln!("{line}");
            }
            ExitCode::from(outcome.exit_code())
        }
    }
}

/// Reach the engine installed beside this program.
fn connect(cli: &Cli<'_>) -> Result<VaultClient, Box<Outcome>> {
    fn failed(code: &str) -> Box<Outcome> {
        Box::new(Outcome::local(Status::TransportFailure, code))
    }
    let suite = (cli.suite)().ok_or_else(|| failed("suite_unresolved"))?;
    let expect = HostExpectation::sibling_executable(executable_name(cli.engine))
        .map_err(|_| failed("host_error"))?;
    VaultClient::connect(&ClientOptions::new(cli.service, cli.app, expect).suite(suite))
}

/// One call, as the outcome to print.
fn answer(cli: &Cli<'_>, call: impl FnOnce(&VaultClient) -> Outcome) -> Outcome {
    match connect(cli) {
        Ok(client) => call(&client),
        Err(outcome) => *outcome,
    }
}

/// The owner's engine for one command, with the waiting message said once it is reached.
fn owner_engine(cli: &Cli<'_>) -> Result<Box<dyn Engine>, Refusal> {
    let engine: Box<dyn Engine> = Box::new(connect(cli).map_err(Refusal)?);
    eprintln!("{}", cli.waiting);
    Ok(engine)
}

fn read(cli: &Cli<'_>, reference: Reference) -> Result<ExitCode, Refusal> {
    let engine = owner_engine(cli)?;
    let value = read_one(&*engine, reference, &CANCEL, &pause)?;
    print(value.as_bytes()).and_then(|_| print(b"\n"))
}

fn run(
    cli: &Cli<'_>,
    profile: Option<&Path>,
    program: &str,
    args: &[String],
) -> Result<ExitCode, Refusal> {
    let connect = || owner_engine(cli);
    run_profile(profile, cli.scheme, program, args, connect, &CANCEL, &pause)
        .map(ExitCode::from)
        .map_err(|error| {
            if let crate::run::RunError::Profile(reason) = &error {
                eprintln!("{}: {reason}", cli.app);
            }
            match run_failure(error) {
                Ok(failure) => Refusal::from(failure),
                Err(refused) => refused,
            }
        })
}

fn fill(
    cli: &Cli<'_>,
    template: &Path,
    out: Option<&Path>,
    overwrite: bool,
) -> Result<ExitCode, Refusal> {
    let output = match out {
        None => Output::Stdout,
        Some(path) => Output::File { path, overwrite },
    };
    // Connects only when the template has a reference, and after the output check.
    let connect = || owner_engine(cli);
    let filled = inject(template, cli.scheme, output, connect, &CANCEL, &pause).map_err(
        |error| {
            if let InjectError::Template(reason) = &error {
                eprintln!("{}: {reason}", cli.app);
            }
            match inject_failure(error) {
                Ok(failure) => Refusal::from(failure),
                Err(refused) => refused,
            }
        },
    )?;
    match filled {
        Some(text) => print(text.as_bytes()),
        None => Ok(ExitCode::SUCCESS),
    }
}

fn print(bytes: &[u8]) -> Result<ExitCode, Refusal> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map(|()| ExitCode::SUCCESS)
        .map_err(|_| refusal(Status::TransportFailure, "host_error"))
}

/// Print the outcome as the single JSON line and return its exit code.
fn emit(outcome: &Outcome) -> ExitCode {
    ExitCode::from(outcome.write_line(&mut io::stdout().lock()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFERED: &[Command] = &[Command {
        name: "status",
        summary: "",
    }];

    fn cli(suite: &dyn Fn() -> Option<Suite>) -> Cli<'_> {
        Cli {
            app: "tv",
            scheme: "tv",
            commands: OFFERED,
            engine: "tv-engine",
            service: "tv-vault",
            suite,
            waiting: "Waiting.",
        }
    }

    #[test]
    fn a_suite_that_cannot_be_resolved_is_a_transport_failure() {
        let outcome = connect(&cli(&|| None)).err();
        assert_eq!(
            outcome.as_ref().map(|outcome| outcome.status),
            Some(Status::TransportFailure)
        );
        assert_eq!(
            outcome.and_then(|outcome| outcome.error_code),
            Some("suite_unresolved".to_owned())
        );
    }

    #[test]
    fn a_command_line_that_is_not_offered_is_an_invalid_request() {
        let unresolved = || None::<Suite>;
        let program = cli(&unresolved);
        for line in [vec![], vec![OsString::from("lock")]] {
            assert_eq!(
                format!("{:?}", run_cli(&program, line)),
                format!("{:?}", ExitCode::from(Status::InvalidRequest.exit_code()))
            );
        }
    }
}
