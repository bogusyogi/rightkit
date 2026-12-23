//! The broker program: its command line, each command and its exit code. The app passes its names and every word a
//! person reads, and its `main` calls [`run`].
//!
//! ```text
//!   <program> enroll --state-dir <dir> --label <name> [--key-file <path>]
//!   <program> run --state-dir <dir> [--key-file <path>] [--revocation-url <https url>]
//!   <program> status --state-dir <dir>
//!   <program> apply-revocations --state-dir <dir> [--file <path>]
//! ```
//!
//! The environment is never read: every setting is an argument, so a unit file or a service definition is the whole
//! configuration. The program exits 0 when done, 2 on a failure that starting again may cure ([`Failure::Retry`], which
//! a usage error is) and 3 on one it will not ([`Failure::Final`], for a service manager not to restart).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::{
    apply_revocations, enroll_interactive, flags, read_document, standing, start, unix_now,
    EnrollPrompts, Enrolled, Failure, Options, Report, Source, Standing, StateDir,
};

/// What one app's broker program is.
pub struct Program<'a> {
    /// The program's name, in the usage text and before an error.
    pub name: &'a str,
    /// The local service name agents connect to.
    pub service: String,
    /// The app label agents say hello with.
    pub agent_app: String,
    /// The program's version, as the service reports it.
    pub version: String,
    /// Where the running broker's events go.
    pub report: Report,
    /// What the person reads while enrolling.
    pub prompts: EnrollPrompts<'a>,
    /// What to say once the machine is enrolled.
    pub enrolled: &'a dyn Fn(&Enrolled) -> String,
    /// What to say for `status`.
    pub status: &'a dyn Fn(&Standing) -> String,
    /// What to say once a revocation list of this sequence number is kept.
    pub revocations_kept: &'a dyn Fn(u64) -> String,
    /// What to say once the broker serves this credential until this unix time.
    pub serving: &'a dyn Fn(&str, u64) -> String,
}

/// One accepted command line.
enum Command {
    Enroll {
        dir: StateDir,
        key_file: PathBuf,
        label: String,
    },
    Run {
        dir: StateDir,
        key_file: PathBuf,
        revocations: Option<Source>,
    },
    Status {
        dir: StateDir,
    },
    ApplyRevocations {
        dir: StateDir,
        file: Option<PathBuf>,
    },
}

fn usage(program: &str) -> String {
    format!(
        "usage: {program} enroll --state-dir <dir> --label <name> [--key-file <path>]\n       \
         {program} run --state-dir <dir> [--key-file <path>] [--revocation-url <https url>]\n       \
         {program} status --state-dir <dir>\n       \
         {program} apply-revocations --state-dir <dir> [--file <path>]"
    )
}

fn required(map: &BTreeMap<String, String>, name: &str, program: &str) -> Result<String, String> {
    map.get(name)
        .cloned()
        .ok_or_else(|| format!("--{name} is required\n{}", usage(program)))
}

fn key_file(map: &BTreeMap<String, String>, dir: &StateDir) -> PathBuf {
    match map.get("key-file") {
        Some(path) => PathBuf::from(path),
        None => dir.default_key_file(),
    }
}

/// The command the words after the program name ask for. Nothing is read or written.
fn command(args: &[String], program: &str) -> Result<Command, String> {
    let (name, rest) = args.split_first().ok_or_else(|| usage(program))?;
    let allowed: &[&str] = match name.as_str() {
        "enroll" => &["state-dir", "label", "key-file"],
        "run" => &["state-dir", "key-file", "revocation-url"],
        "status" => &["state-dir"],
        "apply-revocations" => &["state-dir", "file"],
        _ => return Err(usage(program)),
    };
    let map = flags(rest, allowed).ok_or_else(|| usage(program))?;
    let dir = StateDir::new(&required(&map, "state-dir", program)?)?;
    Ok(match name.as_str() {
        "enroll" => Command::Enroll {
            label: required(&map, "label", program)?,
            key_file: key_file(&map, &dir),
            dir,
        },
        "run" => Command::Run {
            key_file: key_file(&map, &dir),
            revocations: match map.get("revocation-url") {
                None => None,
                Some(url) => Some(Source::new(url).ok_or_else(|| {
                    "--revocation-url must be https://host/path, without a port or a query"
                        .to_string()
                })?),
            },
            dir,
        },
        "status" => Command::Status { dir },
        _ => Command::ApplyRevocations {
            file: map.get("file").map(PathBuf::from),
            dir,
        },
    })
}

fn execute(command: Command, program: &Program<'_>) -> Result<(), Failure> {
    match command {
        Command::Enroll {
            dir,
            key_file,
            label,
        } => {
            let enrolled = enroll_interactive(
                &dir,
                &key_file,
                &label,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout(),
                &program.prompts,
            )?;
            println!("{}", (program.enrolled)(&enrolled));
        }
        Command::Run {
            dir,
            key_file,
            revocations,
        } => {
            let running = start(Options {
                state: dir,
                key_file,
                revocations,
                service: program.service.clone(),
                agent_app: program.agent_app.clone(),
                version: program.version.clone(),
                report: program.report.clone(),
            })?;
            println!(
                "{}",
                (program.serving)(running.credential(), running.expires_at())
            );
            // Serves until the process is stopped.
            loop {
                std::thread::park();
            }
        }
        Command::Status { dir } => {
            println!("{}", (program.status)(&standing(&dir, unix_now())?));
        }
        Command::ApplyRevocations { dir, file } => {
            let text = read_document(file.as_deref().map(Path::new))?;
            let seq = apply_revocations(&dir, &text, unix_now())?;
            println!("{}", (program.revocations_kept)(seq));
        }
    }
    Ok(())
}

fn exit_status(failure: &Failure) -> u8 {
    match failure {
        Failure::Retry(_) => 2,
        Failure::Final(_) => 3,
    }
}

/// Runs one command line, `args` being the words after the program name.
pub fn run(program: Program<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let done = args
        .into_iter()
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| usage(program.name))
        .and_then(|args| command(&args, program.name))
        .map_err(Failure::Retry)
        .and_then(|command| execute(command, &program));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("{}: {failure}", program.name);
            ExitCode::from(exit_status(&failure))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    fn refusal(line: &str) -> Option<String> {
        command(&words(line), "tv-broker").err()
    }

    #[test]
    fn an_unknown_command_or_flag_is_answered_with_the_usage() {
        for line in ["", "serve", "status --label x", "status --state-dir"] {
            assert_eq!(refusal(line), Some(usage("tv-broker")), "{line}");
        }
        assert_eq!(
            refusal("status"),
            Some(format!("--state-dir is required\n{}", usage("tv-broker")))
        );
    }

    #[test]
    fn enroll_needs_a_label_and_keys_default_to_the_state_directory() -> Result<(), String> {
        let state = std::env::temp_dir().join("rk-workload-cli-state");
        let state = state.to_str().ok_or("the temp path is not text")?;
        let args = |rest: &[&str]| -> Vec<String> {
            ["enroll", "--state-dir", state]
                .iter()
                .chain(rest)
                .map(|word| word.to_string())
                .collect()
        };
        assert_eq!(
            command(&args(&[]), "tv-broker").err(),
            Some(format!("--label is required\n{}", usage("tv-broker")))
        );
        match command(&args(&["--label", "Build"]), "tv-broker")? {
            Command::Enroll {
                dir,
                key_file,
                label,
            } => {
                assert_eq!(label, "Build");
                assert_eq!(key_file, dir.default_key_file());
                Ok(())
            }
            _ => Err("not an enrolment".to_string()),
        }
    }

    #[test]
    fn only_an_https_revocation_address_is_taken() -> Result<(), String> {
        let state = std::env::temp_dir().join("rk-workload-cli-run");
        let state = state.to_str().ok_or("the temp path is not text")?;
        let args = [
            "run",
            "--state-dir",
            state,
            "--revocation-url",
            "http://a.example/l",
        ]
        .map(str::to_string);
        assert_eq!(
            command(&args, "tv-broker").err(),
            Some(
                "--revocation-url must be https://host/path, without a port or a query".to_string()
            )
        );
        Ok(())
    }

    #[test]
    fn only_a_final_failure_exits_three() {
        assert_eq!(exit_status(&Failure::Retry(String::new())), 2);
        assert_eq!(exit_status(&Failure::Final(String::new())), 3);
    }
}
