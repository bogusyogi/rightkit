use rightkit_agent_engine_protocol::{ScheduleRunEvent, ScheduleRunState};
use rightkit_workflow::control_plane::ids::{Prefix, StableId};
use rightkit_workflow::control_plane::trigger::{CausalReceipt, CausalReceiptKind};
use rightkit_workflow::control_plane::waits::TaskIsolationV1;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::execution::{sanitize_id, schedule_run_event};
use super::model::{ScheduleEntry, ScheduleLifecycleState, ScheduleRuntimeMetadata, ScheduleSpec};
use super::time::cron_matches_in_time_zone;

pub(super) fn schedules_path(root: &Path) -> PathBuf {
    root.join(rightkit_agent_config::state_dir_name())
        .join("schedules.json")
}

pub(super) fn runs_path(root: &Path) -> PathBuf {
    root.join(rightkit_agent_config::state_dir_name())
        .join("schedule-runs.json")
}

pub(super) fn load_schedules(root: &Path) -> Result<HashMap<String, ScheduleEntry>, String> {
    let path = schedules_path(root);
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read schedules '{}': {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("invalid schedules '{}': {e}", path.display()))
}

pub(super) fn load_runtime_metadata(
    root: &Path,
    entry: &ScheduleEntry,
) -> Result<ScheduleRuntimeMetadata, String> {
    let path = schedules_path(root);
    if path.exists() {
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| e.to_string())?)
                .map_err(|e| format!("invalid schedules '{}': {e}", path.display()))?;
        if let Some(raw) = value.get(&entry.id) {
            let mut metadata = ScheduleRuntimeMetadata {
                profile: raw
                    .get("botProfile")
                    .or_else(|| raw.get("profile"))
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok()),
                trigger: raw
                    .get("trigger")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok()),
                lifecycle: raw
                    .get("lifecycle")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or_else(ScheduleLifecycleState::conservative),
                ..Default::default()
            };
            if metadata.trigger.is_none() {
                metadata.trigger = Some(ScheduleSpec::from_legacy(
                    &entry.cron_expr,
                    &entry.time_zone,
                )?);
            }
            return Ok(metadata);
        }
    }
    let schedule = ScheduleSpec::from_legacy(&entry.cron_expr, &entry.time_zone)?;
    Ok(ScheduleRuntimeMetadata {
        trigger: Some(schedule),
        ..ScheduleRuntimeMetadata::default()
    })
}

pub(super) fn load_run_state(root: &Path) -> Result<ScheduleRunState, String> {
    let path = runs_path(root);
    if !path.exists() {
        return Ok(ScheduleRunState::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read schedule runs '{}': {e}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("invalid schedule runs '{}': {e}", path.display()))
}

pub(super) fn save_run_state(root: &Path, state: &ScheduleRunState) -> Result<(), String> {
    let path = runs_path(root);
    let text = serde_json::to_string_pretty(state).map_err(|e| format!("serialize runs: {e}"))?;
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..rightkit_fs::AtomicOptions::default()
        },
        |f| std::io::Write::write_all(f, text.as_bytes()),
    )
    .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

pub(super) fn append_run_event(root: &Path, event: ScheduleRunEvent) -> Result<(), String> {
    let mut state = load_run_state(root)?;
    state.history.push(event);
    if state.history.len() > 500 {
        let keep_from = state.history.len().saturating_sub(500);
        state.history.drain(0..keep_from);
    }
    save_run_state(root, &state)
}

pub(super) fn release_queued_occurrence(root: &Path, schedule_id: &str) -> Result<bool, String> {
    let mut state = load_run_state(root)?;
    let Some(event) = state
        .history
        .iter_mut()
        .find(|event| event.schedule_id == schedule_id && event.status == "queued")
    else {
        return Ok(false);
    };
    event.status = "dequeued".into();
    event.message = "queue-one occurrence released after prior terminal result".into();
    state.last_claimed_minute.remove(schedule_id);
    save_run_state(root, &state)?;
    Ok(true)
}

pub(super) fn causal_message_with_isolation(
    message: &str,
    chain: &[CausalReceipt],
    isolation: Option<&TaskIsolationV1>,
) -> String {
    let mut value = serde_json::json!({
        "message": message,
        "causalReceipts": chain,
    });
    if let Some(isolation) = isolation {
        value["taskIsolation"] = serde_json::to_value(isolation).unwrap_or_default();
    }
    value.to_string()
}

/// Deterministic, prefix-bound evidence id (`wf_ev_*`) for one causal hop.
/// The occurrence discriminator keeps ids unique per fired occurrence while
/// the kind keeps them stable across replay.
pub(super) fn causal_receipt_id(kind: &str, occurrence: &str) -> String {
    StableId::new(Prefix::Evidence, format!("{kind}:{occurrence}"))
        .as_str()
        .to_string()
}

/// Hop 0 — the trigger fire. Trigger identity stays the stable schedule id;
/// the receipt id and timestamp are captured at this hop.
pub(super) fn trigger_receipt(
    trigger_id: &str,
    occurrence: &str,
    at_unix_ms: u128,
) -> CausalReceipt {
    CausalReceipt {
        id: causal_receipt_id("trigger", occurrence),
        sequence: 0,
        kind: CausalReceiptKind::Trigger {
            trigger_id: trigger_id.to_string(),
        },
        created_at_unix_ms: at_unix_ms.min(i64::MAX as u128) as i64,
    }
}

/// Next hop — a run admitted by the previous receipt.
pub(super) fn run_receipt(
    parent: &CausalReceipt,
    run_id: &str,
    occurrence: &str,
    at_unix_ms: u128,
) -> CausalReceipt {
    CausalReceipt {
        id: causal_receipt_id("run", occurrence),
        sequence: parent.sequence + 1,
        kind: CausalReceiptKind::Run {
            run_id: run_id.to_string(),
            trigger_receipt_id: parent.id.clone(),
        },
        created_at_unix_ms: at_unix_ms.min(i64::MAX as u128) as i64,
    }
}

/// Next hop — a child task executed by the previous receipt (the agent
/// session itself, or a post-run verifier session).
pub(super) fn child_task_receipt(
    parent: &CausalReceipt,
    task_id: &str,
    occurrence: &str,
    at_unix_ms: u128,
) -> CausalReceipt {
    CausalReceipt {
        id: causal_receipt_id("child", occurrence),
        sequence: parent.sequence + 1,
        kind: CausalReceiptKind::ChildTask {
            task_id: task_id.to_string(),
            run_receipt_id: parent.id.clone(),
        },
        created_at_unix_ms: at_unix_ms.min(i64::MAX as u128) as i64,
    }
}

/// Final hop — the gated terminal outcome (run result or verifier verdict).
pub(super) fn result_receipt(
    parent: &CausalReceipt,
    result_id: &str,
    occurrence: &str,
    at_unix_ms: u128,
) -> CausalReceipt {
    CausalReceipt {
        id: causal_receipt_id("result", occurrence),
        sequence: parent.sequence + 1,
        kind: CausalReceiptKind::Result {
            result_id: result_id.to_string(),
            task_receipt_id: parent.id.clone(),
        },
        created_at_unix_ms: at_unix_ms.min(i64::MAX as u128) as i64,
    }
}

pub(super) fn replay_causal_receipts(
    root: &Path,
    schedule_id: &str,
) -> Result<Vec<Vec<CausalReceipt>>, String> {
    let state = load_run_state(root)?;
    let mut chains = Vec::new();
    for event in state
        .history
        .iter()
        .filter(|e| e.schedule_id == schedule_id)
    {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&event.message) else {
            continue;
        };
        let Some(raw) = value.get("causalReceipts") else {
            continue;
        };
        let chain: Vec<CausalReceipt> = serde_json::from_value(raw.clone())
            .map_err(|e| format!("invalid causal receipt chain: {e}"))?;
        CausalReceipt::validate_chain(&chain)?;
        chains.push(chain);
    }
    Ok(chains)
}

/// Record, once, that a schedule record could not be interpreted (R6). The event stays in the run
/// list with the reason; the same reason is not written again while it is the latest event.
fn record_bad_schedule(
    run_state: &mut ScheduleRunState,
    entry: &ScheduleEntry,
    epoch_minute: i64,
    reason: &str,
) {
    let message = format!("schedule record cannot be run: {reason}");
    let already_recorded = run_state
        .history
        .iter()
        .rev()
        .find(|event| event.schedule_id == entry.id)
        .is_some_and(|event| event.status == "failed" && event.message == message);
    tracing::warn!(schedule_id = %entry.id, %reason, "skipping an unreadable schedule record");
    if already_recorded {
        return;
    }
    run_state.history.push(schedule_run_event(
        entry,
        epoch_minute,
        "failed",
        &format!("schedule-{}", sanitize_id(&entry.id)),
        &message,
    ));
}

/// R7: a run left `claimed`, `submitted` or `queued` by a daemon that died is closed as `failed`
/// with the reason `daemon_restarted`, so a stale event never blocks a later occurrence under any
/// overlap policy. Returns how many runs were closed. Call once per workspace when this daemon
/// first sees it. With `host_options::set_resumable_interrupted_runs`, a `submitted` run is closed
/// as `interrupted` instead: it frees the next occurrence the same way, but is not retried by
/// itself. A `claimed` or `queued` run never started, so it stays `failed`.
pub(crate) fn reconcile_orphaned_runs(root: &Path) -> Result<usize, String> {
    close_orphaned_runs(root, crate::host_options::resumable_interrupted_runs())
}

fn close_orphaned_runs(root: &Path, resumable: bool) -> Result<usize, String> {
    let mut run_state = load_run_state(root)?;
    let mut latest: HashMap<String, usize> = HashMap::new();
    for (index, event) in run_state.history.iter().enumerate() {
        latest.insert(event.schedule_id.clone(), index);
    }
    let mut orphans: Vec<usize> = latest
        .into_values()
        .filter(|index| {
            matches!(
                run_state.history[*index].status.as_str(),
                "claimed" | "submitted" | "queued"
            )
        })
        .collect();
    orphans.sort_unstable();
    for index in &orphans {
        let mut closed = run_state.history[*index].clone();
        tracing::warn!(
            schedule_id = %closed.schedule_id,
            minute = closed.epoch_minute,
            was = %closed.status,
            "closing a run left open by a daemon that stopped"
        );
        closed.status = if resumable && closed.status == "submitted" {
            "interrupted"
        } else {
            "failed"
        }
        .to_string();
        closed.message = "daemon_restarted".to_string();
        closed.finished_at = Some(crate::api::now_iso());
        run_state.history.push(closed);
    }
    if !orphans.is_empty() {
        save_run_state(root, &run_state)?;
    }
    Ok(orphans.len())
}

/// R8: whether the newest run of `schedule_id` failed and may be retried now. The chain is the
/// original claim plus its retries; failures in it are counted, and the retry is allowed while
/// that count is at most `retry_limit` (so `retryLimit` 2 gives three attempts in all) and the
/// failure is from an earlier minute than `epoch_minute`.
fn pending_retry(
    run_state: &ScheduleRunState,
    schedule_id: &str,
    retry_limit: u32,
    epoch_minute: i64,
) -> bool {
    let mut failures = 0u32;
    let mut newest_minute = None;
    for event in run_state
        .history
        .iter()
        .rev()
        .filter(|event| event.schedule_id == schedule_id)
    {
        if newest_minute.is_none() {
            if event.status != "failed" {
                return false;
            }
            newest_minute = Some(event.epoch_minute);
        }
        match event.status.as_str() {
            "failed" => failures += 1,
            "submitted" | "queued" => {}
            // The original claim ends the chain; a retry claim belongs to it.
            "claimed" if event.message.contains("claimed bounded retry") => {}
            _ => break,
        }
    }
    failures > 0
        && failures <= retry_limit
        && newest_minute.is_some_and(|minute| epoch_minute > minute)
}

/// When this process's schedule runner started, in Unix milliseconds: a one-shot due
/// before it was missed while no daemon ran.
static RUNNER_STARTED_MS: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

pub(crate) fn mark_runner_started(now_unix_ms: i64) {
    let _ = RUNNER_STARTED_MS.set(now_unix_ms);
}

pub fn claim_due_schedules(root: &Path, epoch_minute: i64) -> Result<Vec<ScheduleEntry>, String> {
    let schedules = load_schedules(root)?;
    let mut run_state = load_run_state(root)?;
    let mut due = Vec::new();
    let mut changed = false;
    for entry in schedules.values() {
        // R6 / D16: a bad record never stops the other schedules. It is recorded in the run list
        // once, with its reason, and the scan moves on.
        let metadata = match load_runtime_metadata(root, entry) {
            Ok(metadata) => metadata,
            Err(reason) => {
                record_bad_schedule(&mut run_state, entry, epoch_minute, &reason);
                changed = true;
                continue;
            }
        };
        if entry.paused
            || metadata.lifecycle.paused
            || metadata.profile.as_ref().is_some_and(|p| !p.enabled)
        {
            continue;
        }
        let trigger = metadata.trigger.clone().unwrap_or(ScheduleSpec::Cron {
            expression: entry.cron_expr.clone(),
            time_zone: entry.time_zone.clone(),
        });
        let now_ms = epoch_minute.saturating_mul(60_000);
        let is_once = matches!(&trigger, ScheduleSpec::Once { .. });
        let retry_limit = metadata.lifecycle.retry_limit;
        let failed_total = run_state
            .history
            .iter()
            .filter(|event| event.schedule_id == entry.id && event.status == "failed")
            .count() as u32;
        // An interrupted run waits for the user: nothing here runs it again, neither a once-schedule
        // (whatever failed before it) nor the minute it was claimed in.
        if run_state.history.iter().any(|event| {
            event.schedule_id == entry.id
                && event.status == "interrupted"
                && (is_once || event.epoch_minute == epoch_minute)
        }) {
            continue;
        }
        let mut due_now = match trigger.clone() {
            ScheduleSpec::Once { at_unix_ms } => at_unix_ms.div_euclid(60_000) <= epoch_minute,
            ScheduleSpec::Cron {
                expression,
                time_zone,
            } => match cron_matches_in_time_zone(&expression, epoch_minute, &time_zone) {
                Ok(due) => due,
                Err(reason) => {
                    record_bad_schedule(&mut run_state, entry, epoch_minute, &reason);
                    changed = true;
                    continue;
                }
            },
            ScheduleSpec::Interval {
                every_seconds,
                start_unix_ms,
            } => {
                let step = (every_seconds as i64).saturating_mul(1_000);
                // An interval with no stored start is invalid (R51); it is never due, rather
                // than fired every minute from a start of "now" on each tick (D3).
                match start_unix_ms {
                    Some(start) => {
                        step >= 60_000 && now_ms >= start && (now_ms - start) % step < 60_000
                    }
                    None => false,
                }
            }
            ScheduleSpec::Monitor { .. } => false,
        };
        // R8: a cron or interval run that failed is retried at the next ticks, at most
        // `retryLimit` times, even when the expression does not match again.
        let retry_due = !due_now
            && !is_once
            && retry_limit > 0
            && pending_retry(&run_state, &entry.id, retry_limit, epoch_minute);
        if retry_due {
            due_now = true;
        }
        // Once triggers are consumed permanently after their first claim;
        // later daemon ticks must not replay them.
        if is_once
            && !(failed_total > 0 && failed_total <= retry_limit)
            && run_state.history.iter().any(|event| {
                event.schedule_id == entry.id
                    && matches!(
                        event.status.as_str(),
                        "claimed" | "submitted" | "completed" | "failed"
                    )
            })
        {
            due_now = false;
        }
        // R8: a one-shot whose time passed while no daemon ran is a missed occurrence. Under
        // `skip` it is recorded as skipped once and never run; a retry of a run that did start
        // is not a missed occurrence.
        if let ScheduleSpec::Once { at_unix_ms } = &trigger {
            let missed = epoch_minute - at_unix_ms.div_euclid(60_000) > 1
                || RUNNER_STARTED_MS
                    .get()
                    .is_some_and(|started| *at_unix_ms < *started);
            let started = run_state
                .history
                .iter()
                .any(|event| event.schedule_id == entry.id && event.status != "skipped");
            if due_now && missed && !started && metadata.lifecycle.misfire.trim() == "skip" {
                due_now = false;
                let already_skipped = run_state
                    .history
                    .iter()
                    .any(|event| event.schedule_id == entry.id && event.status == "skipped");
                if !already_skipped {
                    run_state.history.push(schedule_run_event(
                        entry,
                        epoch_minute,
                        "skipped",
                        &format!("schedule-{}", sanitize_id(&entry.id)),
                        "missed one-shot occurrence skipped by its misfire policy",
                    ));
                    changed = true;
                }
            }
        }
        let mut misfire_recovered = false;
        if !due_now && metadata.lifecycle.misfire.trim() != "skip" {
            let watermark = run_state.last_claimed_minute.get(&entry.id).copied();
            let missed = match trigger {
                ScheduleSpec::Interval {
                    every_seconds,
                    start_unix_ms,
                } => {
                    let step = (every_seconds as i64).saturating_mul(1_000);
                    // No stored start: not a valid interval (R51), nothing to recover.
                    let Some(start) = start_unix_ms else {
                        continue;
                    };
                    if step <= 0 {
                        false
                    } else {
                        let candidate = start + ((now_ms - start) / step).saturating_mul(step);
                        now_ms > start
                            && (now_ms - start) / step > 0
                            && watermark.is_none_or(|seen| seen < candidate.div_euclid(60_000))
                    }
                }
                ScheduleSpec::Cron {
                    expression,
                    time_zone,
                } => (1..=60)
                    .find_map(|minutes| {
                        let candidate = epoch_minute - minutes;
                        cron_matches_in_time_zone(&expression, candidate, &time_zone)
                            .unwrap_or(false)
                            .then_some(candidate)
                    })
                    .is_some_and(|candidate| watermark.is_none_or(|seen| seen < candidate)),
                ScheduleSpec::Once { .. } | ScheduleSpec::Monitor { .. } => false,
            };
            if missed {
                // Both coalesce & catch-up are bounded to one recovered claim
                // per daemon tick; catch-up never floods missed occurrences.
                due_now = true;
                misfire_recovered = true;
            }
        }
        if !due_now {
            continue;
        }
        let last = run_state.last_claimed_minute.get(&entry.id).copied();
        let latest = run_state
            .history
            .iter()
            .filter(|event| event.schedule_id == entry.id)
            .rev()
            .find(|_| true);
        let idempotency_seen = metadata
            .lifecycle
            .idempotency_key
            .as_deref()
            .is_some_and(|key| {
                run_state.history.iter().any(|event| {
                    event.schedule_id == entry.id
                        && event.epoch_minute == epoch_minute
                        && serde_json::from_str::<serde_json::Value>(&event.message)
                            .ok()
                            .and_then(|value| {
                                value
                                    .get("idempotencyKey")
                                    .and_then(serde_json::Value::as_str)
                                    .map(|seen| seen == key)
                            })
                            .unwrap_or(false)
                })
            });
        if idempotency_seen {
            continue;
        }
        let failed_attempts = run_state
            .history
            .iter()
            .filter(|event| {
                event.schedule_id == entry.id
                    && event.epoch_minute == epoch_minute
                    && event.status == "failed"
            })
            .count() as u32;
        let retrying = if retry_due {
            true
        } else if is_once {
            failed_total > 0 && failed_total <= retry_limit
        } else {
            failed_attempts > 0 && failed_attempts <= retry_limit
        };
        if last == Some(epoch_minute) && !retrying {
            continue;
        }
        let overlap = metadata.lifecycle.overlap.trim().to_ascii_lowercase();
        // A submitted/claimed run remains active across minute boundaries
        // until its terminal event is persisted.
        let active =
            latest.is_some_and(|event| matches!(event.status.as_str(), "submitted" | "queued"));
        let active_count = run_state
            .history
            .iter()
            .filter(|event| event.schedule_id == entry.id)
            .fold(HashMap::<String, String>::new(), |mut active, event| {
                active.insert(event.session_id.clone(), event.status.clone());
                active
            })
            .values()
            .filter(|status| matches!(status.as_str(), "submitted" | "queued"))
            .count() as u32;
        if active && overlap == "skip" {
            run_state
                .last_claimed_minute
                .insert(entry.id.clone(), epoch_minute);
            run_state.history.push(schedule_run_event(
                entry,
                epoch_minute,
                "skipped",
                &format!("schedule-{}", sanitize_id(&entry.id)),
                "overlap policy skipped occurrence",
            ));
            changed = true;
            continue;
        }
        if overlap == "bounded-parallel"
            && active_count
                >= metadata
                    .profile
                    .as_ref()
                    .map(|profile| profile.concurrency_cap)
                    .unwrap_or(1)
        {
            run_state
                .last_claimed_minute
                .insert(entry.id.clone(), epoch_minute);
            run_state.history.push(schedule_run_event(
                entry,
                epoch_minute,
                "skipped",
                &format!("schedule-{}", sanitize_id(&entry.id)),
                "bounded-parallel cap reached",
            ));
            changed = true;
            continue;
        }
        run_state
            .last_claimed_minute
            .insert(entry.id.clone(), epoch_minute);
        let status = if active && overlap == "queue-one" {
            "queued"
        } else {
            "claimed"
        };
        run_state.history.push(schedule_run_event(
            entry,
            epoch_minute,
            status,
            &format!("schedule-{}", sanitize_id(&entry.id)),
            &serde_json::json!({
                "message": if retrying { "claimed bounded retry" } else if misfire_recovered { "claimed bounded misfire recovery" } else { "claimed for execution" },
                "idempotencyKey": metadata.lifecycle.idempotency_key,
            }).to_string(),
        ));
        changed = true;
        if status == "claimed" {
            due.push(entry.clone());
        }
    }
    if changed {
        save_run_state(root, &run_state)?;
    }
    due.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(due)
}

#[cfg(test)]
mod orphaned_run_tests {
    use super::*;

    #[test]
    fn a_resumable_host_stores_a_submitted_orphan_as_interrupted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let event = |id: &str, status: &str| {
            serde_json::json!({
                "scheduleId": id, "epochMinute": 1, "status": status,
                "sessionId": format!("schedule-{id}"), "message": "",
            })
        };
        let state: ScheduleRunState = serde_json::from_value(serde_json::json!({
            "history": [event("ran", "submitted"), event("waiting", "claimed")],
        }))
        .expect("run state");
        save_run_state(dir.path(), &state).expect("save");

        assert_eq!(close_orphaned_runs(dir.path(), true), Ok(2));

        let closed = load_run_state(dir.path()).expect("load");
        let latest = |id: &str| {
            closed
                .history
                .iter()
                .rev()
                .find(|event| event.schedule_id == id)
                .map(|event| event.status.as_str())
        };
        assert_eq!(latest("ran"), Some("interrupted"));
        assert_eq!(latest("waiting"), Some("failed"));
    }
    #[test]
    fn an_interrupted_once_schedule_is_not_claimed_again_after_an_earlier_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let schedules = schedules_path(dir.path());
        std::fs::create_dir_all(schedules.parent().expect("state dir")).expect("state dir");
        std::fs::write(
            &schedules,
            serde_json::json!({"once": {
                "id": "once", "cron_expr": "* * * * *", "prompt": "p",
                "trigger": {"kind": "once", "at_unix_ms": 60_000},
                "lifecycle": {"paused": false, "overlap": "skip", "misfire": "skip", "retryLimit": 2},
            }})
            .to_string(),
        )
        .expect("schedules");
        let event = |minute: i64, status: &str| {
            serde_json::json!({
                "scheduleId": "once", "epochMinute": minute, "status": status,
                "sessionId": "schedule-once", "message": "",
            })
        };
        let state: ScheduleRunState = serde_json::from_value(serde_json::json!({
            "history": [event(1, "failed"), event(2, "interrupted")],
        }))
        .expect("run state");
        save_run_state(dir.path(), &state).expect("save");

        assert!(claim_due_schedules(dir.path(), 3)
            .expect("claim")
            .is_empty());
    }
}

#[cfg(test)]
mod causal_receipt_tests {
    use super::*;

    #[test]
    fn causal_receipts_build_a_valid_hop_distinct_chain() {
        let trigger = trigger_receipt("sched-1", "sched-1-occ-1", 1_000);
        let run = run_receipt(&trigger, "schedule-sched-1-abc", "sched-1-occ-1", 1_050);
        let child = child_task_receipt(&run, "schedule-sched-1-abc", "sched-1-occ-1", 1_100);
        let result = result_receipt(
            &child,
            "outcome:completed:schedule-sched-1-abc",
            "sched-1-occ-1",
            9_000,
        );
        let chain = vec![trigger, run, child, result];
        CausalReceipt::validate_chain(&chain).expect("chain validates");
        // Each hop carries its own captured timestamp — the honesty defect of
        // identical fire-time stamps is gone.
        let stamps: Vec<i64> = chain.iter().map(|r| r.created_at_unix_ms).collect();
        assert_eq!(stamps, vec![1_000, 1_050, 1_100, 9_000]);
        // Ids are prefix-bound, unique per receipt, and sequences are dense.
        for (index, receipt) in chain.iter().enumerate() {
            assert!(receipt.id.starts_with("wf_ev_"), "{}", receipt.id);
            assert_eq!(receipt.sequence, index as u32);
        }
        let ids: std::collections::HashSet<&str> = chain.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids.len(), chain.len());
    }

    #[test]
    fn verifier_child_hop_extends_the_chain_validly() {
        let trigger = trigger_receipt("sched-1", "sched-1-occ-2", 1);
        let run = run_receipt(&trigger, "run-1", "sched-1-occ-2", 2);
        let agent = child_task_receipt(&run, "run-1", "sched-1-occ-2", 3);
        let verifier = child_task_receipt(&agent, "run-1-verifier", "sched-1-occ-2", 4);
        let verdict = result_receipt(&verifier, "verdict:approved:run-1", "sched-1-occ-2", 5);
        let chain = vec![trigger, run, agent, verifier, verdict];
        CausalReceipt::validate_chain(&chain).expect("five-hop chain validates");
    }

    #[test]
    fn causal_message_with_isolation_omits_field_when_absent() {
        let trigger = trigger_receipt("s", "occ", 0);
        let with = causal_message_with_isolation(
            "m",
            std::slice::from_ref(&trigger),
            Some(&TaskIsolationV1::fresh("occ").unwrap()),
        );
        let value: serde_json::Value = serde_json::from_str(&with).unwrap();
        assert!(value.get("taskIsolation").is_some());
        assert_eq!(value["message"], "m");
        let without = causal_message_with_isolation("m", &[trigger], None);
        let value: serde_json::Value = serde_json::from_str(&without).unwrap();
        assert!(value.get("taskIsolation").is_none());
        assert_eq!(value["causalReceipts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn trigger_identity_is_stable_while_receipt_ids_vary_per_occurrence() {
        let a = trigger_receipt("sched-1", "occ-a", 1);
        let b = trigger_receipt("sched-1", "occ-b", 2);
        assert_eq!(a.id, "wf_ev_trigger:occ-a");
        assert_eq!(b.id, "wf_ev_trigger:occ-b");
        assert_ne!(a.id, b.id);
        assert!(matches!(
            a.kind,
            CausalReceiptKind::Trigger { ref trigger_id } if trigger_id == "sched-1"
        ));
    }
}

#[cfg(test)]
mod paused_claim_tests {
    use super::*;

    #[test]
    fn a_paused_schedule_is_not_claimed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let schedules = schedules_path(dir.path());
        std::fs::create_dir_all(schedules.parent().expect("state dir")).expect("state dir");
        std::fs::write(
            &schedules,
            serde_json::json!({"daily": {
                "id": "daily", "cron_expr": "* * * * *", "prompt": "p", "paused": true,
            }})
            .to_string(),
        )
        .expect("schedules");

        assert!(claim_due_schedules(dir.path(), 42)
            .expect("claim")
            .is_empty());
    }
}
