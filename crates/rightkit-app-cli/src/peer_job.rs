//! Running one job on another of the owner's computers from a command line.

use std::time::Duration;

use serde_json::{Value, json};

use crate::args;
use crate::engine::{Failure, UNKNOWN_EXIT, step_failure};
use crate::out;
use crate::request::{self, CommandNotes, FollowRules, Followed, JobStep};

/// What a `<verb> <device> --repo … -- <job>` command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerJob {
    pub device: String,
    pub repo: String,
    pub branch: String,
    pub commit: String,
    pub subdir: Option<String>,
    pub job: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Help,
    Run(PeerJob),
}

/// Why the command line was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    UnknownOption(String),
    NoValue(String),
    /// The device, repository, branch or commit is missing.
    Incomplete,
    NoJob,
}

/// Reads `run <device> --repo … --branch … --commit … [--subdir …] -- <job>`; anything that does
/// not start with `run` asks for help.
pub fn parse(arguments: &[String]) -> Result<Parsed, Refused> {
    let (before, job) = args::split_literal(arguments);
    if before.first().map(String::as_str) != Some("run")
        || before
            .iter()
            .any(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
    {
        return Ok(Parsed::Help);
    }
    let mut device = None;
    let mut repo = None;
    let mut commit = None;
    let mut branch = None;
    let mut subdir = None;
    let mut options = before[1..].iter();
    while let Some(flag) = options.next() {
        let slot = match flag.as_str() {
            "--repo" => &mut repo,
            "--commit" => &mut commit,
            "--branch" => &mut branch,
            "--subdir" => &mut subdir,
            other if !other.starts_with("--") && device.is_none() => {
                device = Some(other.to_string());
                continue;
            }
            other => return Err(Refused::UnknownOption(other.to_string())),
        };
        match options.next() {
            Some(value) if !value.starts_with("--") => *slot = Some(value.clone()),
            _ => return Err(Refused::NoValue(flag.clone())),
        }
    }
    let (Some(device), Some(repo), Some(branch), Some(commit)) = (device, repo, branch, commit)
    else {
        return Err(Refused::Incomplete);
    };
    let Some(job) = job.filter(|job| !job.is_empty()) else {
        return Err(Refused::NoJob);
    };
    Ok(Parsed::Run(PeerJob {
        device,
        repo,
        branch,
        commit,
        subdir,
        job: job.to_vec(),
    }))
}

/// Refusal codes of a peer job that pass on their own and are waited out.
pub const TRANSIENT: [&str; 4] = [
    "host_unreachable",
    "request_failed",
    "mesh_off",
    "engine_unavailable",
];

/// What the program's remote job command is called, how long it waits and what it says.
pub struct PeerCommand<'a> {
    /// The engine method, named in failure receipts.
    pub method: &'a str,
    /// The `tool` of every call.
    pub tool: &'a str,
    /// The command as a failure line names it.
    pub label: &'a str,
    /// The program name its output is written under.
    pub program: &'a str,
    pub refused_exit: u8,
    pub give_up: Duration,
    /// Why nothing came back after `give_up`.
    pub gave_up: &'a str,
    pub reconnect: Duration,
    pub retry: Duration,
    /// Why the id is missing when the engine did not return one.
    pub missing_id: &'a str,
    /// The line for `(device, id)` while the other computer's owner is asked.
    pub awaiting_grant: &'a dyn Fn(&str, &str) -> String,
    /// The line for `device` when it stops answering.
    pub reconnecting: &'a dyn Fn(&str) -> String,
    pub notes: CommandNotes<'a>,
}

fn failed(spec: &PeerCommand<'_>, machine: bool, step: &str, failure: Failure) -> u8 {
    step_failure(spec.method, spec.label, step, failure, spec.refused_exit).report(
        spec.program,
        machine,
        true,
    )
}

/// Submits `job` in the name of `chat`, streams its output (or collects it for `machine`) and
/// returns the job's own exit code as the error when it is not success. `call` takes the params.
pub fn run(
    spec: &PeerCommand<'_>,
    job: PeerJob,
    chat: &str,
    machine: bool,
    call: impl Fn(Value) -> Result<Value, Failure>,
) -> Result<(), u8> {
    let device = job.device;
    let mut params = json!({
        "tool": spec.tool,
        "op": "submit",
        "device": device,
        "repo": job.repo,
        "branch": job.branch,
        "commit": job.commit.to_ascii_lowercase(),
        "argv": job.job,
        "chat": chat,
    });
    if let Some(subdir) = job.subdir {
        params["subdir"] = json!(subdir);
    }
    let follow = |op: &str, extra: Value| {
        let mut p = json!({ "tool": spec.tool, "op": op, "device": device });
        if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(extra.clone());
        }
        call(p)
    };
    let submitted = call(params).map_err(|f| failed(spec, machine, "submit", f))?;
    let id = request::id_of(&submitted, spec.missing_id)
        .map_err(|f| failed(spec, machine, "submit", f))?;
    if submitted["awaitingGrant"] == true && !machine {
        eprintln!("{}", (spec.awaiting_grant)(&device, &id));
    }
    let (mut out_all, mut err_all) = (String::new(), String::new());
    let rules = FollowRules {
        give_up: spec.give_up,
        gave_up: Failure::Unknown(spec.gave_up.to_string()),
        reconnect: spec.reconnect,
        retry: spec.retry,
        transient: &TRANSIENT,
    };
    let followed = request::follow_job(&id, &rules, follow, |step| match step {
        JobStep::Reconnecting => {
            if !machine {
                eprintln!("{}", (spec.reconnecting)(&device));
            }
            true
        }
        JobStep::Output { stdout, stderr } => {
            if machine {
                out_all.push_str(stdout);
                err_all.push_str(stderr);
            } else {
                out::write(spec.program, format_args!("{stdout}"), false);
                eprint!("{stderr}");
            }
            true
        }
    });
    let answer = match followed {
        Followed::Finished(answer) => answer,
        Followed::Refused(failure) => return Err(failed(spec, machine, "run", failure)),
        Followed::Failed(failure) => return Err(failed(spec, machine, "wait", failure)),
        Followed::Stopped => return Err(UNKNOWN_EXIT),
    };
    let code = answer["exitCode"].as_i64();
    let timed_out = answer["timedOut"] == true;
    if machine {
        let receipt = json!({ "id": id, "exitCode": code, "timedOut": timed_out, "installedSha256": answer["installedSha256"], "cut": answer["cut"], "stdout": out_all, "stderr": err_all });
        out::write(spec.program, format_args!("{receipt}"), true);
    } else {
        if answer["cut"] == true {
            eprintln!("{}", spec.notes.cut);
        }
        if timed_out {
            eprintln!("{}", spec.notes.stopped);
        }
    }
    exit_of(code, timed_out)
}

/// A job's exit code as this command's: its own from 1 to 255, else 1.
fn exit_of(code: Option<i64>, timed_out: bool) -> Result<(), u8> {
    match code {
        Some(0) if !timed_out => Ok(()),
        Some(c) if (1..=255).contains(&c) && !timed_out => Err(c as u8),
        _ => Err(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_refusals_that_pass_are_waited_out() {
        assert_eq!(
            TRANSIENT,
            [
                "host_unreachable",
                "request_failed",
                "mesh_off",
                "engine_unavailable"
            ]
        );
        assert!(!TRANSIENT.contains(&"denied"));
    }

    #[test]
    fn only_a_job_that_finished_in_time_passes_its_code_on() {
        assert_eq!(exit_of(Some(0), false), Ok(()));
        assert_eq!(exit_of(Some(7), false), Err(7));
        assert_eq!(exit_of(Some(0), true), Err(1));
        assert_eq!(exit_of(Some(256), false), Err(1));
        assert_eq!(exit_of(None, false), Err(1));
    }
}
