//! A command line asking the owner to run or sign one thing as themselves.

use serde_json::{Value, json};

use crate::args;
use crate::engine::Failure;
use crate::request::{OwnerCommand, owner_command};

/// What a `run` or `sign` command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerRun {
    pub reason: String,
    pub cwd: Option<String>,
    pub from: Option<String>,
    /// The paired computer that is asked and runs it.
    pub on: Option<String>,
    pub argv: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Help,
    Run(OwnerRun),
}

/// Why a `run` or `sign` command line was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    UnknownOption(String),
    NoValue(String),
    NoReason,
    /// `sign` takes one path and `--identity`.
    SignShape,
    /// `sign` on this computer needs macOS.
    SignNeedsMacos,
    /// `run` without `--as-owner`.
    NotAsOwner,
    /// `run` without a command after `--`.
    NoCommand,
}

/// The macOS signing command for `path`.
pub fn codesign_argv(path: &str, identity: &str, runtime: bool) -> Vec<String> {
    let mut argv: Vec<String> = ["/usr/bin/codesign", "--force", "--timestamp"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if runtime {
        argv.extend(["--options".to_string(), "runtime".to_string()]);
    }
    argv.extend(["--sign".to_string(), identity.to_string(), path.to_string()]);
    argv
}

/// Reads the arguments after the verb; `sign` says which verb. Words after `--` are the command.
pub fn parse(arguments: &[String], sign: bool) -> Result<Parsed, Refused> {
    let (before, command) = args::split_literal(arguments);
    if before
        .iter()
        .any(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
        || (before.is_empty() && command.is_none())
    {
        return Ok(Parsed::Help);
    }

    let mut reason = None;
    let mut cwd = None;
    let mut from = None;
    let mut identity = None;
    let mut on = None;
    let mut as_owner = false;
    let mut runtime = false;
    let mut positional: Vec<String> = Vec::new();
    let mut options = before.iter();
    while let Some(flag) = options.next() {
        let slot = match flag.as_str() {
            "--as-owner" => {
                as_owner = true;
                continue;
            }
            "--runtime" if sign => {
                runtime = true;
                continue;
            }
            "--reason" => &mut reason,
            "--cwd" => &mut cwd,
            "--from" => &mut from,
            "--on" => &mut on,
            "--identity" if sign => &mut identity,
            other if sign && !other.starts_with("--") => {
                positional.push(other.to_string());
                continue;
            }
            other => return Err(Refused::UnknownOption(other.to_string())),
        };
        match options.next() {
            Some(value) if !value.starts_with("--") => *slot = Some(value.clone()),
            _ => return Err(Refused::NoValue(flag.clone())),
        }
    }
    let Some(reason) = reason else {
        return Err(Refused::NoReason);
    };
    let argv = if sign {
        let ([path], Some(identity)) = (positional.as_slice(), identity) else {
            return Err(Refused::SignShape);
        };
        if on.is_none() && !cfg!(target_os = "macos") {
            return Err(Refused::SignNeedsMacos);
        }
        codesign_argv(path, &identity, runtime)
    } else {
        if !as_owner {
            return Err(Refused::NotAsOwner);
        }
        let Some(command) = command.filter(|command| !command.is_empty()) else {
            return Err(Refused::NoCommand);
        };
        command.to_vec()
    };
    Ok(Parsed::Run(OwnerRun {
        reason,
        cwd,
        from,
        on,
        argv,
    }))
}

/// Submits `run` in the name of `chat` through `call`, waits for the owner and prints the result.
/// The error is the exit code of what was already printed.
pub fn submit(
    spec: &OwnerCommand<'_>,
    run: OwnerRun,
    chat: &str,
    machine: bool,
    call: impl Fn(Value) -> Result<Value, Failure>,
) -> Result<(), u8> {
    let mut params = json!({
        "op": "submit",
        "argv": run.argv,
        "reason": run.reason,
        "chat": chat,
    });
    if let Some(from) = run.from {
        params["agent"] = json!(from);
    }
    if let Some(cwd) = run.cwd {
        params["cwd"] = json!(cwd);
    }
    let on = run.on;
    if let Some(on) = &on {
        params["device"] = json!(on);
    }
    owner_command(spec, params, machine, |mut params: Value| {
        if let Some(on) = &on {
            params["device"] = json!(on);
        }
        call(params)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_run_needs_the_owner_flag_and_keeps_the_command_as_typed() {
        assert_eq!(
            parse(&words("--reason r -- ls -h"), false),
            Err(Refused::NotAsOwner)
        );
        let Ok(Parsed::Run(run)) = parse(&words("--as-owner --reason r -- ls -h"), false) else {
            panic!("refused");
        };
        assert_eq!(run.argv, words("ls -h"));
    }

    #[test]
    fn signing_elsewhere_builds_the_codesign_list() {
        let Ok(Parsed::Run(run)) = parse(
            &words("a.app --identity me --reason r --runtime --on mac"),
            true,
        ) else {
            panic!("refused");
        };
        assert_eq!(
            run.argv,
            words("/usr/bin/codesign --force --timestamp --options runtime --sign me a.app")
        );
    }
}
