//! The command line for a supervised resident engine: `status`, `stop` and `restart`. The engine
//! is found by process name and flags, its state by the files the supervisor keeps in the app's
//! state directory. The app names those, sends the shutdown request and says how a restart is
//! asked for ([`EngineCli`]).

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rightkit_app_cli::engine::Failure;
use serde_json::{json, Value};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};

/// The engine's own record in the state directory.
pub const RECORD_FILE: &str = "resident.json";
/// The supervisor's record in the state directory.
pub const SUPERVISOR_FILE: &str = "engine-supervisor.json";
/// Written before a stop, so the supervisor's parent knows the exit was asked for.
pub const STOP_REQUEST_FILE: &str = "engine-stop-requested.json";

/// What the app supplies to [`run`].
pub struct EngineCli<'a> {
    pub usage: &'a str,
    /// Engine and supervisor processes have names that start with this (lower case).
    pub process_prefix: &'a str,
    /// The argument that marks an engine process.
    pub engine_flag: &'a str,
    /// The argument that marks a supervisor process.
    pub supervisor_flag: &'a str,
    pub state_dir: &'a dyn Fn() -> Option<PathBuf>,
    /// Named in the stop request as the program that asked.
    pub requester: &'a str,
    /// Asks the running engine to drain and exit.
    pub shutdown: &'a dyn Fn() -> ShutdownReply,
    pub supervisor_log: SupervisorLog<'a>,
    pub restart: Restart<'a>,
}

/// What the engine answered to the shutdown request.
pub enum ShutdownReply {
    Accepted,
    NoAnswer,
    Refused(String),
    Unreachable,
}

/// What a call of the engine's `shutdown` method says.
impl<T> From<Result<T, Failure>> for ShutdownReply {
    fn from(answer: Result<T, Failure>) -> Self {
        match answer {
            Ok(_) => ShutdownReply::Accepted,
            Err(Failure::Unknown(_)) => ShutdownReply::NoAnswer,
            Err(Failure::Refused { code, .. }) => ShutdownReply::Refused(code),
            Err(Failure::Unreachable(_)) => ShutdownReply::Unreachable,
        }
    }
}

/// The supervisor's JSON-lines log, read for its own stop and ready times.
pub struct SupervisorLog<'a> {
    /// Relative to the state directory.
    pub path: &'a str,
    pub exited_event: &'a str,
    pub ready_event: &'a str,
}

/// How a restart happens.
pub enum Restart<'a> {
    /// A parent process owns the engine and is asked to restart it.
    Parent(ParentRestart<'a>),
    /// Linux without a parent: a systemd user unit, or a detached supervisor.
    Guest(GuestService<'a>),
}

impl<'a> Restart<'a> {
    /// This platform's restart: the guest service on Linux, the parent elsewhere.
    pub fn here(guest: GuestService<'a>, parent: ParentRestart<'a>) -> Self {
        if cfg!(target_os = "linux") {
            Restart::Guest(guest)
        } else {
            Restart::Parent(parent)
        }
    }
}

pub struct ParentRestart<'a> {
    /// What the parent is called; also the reported route and the `<name>Running` key.
    pub name: &'static str,
    pub running: &'a dyn Fn() -> bool,
    pub ask: &'a dyn Fn() -> Result<(), CliFailure>,
}

pub struct GuestService<'a> {
    pub unit: &'a str,
    /// A line in the user unit file that says the app's installer wrote it.
    pub unit_mark: &'a str,
    /// The engine's file name, beside the running program.
    pub program: &'a str,
    /// The folder under the XDG data directory.
    pub data_dir: &'a str,
    pub log_file: &'a str,
    pub pid_file: &'a str,
}

/// A command that did not succeed: the JSON to print, if any, and the exit code.
#[derive(Debug)]
pub struct CliFailure {
    pub body: Option<Value>,
    pub exit: u8,
}

impl From<String> for CliFailure {
    fn from(message: String) -> Self {
        Self {
            body: Some(json!({ "error": message })),
            exit: 2,
        }
    }
}

impl From<&str> for CliFailure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

const CLEAN_WAIT: Duration = Duration::from_secs(50);
const TERM_WAIT: Duration = Duration::from_secs(50);
const KILL_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(250);
const RESTART_STOP_WAIT: Duration = Duration::from_secs(20);
const RESTART_READY_WAIT: Duration = Duration::from_secs(90);
const RESTART_START_BUDGET: Duration = Duration::from_secs(70);
const LOG_TAIL: u64 = 512 * 1024;

/// Runs `status`, `stop [--yes]` or `restart [--yes]`.
pub fn run(arguments: Vec<String>, machine: bool, app: &EngineCli<'_>) -> Result<(), CliFailure> {
    if arguments.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", app.usage);
        return Ok(());
    }
    let mut yes = false;
    let mut words = Vec::new();
    for argument in arguments {
        if argument == "--yes" {
            yes = true;
        } else {
            words.push(argument);
        }
    }
    match words.as_slice() {
        [word] if word == "status" && !yes => {
            status(app, machine);
            Ok(())
        }
        [word] if word == "stop" => stop(app, yes, machine),
        [word] if word == "restart" => restart(app, yes, machine),
        _ => Err(app.usage.to_string().into()),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Identity {
    pid: u32,
    start: u64,
}

struct Processes {
    engines: Vec<Identity>,
    supervisors: Vec<Identity>,
    parents: Vec<(u32, u32)>,
}

fn kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .without_tasks()
        .with_cmd(UpdateKind::Always)
}

fn processes(app: &EngineCli<'_>) -> Processes {
    let Ok(mut system) = System::new() else {
        return Processes {
            engines: Vec::new(),
            supervisors: Vec::new(),
            parents: Vec::new(),
        };
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind());
    let mut found = Processes {
        engines: Vec::new(),
        supervisors: Vec::new(),
        parents: Vec::new(),
    };
    for (pid, process) in system.processes() {
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with(app.process_prefix) {
            continue;
        }
        let identity = Identity {
            pid: pid.as_u32(),
            start: process.start_time(),
        };
        let cmd = process.cmd();
        if cmd.iter().any(|a| a == app.engine_flag) {
            found.engines.push(identity);
            if let Some(parent) = process.parent() {
                found.parents.push((identity.pid, parent.as_u32()));
            }
        } else if cmd.iter().any(|a| a == app.supervisor_flag) {
            found.supervisors.push(identity);
        }
    }
    found
}

fn alive(identity: Identity) -> bool {
    let Ok(mut system) = System::new() else {
        return false;
    };
    let pid = Pid::from_u32(identity.pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .process(pid)
        .is_some_and(|p| p.start_time() == identity.start)
}

fn signal(identity: Identity, how: Option<Signal>) -> Option<bool> {
    let Ok(mut system) = System::new() else {
        return None;
    };
    let pid = Pid::from_u32(identity.pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    let process = system.process(pid)?;
    if process.start_time() != identity.start {
        return Some(false);
    }
    match how {
        Some(signal) => process.kill_with(signal),
        None => Some(process.kill()),
    }
}

fn record(app: &EngineCli<'_>) -> Option<Value> {
    let path = (app.state_dir)()?.join(RECORD_FILE);
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn supervisor_record(app: &EngineCli<'_>, supervisors: &[Identity]) -> Option<Value> {
    let path = (app.state_dir)()?.join(SUPERVISOR_FILE);
    let value: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let pid = u32::try_from(value["pid"].as_u64()?).ok()?;
    if !supervisors.iter().any(|s| s.pid == pid) {
        return None;
    }
    let age = value["updatedMs"]
        .as_u64()
        .map(|updated| now_ms().saturating_sub(updated));
    Some(json!({
        "pid": pid,
        "state": value["state"],
        "enginePid": value["enginePid"],
        "launches": value["launches"],
        "restartsInWindow": value["restartsInWindow"],
        "restartDelayMs": value["restartDelayMs"],
        "lastExit": value["lastExit"],
        "lastProbeFailure": value["lastProbeFailure"],
        "recordAgeMs": age,
    }))
}

fn mark_stop_requested(app: &EngineCli<'_>) {
    let Some(dir) = (app.state_dir)() else {
        return;
    };
    let path = dir.join(STOP_REQUEST_FILE);
    let body = json!({
        "version": 1,
        "pid": std::process::id(),
        "requestedMs": now_ms(),
        "app": app.requester,
    })
    .to_string();
    let options = rightkit_fs::AtomicOptions {
        durable: false,
        ..Default::default()
    };
    if let Err(error) =
        rightkit_fs::atomic_write_with(&path, options, |file| file.write_all(body.as_bytes()))
    {
        eprintln!("could not record the stop request: {error}");
    }
}

fn record_exists(app: &EngineCli<'_>) -> bool {
    (app.state_dir)().is_some_and(|dir| dir.join(RECORD_FILE).exists())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn pick_engine(found: &Processes, recorded_pid: Option<u32>) -> Option<Identity> {
    let recorded = recorded_pid.and_then(|pid| found.engines.iter().find(|e| e.pid == pid));
    if let Some(engine) = recorded {
        return Some(*engine);
    }
    match found.engines.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

fn pick_supervisor(found: &Processes, engine: Identity) -> Option<Identity> {
    let parent = found.parents.iter().find(|(pid, _)| *pid == engine.pid)?.1;
    found.supervisors.iter().find(|s| s.pid == parent).copied()
}

fn status(app: &EngineCli<'_>, machine: bool) {
    let found = processes(app);
    let record = record(app);
    let recorded_pid = record
        .as_ref()
        .and_then(|r| r["pid"].as_u64())
        .and_then(|p| u32::try_from(p).ok());
    let phase = record
        .as_ref()
        .and_then(|r| r["state"]["phase"].as_str())
        .map(str::to_owned);
    let beat_age_ms = record
        .as_ref()
        .and_then(|r| r["updated_ms"].as_u64())
        .map(|updated| now_ms().saturating_sub(updated));
    let recorded_alive = recorded_pid.is_some_and(|pid| found.engines.iter().any(|e| e.pid == pid));
    let state = match (found.engines.len(), recorded_alive, phase.as_deref()) {
        (0, _, _) if record.is_none() => "stopped",
        (1, true, Some("ready")) => "ready",
        (1, true, Some("starting")) => "starting",
        (1, true, Some("stalled")) => "stalled",
        _ => "unknown",
    };
    let supervisor = supervisor_record(app, &found.supervisors);
    let body = json!({
        "command": "engine status",
        "state": state,
        "supervisor": supervisor,
        "oneEngine": found.engines.len() <= 1,
        "engines": found.engines.iter().map(|e| e.pid).collect::<Vec<_>>(),
        "supervisors": found.supervisors.iter().map(|s| s.pid).collect::<Vec<_>>(),
        "record": record.as_ref().map(|r| json!({
            "pid": recorded_pid,
            "pidAlive": recorded_alive,
            "phase": phase,
            "version": r["state"]["version"],
            "startedMs": r["state"]["startedMs"],
            "heartbeatAgeMs": beat_age_ms,
        })),
    });
    if machine {
        println!("{body}");
    } else {
        let detail = supervisor.as_ref().map_or_else(String::new, |s| {
            let failure = s["lastProbeFailure"]["reason"]
                .as_str()
                .map_or_else(String::new, |reason| {
                    format!(", last probe failure {reason}")
                });
            format!(
                "; supervisor {}, {} launch(es), {} restart(s) in 60 s{failure}",
                s["state"].as_str().unwrap_or("unknown"),
                s["launches"].as_u64().unwrap_or(0),
                s["restartsInWindow"].as_u64().unwrap_or(0),
            )
        });
        println!(
            "engine {state}; {} engine process(es), {} supervisor(s){}{detail}",
            found.engines.len(),
            found.supervisors.len(),
            if found.engines.len() > 1 {
                " (more than one engine: that must never be)"
            } else {
                ""
            }
        );
    }
}

fn wait_gone(identities: &[Identity], limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        if identities.iter().all(|i| !alive(*i)) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

fn stop(app: &EngineCli<'_>, yes: bool, machine: bool) -> Result<(), CliFailure> {
    let found = processes(app);
    let recorded_pid = record(app)
        .and_then(|r| r["pid"].as_u64())
        .and_then(|p| u32::try_from(p).ok());
    if found.engines.len() > 1 && pick_engine(&found, recorded_pid).is_none() {
        return Err(CliFailure {
            body: Some(json!({
                "error": "more than one engine runs and none is the recorded one; nothing was stopped",
                "code": "engine_ambiguous",
                "engines": found.engines.iter().map(|e| e.pid).collect::<Vec<_>>(),
            })),
            exit: 2,
        });
    }
    let Some(engine) = pick_engine(&found, recorded_pid) else {
        let body = json!({
            "command": "engine stop",
            "status": "notRunning",
            "supervisors": found.supervisors.iter().map(|s| s.pid).collect::<Vec<_>>(),
            "recordLeft": record_exists(app),
        });
        report(machine, &body, "no engine is running".into());
        return Ok(());
    };
    let supervisor = pick_supervisor(&found, engine);
    let mut targets = vec![engine];
    targets.extend(supervisor);
    if !yes {
        let body = json!({
            "command": "engine stop",
            "status": "dryRun",
            "enginePid": engine.pid,
            "supervisorPid": supervisor.map(|s| s.pid),
            "cleanWaitSeconds": CLEAN_WAIT.as_secs(),
            "termWaitSeconds": TERM_WAIT.as_secs(),
        });
        report(
            machine,
            &body,
            format!(
                "would stop the engine (pid {}) and its supervisor: shutdown request, up to {} s, then SIGTERM up to {} s, then kill; add --yes",
                engine.pid,
                CLEAN_WAIT.as_secs(),
                TERM_WAIT.as_secs()
            ),
        );
        return Ok(());
    }

    let started = Instant::now();
    mark_stop_requested(app);
    let request = match (app.shutdown)() {
        ShutdownReply::Accepted => "accepted".to_string(),
        ShutdownReply::NoAnswer => "sentNoAnswer".to_string(),
        ShutdownReply::Refused(code) => format!("refused:{code}"),
        ShutdownReply::Unreachable => "unreachable".to_string(),
    };
    let mut gone = false;
    let mut escalation = "none";
    if request == "accepted" || request == "sentNoAnswer" {
        gone = wait_gone(&targets, CLEAN_WAIT);
    }
    if !gone {
        escalation = "sigterm";
        let mut sent = false;
        for target in targets.iter().rev() {
            sent |= signal(*target, Some(Signal::Term)).unwrap_or(false);
        }
        gone = if sent {
            wait_gone(&targets, TERM_WAIT)
        } else {
            false
        };
    }
    if !gone {
        escalation = "kill";
        if let Some(supervisor) = supervisor {
            signal(supervisor, None);
        }
        std::thread::sleep(Duration::from_millis(500));
        signal(engine, None);
        wait_gone(&targets, KILL_WAIT);
    }
    let engine_gone = !alive(engine);
    let supervisor_gone = supervisor.is_none_or(|s| !alive(s));
    let record_removed = !record_exists(app);
    let status = if !(engine_gone && supervisor_gone) {
        "stillRunning"
    } else if escalation == "none" {
        "stopped"
    } else {
        "escalated"
    };
    let body = json!({
        "command": "engine stop",
        "status": status,
        "enginePid": engine.pid,
        "supervisorPid": supervisor.map(|s| s.pid),
        "shutdownRequest": request,
        "escalation": escalation,
        "engineGone": engine_gone,
        "supervisorGone": supervisor_gone,
        "recordRemoved": record_removed,
        "waitedMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    });
    report(
        machine,
        &body,
        format!(
            "engine {status} after {} ms (shutdown request {request}, escalation {escalation}, record {})",
            started.elapsed().as_millis(),
            if record_removed { "removed" } else { "left" }
        ),
    );
    if status == "stopped" {
        Ok(())
    } else {
        Err(CliFailure {
            body: None,
            exit: 1,
        })
    }
}

fn report(machine: bool, body: &Value, line: String) {
    if machine {
        println!("{body}");
    } else {
        println!("{line}");
    }
}

fn supervisor_timings(app: &EngineCli<'_>, since_ms: u64) -> (Option<u64>, Option<u64>) {
    let Some(path) = (app.state_dir)().map(|dir| dir.join(app.supervisor_log.path)) else {
        return (None, None);
    };
    let Ok(bytes) = rightkit_logs::tail_bytes(&path, LOG_TAIL) else {
        return (None, None);
    };
    let (mut stop, mut ready) = (None, None);
    for line in String::from_utf8_lossy(&bytes).lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["ts_ms"].as_u64().is_none_or(|ts| ts < since_ms) {
            continue;
        }
        match entry["event"].as_str() {
            Some(event) if event == app.supervisor_log.exited_event => {
                stop = entry["stop_ms"].as_u64().or(stop)
            }
            Some(event) if event == app.supervisor_log.ready_event => {
                ready = entry["ready_ms"].as_u64().or(ready)
            }
            _ => {}
        }
    }
    (stop, ready)
}

fn restart(app: &EngineCli<'_>, yes: bool, machine: bool) -> Result<(), CliFailure> {
    let found = processes(app);
    let recorded_pid = record(app)
        .and_then(|r| r["pid"].as_u64())
        .and_then(|p| u32::try_from(p).ok());
    if found.engines.len() > 1 && pick_engine(&found, recorded_pid).is_none() {
        return Err(CliFailure {
            body: Some(json!({
                "error": "more than one engine runs and none is the recorded one; nothing was restarted",
                "code": "engine_ambiguous",
                "engines": found.engines.iter().map(|e| e.pid).collect::<Vec<_>>(),
            })),
            exit: 2,
        });
    }
    let old = pick_engine(&found, recorded_pid);
    if !yes {
        let route = restart_route(app);
        let Restart::Parent(parent) = &app.restart else {
            let body = json!({
                "command": "engine restart",
                "status": "dryRun",
                "enginePid": old.map(|e| e.pid),
                "route": route,
                "stopWaitSeconds": RESTART_STOP_WAIT.as_secs(),
                "readyWaitSeconds": RESTART_READY_WAIT.as_secs(),
            });
            report(
                machine,
                &body,
                format!(
                    "would restart the engine ({}) through {route}, then wait up to {} s for it to be ready, naming each phase and any budget it passed; add --yes",
                    old.map_or("none is running".to_string(), |e| format!("pid {}", e.pid)),
                    RESTART_READY_WAIT.as_secs(),
                ),
            );
            return Ok(());
        };
        let running = (parent.running)();
        let name = parent.name;
        let body = json!({
            "command": "engine restart",
            "status": "dryRun",
            "enginePid": old.map(|e| e.pid),
            "route": route,
            (format!("{name}Running")): running,
            "stopWaitSeconds": RESTART_STOP_WAIT.as_secs(),
            "readyWaitSeconds": RESTART_READY_WAIT.as_secs(),
        });
        report(
            machine,
            &body,
            format!(
                "would ask the {name} to restart the engine ({}); it stops it (up to 15 s, then kill) and starts a new one, which this waits for up to {} s, naming each phase and any budget it passed; {}add --yes",
                old.map_or("none is running".to_string(), |e| format!("pid {}", e.pid)),
                RESTART_READY_WAIT.as_secs(),
                if running {
                    String::new()
                } else {
                    format!("the {name} is not running, so it cannot; ")
                }
            ),
        );
        return Ok(());
    }
    let asked_ms = now_ms();
    let route = ask_restart(app, &found, old)?;
    let started = Instant::now();
    let elapsed = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut phases: Vec<Value> = Vec::new();
    let mut last = String::new();
    let (mut stop_ms, mut ready_ms, mut new_pid) = (None, None, None);
    let status = loop {
        let found = processes(app);
        let rec = record(app);
        let rec_pid = rec
            .as_ref()
            .and_then(|r| r["pid"].as_u64())
            .and_then(|p| u32::try_from(p).ok());
        let phase = rec
            .as_ref()
            .and_then(|r| r["state"]["phase"].as_str())
            .unwrap_or("none");
        let old_alive = old.is_some_and(|o| found.engines.contains(&o));
        let fresh = found
            .engines
            .iter()
            .find(|e| Some(e.pid) != old.map(|o| o.pid));
        let label = if old_alive {
            format!("old {phase}")
        } else if let Some(engine) = fresh {
            if rec_pid == Some(engine.pid) {
                phase.to_string()
            } else {
                "starting".to_string()
            }
        } else {
            "down".to_string()
        };
        if label != last {
            phases.push(json!({ "atMs": elapsed(), "phase": label }));
            last = label;
        }
        if !old_alive && stop_ms.is_none() {
            stop_ms = Some(elapsed());
        }
        if let Some(engine) = fresh {
            new_pid = Some(engine.pid);
            if rec_pid == Some(engine.pid) && phase == "ready" {
                ready_ms = Some(elapsed());
                break "restarted";
            }
        }
        if old_alive && started.elapsed() >= RESTART_STOP_WAIT {
            break "notStopped";
        }
        if started.elapsed() >= RESTART_READY_WAIT {
            break "notReady";
        }
        std::thread::sleep(POLL);
    };
    let (log_stop, log_ready) = supervisor_timings(app, asked_ms);
    let end_ms = elapsed();
    let phases: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let at = p["atMs"].as_u64().unwrap_or(0);
            let next = phases
                .get(i + 1)
                .and_then(|n| n["atMs"].as_u64())
                .unwrap_or(end_ms);
            json!({ "atMs": at, "phase": p["phase"], "durationMs": next.saturating_sub(at) })
        })
        .collect();
    let mut over_budget: Vec<&str> = Vec::new();
    if stop_ms.is_none_or(|v| v > RESTART_STOP_WAIT.as_millis() as u64) {
        over_budget.push("stop");
    }
    let start_ms = ready_ms.zip(stop_ms).map(|(r, s)| r.saturating_sub(s));
    let start_budget_ms = RESTART_START_BUDGET.as_millis() as u64;
    if start_ms.is_none_or(|v| v > start_budget_ms) && stop_ms.is_some() {
        over_budget.push("start");
    }
    let body = json!({
        "command": "engine restart",
        "status": status,
        "route": route,
        "oldEnginePid": old.map(|e| e.pid),
        "newEnginePid": new_pid,
        "phases": phases,
        "stopMs": stop_ms,
        "startMs": start_ms,
        "readyMs": ready_ms,
        "stopBudgetMs": RESTART_STOP_WAIT.as_millis() as u64,
        "startBudgetMs": start_budget_ms,
        "overBudget": over_budget,
        "supervisorLog": { "stopMs": log_stop, "readyMs": log_ready },
    });
    report(
        machine,
        &body,
        format!(
            "engine {status}; stop {} ms, ready {} ms{}; phases: {}",
            stop_ms.map_or("unknown".to_string(), |v| v.to_string()),
            ready_ms.map_or("unknown".to_string(), |v| v.to_string()),
            if over_budget.is_empty() {
                String::new()
            } else {
                format!(" (over budget: {})", over_budget.join(", "))
            },
            phases
                .iter()
                .map(|p| {
                    format!(
                        "{} {} ms",
                        p["phase"].as_str().unwrap_or(""),
                        p["durationMs"].as_u64().unwrap_or(0)
                    )
                })
                .collect::<Vec<_>>()
                .join(" > ")
        ),
    );
    if status == "restarted" {
        Ok(())
    } else {
        Err(CliFailure {
            body: None,
            exit: 1,
        })
    }
}

#[cfg(not(target_os = "linux"))]
fn restart_route(app: &EngineCli<'_>) -> &'static str {
    match &app.restart {
        Restart::Parent(parent) => parent.name,
        Restart::Guest(_) => "nohup",
    }
}

#[cfg(not(target_os = "linux"))]
fn ask_restart(
    app: &EngineCli<'_>,
    _found: &Processes,
    _old: Option<Identity>,
) -> Result<&'static str, CliFailure> {
    match &app.restart {
        Restart::Parent(parent) => {
            (parent.ask)()?;
            Ok(parent.name)
        }
        Restart::Guest(_) => Err("a guest service restart is for Linux only"
            .to_string()
            .into()),
    }
}

#[cfg(target_os = "linux")]
fn xdg_dir(variable: &str, fallback: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| std::path::PathBuf::from(home).join(fallback))
        })
}

#[cfg(target_os = "linux")]
fn system_unit_runs_engine(guest: &GuestService<'_>) -> bool {
    rightkit_child_process::command_std("systemctl")
        .args(["show", "-p", "ActiveState", "--value", guest.unit])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| {
            matches!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "active" | "activating" | "reloading"
            )
        })
}

#[cfg(target_os = "linux")]
fn guest_unit_managed(guest: &GuestService<'_>) -> bool {
    let Some(unit) = xdg_dir("XDG_CONFIG_HOME", ".config")
        .map(|dir| dir.join("systemd").join("user").join(guest.unit))
    else {
        return false;
    };
    let marked = std::fs::read_to_string(unit)
        .is_ok_and(|text| text.lines().any(|line| line == guest.unit_mark));
    marked
        && rightkit_child_process::command_std("systemctl")
            .args(["--user", "show-environment"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

#[cfg(target_os = "linux")]
fn restart_route(app: &EngineCli<'_>) -> &'static str {
    match &app.restart {
        Restart::Parent(parent) => parent.name,
        Restart::Guest(guest) => {
            if system_unit_runs_engine(guest) {
                "systemUnit"
            } else if guest_unit_managed(guest) {
                "systemd"
            } else {
                "nohup"
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn ask_restart(
    app: &EngineCli<'_>,
    found: &Processes,
    old: Option<Identity>,
) -> Result<&'static str, CliFailure> {
    let guest = match &app.restart {
        Restart::Parent(parent) => {
            (parent.ask)()?;
            return Ok(parent.name);
        }
        Restart::Guest(guest) => guest,
    };
    let unit = guest.unit;
    match restart_route(app) {
        "systemUnit" => Err(CliFailure {
            body: Some(json!({
                "error": format!("the system unit {unit} runs the engine; restart it with `sudo systemctl restart {unit}`; nothing was restarted"),
                "code": "engine_system_unit",
            })),
            exit: 2,
        }),
        "systemd" => {
            let status = rightkit_child_process::command_std("systemctl")
                .args(["--user", "restart", unit])
                .status()
                .map_err(|error| format!("systemctl --user restart {unit}: {error}"))?;
            if status.success() {
                Ok("systemd")
            } else {
                Err(format!(
                    "systemctl --user restart {unit} failed ({status}); nothing else was tried"
                )
                .into())
            }
        }
        _ => {
            let engine = resident_engine(guest)?;
            let mut targets: Vec<Identity> = old.into_iter().collect();
            targets.extend(found.supervisors.iter().copied());
            for target in targets.iter().rev() {
                signal(*target, Some(Signal::Term));
            }
            if !wait_gone(&targets, RESTART_STOP_WAIT) {
                for target in targets.iter().rev() {
                    signal(*target, None);
                }
                if !wait_gone(&targets, KILL_WAIT) {
                    return Err(
                        "the old engine did not end; no second one was started beside it".into(),
                    );
                }
            }
            start_resident(app, guest, &engine)?;
            Ok("nohup")
        }
    }
}

#[cfg(target_os = "linux")]
fn resident_engine(guest: &GuestService<'_>) -> Result<std::path::PathBuf, CliFailure> {
    let engine = std::env::current_exe()
        .map_err(|error| {
            format!("cannot find this program's folder: {error}; nothing was stopped")
        })?
        .with_file_name(guest.program);
    if engine.is_file() {
        Ok(engine)
    } else {
        Err(format!(
            "no {} beside this program at {}; nothing was stopped or started",
            guest.program,
            engine.display()
        )
        .into())
    }
}

#[cfg(target_os = "linux")]
fn start_resident(
    app: &EngineCli<'_>,
    guest: &GuestService<'_>,
    engine: &std::path::Path,
) -> Result<(), CliFailure> {
    use std::os::unix::process::CommandExt;
    let data = xdg_dir("XDG_DATA_HOME", ".local/share")
        .map(|dir| dir.join(guest.data_dir))
        .ok_or("neither XDG_DATA_HOME nor HOME is set; nothing was started")?;
    std::fs::create_dir_all(&data)
        .map_err(|error| format!("cannot make {}: {error}", data.display()))?;
    let log_path = data.join(guest.log_file);
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| format!("cannot open {}: {error}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|error| format!("cannot open {}: {error}", log_path.display()))?;
    let child = rightkit_child_process::command_std(engine)
        .arg(app.supervisor_flag)
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .process_group(0)
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", engine.display()))?;
    let pid_path = data.join(guest.pid_file);
    std::fs::write(&pid_path, format!("{}\n", child.id())).map_err(|error| {
        format!(
            "started pid {} but cannot write {}: {error}",
            child.id(),
            pid_path.display()
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pid: u32) -> Identity {
        Identity { pid, start: 1 }
    }

    #[test]
    fn the_recorded_engine_is_picked_among_several_and_a_lone_one_without_a_record() {
        let several = Processes {
            engines: vec![at(1), at(2)],
            supervisors: vec![at(9)],
            parents: vec![(2, 9)],
        };
        assert!(pick_engine(&several, None).is_none());
        let engine = pick_engine(&several, Some(2)).unwrap();
        assert_eq!(engine.pid, 2);
        assert_eq!(pick_supervisor(&several, engine).unwrap().pid, 9);
        let lone = Processes {
            engines: vec![at(3)],
            supervisors: Vec::new(),
            parents: Vec::new(),
        };
        assert_eq!(pick_engine(&lone, Some(7)).unwrap().pid, 3);
    }
}

#[cfg(test)]
mod shutdown_reply_tests {
    use super::*;

    fn said(answer: Result<(), Failure>) -> String {
        match ShutdownReply::from(answer) {
            ShutdownReply::Accepted => "accepted".to_string(),
            ShutdownReply::NoAnswer => "no answer".to_string(),
            ShutdownReply::Refused(code) => format!("refused {code}"),
            ShutdownReply::Unreachable => "unreachable".to_string(),
        }
    }

    #[test]
    fn each_call_outcome_is_its_shutdown_reply() {
        assert_eq!(said(Ok(())), "accepted");
        assert_eq!(said(Err(Failure::Unknown(String::new()))), "no answer");
        assert_eq!(
            said(Err(Failure::Unreachable(String::new()))),
            "unreachable"
        );
        let refused = Failure::Refused {
            code: "busy".to_string(),
            message: String::new(),
        };
        assert_eq!(said(Err(refused)), "refused busy");
    }
}

#[cfg(test)]
mod restart_here_tests {
    use super::*;

    #[test]
    fn linux_restarts_the_guest_service_and_the_rest_ask_the_parent() {
        let guest = GuestService {
            unit: "u",
            unit_mark: "m",
            program: "p",
            data_dir: "d",
            log_file: "l",
            pid_file: "i",
        };
        let parent = ParentRestart {
            name: "shell",
            running: &|| true,
            ask: &|| Ok(()),
        };
        let restart = Restart::here(guest, parent);
        assert_eq!(
            matches!(restart, Restart::Guest(_)),
            cfg!(target_os = "linux")
        );
    }
}
