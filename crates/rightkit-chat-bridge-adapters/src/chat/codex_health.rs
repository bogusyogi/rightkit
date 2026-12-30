//! Whether Codex really runs the host app's hook. `config.toml` cannot say: after the plugin was
//! installed again Codex asks for the hooks to be trusted again, runs none of them until then, and
//! leaves the approvals it has recorded as they were (bogusyogi/prana#1050). Read-only.

use super::brand::brand;
use super::brand::branded;
use super::codex_hook;
use super::deliver_codex::RunState;
use super::deliver_codex::highest_db;
use super::deliver_codex::list_threads;
use super::deliver_codex::open_state;
use super::deliver_codex::thread_run;
use rightkit_db::rusqlite;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

/// How much later than the hook a chat's run may be recorded before the hook counts as silent.
pub const SILENT_AFTER_SECS: u64 = 60;

/// A settings screen asks every few seconds: an answer is kept this long.
pub const KEPT_FOR: Duration = Duration::from_secs(10);

/// The newest Codex chats looked at.
pub const CHATS: usize = 10;

/// Codex works in its chats and the hook does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookTrouble {
    /// Calls Codex logged as failed since the hook last ran; 0 when it logged none and a chat ran
    /// without the hook.
    pub failed_calls: u64,
    /// The newest such call or run (unix seconds).
    pub last_secs: u64,
}

pub static KEPT: Mutex<Option<(Instant, Option<HookTrouble>)>> = Mutex::new(None);

/// What is wrong with the Codex hook now, if anything. It clears when the hook runs again.
pub fn hook_trouble() -> Option<HookTrouble> {
    let kept = *super::roster::lock_timed(&KEPT);
    if let Some((at, trouble)) = kept
        && at.elapsed() < KEPT_FOR
    {
        return trouble;
    }
    let trouble = look();
    *super::roster::lock_timed(&KEPT) = Some((Instant::now(), trouble));
    trouble
}

pub fn look() -> Option<HookTrouble> {
    let ran = codex_hook::newest_heartbeat();
    failed_calls(ran.unwrap_or(0)).or_else(|| {
        let ran = ran?;
        let runs = list_threads(CHATS)
            .into_iter()
            .filter(|t| t.updated_ms / 1000 > ran)
            .map(|t| thread_run(&t.id));
        silent_since(runs, ran)
    })
}

/// What a person can do about it, for `status` and receipts.
pub fn advice() -> String {
    branded("open /hooks in Codex and trust @product@'s hooks again")
}

pub fn failed_calls(ran: u64) -> Option<HookTrouble> {
    let conn = open_state(&highest_db("logs")?).ok()?;
    failed_calls_in(&conn, &brand().plugin_id, ran).ok()?
}

/// Codex logs every failed hook call with its plugin and how long it took. A call that began
/// no later than the hook last ran (both in whole seconds) is not counted: a hook that is cut off by its time limit did run.
pub fn failed_calls_in(
    conn: &rusqlite::Connection,
    plugin: &str,
    ran: u64,
) -> Result<Option<HookTrouble>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT ts, feedback_log_body FROM logs \
         WHERE ts > ?1 AND target = 'codex_hook_timing' AND feedback_log_body IS NOT NULL",
    )?;
    let rows = stmt.query_map([i64::try_from(ran).unwrap_or(i64::MAX)], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut trouble: Option<HookTrouble> = None;
    for row in rows {
        let (ended, body) = row?;
        let ended = u64::try_from(ended).unwrap_or(0);
        let field = |name: &str| {
            body.split_whitespace()
                .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
                .map(|value| value.trim_matches('"'))
        };
        let took = field("ms").and_then(|ms| ms.parse::<u64>().ok());
        let began = ended.saturating_sub(took.unwrap_or(0).div_ceil(1000));
        if field("plugin") != Some(plugin) || field("failed") != Some("true") || began <= ran {
            continue;
        }
        let known = trouble.get_or_insert(HookTrouble {
            failed_calls: 0,
            last_secs: ended,
        });
        known.failed_calls += 1;
        known.last_secs = known.last_secs.max(ended);
    }
    Ok(trouble)
}

/// A run the owner stopped has no hook at its end, so it does not count.
pub fn silent_since(
    runs: impl Iterator<Item = (RunState, Option<u64>)>,
    ran: u64,
) -> Option<HookTrouble> {
    runs.filter(|(state, _)| matches!(state, RunState::Running | RunState::Finished))
        .filter_map(|(_, at)| at)
        .filter(|at| *at > ran.saturating_add(SILENT_AFTER_SECS))
        .max()
        .map(|last_secs| HookTrouble {
            failed_calls: 0,
            last_secs,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAN: u64 = 1_798_519_396;

    fn log(rows: &[(u64, &str)]) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("a database");
        conn.execute_batch(
            "CREATE TABLE logs (id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, \
             target TEXT NOT NULL, feedback_log_body TEXT)",
        )
        .expect("Codex's log table");
        for (ts, body) in rows {
            conn.execute(
                "INSERT INTO logs (ts, target, feedback_log_body) \
                 VALUES (?1, 'codex_hook_timing', ?2)",
                rusqlite::params![i64::try_from(*ts).expect("a time"), body],
            )
            .expect("a row");
        }
        conn
    }

    fn call(plugin: &str, ms: u64, status: &str) -> String {
        let failed = status == "Failed";
        format!(
            "hook_timing thread_id=t event=\"PostToolUse\" source=\"plugin\" \
             plugin=\"{plugin}\" ms={ms} timeout_sec=10 status={status} failed={failed}"
        )
    }

    #[test]
    fn calls_that_fail_after_the_hook_last_ran_are_trouble() {
        let failed = call("pulse", 3, "Failed");
        let conn = log(&[
            (RAN - 60, &failed),
            (RAN + 476, &failed),
            (RAN + 900, &failed),
        ]);
        assert_eq!(
            failed_calls_in(&conn, "pulse", RAN).expect("the log"),
            Some(HookTrouble {
                failed_calls: 2,
                last_secs: RAN + 900
            })
        );
        assert_eq!(
            failed_calls_in(&conn, "pulse", RAN + 1000).expect("the log"),
            None
        );
    }

    #[test]
    fn another_plugin_a_finished_call_and_a_call_cut_off_after_it_ran_are_no_trouble() {
        let conn = log(&[
            (RAN + 1, &call("pulse", 300, "Failed")),
            (RAN + 5, &call("legion", 3, "Failed")),
            (RAN + 6, &call("pulse", 2100, "Completed")),
            (RAN + 9, &call("pulse", 10_000, "Failed")),
        ]);
        assert_eq!(failed_calls_in(&conn, "pulse", RAN).expect("the log"), None);
    }

    #[test]
    fn a_chat_that_runs_without_the_hook_is_trouble() {
        let silent = |runs: Vec<(RunState, Option<u64>)>| silent_since(runs.into_iter(), RAN);
        assert_eq!(
            silent(vec![(RunState::Finished, Some(RAN + 300))]),
            Some(HookTrouble {
                failed_calls: 0,
                last_secs: RAN + 300
            })
        );
        assert_eq!(silent(vec![(RunState::Finished, Some(RAN + 2))]), None);
        assert_eq!(silent(vec![(RunState::Stopped, Some(RAN + 300))]), None);
        assert_eq!(silent(vec![(RunState::Unknown, None)]), None);
    }
}
