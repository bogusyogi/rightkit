//! The schedule runner as a library: decides which schedule minutes are due and claims each one
//! exactly once in SQLite. It runs nothing itself; the host fires the work for every [`Claim`]
//! returned.
//!
//! * A claim is keyed on `(schedule id, UTC epoch minute)` with a primary key, taken in one
//!   `BEGIN IMMEDIATE` transaction together with the schedule's cursor, so two runners (or a
//!   restart) cannot both win a minute.
//! * `MisfirePolicy` decides what a late tick does with minutes that came due while the runner
//!   was not ticking: `Skip` drops them, `Coalesce` runs once for all of them, `CatchUp` runs each.
//! * Cron times are matched on the zone's wall clock. A wall time that falls in a clock gap
//!   (spring forward) runs once, at the first minute after the gap; a wall time that occurs twice
//!   (fall back) runs once, at its first occurrence, unless the hour field is a bare `*`: such a
//!   schedule runs through both hours.
//! * Nothing is scheduled until the host confirms it: a schedule with `confirmed == false` is
//!   never claimed and its cursor never moves.
//!
//! * A claim's key is the occurrence id of the task contract (`schedule:<id>:<minute>`, [`Claim::occurrence_id`]),
//!   so a circle claim another computer writes for the same minute is the same record ([`Claim::task_claim`]).
//!   The unconfirmed circle claim permits no effect that cannot be undone; confirming it is the host's.
//! * `Coalesce` is the one catch-up: everything missed runs once, on the latest minute, and the claim says how
//!   many minutes it stands in for ([`Claim::missed`]).
//! * A paused schedule is held ([`hold_schedule`]): its cursor moves, nothing is claimed, so resuming does not
//!   replay the pause.
//! * A claim that never got an outcome is interrupted, not replayed ([`interrupt_unfinished`]); outcomes are
//!   recorded with [`record_outcome`].
//!
//! Zone offsets come from [`time_zone_offset_minutes_at`], so every zone a schedule can be added
//! with runs here. A zone it does not know is an error for that schedule, never a guess.

use std::fmt;

use rightkit_agent_task_contract::claim::CLAIM_SCHEMA_VERSION;
use rightkit_agent_task_contract::{
    Claim as TaskClaim, ClaimBasis, ClaimHolder, ClaimTerm, PersonScope,
};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};

use crate::model::{occurrence_id, ScheduleSpec};
use crate::profile::MisfirePolicy;
use crate::time::{cron_matches_local_minute, cron_occurrence_at_minute};
use crate::timezone::{normalize_time_zone, time_zone_offset_minutes_at};

/// A minute this close to the tick (the tick's own minute and the one before it) is on time. An
/// older due minute is a misfire and goes through the schedule's [`MisfirePolicy`].
pub const ON_TIME_GRACE_MINUTES: i64 = 1;

/// The longest gap one tick looks back across. A runner that was down longer resumes from
/// `now - MAX_CATCHUP_MINUTES`; the older minutes are dropped.
pub const MAX_CATCHUP_MINUTES: i64 = 7 * 24 * 60;

/// A schedule as the runner needs it.
#[derive(Clone, Debug)]
pub struct RunnerSchedule {
    pub id: String,
    pub spec: ScheduleSpec,
    pub misfire: MisfirePolicy,
    /// The host has confirmed this schedule. The runner claims nothing for an unconfirmed one.
    pub confirmed: bool,
}

/// One minute of one schedule that this runner won and the host should now run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub schedule_id: String,
    /// UTC minutes since the epoch.
    pub minute: i64,
    /// How many earlier due minutes this claim stands in for: the one catch-up of `MisfirePolicy::Coalesce`
    /// for everything missed. Zero for an on-time minute and under the other policies.
    pub missed: u32,
}

impl Claim {
    /// The occurrence id of this minute (`schedule:<id>:<minute>`), the key of the claim record. `None` for a
    /// minute before the epoch.
    pub fn occurrence_id(&self) -> Option<String> {
        occurrence_id(&self.schedule_id, self.minute)
    }

    /// The circle claim for this minute, not yet confirmed: the same occurrence id on every computer, so
    /// competing claims collide on one record. A claim on background work is confirmed when every present agent
    /// computer acknowledged it or one sync round showed no competitor (`TaskClaim::confirm`); until then it
    /// permits no effect of class asks-once, mandate or scheduled send (`TaskClaim::permits`).
    pub fn task_claim(
        &self,
        task_id: impl Into<String>,
        scope: PersonScope,
        holder: ClaimHolder,
        term: ClaimTerm,
    ) -> Option<TaskClaim> {
        Some(TaskClaim {
            schema_version: CLAIM_SCHEMA_VERSION,
            task_id: task_id.into(),
            occurrence_id: Some(self.occurrence_id()?),
            scope,
            holder_device_id: holder.device_id,
            holder_always_on: holder.always_on,
            generation: term.generation,
            membership_revision: term.membership_revision,
            granted_at_ms: term.now_ms,
            expires_at_ms: term.now_ms.saturating_add(term.ttl_ms),
            confirmed: false,
            basis: ClaimBasis::Unconfirmed,
        })
    }
}

/// How a claimed minute ended. `uncertain` and `interrupted` may later be replaced by what the outside
/// service shows ([`record_outcome`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Done,
    Failed,
    /// The effect may or may not have happened. It is held until the outside service is read again.
    Uncertain,
    /// The claim never got a result (a restart, a lost run). Never replayed.
    Interrupted,
}

impl RunOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Interrupted => "interrupted",
        }
    }
}

/// What one tick over several schedules produced. A schedule that fails (bad expression, a zone
/// outside the offset tables) is listed in `errors` and rolled back; the others still run.
#[derive(Debug, Default)]
pub struct TickOutcome {
    pub claims: Vec<Claim>,
    pub errors: Vec<(String, RunnerError)>,
}

#[derive(Debug)]
pub enum RunnerError {
    Db(rightkit_db::DbError),
    Sqlite(rightkit_db::rusqlite::Error),
    /// The schedule itself is not valid or cannot be evaluated.
    Spec(String),
}

impl fmt::Display for RunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "scheduler database: {e}"),
            Self::Sqlite(e) => write!(f, "scheduler database: {e}"),
            Self::Spec(e) => write!(f, "schedule: {e}"),
        }
    }
}

impl std::error::Error for RunnerError {}

impl From<rightkit_db::DbError> for RunnerError {
    fn from(e: rightkit_db::DbError) -> Self {
        Self::Db(e)
    }
}

impl From<rightkit_db::rusqlite::Error> for RunnerError {
    fn from(e: rightkit_db::rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

/// Create the runner's three tables if they are missing. Idempotent; the host may call it at every
/// start or fold the statements into its own migrations.
pub fn init_claim_tables(conn: &Connection) -> Result<(), RunnerError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schedule_claims (
             schedule_id   TEXT NOT NULL,
             minute        INTEGER NOT NULL,
             outcome       TEXT NOT NULL CHECK (outcome IN ('claimed', 'skipped', 'coalesced')),
             claimed_at_ms INTEGER NOT NULL,
             PRIMARY KEY (schedule_id, minute)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS schedule_cursor (
             schedule_id    TEXT NOT NULL PRIMARY KEY,
             through_minute INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS schedule_outcomes (
             schedule_id    TEXT NOT NULL,
             minute         INTEGER NOT NULL,
             outcome        TEXT NOT NULL CHECK (outcome IN ('done', 'failed', 'uncertain', 'interrupted')),
             recorded_at_ms INTEGER NOT NULL,
             PRIMARY KEY (schedule_id, minute)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// Claim every due minute of every schedule at `now_ms` (UTC epoch milliseconds). One
/// transaction per schedule.
pub fn claim_due(conn: &mut Connection, schedules: &[RunnerSchedule], now_ms: i64) -> TickOutcome {
    let mut out = TickOutcome::default();
    for schedule in schedules {
        match claim_schedule(conn, schedule, now_ms) {
            Ok(mut claims) => out.claims.append(&mut claims),
            Err(e) => out.errors.push((schedule.id.clone(), e)),
        }
    }
    out
}

/// Claim the due minutes of one schedule in one transaction: read its cursor, work out the due
/// minutes after it up to `now_ms`, apply the misfire policy, insert the claims (the primary key
/// refuses a minute that is already claimed), move the cursor and commit. An error rolls the whole
/// thing back, cursor included.
///
/// A schedule with no cursor (one [`crate::service::confirm`] did not start) only gets one, at the
/// current minute, on its first tick: nothing before is replayed.
pub fn claim_schedule(
    conn: &mut Connection,
    schedule: &RunnerSchedule,
    now_ms: i64,
) -> Result<Vec<Claim>, RunnerError> {
    if !schedule.confirmed {
        return Ok(Vec::new());
    }
    schedule.spec.validate().map_err(RunnerError::Spec)?;
    let now_minute = now_ms.div_euclid(60_000);
    let tx = rightkit_db::write_txn(conn)?;
    let cursor: Option<i64> = tx
        .query_row(
            "SELECT through_minute FROM schedule_cursor WHERE schedule_id = ?1",
            params![schedule.id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(cursor) = cursor else {
        let initial = if has_pending_in_minute(&schedule.spec, now_ms, now_minute)
            .map_err(RunnerError::Spec)?
        {
            now_minute - 1
        } else {
            now_minute
        };
        tx.execute(
            "INSERT INTO schedule_cursor (schedule_id, through_minute) VALUES (?1, ?2)",
            params![schedule.id, initial],
        )?;
        tx.commit()?;
        return Ok(Vec::new());
    };
    if now_minute <= cursor {
        // The clock did not advance (or went back): nothing new is due, and a backward clock must
        // not move the cursor, or minutes would be claimed twice. Dropping the transaction rolls
        // back its (empty) work.
        return Ok(Vec::new());
    }
    let after = cursor.max(now_minute.saturating_sub(MAX_CATCHUP_MINUTES));
    let (due, pending_in_now_minute) =
        due_minutes_at(&schedule.spec, after, now_ms, now_minute).map_err(RunnerError::Spec)?;
    let on_time_from = now_minute.saturating_sub(ON_TIME_GRACE_MINUTES);
    let missed = due.iter().any(|m| *m < on_time_from);
    let mut claimed = Vec::new();
    let mut coalesced = 0u32;
    let insert = |minute: i64, outcome: &str| -> Result<bool, RunnerError> {
        let changed = tx.execute(
            "INSERT OR IGNORE INTO schedule_claims (schedule_id, minute, outcome, claimed_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![schedule.id, minute, outcome, now_ms],
        )?;
        Ok(changed == 1)
    };
    match schedule.misfire {
        MisfirePolicy::CatchUp => {
            for minute in &due {
                if insert(*minute, "claimed")? {
                    claimed.push(*minute);
                }
            }
        }
        MisfirePolicy::Skip => {
            for minute in &due {
                if *minute >= on_time_from {
                    if insert(*minute, "claimed")? {
                        claimed.push(*minute);
                    }
                } else {
                    insert(*minute, "skipped")?;
                }
            }
        }
        MisfirePolicy::Coalesce => {
            // Any missed minute: one run for everything due, on the latest minute. Otherwise each
            // on-time minute runs as normal.
            let last = due.last().copied();
            for minute in &due {
                if !missed || Some(*minute) == last {
                    if insert(*minute, "claimed")? {
                        claimed.push(*minute);
                    }
                } else if insert(*minute, "coalesced")? {
                    coalesced = coalesced.saturating_add(1);
                }
            }
        }
    }
    // If a second-specific Once/Interval occurrence sits later inside `now_minute` (`> now_ms`),
    // hold the cursor at `now_minute - 1` so a later tick in the same minute can still claim it
    // once its exact due instant arrives.
    let next_cursor = if pending_in_now_minute {
        cursor.max(now_minute - 1)
    } else {
        now_minute
    };
    if next_cursor > cursor {
        tx.execute(
            "UPDATE schedule_cursor SET through_minute = ?2 WHERE schedule_id = ?1",
            params![schedule.id, next_cursor],
        )?;
    }
    tx.commit()?;
    Ok(claimed
        .into_iter()
        .map(|minute| Claim {
            schedule_id: schedule.id.clone(),
            minute,
            missed: if due.last() == Some(&minute) {
                coalesced
            } else {
                0
            },
        })
        .collect())
}

/// Sets where a newly confirmed schedule starts: the minutes after `through_minute` can come due.
pub(crate) fn start_cursor(
    conn: &Connection,
    schedule_id: &str,
    through_minute: i64,
) -> Result<(), RunnerError> {
    conn.execute(
        "INSERT INTO schedule_cursor (schedule_id, through_minute) VALUES (?1, ?2)
         ON CONFLICT(schedule_id) DO UPDATE SET through_minute = excluded.through_minute",
        params![schedule_id, through_minute],
    )?;
    Ok(())
}

/// Holds a paused schedule: moves its cursor to the minute of `now_ms` and claims nothing, so that resuming
/// does not replay what came due while it was paused. A cursor only moves forward; a schedule with no cursor
/// yet gets one at `now_ms`, as its first tick would.
pub fn hold_schedule(
    conn: &mut Connection,
    schedule_id: &str,
    now_ms: i64,
) -> Result<(), RunnerError> {
    let tx = rightkit_db::write_txn(conn)?;
    tx.execute(
        "INSERT INTO schedule_cursor (schedule_id, through_minute) VALUES (?1, ?2)
         ON CONFLICT(schedule_id) DO UPDATE
             SET through_minute = MAX(through_minute, excluded.through_minute)",
        params![schedule_id, now_ms.div_euclid(60_000)],
    )?;
    tx.commit()?;
    Ok(())
}

/// Records how a claimed minute ended. The first outcome stands, except that `uncertain` and `interrupted` are
/// replaced by a later one (the outside service was read again). True when a row was written.
pub fn record_outcome(
    conn: &Connection,
    schedule_id: &str,
    minute: i64,
    outcome: RunOutcome,
    now_ms: i64,
) -> Result<bool, RunnerError> {
    let changed = conn.execute(
        "INSERT INTO schedule_outcomes (schedule_id, minute, outcome, recorded_at_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(schedule_id, minute) DO UPDATE
             SET outcome = excluded.outcome, recorded_at_ms = excluded.recorded_at_ms
             WHERE schedule_outcomes.outcome IN ('uncertain', 'interrupted')",
        params![schedule_id, minute, outcome.as_str(), now_ms],
    )?;
    Ok(changed == 1)
}

/// Marks every claim of `schedule_id` that was taken before `older_than_ms` and has no outcome as interrupted,
/// and returns them. They are not replayed: a run with no result may have had its effect, so it is held until
/// the outside service is read again (then record the result with [`record_outcome`]).
pub fn interrupt_unfinished(
    conn: &mut Connection,
    schedule_id: &str,
    older_than_ms: i64,
    now_ms: i64,
) -> Result<Vec<Claim>, RunnerError> {
    let tx = rightkit_db::write_txn(conn)?;
    let minutes: Vec<i64> = {
        let mut statement = tx.prepare(
            "SELECT c.minute FROM schedule_claims c
             LEFT JOIN schedule_outcomes o
                    ON o.schedule_id = c.schedule_id AND o.minute = c.minute
             WHERE c.schedule_id = ?1 AND c.outcome = 'claimed' AND o.minute IS NULL
               AND c.claimed_at_ms < ?2
             ORDER BY c.minute",
        )?;
        let rows = statement.query_map(params![schedule_id, older_than_ms], |row| row.get(0))?;
        rows.collect::<Result<Vec<i64>, _>>()?
    };
    for minute in &minutes {
        tx.execute(
            "INSERT OR IGNORE INTO schedule_outcomes (schedule_id, minute, outcome, recorded_at_ms)
             VALUES (?1, ?2, 'interrupted', ?3)",
            params![schedule_id, minute, now_ms],
        )?;
    }
    tx.commit()?;
    Ok(minutes
        .into_iter()
        .map(|minute| Claim {
            schedule_id: schedule_id.to_string(),
            minute,
            missed: 0,
        })
        .collect())
}

/// Whether `spec` has a second-specific occurrence strictly after `now_ms` within `now_minute`.
fn has_pending_in_minute(
    spec: &ScheduleSpec,
    now_ms: i64,
    now_minute: i64,
) -> Result<bool, String> {
    let (_, pending) = due_minutes_at(spec, now_minute - 1, now_ms, now_minute)?;
    Ok(pending)
}

/// The UTC minutes in `(after, now_minute]` whose exact due instant is `<= now_ms`, ascending,
/// plus whether a second-specific `Once`/`Interval` occurrence still lies later in `now_minute`
/// (`> now_ms`). A monitor is driven by events, not the clock, so it is never due here.
fn due_minutes_at(
    spec: &ScheduleSpec,
    after: i64,
    now_ms: i64,
    now_minute: i64,
) -> Result<(Vec<i64>, bool), String> {
    match spec {
        ScheduleSpec::Once { at_unix_ms } => {
            let minute = at_unix_ms.div_euclid(60_000);
            if minute > after && minute <= now_minute {
                if *at_unix_ms <= now_ms {
                    Ok((vec![minute], false))
                } else {
                    Ok((Vec::new(), minute == now_minute))
                }
            } else {
                Ok((Vec::new(), false))
            }
        }
        ScheduleSpec::Interval {
            every_seconds,
            start_unix_ms,
        } => {
            let start = start_unix_ms.ok_or_else(|| "interval needs a start time".to_string())?;
            let step = (*every_seconds as i64).saturating_mul(1_000);
            if step <= 0 {
                return Err("interval must be positive".to_string());
            }
            let lo = (after + 1).saturating_mul(60_000);
            let mut k = if lo <= start {
                0
            } else {
                (lo - start + step - 1) / step
            };
            let mut out = Vec::new();
            let mut pending_in_now_minute = false;
            loop {
                let at_ms = start.saturating_add(k.saturating_mul(step));
                let minute = at_ms.div_euclid(60_000);
                if minute > now_minute {
                    break;
                }
                if at_ms <= now_ms {
                    if out.last() != Some(&minute) {
                        out.push(minute);
                    }
                } else if minute == now_minute {
                    pending_in_now_minute = true;
                    break;
                }
                k += 1;
            }
            Ok((out, pending_in_now_minute))
        }
        ScheduleSpec::Cron {
            expression,
            time_zone,
        } => Ok((cron_due(expression, time_zone, after, now_minute)?, false)),
        ScheduleSpec::Monitor { .. } => Ok((Vec::new(), false)),
    }
}

/// The UTC minutes in `(after, through]` at which the cron `expr` is due in `zone`, ascending, with
/// the clock-change rule of this module.
pub fn cron_due(expr: &str, zone: &str, after: i64, through: i64) -> Result<Vec<i64>, String> {
    let zone = normalize_time_zone(zone)?;
    // A malformed expression fails even when no minute is in range.
    cron_matches_local_minute(expr, 0)?;
    // "Every hour" counts real hours, so a wildcard hour also runs in the repeated one. Only a bare
    // `*` is a wildcard: a stepped hour (`*/1` included) is a set of wall hours.
    let every_hour = expr.split_whitespace().nth(1) == Some("*");
    let mut out = Vec::new();
    let mut prev = time_zone_offset_minutes_at(&zone, after)?;
    for u in (after + 1)..=through {
        let cur = time_zone_offset_minutes_at(&zone, u)?;
        if cron_occurrence_at_minute(expr, &zone, every_hour, u, prev, cur)? {
            out.push(u);
        }
        prev = cur;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_set_hour_skips_the_repeated_hour() {
        // New York, 7 November 2027: 05:45 UTC is the first 01:45, and 06:00 the second 01:00.
        let at_0545 = 1_825_565_400 / 60 + 15;
        let due = |expr| cron_due(expr, "America/New_York", at_0545, at_0545 + 75).expect(expr);
        assert_eq!(
            due("*/15 * * * *"),
            [15, 30, 45, 60, 75].map(|minutes| at_0545 + minutes)
        );
        assert!(due("30 1 * * *").is_empty());
        // A stepped hour is a set of wall hours: the repeated 01:00 does not run again.
        assert!(due("0 */1 * * *").len() == 1 && due("0 1/2 * * *").is_empty());
    }

    #[test]
    fn a_zone_the_service_accepts_is_one_the_runner_runs() {
        // 09:00 in Tokyo and, past 2027, 09:00 in London in winter.
        for (zone, minute) in [
            ("Asia/Tokyo", 1_800_057_600 / 60),
            ("Europe/London", 1_831_107_600 / 60),
        ] {
            let mut conn = Connection::open_in_memory().expect("database");
            init_claim_tables(&conn).expect("tables");
            let schedule = RunnerSchedule {
                id: "s".to_string(),
                spec: ScheduleSpec::Cron {
                    expression: "0 9 * * *".to_string(),
                    time_zone: zone.to_string(),
                },
                misfire: MisfirePolicy::Skip,
                confirmed: true,
            };
            claim_schedule(&mut conn, &schedule, (minute - 2) * 60_000).expect(zone);
            let claims = claim_schedule(&mut conn, &schedule, minute * 60_000).expect(zone);
            assert_eq!(
                claims.iter().map(|c| c.minute).collect::<Vec<_>>(),
                [minute],
                "{zone}"
            );
        }
    }
}
