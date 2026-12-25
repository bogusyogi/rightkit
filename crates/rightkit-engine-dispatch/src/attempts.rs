//! Attempt rows as the dispatch uses them: the settle of dead `running` rows, the leftover sweep, and the in-process
//! flight guard. The rows are read and written only through the `port` traits; the store owner decides how.
//!
//! A `running` row is dead when its owner process is gone, or when its age passes any possible run (by the earlier of
//! the call's `now` and this computer's clock, so a caller's `now` cannot make a live run look old). A dead row's recorded engine is terminated only when a live process still matches
//! the recorded identity (see `child`); where identity cannot be read nothing is killed and the row says so.
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_child_process::AdoptedProcess;
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::child::{self, EngineRecord, Standing};
use crate::commands::{load_brief, Dispatch};
use crate::port::{AttemptRead, AttemptTxn, RunningRow};
use crate::protocol::DispatchSwept;
use crate::{KILL_GRACE, MAX_TIMEOUT_SECS};

const SWEEP_KILLED: &str = "swept_killed";
const SWEEP_ALREADY_GONE: &str = "swept_already_gone";
const SWEEP_UNVERIFIED: &str = "sweep_unverified";
const SWEEP_NO_ENGINE: &str = "sweep_no_engine";
const SWEEP_KILL_FAILED: &str = "sweep_kill_failed";

/// A `running` row older than this (see [`age_secs`]) is dead whatever its owner pid says.
const STALE_AFTER_SECS: i64 = MAX_TIMEOUT_SECS as i64 + 120;

static IN_FLIGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// One `dispatch.run` per request at a time inside this process, held until the call returns.
pub struct Flight(String);

fn flight_key(scope: &Scope, request_id: &str) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{request_id}",
        scope.venture, scope.channel, scope.account
    )
}

/// True when another call of this process is dispatching the request right now (its `running` row is live).
pub fn in_flight(scope: &Scope, request_id: &str) -> bool {
    let key = flight_key(scope, request_id);
    IN_FLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&key)
}

impl Flight {
    pub fn enter(scope: &Scope, request_id: &str) -> Result<Flight, Fail> {
        let key = flight_key(scope, request_id);
        let mut held = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if held.contains(&key) {
            return Err((
                "in_progress",
                format!("request {request_id} is already being dispatched by this process"),
            ));
        }
        held.push(key.clone());
        Ok(Flight(key))
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        let mut held = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|k| *k != self.0);
    }
}

/// The pid of this process, as stored on an attempt row.
pub fn owner_pid() -> i64 {
    i64::from(std::process::id())
}

/// A process is a live owner only when it is another process that still runs. This process's own `running` rows
/// are leftovers (a panic): the in-flight guard already excludes a concurrent run of the same request here.
pub fn owner_alive(pid: i64) -> bool {
    if pid == owner_pid() {
        return false;
    }
    u32::try_from(pid)
        .ok()
        .and_then(NonZeroU32::new)
        .is_some_and(|p| AdoptedProcess::new(p).is_running().unwrap_or(false))
}

/// Settles the `running` rows of one request whose owner is gone (or whose age passes any possible run).
/// A request that is not delivered: they become `interrupted` and a live owner is `in_progress`. A request that is
/// delivered: they become `delivered` (the crash fell after the envelope was accepted) and a live owner is left
/// alone. Returns the settled attempt ids.
pub fn settle_running(
    tx: &mut dyn AttemptTxn,
    scope: &Scope,
    request_id: &str,
    delivered: bool,
    now_secs: i64,
    stamp: &str,
) -> Result<Vec<i64>, Fail> {
    let mut dead = Vec::new();
    let mut live = Vec::new();
    for row in tx.running(scope, Some(request_id))? {
        let age = age_secs(&row.started_at, now_secs)?;
        if age <= STALE_AFTER_SECS && owner_alive(row.owner_pid) {
            live.push(row.attempt_id);
        } else {
            dead.push(row.attempt_id);
        }
    }
    if !delivered && !live.is_empty() {
        return Err((
            "in_progress",
            format!(
                "request {request_id} has attempt {} still running in another process",
                live[0]
            ),
        ));
    }
    let (outcome, detail) = settle_outcome(delivered);
    for id in &dead {
        tx.finish(*id, stamp, None, outcome, &detail)?;
    }
    Ok(dead)
}

/// The outcome and detail a dead `running` attempt is settled to.
pub fn settle_outcome(delivered: bool) -> (&'static str, Value) {
    if delivered {
        (
            "delivered",
            json!({ "recovered": true, "message": "the envelope was accepted before the attempt was finished" }),
        )
    } else {
        (
            "interrupted",
            json!({ "message": "the run ended without recording a result: the engine process died or the call crashed" }),
        )
    }
}

/// The age of an attempt by the earlier of `now_secs` (the caller's) and this computer's clock.
fn age_secs(started_at: &str, now_secs: i64) -> Result<i64, Fail> {
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(now_secs);
    let started = time::parse_instant(started_at, "started_at")?;
    Ok(now_secs.min(clock).saturating_sub(started))
}

/// True when a `running` row is dead: its owner is gone, or its age passes any possible run.
fn attempt_is_dead(owner_pid: i64, started_at: &str, now_secs: i64) -> Result<bool, Fail> {
    let age = age_secs(started_at, now_secs)?;
    Ok(age > STALE_AFTER_SECS || !owner_alive(owner_pid))
}

// ------------------------------------------------------------------------------------------------ leftover sweep

/// A `running` attempt with a dead owner, as the sweep reads it.
struct DeadAttempt {
    attempt_id: i64,
    request_id: String,
    record: EngineRecord,
    /// Set when an earlier sweep already acted on this row (the settle step after it did not happen).
    earlier: Option<(String, String)>,
}

/// What the sweep decided about one recorded engine.
struct SweepDone {
    action: &'static str,
    detail: String,
}

fn done(action: &'static str, detail: impl Into<String>) -> SweepDone {
    SweepDone {
        action,
        detail: detail.into(),
    }
}

/// Decides, and does, the sweep of one recorded engine. Kills only a live process that matches the recorded pid,
/// start identity and identity source, all at once (rightkit-child-process verifies before every signal).
fn sweep_engine(record: &EngineRecord) -> SweepDone {
    let Some(pid) = record.pid else {
        return done(
            SWEEP_NO_ENGINE,
            "no engine process was recorded: the run ended before the spawn was recorded",
        );
    };
    match child::standing(record, pid) {
        Standing::Gone => done(SWEEP_ALREADY_GONE, format!("pid {pid} is not running")),
        Standing::Replaced => done(
            SWEEP_ALREADY_GONE,
            format!("pid {pid} now belongs to a different process (start time differs); it was not touched"),
        ),
        Standing::Unverified(why) => done(
            SWEEP_UNVERIFIED,
            format!("pid {pid} could not be verified, nothing was killed: {why}"),
        ),
        Standing::Ours(identity) => match child::terminate(&identity, KILL_GRACE) {
            Ok(()) => done(
                SWEEP_KILLED,
                format!("the recorded engine {pid} and its descendants were terminated"),
            ),
            Err(why) => done(SWEEP_KILL_FAILED, why),
        },
    }
}

/// Reads the dead `running` attempts of one scope: owner gone, or older than any possible run.
///
/// A row owned by this very process counts as dead (a leftover of a panic) except while another call of this process
/// is dispatching its request: that engine is live and is never swept. `own_request` is the caller's request, whose
/// own flight is held by the caller itself.
fn read_dead_attempts(
    read: &dyn AttemptRead,
    scope: &Scope,
    now_secs: i64,
    own_request: Option<&str>,
) -> Result<Vec<DeadAttempt>, Fail> {
    let mut dead = Vec::new();
    for row in read.running(scope, None)? {
        let RunningRow {
            attempt_id,
            request_id,
            owner_pid,
            started_at,
            record,
            sweep_action,
            sweep_detail,
        } = row;
        let ours_and_live = owner_pid == crate::attempts::owner_pid()
            && own_request != Some(request_id.as_str())
            && in_flight(scope, &request_id);
        if !ours_and_live && attempt_is_dead(owner_pid, &started_at, now_secs)? {
            let earlier = sweep_action.map(|a| (a, sweep_detail.unwrap_or_default()));
            dead.push(DeadAttempt {
                attempt_id,
                request_id,
                record,
                earlier,
            });
        }
    }
    Ok(dead)
}

/// Terminates the recorded engines of the dead `running` attempts of one scope and records on each row what was done.
/// No transaction is held while a process is killed. When `settle` is set the attempts are then finished
/// (`interrupted`, or `delivered` when their request is delivered); otherwise they stay `running` for the caller's own
/// settle step. Returns what was done to each attempt, oldest first.
pub fn sweep_dead(
    ctx: &Dispatch<'_>,
    scope: &Scope,
    now_secs: i64,
    stamp: &str,
    settle: bool,
    own_request: Option<&str>,
) -> Result<Vec<DispatchSwept>, Fail> {
    let dead = {
        let read = ctx.store.read()?;
        read_dead_attempts(&*read, scope, now_secs, own_request)?
    };
    let mut acted: Vec<(i64, String, String, String)> = Vec::new();
    for attempt in dead {
        let (action, detail) = match attempt.earlier {
            Some((action, detail)) => (action, detail),
            None => {
                let outcome = sweep_engine(&attempt.record);
                (outcome.action.to_string(), outcome.detail)
            }
        };
        acted.push((attempt.attempt_id, attempt.request_id, action, detail));
    }
    if acted.is_empty() {
        return Ok(Vec::new());
    }
    let mut delivered_requests: Vec<(String, bool)> = Vec::new();
    if settle {
        for (_, request_id, _, _) in &acted {
            if !delivered_requests.iter().any(|(r, _)| r == request_id) {
                let delivered = load_brief(ctx.host, scope, request_id)?.state == "delivered";
                delivered_requests.push((request_id.clone(), delivered));
            }
        }
    }
    let mut tx = ctx.store.write()?;
    let mut swept = Vec::new();
    for (attempt_id, request_id, action, detail) in acted {
        tx.record_sweep(attempt_id, &action, stamp, &detail)?;
        let mut outcome = "running".to_string();
        if settle {
            let delivered = delivered_requests
                .iter()
                .any(|(r, d)| *d && *r == request_id);
            let (settled, message) = settle_outcome(delivered);
            if tx.settle_if_running(attempt_id, stamp, settled, &message)? {
                outcome = settled.to_string();
            }
        }
        swept.push(DispatchSwept {
            attempt_id,
            request_id,
            action,
            detail,
            outcome,
        });
    }
    tx.commit()?;
    Ok(swept)
}

#[cfg(test)]
mod age_tests {
    use super::*;

    #[test]
    fn a_later_now_from_the_caller_does_not_age_a_fresh_attempt() {
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let started = time::format_instant(clock);
        assert!(age_secs(&started, clock + 10 * STALE_AFTER_SECS).unwrap() <= STALE_AFTER_SECS);
        assert_eq!(age_secs(&started, clock - 5).unwrap(), -5);
    }
}
