//! Persisted per-run sub-agent budget state (Lane C3 task 2, additive).
//!
//! The `RunBudgetLedger` lives in process memory inside the daemon. A sub-agent's reservation is
//! its place in the cumulative count, and that count is written here at admission, before the
//! child starts (`admit_subagent_budget_once` in `rightkit-agent-server`): if the write fails the
//! admission is rolled back and the spawn refused, a rollback is written too, and a new run's
//! reset to zero is written. On restart the daemon re-reads the count at the next admission, so a
//! run cannot exceed its call cap by restarting (EFX-2, rightkit#2107).
//!
//! The concurrent count is intentionally NOT persisted: it lives in memory and is 0 after a
//! restart, which is correct while no sub-agent is in flight across a daemon restart (a restart
//! replays an interrupted call as an interrupted error and resumes none). A reservation that was
//! admitted and whose child never ran because the daemon stopped stays counted: the count errs
//! toward the cap, never past it. If sub-agents are ever resumed across a restart, each needs its
//! own reservation row here; this table has none.

use crate::error::Result;
use crate::Storage;
use rightkit_db::rusqlite;
use rightkit_db::rusqlite::OptionalExtension;

/// Wall-clock seconds since epoch, zero-padded RFC 3339 UTC. Mirrors the
/// shape `events::append::iso8601_now_secs` produces so column comparisons
/// remain comparable.
fn iso8601_now_secs() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

impl Storage {
    /// Persist the cumulative sub-agent count for `session_id`. Called after
    /// every successful `RunBudgetLedger::mark` so a daemon restart restores
    /// the cap correctly. Uses `INSERT OR REPLACE` so re-persisting on the
    /// same session is a no-op on the row count.
    pub fn upsert_run_budget(&mut self, session_id: &str, cumulative_used: u32) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO run_budget_state(session_id, cumulative_used, last_admit_at) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![session_id, cumulative_used as i64, iso8601_now_secs(),],
        )?;
        Ok(())
    }

    /// Restore the cumulative sub-agent count for `session_id` on daemon
    /// restart. Returns `None` when the session has no persisted budget
    /// row — the daemon then constructs a fresh ledger with the effective
    /// policy defaults.
    pub fn restore_run_budget(&self, session_id: &str) -> Result<Option<u32>> {
        let row: Option<i64> = self
            .conn
            .query_row(
                "SELECT cumulative_used FROM run_budget_state WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(row.map(|value| value.max(0) as u32))
    }
}

#[cfg(test)]
mod tests {
    use crate::Storage;

    fn temp_db(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rk-run-budget-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        dir.join("sessions.db")
    }

    #[test]
    fn a_reservation_written_at_admission_is_there_after_a_restart() {
        let db = temp_db("restart");
        {
            let mut storage = Storage::open(&db).expect("open");
            assert_eq!(storage.restore_run_budget("parent").expect("read"), None);
            // Three admissions, each written before its child starts.
            for used in 1..=3 {
                storage.upsert_run_budget("parent", used).expect("write");
            }
            // The process stops here, with the third child never having run.
        }
        let storage = Storage::open(&db).expect("reopen");
        assert_eq!(
            storage.restore_run_budget("parent").expect("read"),
            Some(3),
            "the count a restart restores includes every reservation that was admitted"
        );
        assert_eq!(storage.restore_run_budget("other").expect("read"), None);
        let _ = std::fs::remove_dir_all(db.parent().expect("dir"));
    }

    #[test]
    fn a_rollback_and_a_new_run_reset_are_what_a_restart_reads() {
        let db = temp_db("rollback");
        {
            let mut storage = Storage::open(&db).expect("open");
            storage.upsert_run_budget("parent", 2).expect("admit");
            // An admission that never registered a child is rolled back and written.
            storage.upsert_run_budget("parent", 1).expect("rollback");
        }
        {
            let mut storage = Storage::open(&db).expect("reopen");
            assert_eq!(storage.restore_run_budget("parent").expect("read"), Some(1));
            // A new run starts from zero, in storage too.
            storage.upsert_run_budget("parent", 0).expect("reset");
        }
        let storage = Storage::open(&db).expect("reopen");
        assert_eq!(storage.restore_run_budget("parent").expect("read"), Some(0));
        let _ = std::fs::remove_dir_all(db.parent().expect("dir"));
    }
}
