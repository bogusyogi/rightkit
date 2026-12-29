//! The schedule service: what a host does with schedule records between the owner's card and the runner's claim.
//!
//! Neutral logic over a [`Connection`] the host opens (where the file lives, who may call which method, what is logged and what a
//! claim fires all stay with the host):
//!
//! * **Nothing is scheduled until the owner confirms the card.** [`add`] stores an unconfirmed schedule and returns its next
//!   [`SHOWN`] run times and a digest of them; [`confirm`] confirms exactly what was shown (a digest that differs, or a first
//!   time already past, is refused `schedule_changed`). The runner is asked only for confirmed schedules ([`claim_confirmed`]).
//! * **Sync rows.** [`apply_synced_row`] lands a row that arrived through the owner's own encrypted sync; call it from nowhere else.
//!
//! Errors are [`ServiceError`]: bad input, a refusal with a stable code, or a storage failure the host logs and hides.

use std::fmt::Display;

use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::model::{ScheduleSpec, MIN_INTERVAL_SECONDS};
use crate::profile::MisfirePolicy;
use crate::rows::{
    delete_row, get_row, insert_new_row, misfire_of, misfire_word, upsert_row, upsert_row_if_newer,
    ScheduleRow,
};
use crate::runner::{claim_due, start_cursor, RunnerError, RunnerSchedule, TickOutcome};
use crate::time::next_due_epoch_minute_in_time_zone;
use crate::timezone::normalize_time_zone;

/// Most schedules a host holds.
pub const MAX_SCHEDULES: i64 = 50;
/// Longest label kept, in characters.
pub const LABEL_MAX_CHARS: usize = 80;
/// How far ahead a cron time is looked for (a week and a day: a weekly schedule and a clock change both fit).
pub const SEARCH_MINUTES: i64 = 8 * 24 * 60;
/// How many next run times the owner is shown.
pub const SHOWN: usize = 3;

/// Why a service call did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    /// The caller's parameters are wrong; the text says how.
    BadInput(String),
    /// Refused, with a stable code a caller can match.
    Refused { code: &'static str, message: String },
    /// The records could not be read or written; the host logs the text and shows a plain refusal.
    Storage(String),
}

pub type ServiceResult<T> = Result<T, ServiceError>;

/// `error` as a job error. A storage failure is told to `warn` and refused as `schedule_unavailable`,
/// without its detail.
#[cfg(feature = "jobs")]
pub fn job_error(
    error: ServiceError,
    warn: impl FnOnce(&str, Value),
) -> rightkit_job_queue::JobError {
    use rightkit_job_queue::JobError;
    match error {
        ServiceError::BadInput(message) => JobError::bad_input(message),
        ServiceError::Refused { code, message } => JobError::new(code, message),
        ServiceError::Storage(message) => {
            warn(
                "schedule.store_failed",
                serde_json::json!({ "message": message }),
            );
            JobError::new(
                "schedule_unavailable",
                "the schedules could not be read or written",
            )
        }
    }
}

fn refuse(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError::Refused {
        code,
        message: message.into(),
    }
}

fn bad(message: impl Into<String>) -> ServiceError {
    ServiceError::BadInput(message.into())
}

fn storage(error: impl Display) -> ServiceError {
    ServiceError::Storage(error.to_string())
}

/// A schedule id: 1 to 64 characters, ASCII letters and digits, `-` and `_`.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// The `id` parameter of a call, as a plain id.
pub fn id_param(params: &Value) -> ServiceResult<String> {
    match params.get("id").and_then(Value::as_str) {
        Some(id) if plain_id(id) => Ok(id.to_string()),
        Some(_) => Err(bad("param `id` is not a plain id")),
        None => Err(bad("missing param `id`")),
    }
}

/// The 16-character digest of what the owner was shown: the id, the spec text and the run times.
pub fn digest_of(id: &str, spec: &str, shown: &[i64]) -> String {
    let text = format!("schedule:{id}:{spec}:{shown:?}");
    let full = rightkit_fs::digest::sha256_bytes(text.as_bytes());
    full.chars().take(16).collect()
}

/// The next [`SHOWN`] run times (Unix seconds) after `now_ms`, or why they cannot be worked out.
pub fn next_runs(spec: &ScheduleSpec, now_ms: i64) -> Result<Vec<i64>, String> {
    let now = now_ms / 1000;
    match spec {
        ScheduleSpec::Cron {
            expression,
            time_zone,
        } => {
            let mut after = now.div_euclid(60);
            let mut found = Vec::new();
            for _ in 0..SHOWN {
                match next_due_epoch_minute_in_time_zone(
                    expression,
                    time_zone,
                    after,
                    SEARCH_MINUTES,
                )? {
                    Some(minute) => {
                        found.push(minute * 60);
                        after = minute;
                    }
                    None => break,
                }
            }
            Ok(found)
        }
        ScheduleSpec::Interval {
            every_seconds,
            start_unix_ms,
        } => {
            let every =
                i64::try_from(*every_seconds).map_err(|_| "interval too long".to_string())?;
            let start = start_unix_ms.map_or(now, |ms| ms / 1000);
            let first = if start > now {
                start
            } else {
                start + ((now - start) / every + 1) * every
            };
            Ok((0..SHOWN as i64).map(|k| first + k * every).collect())
        }
        ScheduleSpec::Once { at_unix_ms } => {
            let at = at_unix_ms / 1000;
            Ok(if at > now { vec![at] } else { Vec::new() })
        }
        ScheduleSpec::Monitor { .. } => Err("monitor schedules are not offered".to_string()),
    }
}

/// The spec a caller described: `daily {time: "HH:MM", zone}`, `interval {everySeconds}` or `once {atUnix}`.
pub fn spec_of(params: &Value) -> ServiceResult<ScheduleSpec> {
    match params.get("kind").and_then(Value::as_str) {
        Some("daily") => {
            let time = params.get("time").and_then(Value::as_str).unwrap_or("");
            let (hour, minute) = time
                .split_once(':')
                .and_then(|(h, m)| h.parse::<u8>().ok().zip(m.parse::<u8>().ok()))
                .filter(|(h, m)| *h < 24 && *m < 60)
                .ok_or_else(|| bad("`time` is HH:MM"))?;
            let zone = params.get("zone").and_then(Value::as_str).unwrap_or("UTC");
            let zone = normalize_time_zone(zone).map_err(|_| {
                refuse(
                    "unsupported_zone",
                    "that time zone is not one RightKit's tables know",
                )
            })?;
            Ok(ScheduleSpec::Cron {
                expression: format!("{minute} {hour} * * *"),
                time_zone: zone,
            })
        }
        Some("interval") => {
            let every = params
                .get("everySeconds")
                .and_then(Value::as_u64)
                .filter(|s| (MIN_INTERVAL_SECONDS..=30 * 86_400).contains(s))
                .ok_or_else(|| bad("`everySeconds` is 60 to 30 days"))?;
            Ok(ScheduleSpec::Interval {
                every_seconds: every,
                start_unix_ms: None,
            })
        }
        Some("once") => {
            let at = params
                .get("atUnix")
                .and_then(Value::as_i64)
                .ok_or_else(|| bad("`atUnix` is Unix seconds"))?;
            Ok(ScheduleSpec::Once {
                at_unix_ms: at.saturating_mul(1000),
            })
        }
        _ => Err(bad("`kind` is daily, interval or once")),
    }
}

/// One schedule as the JSON a surface shows.
pub fn row_value(
    id: &str,
    label: &str,
    spec: &str,
    misfire: &str,
    shown: &str,
    digest: &str,
    confirmed: Option<i64>,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "spec": serde_json::from_str::<Value>(spec).unwrap_or(Value::Null),
        "misfire": misfire,
        "nextRuns": serde_json::from_str::<Value>(shown).unwrap_or(Value::Null),
        "digest": digest,
        "confirmed": confirmed.is_some(),
        "confirmedAt": confirmed.map(|ms| ms / 1000),
    })
}

/// `{"schedules": [...]}`, oldest first.
pub fn list(conn: &Connection) -> ServiceResult<Value> {
    let mut statement = conn
        .prepare("SELECT id, label, spec, misfire, shown, digest, confirmed_ms FROM schedules ORDER BY created_ms")
        .map_err(storage)?;
    let rows = statement
        .query_map([], |row| {
            Ok(row_value(
                &row.get::<_, String>(0)?,
                &row.get::<_, String>(1)?,
                &row.get::<_, String>(2)?,
                &row.get::<_, String>(3)?,
                &row.get::<_, String>(4)?,
                &row.get::<_, String>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })
        .map_err(storage)?
        .collect::<Result<Vec<Value>, _>>()
        .map_err(storage)?;
    Ok(json!({ "schedules": rows }))
}

/// Adds an unconfirmed schedule. `open` is called only after the parameters are checked and the run times worked out, so a bad
/// request is refused before the host's storage is touched.
pub fn add(
    open: impl FnOnce() -> Result<Connection, String>,
    params: &Value,
    now_ms: i64,
) -> ServiceResult<Value> {
    let id = id_param(params)?;
    let label: String = params
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(LABEL_MAX_CHARS)
        .collect();
    let misfire = match params.get("misfire").and_then(Value::as_str) {
        None => MisfirePolicy::Skip,
        Some(word) => {
            misfire_of(word).ok_or_else(|| bad("`misfire` is skip, coalesce or catch_up"))?
        }
    };
    let mut spec = spec_of(params)?;
    // An interval counts from when it is added, and cannot be stored without that start.
    if let ScheduleSpec::Interval { start_unix_ms, .. } = &mut spec {
        *start_unix_ms = Some(now_ms);
    }
    let shown = next_runs(&spec, now_ms).map_err(|why| refuse("unsupported_zone", why))?;
    if shown.is_empty() {
        return Err(refuse(
            "never_runs",
            "that schedule has no run time ahead of it",
        ));
    }
    let spec_text = serde_json::to_string(&spec).map_err(storage)?;
    let digest = digest_of(&id, &spec_text, &shown);
    let shown_text = serde_json::to_string(&shown).map_err(storage)?;
    let mut conn = open().map_err(storage)?;
    let tx = rightkit_db::write_txn(&mut conn).map_err(storage)?;
    let count: i64 = tx
        .query_row("SELECT COUNT(*) FROM schedules", [], |row| row.get(0))
        .map_err(storage)?;
    if count >= MAX_SCHEDULES {
        return Err(refuse(
            "too_many_schedules",
            "remove a schedule before adding another",
        ));
    }
    // A new schedule is never confirmed here, and a schedule that exists is not replaced: remove it first.
    let inserted = insert_new_row(
        &tx,
        &ScheduleRow {
            id: id.clone(),
            label: label.clone(),
            spec: spec.clone(),
            misfire,
            shown: shown.clone(),
            digest: digest.clone(),
            created_ms: now_ms,
            confirmed_ms: None,
            updated_ms: now_ms,
        },
    )
    .map_err(storage)?;
    if !inserted {
        return Err(refuse(
            "exists",
            "a schedule with that id exists; remove it first",
        ));
    }
    tx.commit().map_err(storage)?;
    Ok(row_value(
        &id,
        &label,
        &spec_text,
        misfire_word(misfire),
        &shown_text,
        &digest,
        None,
    ))
}

/// Confirms the schedule `params.id` when `params.digest` is what was shown. Returns the reply and whether this call made the
/// confirmation (false when it was already confirmed).
pub fn confirm(conn: &Connection, params: &Value, now_ms: i64) -> ServiceResult<(Value, bool)> {
    let id = id_param(params)?;
    let given = params.get("digest").and_then(Value::as_str).unwrap_or("");
    let found: Option<(String, String, String, Option<i64>)> = conn
        .query_row(
            "SELECT spec, shown, digest, confirmed_ms FROM schedules WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((spec_text, shown_text, digest, confirmed)) = found else {
        return Err(refuse("not_found", "no schedule has that id"));
    };
    if confirmed.is_some() {
        return Ok((
            json!({ "id": id, "confirmed": true, "changed": false }),
            false,
        ));
    }
    let shown: Vec<i64> = serde_json::from_str(&shown_text).map_err(storage)?;
    let as_shown = given == digest && digest_of(&id, &spec_text, &shown) == digest;
    let first_ahead = shown.first().copied().filter(|t| *t > now_ms / 1000);
    let Some(first) = first_ahead.filter(|_| as_shown) else {
        return Err(refuse(
            "schedule_changed",
            "what you were shown is not what would run now; add the schedule again and look at its dates",
        ));
    };
    if let Some(mut row) = get_row(conn, &id).map_err(storage)? {
        row.confirmed_ms = Some(now_ms);
        row.updated_ms = now_ms;
        // The runner starts here, not at its first tick, so a run due before that tick is not lost.
        // Never past `now`: after a clock change a run can come before the first time shown.
        let through = now_ms.div_euclid(60_000).min(first.div_euclid(60) - 1);
        let tx = rightkit_db::write_txn_unchecked(conn).map_err(storage)?;
        upsert_row(&tx, &row).map_err(storage)?;
        start_cursor(&tx, &id, through).map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    Ok((
        json!({ "id": id, "confirmed": true, "changed": true }),
        true,
    ))
}

/// Removes the schedule `params.id` with the runner's cursor and claims for it.
pub fn remove(conn: &Connection, params: &Value) -> ServiceResult<Value> {
    let id = id_param(params)?;
    let removed = delete_row(conn, &id).map_err(storage)?;
    Ok(json!({ "id": id, "removed": removed }))
}

/// What [`apply_synced_row`] did with a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncedRow {
    /// The schedule is held, in this version or a newer one.
    Held,
    /// There is no room for another schedule. Offer the row again later.
    Full,
    /// This version refuses the row, now and later.
    Refused,
}

/// Lands one row that arrived through the owner's own encrypted sync, when it is newer than the one held. An `Err` is a database
/// that could not be read or written. Reach this from the sync engine only: a row carries the owner's confirmation.
pub fn apply_synced_row(conn: &Connection, row: &ScheduleRow) -> Result<SyncedRow, String> {
    let tx = rightkit_db::write_txn_unchecked(conn).map_err(|e| e.to_string())?;
    match get_row(&tx, &row.id).map_err(|e| e.to_string())? {
        Some(local) if local.updated_ms >= row.updated_ms => return Ok(SyncedRow::Held),
        Some(_) => {}
        None => {
            let held: i64 = tx
                .query_row("SELECT COUNT(*) FROM schedules", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if held >= MAX_SCHEDULES {
                return Ok(SyncedRow::Full);
            }
        }
    }
    match upsert_row_if_newer(&tx, row) {
        Ok(_) => {
            tx.commit().map_err(|e| e.to_string())?;
            Ok(SyncedRow::Held)
        }
        Err(RunnerError::Spec(_)) => Ok(SyncedRow::Refused),
        Err(error) => Err(error.to_string()),
    }
}

/// Asks the runner for the due minutes of every confirmed schedule. `None` when the confirmed list cannot be read (nothing is
/// claimed this tick). A stored schedule whose spec or misfire policy is unreadable is left out.
pub fn claim_confirmed(conn: &mut Connection, now_ms: i64) -> Option<TickOutcome> {
    let rows: Vec<(String, String, String)> = {
        let Ok(mut statement) =
            conn.prepare("SELECT id, spec, misfire FROM schedules WHERE confirmed_ms IS NOT NULL")
        else {
            return None;
        };
        let Ok(mapped) = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        else {
            return None;
        };
        let collected: Vec<(String, String, String)> = mapped.flatten().collect();
        collected
    };
    let schedules: Vec<RunnerSchedule> = rows
        .iter()
        .filter_map(|(id, spec, misfire)| {
            Some(RunnerSchedule {
                id: id.clone(),
                spec: serde_json::from_str(spec).ok()?,
                misfire: misfire_of(misfire)?,
                confirmed: true,
            })
        })
        .collect();
    Some(claim_due(conn, &schedules, now_ms))
}

/// Opens the schedule database `file` in the folder `dir`, with the schedule and claim tables.
/// `dir` and its parent are made private first.
pub fn open_database(dir: &std::path::Path, file: &str) -> Result<Connection, String> {
    if let Some(parent) = dir.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| e.to_string())?;
    }
    rightkit_fs::ensure_private_dir(dir).map_err(|e| e.to_string())?;
    let conn = Connection::open(dir.join(file)).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    crate::rows::init_rows_table(&conn).map_err(|e| e.to_string())?;
    crate::runner::init_claim_tables(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// What one [`tick`] reports to the host.
pub enum Tick<'a> {
    StoreFailed(&'a str),
    ClaimFailed { id: &'a str, message: String },
    Claimed(&'a crate::runner::Claim),
}

/// One tick: when the host's switch is on, open the store, claim the due minutes of the confirmed
/// schedules, report each failure and then hand each claim over.
pub fn tick(
    enabled: bool,
    open: impl FnOnce() -> Result<Connection, String>,
    mut on: impl FnMut(Tick<'_>),
) {
    if !enabled {
        return;
    }
    let mut conn = match open() {
        Ok(conn) => conn,
        Err(error) => {
            on(Tick::StoreFailed(&error));
            return;
        }
    };
    let Some(outcome) = claim_confirmed(&mut conn, rightkit_time::unix_millis_now()) else {
        return;
    };
    for (id, error) in &outcome.errors {
        on(Tick::ClaimFailed {
            id,
            message: error.to_string(),
        });
    }
    for claim in &outcome.claims {
        on(Tick::Claimed(claim));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(dir: &std::path::Path) -> Result<Connection, String> {
        let conn = Connection::open(dir.join("schedules.db")).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        crate::rows::init_rows_table(&conn).map_err(|e| e.to_string())?;
        crate::runner::init_claim_tables(&conn).map_err(|e| e.to_string())?;
        Ok(conn)
    }

    /// Adds `params` at `added_ms`, confirms what was shown, and returns the database and the reply.
    fn confirmed(dir: &std::path::Path, params: Value, added_ms: i64) -> (Connection, Value) {
        let added = add(|| database(dir), &params, added_ms).expect("add");
        let conn = database(dir).expect("database");
        let digest = json!({ "id": params["id"], "digest": added["digest"] });
        confirm(&conn, &digest, added_ms + 500).expect("confirm");
        (conn, added)
    }

    fn claimed(conn: &mut Connection, now_ms: i64) -> Vec<i64> {
        let outcome = claim_confirmed(conn, now_ms).expect("tick");
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        outcome.claims.iter().map(|claim| claim.minute).collect()
    }

    #[test]
    fn an_interval_can_be_added_and_runs_one_interval_later() {
        let dir = tempfile::tempdir().expect("tempdir");
        let params = json!({ "id": "s", "kind": "interval", "everySeconds": 3600 });
        let (mut conn, added) = confirmed(dir.path(), params, 1_800_000_040_000);
        assert_eq!(added["nextRuns"][0], 1_800_003_640_i64);
        assert_eq!(claimed(&mut conn, 1_800_003_640_000), [1_800_003_640 / 60]);
    }

    #[test]
    fn a_run_due_before_the_first_tick_after_confirmation_is_claimed() {
        // Due later in the minute it was confirmed in, and due in the next minute.
        for at in [1_800_000_050_i64, 1_800_000_060] {
            let dir = tempfile::tempdir().expect("tempdir");
            let params = json!({ "id": "s", "kind": "once", "atUnix": at });
            let (mut conn, _) = confirmed(dir.path(), params, 1_800_000_040_000);
            assert_eq!(claimed(&mut conn, 1_800_000_065_000), [at / 60], "{at}");
        }
    }

    #[test]
    fn a_time_skipped_by_the_clock_on_the_day_of_confirmation_still_runs() {
        // 2027-03-14: New York goes from 02:00 to 03:00 at 07:00 UTC, so 02:30 runs then.
        // Preview and runner agree on that 07:00 UTC transition-day run.
        let dir = tempfile::tempdir().expect("tempdir");
        let params =
            json!({ "id": "s", "kind": "daily", "time": "02:30", "zone": "America/New_York" });
        let (mut conn, added) = confirmed(dir.path(), params, 1_805_000_410_000);
        assert_eq!(added["nextRuns"][0], 1_805_007_600_i64);
        assert_eq!(claimed(&mut conn, 1_805_007_630_000), [1_805_007_600 / 60]);
    }

    #[test]
    fn fall_back_preview_and_runner_agree_across_repeated_hour() {
        // 2027-11-07 America/New_York: 01:30 EDT is 05:30 UTC (1_825_565_400); repeated 01:30 EST
        // is 06:30 UTC (1_825_569_000); next day's 01:30 EST is 1_825_655_400.
        // Confirming between the two repeated occurrences at 05:45 UTC (1_825_566_300):
        let dir_between = tempfile::tempdir().expect("tempdir");
        let params =
            json!({ "id": "s", "kind": "daily", "time": "01:30", "zone": "America/New_York" });
        let (mut conn_between, added_between) =
            confirmed(dir_between.path(), params.clone(), 1_825_566_300_000);
        assert_eq!(added_between["nextRuns"][0], 1_825_655_400_i64);
        assert!(claimed(&mut conn_between, 1_825_569_030_000).is_empty());
        assert_eq!(
            claimed(&mut conn_between, 1_825_655_430_000),
            [1_825_655_400 / 60]
        );

        // Confirming before the first occurrence at 05:00 UTC (1_825_563_600):
        let dir_before = tempfile::tempdir().expect("tempdir");
        let (mut conn_before, added_before) =
            confirmed(dir_before.path(), params, 1_825_563_600_000);
        assert_eq!(added_before["nextRuns"][0], 1_825_565_400_i64);
        assert_eq!(added_before["nextRuns"][1], 1_825_655_400_i64);
        assert_eq!(
            claimed(&mut conn_before, 1_825_565_410_000),
            [1_825_565_400 / 60]
        );
        assert!(claimed(&mut conn_before, 1_825_569_010_000).is_empty());
    }

    #[test]
    fn second_specific_once_and_interval_do_not_fire_early() {
        // 10:00:00 base (minute boundary: 1_800_000_000 % 60 == 0).
        // One-off for 10:00:50 confirmed at 10:00:10 must not fire at 10:00:11 or 10:00:49.999,
        // and must fire once at 10:00:50.
        let dir_once = tempfile::tempdir().expect("tempdir");
        let once_params = json!({ "id": "once-50", "kind": "once", "atUnix": 1_800_000_050_i64 });
        let (mut conn_once, _) = confirmed(dir_once.path(), once_params, 1_800_000_010_000);
        assert!(claimed(&mut conn_once, 1_800_000_011_000).is_empty());
        assert!(claimed(&mut conn_once, 1_800_000_049_999).is_empty());
        assert_eq!(
            claimed(&mut conn_once, 1_800_000_050_000),
            [1_800_000_050 / 60]
        );
        assert!(claimed(&mut conn_once, 1_800_000_055_000).is_empty());

        // Interval every 60s added at 10:00:40 -> due at 10:01:40, must not fire at 10:01:10.
        let dir_interval = tempfile::tempdir().expect("tempdir");
        let interval_params = json!({ "id": "every-60", "kind": "interval", "everySeconds": 60 });
        let (mut conn_interval, _) =
            confirmed(dir_interval.path(), interval_params, 1_800_000_040_000);
        assert!(claimed(&mut conn_interval, 1_800_000_070_000).is_empty());
        assert_eq!(
            claimed(&mut conn_interval, 1_800_000_100_000),
            [1_800_000_100 / 60]
        );
    }

    #[test]
    fn concurrent_adds_and_stale_sync_updates_are_serialized() {
        use std::sync::{Arc, Barrier};

        // 1. Two independent connections racing `add` on the same ID.
        let dir_same = tempfile::tempdir().expect("tempdir");
        // Initialize tables up front so both threads open an initialized database.
        drop(database(dir_same.path()).expect("init"));
        let barrier = Arc::new(Barrier::new(2));
        let path_a = dir_same.path().to_path_buf();
        let path_b = dir_same.path().to_path_buf();
        let b1 = Arc::clone(&barrier);
        let b2 = Arc::clone(&barrier);
        let t1 = std::thread::spawn(move || {
            let p = json!({ "id": "shared", "label": "first", "kind": "once", "atUnix": 1_800_000_100_i64 });
            let c = database(&path_a).expect("open a");
            b1.wait();
            add(|| Ok(c), &p, 1_800_000_000_000)
        });
        let t2 = std::thread::spawn(move || {
            let p = json!({ "id": "shared", "label": "second", "kind": "once", "atUnix": 1_800_000_200_i64 });
            let c = database(&path_b).expect("open b");
            b2.wait();
            add(|| Ok(c), &p, 1_800_000_000_000)
        });
        let r1 = t1.join().expect("thread 1");
        let r2 = t2.join().expect("thread 2");
        let (winner_label, loser_err) = match (r1, r2) {
            (Ok(ok), Err(err)) => (ok["label"].as_str().unwrap().to_string(), err),
            (Err(err), Ok(ok)) => (ok["label"].as_str().unwrap().to_string(), err),
            other => panic!("expected exactly one winner and one exists refusal, got {other:?}"),
        };
        assert!(matches!(
            loser_err,
            ServiceError::Refused { code: "exists", .. }
        ));
        let conn = database(dir_same.path()).expect("reopen");
        assert_eq!(
            get_row(&conn, "shared").expect("get").expect("row").label,
            winner_label
        );

        // 2. Two independent connections racing `add` for the last available slot.
        let dir_cap = tempfile::tempdir().expect("tempdir");
        drop(database(dir_cap.path()).expect("init"));
        for i in 0..(MAX_SCHEDULES - 1) {
            let p = json!({
                "id": format!("slot-{i:02}"),
                "kind": "once",
                "atUnix": 1_800_000_100_i64 + i
            });
            add(|| database(dir_cap.path()), &p, 1_800_000_000_000).expect("seed");
        }
        let barrier = Arc::new(Barrier::new(2));
        let path_a = dir_cap.path().to_path_buf();
        let path_b = dir_cap.path().to_path_buf();
        let b1 = Arc::clone(&barrier);
        let b2 = Arc::clone(&barrier);
        let t1 = std::thread::spawn(move || {
            let p = json!({ "id": "last-a", "kind": "once", "atUnix": 1_800_000_500_i64 });
            let c = database(&path_a).expect("open a");
            b1.wait();
            add(|| Ok(c), &p, 1_800_000_000_000)
        });
        let t2 = std::thread::spawn(move || {
            let p = json!({ "id": "last-b", "kind": "once", "atUnix": 1_800_000_600_i64 });
            let c = database(&path_b).expect("open b");
            b2.wait();
            add(|| Ok(c), &p, 1_800_000_000_000)
        });
        let r1 = t1.join().expect("thread 1");
        let r2 = t2.join().expect("thread 2");
        let loser_err = match (r1, r2) {
            (Ok(_), Err(err)) | (Err(err), Ok(_)) => err,
            other => panic!("expected one winner and one capacity refusal, got {other:?}"),
        };
        assert!(matches!(
            loser_err,
            ServiceError::Refused {
                code: "too_many_schedules",
                ..
            }
        ));
        let conn_cap = database(dir_cap.path()).expect("reopen cap");
        let total: i64 = conn_cap
            .query_row("SELECT COUNT(*) FROM schedules", [], |r| r.get(0))
            .expect("count");
        assert_eq!(total, MAX_SCHEDULES);

        // 3. Stale sync update cannot overwrite a newer stored row (both via service and SQL gate).
        let newer = ScheduleRow {
            id: "sync-id".to_string(),
            label: "newer".to_string(),
            spec: ScheduleSpec::Once {
                at_unix_ms: 1_800_000_500_000,
            },
            misfire: MisfirePolicy::Skip,
            shown: vec![1_800_000_500],
            digest: "d1".to_string(),
            created_ms: 1_000,
            confirmed_ms: Some(1_500),
            updated_ms: 2_000,
        };
        let stale = ScheduleRow {
            label: "older".to_string(),
            updated_ms: 1_500,
            ..newer.clone()
        };
        assert_eq!(
            apply_synced_row(&conn, &newer).expect("newer"),
            SyncedRow::Held
        );
        assert_eq!(
            apply_synced_row(&conn, &stale).expect("stale"),
            SyncedRow::Held
        );
        assert!(!upsert_row_if_newer(&conn, &stale).expect("sql gate"));
        let stored = get_row(&conn, "sync-id").expect("get").expect("row");
        assert_eq!(stored.label, "newer");
        assert_eq!(stored.updated_ms, 2_000);
    }
}

#[cfg(all(test, feature = "jobs"))]
mod job_error_tests {
    use super::*;

    #[test]
    fn a_storage_failure_is_logged_and_refused_without_its_detail() {
        let mut logged = None;
        let error = job_error(
            ServiceError::Storage("disk path".into()),
            |event, fields| {
                logged = Some((event.to_string(), fields));
            },
        );
        assert_eq!(error.code, "schedule_unavailable");
        assert!(!error.message.contains("disk path"));
        let (event, fields) = logged.expect("logged");
        assert_eq!(event, "schedule.store_failed");
        assert_eq!(fields["message"], "disk path");
        let refused = ServiceError::Refused {
            code: "schedule_changed",
            message: "no".into(),
        };
        assert_eq!(
            job_error(refused, |_, _| panic!("logged")).code,
            "schedule_changed"
        );
    }
}
