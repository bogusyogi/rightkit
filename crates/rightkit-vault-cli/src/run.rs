//! Runs a program with a profile's values in its environment, after the owner approves.
//!
//! The program is located before the owner is asked, and the owner sees the located path.
//! Secret values go into the child's environment only, never into argv. The child inherits
//! the parent's environment, then the profile's entries are added over it. Standard streams
//! are inherited and the child stays in the terminal's foreground, so it can read the keyboard
//! and Ctrl-C reaches it. On Unix every other descriptor is closed in the child
//! (`rightkit_child_process::status_inherited_terminal`).

use crate::envfile::{self, EnvError, Profile, Setting};
use crate::owner::{ask, Action, Engine, OwnerError, Request};
use crate::read_text;
use crate::reference::Reference;
use rightkit_child_process::status_inherited_terminal;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Runs `program` with `args` under `profile`, after one owner request that names both.
///
/// Returns the child's exit code. A signal exit is reported as 128 plus the signal number.
/// `cancel` ends the wait for the owner. Once the program runs, it ends when it ends.
pub fn run(
    engine: &dyn Engine,
    profile: Profile,
    program: &str,
    args: &[String],
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<i32, OwnerError> {
    // The full path, so the owner reads where the program is and not where the caller stands.
    let located = std::path::absolute(locate_program(program)?)
        .map_err(|error| OwnerError::Spawn(error.kind()))?;
    let shown = located
        .to_str()
        .ok_or(OwnerError::ProgramNotFound)?
        .to_owned();
    let secret_refs: Vec<Reference> = profile
        .entries()
        .iter()
        .filter_map(|entry| match entry.setting() {
            Setting::Secret(reference) => Some(reference.clone()),
            Setting::Plain(_) => None,
        })
        .collect();
    let request = Request {
        action: Action::Run,
        refs: secret_refs,
        program: Some(shown),
        args: args.to_vec(),
    };
    // Without a secret there is nothing for the owner to decide.
    let values = if request.refs.is_empty() {
        Vec::new()
    } else {
        ask(engine, request, cancel, wait)?
    };

    let mut command = Command::new(&located);
    command.args(args);
    let mut approved = values.iter();
    for entry in profile.entries() {
        match entry.setting() {
            Setting::Plain(text) => {
                command.env(entry.name(), text);
            }
            Setting::Secret(_) => {
                let value = approved.next().ok_or(OwnerError::CountMismatch)?;
                command.env(entry.name(), value.as_str());
            }
        }
    }
    drop(values);
    status_inherited_terminal(&mut command)
        .map(exit_code)
        .map_err(|error| OwnerError::Spawn(error.kind()))
}

/// Why [`run_profile`] did not start the program. `Connect` carries the error of the caller's `connect`.
#[derive(Debug)]
pub enum RunError<E> {
    /// The profile file could not be read, or is over the size limit.
    Unreadable,
    /// The profile was refused.
    Profile(EnvError),
    /// `connect` could not reach the engine.
    Connect(E),
    /// The owner request ended without values, or the program could not start.
    Owner(OwnerError),
}

/// [`run`] with the profile read from `path` (an empty profile without one). `connect` runs only once the profile is
/// accepted. The exit code is a byte: one that does not fit (Windows codes are 32 bits) is 1, still a failure.
pub fn run_profile<'e, E>(
    path: Option<&Path>,
    scheme: &str,
    program: &str,
    args: &[String],
    connect: impl FnOnce() -> Result<Box<dyn Engine + 'e>, E>,
    cancel: &AtomicBool,
    wait: &dyn Fn(Duration),
) -> Result<u8, RunError<E>> {
    let profile = match path {
        None => Profile::default(),
        Some(path) => {
            let text = read_text(path).map_err(|_| RunError::Unreadable)?;
            envfile::parse(&text, scheme).map_err(RunError::Profile)?
        }
    };
    let engine = connect().map_err(RunError::Connect)?;
    let code =
        run(&*engine, profile, program, args, cancel, wait).map_err(RunError::Owner)?;
    Ok(u8::try_from(code).unwrap_or(1))
}

/// Finds the program on disk. A name with a directory part is checked as given; a bare name
/// is searched on `PATH`. Only existence as a file is checked, not the execute bit.
fn locate_program(program: &str) -> Result<PathBuf, OwnerError> {
    if program.is_empty() {
        return Err(OwnerError::ProgramNotFound);
    }
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        return if direct.is_file() {
            Ok(direct.to_path_buf())
        } else {
            Err(OwnerError::ProgramNotFound)
        };
    }
    let names = candidate_names(program);
    let path_var = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path_var) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(OwnerError::ProgramNotFound)
}

fn candidate_names(program: &str) -> Vec<String> {
    if !cfg!(windows) || Path::new(program).extension().is_some() {
        return vec![program.to_owned()];
    }
    let exts = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    let mut names = vec![program.to_owned()];
    names.extend(
        exts.split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| format!("{program}{ext}")),
    );
    names
}

fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::owner::testing::{reply, Script};
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn child_gets_profile_values_and_parent_env_is_unchanged() -> TestResult {
        let profile = envfile::parse(
            "SYNTHETIC_CLI_SECRET=example://item/field\nSYNTHETIC_CLI_PLAIN=plain-text\n",
            "example",
        )?;
        let script = Script::new(vec![
            reply(json!({"request": "run-1", "expires_in": 30})),
            reply(json!({"state": "approved", "values": ["synthetic-cli-value"]})),
        ]);
        let args = vec![
            "-c".to_owned(),
            "[ \"$SYNTHETIC_CLI_SECRET\" = synthetic-cli-value ] && [ \"$SYNTHETIC_CLI_PLAIN\" = plain-text ] && exit 7; exit 3"
                .to_owned(),
        ];
        let cancel = AtomicBool::new(false);
        let code = run(
            &script,
            profile,
            "/bin/sh",
            &args,
            &cancel,
            &|_: Duration| {},
        )?;
        assert_eq!(code, 7);
        assert!(env::var_os("SYNTHETIC_CLI_SECRET").is_none());
        assert_eq!(
            script.methods(),
            ["vault.owner.request", "vault.owner.result"]
        );
        let sent = script.params(0).ok_or("no request sent")?;
        assert_eq!(sent.get("action"), Some(&json!("run")));
        assert_eq!(sent.get("program"), Some(&json!("/bin/sh")));
        Ok(())
    }

    #[test]
    fn a_profile_that_is_not_accepted_never_connects() -> TestResult {
        let path = std::env::temp_dir().join(format!(
            "rightkit-vault-cli-run-{}-profile",
            std::process::id()
        ));
        let attempt = |path: &Path| {
            run_profile(
                Some(path),
                "example",
                "/bin/sh",
                &[],
                || Err::<Box<dyn Engine>, &str>("connected"),
                &AtomicBool::new(false),
                &|_: Duration| {},
            )
        };
        assert!(matches!(attempt(&path), Err(RunError::Unreadable)));
        std::fs::write(&path, "PATH=/synthetic\n")?;
        let refused = attempt(&path);
        std::fs::write(&path, "SYNTHETIC_CLI_PLAIN=plain-text\n")?;
        let accepted = attempt(&path);
        std::fs::remove_file(&path)?;
        assert!(matches!(refused, Err(RunError::Profile(_))));
        assert!(matches!(accepted, Err(RunError::Connect("connected"))));
        Ok(())
    }

    #[test]
    fn a_run_without_a_profile_returns_the_childs_code() {
        let code = run_profile(
            None,
            "example",
            "/bin/sh",
            &["-c".to_owned(), "exit 4".to_owned()],
            || Ok::<Box<dyn Engine>, ()>(Box::new(Script::new(Vec::new()))),
            &AtomicBool::new(false),
            &|_: Duration| {},
        );
        assert!(matches!(code, Ok(4)));
    }

    #[test]
    fn missing_program_is_refused_before_asking_the_owner() -> TestResult {
        let script = Script::new(Vec::new());
        let cancel = AtomicBool::new(false);
        let result = run(
            &script,
            Profile::default(),
            "no-such-program-for-this-test",
            &[],
            &cancel,
            &|_: Duration| {},
        );
        assert_eq!(result.err(), Some(OwnerError::ProgramNotFound));
        assert!(script.methods().is_empty());
        Ok(())
    }

    #[test]
    fn a_profile_without_secrets_runs_without_asking() -> TestResult {
        let script = Script::new(Vec::new());
        let cancel = AtomicBool::new(false);
        let args = vec!["-c".to_owned(), "exit 4".to_owned()];
        let code = run(
            &script,
            Profile::default(),
            "/bin/sh",
            &args,
            &cancel,
            &|_: Duration| {},
        )?;
        assert_eq!(code, 4);
        assert!(script.methods().is_empty());
        Ok(())
    }
}
