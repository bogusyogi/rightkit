//! The routed methods: `dispatch.run`, `dispatch.list`, `dispatch.sweep`, with the pre-flight and the helpers they share.
//!
//! `dispatch.run` order: read the brief, take the in-process flight, sweep dead leftovers, answer a delivered request
//! without spawning, run the pre-flight (contract check, text gate on the hook, engine `--dry-run`), then open one
//! write transaction. Under that transaction's lock the brief state is read again: a request delivered in the window
//! since the first read is answered as delivered, with nothing recorded and nothing spawned. Otherwise the dead rows
//! of the request are settled, the new attempt is recorded, and only then the engine runs.
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_social_publish::Fail;
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::attempts::{Flight, owner_pid, settle_running, sweep_dead};
use crate::child::{Ended, EngineRecord, Execution, execute, spawn_failure};
use crate::judge::judge;
use crate::port::{AttemptRead, AttemptStore, AttemptTxn, BriefView, DispatchHost, NewAttempt};
use crate::protocol::{
    DispatchAttempt, DispatchListInput, DispatchListOutput, DispatchRunInput, DispatchRunOutput,
    DispatchSweepInput, DispatchSweepOutput,
};
use crate::{DEFAULT_TIMEOUT_SECS, EngineDef, MAX_TIMEOUT_SECS};

/// The host's ports and the engines it registers, for one call.
pub struct Dispatch<'a> {
    pub store: &'a dyn AttemptStore,
    pub host: &'a dyn DispatchHost,
    /// The engines the host runs. Each `id` is a value `engine` may take.
    pub engines: &'a [EngineDef],
}

/// Methods that write. A dry run reports these and runs nothing.
pub const WRITE_METHODS: &[&str] = &["dispatch.run", "dispatch.sweep"];

/// Every method this module routes.
pub const METHODS: &[&str] = &["dispatch.run", "dispatch.list", "dispatch.sweep"];

/// Route one method. Unknown methods are `unknown_method`.
pub fn dispatch(ctx: &Dispatch<'_>, method: &str, input: Value) -> Result<Value, Fail> {
    match method {
        "dispatch.run" => dispatch_run(ctx, input),
        "dispatch.list" => dispatch_list(ctx, input),
        "dispatch.sweep" => dispatch_sweep(ctx, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}

fn bad(msg: impl Into<String>) -> Fail {
    ("bad_input", msg.into())
}

fn internal(e: impl std::fmt::Display) -> Fail {
    ("internal", e.to_string())
}

fn encoded(value: serde_json::Result<Value>) -> Result<Value, Fail> {
    value.map_err(internal)
}

fn parse<T: DeserializeOwned>(input: Value, method: &str) -> Result<T, Fail> {
    serde_json::from_value(input).map_err(|e| bad(format!("{method} input: {e}")))
}

/// The engine the request names, from the host's registry.
fn engine_def<'a>(engines: &'a [EngineDef], raw: &str) -> Result<&'a EngineDef, Fail> {
    engines.iter().find(|e| e.id == raw).ok_or_else(|| {
        let ids: Vec<&str> = engines.iter().map(|e| e.id).collect();
        bad(format!("engine must be {}, got {raw:?}", ids.join(" or ")))
    })
}

/// The installed engine executable, found by rightkit-daemon's installed-app discovery. An app that is not installed,
/// or whose bundle has no engine, is an error naming the app; nothing is read from the environment or PATH.
pub fn discover_engine(engine: &EngineDef) -> Result<PathBuf, String> {
    let found = rightkit_daemon::discover_apps_in(&[(engine.app, engine.exe)]);
    let installed = found.into_iter().next().ok_or_else(|| {
        format!(
            "{} is not installed: the {} engine is located only through the installed app",
            engine.app, engine.id
        )
    })?;
    let path = PathBuf::from(&installed.engine_path);
    if !path.is_file() {
        return Err(format!(
            "{} is installed but its engine {} is missing",
            engine.app,
            path.display()
        ));
    }
    Ok(path)
}

fn timeout_from(raw: Option<u64>) -> Result<Duration, Fail> {
    let secs = raw.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if secs == 0 || secs > MAX_TIMEOUT_SECS {
        return Err(bad(format!(
            "timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, got {secs}"
        )));
    }
    Ok(Duration::from_secs(secs))
}

/// The project directory: an absolute path to an existing directory, passed on with its separators normalised first
/// (callers pass either separator, and a Windows verbatim path accepts only `\`).
fn project_dir(raw: Option<&str>) -> Result<PathBuf, Fail> {
    let raw = raw.ok_or_else(|| bad("project_dir is required (the engine's --project)"))?;
    let path = PathBuf::from(raw.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR));
    if !path.is_absolute() {
        return Err(bad(format!(
            "project_dir must be an absolute path, got {raw:?}"
        )));
    }
    if !path.is_dir() {
        return Err(bad(format!(
            "project_dir {raw:?} is not an existing directory"
        )));
    }
    Ok(path)
}

/// The engine's brief command line: `brief run --project <dir> --input <file>`. Every registered engine takes it.
fn brief_args(project: &Path, brief: &Path) -> Vec<OsString> {
    vec![
        "brief".into(),
        "run".into(),
        "--project".into(),
        project.into(),
        "--input".into(),
        brief.into(),
    ]
}

/// The outgoing brief of a request, through the host. An unknown request is `unknown_request`.
pub fn load_brief(
    host: &dyn DispatchHost,
    scope: &Scope,
    request_id: &str,
) -> Result<BriefView, Fail> {
    host.load_brief(scope, request_id)?.ok_or_else(|| {
        (
            "unknown_request",
            format!("no outgoing brief for request {request_id} in this scope"),
        )
    })
}

fn load_attempt(read: &dyn AttemptRead, attempt_id: i64) -> Result<DispatchAttempt, Fail> {
    read.attempt(attempt_id)?
        .ok_or_else(|| ("not_found", format!("no dispatch attempt {attempt_id}")))
}

fn blank(scope: &Scope, request_id: &str, engine: &EngineDef, outcome: &str) -> DispatchRunOutput {
    DispatchRunOutput {
        scope: scope.clone(),
        request_id: request_id.to_string(),
        engine: engine.id.to_string(),
        outcome: outcome.to_string(),
        spawned: false,
        brief_state: "issued".to_string(),
        attempt: None,
        delivery: None,
        deliveries: Vec::new(),
        skipped: Vec::new(),
        message: None,
        stderr_tail: None,
        engine_error: None,
        interrupted: Vec::new(),
    }
}

/// The pre-flight (decided 2026-10-16): the brief must pass the contract check and the text gate on its hook, and the
/// engine must accept it under `--dry-run`. Every refusal is `preflight_refused` (or the host's own error) and nothing
/// is written or spent.
fn preflight(
    ctx: &Dispatch<'_>,
    req: &DispatchRunInput,
    document: &Value,
    engine: &EngineDef,
    exe: &Path,
    project: &Path,
    timeout: Duration,
) -> Result<(), Fail> {
    let checked = ctx.host.check_brief(document)?;
    if checked.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err((
            "preflight_refused",
            format!(
                "the brief check refused request {}: {}",
                req.request_id,
                checked.get("errors").unwrap_or(&Value::Null)
            ),
        ));
    }

    let hook = document.get("hook").and_then(Value::as_str).unwrap_or("");
    let disposition = ctx
        .host
        .gate_hook(&req.scope, &req.request_id, hook, &req.now)?
        .unwrap_or_else(|| "block".to_string());
    if disposition != "pass" {
        return Err((
            "preflight_refused",
            format!(
                "the text gate returned {disposition} for the hook of request {}",
                req.request_id
            ),
        ));
    }

    // The brief is written to a file the engine reads, under the scratch root, and removed afterwards.
    let work_dir = ctx.host.scratch_root().join("dispatch").join("preflight");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let brief_path = work_dir.join(format!("brief-{}-{stamp}.json", std::process::id()));
    let written = fs::create_dir_all(&work_dir).and_then(|()| {
        let bytes = serde_json::to_vec(document).map_err(std::io::Error::other)?;
        rightkit_fs::atomic_write_private(&brief_path, &bytes).map_err(std::io::Error::other)
    });
    if let Err(e) = written {
        return Err((
            "io_error",
            format!("could not write the pre-flight brief: {e}"),
        ));
    }
    let mut args = brief_args(project, &brief_path);
    args.push("--dry-run".into());
    let mut no_record = |_: &EngineRecord| -> Result<(), String> { Ok(()) };
    let run = execute(exe, &args, project, timeout, &mut no_record);
    let _ = fs::remove_file(&brief_path);

    if !matches!(run.ended, Ended::Exited) || run.exit_code != Some(0) {
        return Err((
            "preflight_refused",
            format!(
                "engine {} --dry-run did not accept request {} (exit {:?}): {}",
                engine.id,
                req.request_id,
                run.exit_code,
                run.stderr_tail.trim()
            ),
        ));
    }
    Ok(())
}

/// `dispatch.run`: see the module comment.
fn dispatch_run(ctx: &Dispatch<'_>, input: Value) -> Result<Value, Fail> {
    let req: DispatchRunInput = parse(input, "dispatch.run")?;
    let now_secs = time::parse_instant(&req.now, "now")?;
    let stamp = time::format_instant(now_secs);
    let engine = engine_def(ctx.engines, &req.engine)?;
    let timeout = timeout_from(req.timeout_secs)?;
    let brief = load_brief(ctx.host, &req.scope, &req.request_id)?;
    let _flight = Flight::enter(&req.scope, &req.request_id)?;

    // Leftovers of any request in this scope come first: a dead owner's engine is terminated (when it is provably
    // the recorded one) before this call settles or runs anything. The rows stay `running` here; the settle step
    // below finishes the ones of this request.
    sweep_dead(
        ctx,
        &req.scope,
        now_secs,
        &stamp,
        false,
        Some(req.request_id.as_str()),
    )?;

    if brief.state == "delivered" {
        return encoded(serde_json::to_value(already_delivered(
            ctx, &req, &brief, engine, now_secs, &stamp,
        )?));
    }
    let project = project_dir(req.project_dir.as_deref())?;

    // A missing engine skips the pre-flight and keeps the `engine_missing` record below.
    if let Ok(exe) = ctx.host.locate_engine(engine) {
        preflight(ctx, &req, &brief.document, engine, &exe, &project, timeout)?;
    }

    // Everything below runs under one write lock. A delivery accepted after the check above (during the pre-flight,
    // or by another writer) is seen here: the request is answered as delivered, and no attempt is recorded and no
    // engine is spawned for it.
    let mut tx = ctx.store.write()?;
    if tx
        .brief_state_locked(&req.scope, &req.request_id)?
        .as_deref()
        == Some("delivered")
    {
        tx.commit()?;
        let fresh = load_brief(ctx.host, &req.scope, &req.request_id)?;
        return encoded(serde_json::to_value(already_delivered(
            ctx, &req, &fresh, engine, now_secs, &stamp,
        )?));
    }

    // Settle dead attempts, gate on an interrupted one, then record the new attempt before anything spawns.
    let settled = settle_running(
        &mut *tx,
        &req.scope,
        &req.request_id,
        false,
        now_secs,
        &stamp,
    )?;
    let latest = tx.latest_outcome(&req.scope, &req.request_id)?;
    let retry = req.retry_interrupted.unwrap_or(false);
    if !retry && (!settled.is_empty() || latest.as_deref() == Some("interrupted")) {
        tx.commit()?;
        return Err((
            "attempt_interrupted",
            format!(
                "an earlier attempt for request {} ended without a recorded result (marked now: {settled:?}); the engine may have written output. Run dispatch.list, then pass retry_interrupted=true to run again",
                req.request_id
            ),
        ));
    }
    let exe = match ctx.host.locate_engine(engine) {
        Ok(exe) => exe,
        Err(message) => {
            let detail = json!({ "message": message });
            let id = tx.insert(&NewAttempt {
                scope: &req.scope,
                request_id: &req.request_id,
                engine: engine.id,
                owner_pid: owner_pid(),
                started_at: stamp.as_str(),
                finished_at: Some(stamp.as_str()),
                outcome: "engine_missing",
                detail: &detail,
            })?;
            let attempt = load_attempt(&*tx, id)?;
            tx.commit()?;
            let mut out = blank(&req.scope, &req.request_id, engine, "engine_missing");
            out.attempt = Some(attempt);
            out.message = Some(message);
            out.interrupted = settled;
            return encoded(serde_json::to_value(out));
        }
    };
    let attempt_id = tx.insert(&NewAttempt {
        scope: &req.scope,
        request_id: &req.request_id,
        engine: engine.id,
        owner_pid: owner_pid(),
        started_at: stamp.as_str(),
        finished_at: None,
        outcome: "running",
        detail: &json!({}),
    })?;
    tx.commit()?;

    // The brief goes to the engine as a file (`--input`), under the scratch root, removed afterwards.
    let work_dir = ctx
        .host
        .scratch_root()
        .join("dispatch")
        .join(format!("attempt-{attempt_id}"));
    let brief_path = work_dir.join("brief.json");
    let written = fs::create_dir_all(&work_dir).and_then(|()| {
        let bytes = serde_json::to_vec(&brief.document).map_err(std::io::Error::other)?;
        rightkit_fs::atomic_write_private(&brief_path, &bytes).map_err(std::io::Error::other)
    });
    let mut record = |engine_record: &EngineRecord| record_engine(ctx, attempt_id, engine_record);
    let run = match written {
        Ok(()) => execute(
            &exe,
            &brief_args(&project, &brief_path),
            &project,
            timeout,
            &mut record,
        ),
        Err(e) => Execution {
            ended: Ended::NotStarted(format!("could not write the brief file: {e}")),
            ..spawn_failure(String::new(), Instant::now())
        },
    };
    let _ = fs::remove_dir_all(&work_dir);

    let verdict = match judge(ctx, &req, &project, &run) {
        Ok(verdict) => verdict,
        Err(fail) => {
            // The envelope may be accepted or not; the attempt must not stay `running` either way.
            let detail =
                json!({ "message": fail.1, "code": fail.0, "stderr_tail": run.stderr_tail });
            let mut tx = ctx.store.write()?;
            tx.finish(
                attempt_id,
                stamp.as_str(),
                run.exit_code,
                "interrupted",
                &detail,
            )?;
            tx.commit()?;
            return Err(fail);
        }
    };

    let produced: Vec<&str> = verdict
        .deliveries
        .iter()
        .map(|d| {
            d.get("deliverable")
                .and_then(Value::as_str)
                .unwrap_or_default()
        })
        .collect();
    let detail = json!({
        "message": verdict.message,
        "engine_error": verdict.engine_error,
        "engine_status": verdict.engine_status,
        "deliverables": produced,
        "skipped": verdict.skipped,
        "stderr_tail": run.stderr_tail,
        "stdout_bytes": run.stdout.len(),
        "elapsed_ms": run.elapsed_ms,
        "timeout_secs": timeout.as_secs(),
        "tree_reaped": run.reaped,
    });
    let mut tx = ctx.store.write()?;
    tx.finish(
        attempt_id,
        stamp.as_str(),
        run.exit_code,
        verdict.outcome,
        &detail,
    )?;
    // Saved first: a failed read-back must not roll back the finish of an accepted delivery.
    tx.commit()?;
    let read = ctx.store.read()?;
    let attempt = load_attempt(&*read, attempt_id)?;
    let spawned = !matches!(run.ended, Ended::SpawnFailed(_) | Ended::NotStarted(_));
    let state = load_brief(ctx.host, &req.scope, &req.request_id)?.state;

    let mut out = blank(&req.scope, &req.request_id, engine, verdict.outcome);
    out.spawned = spawned;
    out.brief_state = state;
    out.attempt = Some(attempt);
    out.delivery = verdict.deliveries.first().cloned();
    out.deliveries = verdict.deliveries;
    out.skipped = verdict.skipped;
    out.message = verdict.message;
    out.stderr_tail = spawned.then_some(run.stderr_tail);
    out.engine_error = verdict.engine_error;
    out.interrupted = settled;
    encoded(serde_json::to_value(out))
}

/// Writes the engine's identity on its attempt row, while the row is still `running`.
fn record_engine(ctx: &Dispatch<'_>, attempt_id: i64, record: &EngineRecord) -> Result<(), String> {
    let mut tx = ctx.store.write().map_err(|f| f.1)?;
    let changed = tx.record_engine(attempt_id, record).map_err(|f| f.1)?;
    tx.commit().map_err(|f| f.1)?;
    if changed {
        Ok(())
    } else {
        Err(format!("attempt {attempt_id} is no longer running"))
    }
}

/// A delivered request: the stored envelopes (all of the brief's) and the attempt that produced them, nothing spawned.
/// A `running` row left by a crash after the envelopes were accepted is settled as delivered.
fn already_delivered(
    ctx: &Dispatch<'_>,
    req: &DispatchRunInput,
    brief: &BriefView,
    engine: &EngineDef,
    now_secs: i64,
    stamp: &str,
) -> Result<DispatchRunOutput, Fail> {
    let mut tx = ctx.store.write()?;
    settle_running(&mut *tx, &req.scope, &req.request_id, true, now_secs, stamp)?;
    let attempt = tx.last_delivered(&req.scope, &req.request_id)?;
    tx.commit()?;
    let mut out = blank(&req.scope, &req.request_id, engine, "delivered");
    out.brief_state = "delivered".to_string();
    out.attempt = attempt;
    out.delivery = brief.deliveries.first().cloned();
    out.deliveries = brief.deliveries.clone();
    out.message = Some("the request is already delivered; nothing was run".to_string());
    Ok(out)
}

/// `dispatch.sweep`: finds the `running` attempts of the scope whose owner is dead, terminates each recorded engine
/// that is provably still the recorded process, records what was done on the attempt, and settles the attempt
/// (`interrupted`, or `delivered` when its request was already delivered). Returns one entry per attempt, oldest first.
fn dispatch_sweep(ctx: &Dispatch<'_>, input: Value) -> Result<Value, Fail> {
    let req: DispatchSweepInput = parse(input, "dispatch.sweep")?;
    let now_secs = time::parse_instant(&req.now, "now")?;
    let stamp = time::format_instant(now_secs);
    // The host refuses a scope that matches no stored channel.
    ctx.host.check_scope(&req.scope)?;
    let swept = sweep_dead(ctx, &req.scope, now_secs, &stamp, true, None)?;
    encoded(serde_json::to_value(DispatchSweepOutput {
        scope: req.scope,
        swept,
    }))
}

/// `dispatch.list`: attempts of one scope, or of one request. Reads only.
fn dispatch_list(ctx: &Dispatch<'_>, input: Value) -> Result<Value, Fail> {
    let req: DispatchListInput = parse(input, "dispatch.list")?;
    // The scope check and the request check are the host's: a foreign scope or unknown request is refused there.
    match &req.request_id {
        Some(request_id) => {
            load_brief(ctx.host, &req.scope, request_id)?;
        }
        None => ctx.host.check_scope(&req.scope)?,
    }
    let attempts = {
        let read = ctx.store.read()?;
        read.list(&req.scope, req.request_id.as_deref())?
    };
    encoded(serde_json::to_value(DispatchListOutput {
        scope: req.scope,
        attempts,
    }))
}
