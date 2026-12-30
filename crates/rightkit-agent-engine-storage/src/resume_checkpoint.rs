//! Resume checkpoints (`bounded_resume`): the state a resume had rebuilt at one seq, so the
//! next resume reads that and the rows after it instead of the whole log.
//!
//! The log stays the only truth. A checkpoint is used only when its own checksum matches, it was
//! written in the same format for the same workspace, and the event it was taken at is still in the
//! log unchanged. Anything else is reported as unusable and the caller folds the whole log.

use crate::error::{Result, StorageError};
use crate::events::checksum::event_checksum;
use crate::Storage;
use rightkit_db::rusqlite::{self, Connection, OptionalExtension};

/// `INSERT OR REPLACE` on `sessions` does not fire the trigger (`recursive_triggers` is off), so only
/// a real delete drops the checkpoint.
const RESUME_CHECKPOINTS_SQL: &str = "CREATE TABLE IF NOT EXISTS resume_checkpoints (\
    session_id     TEXT PRIMARY KEY, \
    through_seq    INTEGER NOT NULL, \
    format         TEXT NOT NULL, \
    workspace_root TEXT NOT NULL, \
    anchor         TEXT NOT NULL, \
    state_json     TEXT NOT NULL, \
    checksum       TEXT NOT NULL, \
    created_at     TEXT NOT NULL\
);\
CREATE TRIGGER IF NOT EXISTS resume_checkpoints_session_deleted AFTER DELETE ON sessions BEGIN \
    DELETE FROM resume_checkpoints WHERE session_id = old.id; \
END;";

/// Where `Storage::open` stopped checking that payloads are valid JSON, so the next open checks only
/// the rows added since.
pub(crate) const OPEN_SCAN_SQL: &str = "CREATE TABLE IF NOT EXISTS open_scan_state (\
    id             INTEGER PRIMARY KEY CHECK (id = 1), \
    verified_rowid INTEGER NOT NULL\
);";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCheckpoint {
    pub session_id: String,
    /// The last event folded into `state_json`.
    pub through_seq: i64,
    /// Names the build and layout that wrote the state; another build's state is not used.
    pub format: String,
    pub workspace_root: String,
    pub state_json: String,
}

/// What a lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeCheckpointLookup {
    Ready(ResumeCheckpoint),
    Missing,
    /// There is a checkpoint but it must not be used; the text says why.
    Unusable(String),
}

fn state_checksum(checkpoint: &ResumeCheckpoint, anchor: &str) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    let seq = checkpoint.through_seq.to_le_bytes();
    for field in [
        checkpoint.session_id.as_bytes(),
        seq.as_slice(),
        checkpoint.format.as_bytes(),
        checkpoint.workspace_root.as_bytes(),
        anchor.as_bytes(),
        checkpoint.state_json.as_bytes(),
    ] {
        hasher.update(&(field.len() as u64).to_le_bytes());
        hasher.update(field);
    }
    hasher.finalize()
}

/// Fingerprint of the stored row at `seq`, or `None` when there is no such row.
fn anchor_at(conn: &Connection, session_id: &str, seq: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT kind, payload_json, created_at FROM events WHERE session_id = ?1 AND seq = ?2",
            rusqlite::params![session_id, seq],
            |row| {
                Ok(event_checksum(
                    session_id,
                    seq,
                    &row.get::<_, String>(0)?,
                    &row.get::<_, String>(1)?,
                    &row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?)
}

fn look_up(
    conn: &Connection,
    session_id: &str,
    format: &str,
    workspace_root: &str,
) -> Result<ResumeCheckpointLookup> {
    let read = conn
        .query_row(
            "SELECT through_seq, format, workspace_root, anchor, state_json, checksum \
             FROM resume_checkpoints WHERE session_id = ?1",
            [session_id],
            |row| {
                Ok((
                    ResumeCheckpoint {
                        session_id: session_id.to_string(),
                        through_seq: row.get(0)?,
                        format: row.get(1)?,
                        workspace_root: row.get(2)?,
                        state_json: row.get(4)?,
                    },
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(5)?,
                ))
            },
        )
        .optional();
    let found = match read {
        Ok(found) => found,
        Err(error) if error.to_string().contains("no such table") => None,
        // A damaged row (a wrong type, invalid UTF-8) is a corrupt checkpoint, not a failed resume.
        Err(
            error @ (rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::InvalidColumnType(..)),
        ) => {
            return Ok(ResumeCheckpointLookup::Unusable(format!(
                "corrupt: {error}"
            )))
        }
        Err(error) => return Err(error.into()),
    };
    let Some((checkpoint, anchor, checksum)) = found else {
        return Ok(ResumeCheckpointLookup::Missing);
    };
    let unusable = |why: &str| Ok(ResumeCheckpointLookup::Unusable(why.to_string()));
    if state_checksum(&checkpoint, &anchor) != checksum {
        return unusable("corrupt: its checksum does not match");
    }
    if checkpoint.format != format {
        return unusable("stale: written by another build");
    }
    if checkpoint.workspace_root != workspace_root {
        return unusable("stale: written for another workspace");
    }
    if anchor_at(conn, session_id, checkpoint.through_seq)?.as_deref() != Some(anchor.as_str()) {
        return unusable("stale: the event it was taken at is gone or changed");
    }
    Ok(ResumeCheckpointLookup::Ready(checkpoint))
}

impl Storage {
    /// Replace the session's checkpoint. Fails when the log has no event at `through_seq`.
    pub fn save_resume_checkpoint(
        &mut self,
        checkpoint: &ResumeCheckpoint,
        created_at: &str,
    ) -> Result<()> {
        self.conn.execute_batch(RESUME_CHECKPOINTS_SQL)?;
        let tx = rightkit_db::write_txn(&mut self.conn)?;
        let anchor =
            anchor_at(&tx, &checkpoint.session_id, checkpoint.through_seq)?.ok_or_else(|| {
                StorageError::NotFound(format!(
                    "event {} of session {}",
                    checkpoint.through_seq, checkpoint.session_id
                ))
            })?;
        tx.execute(
            "INSERT OR REPLACE INTO resume_checkpoints \
             (session_id, through_seq, format, workspace_root, anchor, state_json, checksum, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                checkpoint.session_id,
                checkpoint.through_seq,
                checkpoint.format,
                checkpoint.workspace_root,
                anchor,
                checkpoint.state_json,
                state_checksum(checkpoint, &anchor),
                created_at,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The session's checkpoint, if it can be used by a build that writes `format`, for `workspace_root`.
    pub fn resume_checkpoint(
        &self,
        session_id: &str,
        format: &str,
        workspace_root: &str,
    ) -> Result<ResumeCheckpointLookup> {
        look_up(&self.conn, session_id, format, workspace_root)
    }
}

impl crate::StoragePool {
    /// [`Storage::resume_checkpoint`] through the read pool, without the writer lock.
    pub fn resume_checkpoint(
        &self,
        session_id: &str,
        format: &str,
        workspace_root: &str,
    ) -> Result<ResumeCheckpointLookup> {
        let conn = self.get()?;
        look_up(&conn, session_id, format, workspace_root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> Storage {
        let mut storage = Storage::open_in_memory().expect("storage");
        for i in 1..=3 {
            storage
                .append_event("s", "k", &format!(r#"{{"i":{i}}}"#))
                .expect("append");
        }
        storage
    }

    fn checkpoint(through_seq: i64) -> ResumeCheckpoint {
        ResumeCheckpoint {
            session_id: "s".into(),
            through_seq,
            format: "f1".into(),
            workspace_root: "/ws".into(),
            state_json: r#"{"messages":[]}"#.into(),
        }
    }

    fn unusable(storage: &Storage, format: &str, workspace: &str) -> String {
        match storage.resume_checkpoint("s", format, workspace) {
            Ok(ResumeCheckpointLookup::Unusable(why)) => why,
            other => panic!("expected an unusable checkpoint, got {other:?}"),
        }
    }

    #[test]
    fn a_saved_checkpoint_is_read_back() {
        let mut storage = seeded();
        assert_eq!(
            storage.resume_checkpoint("s", "f1", "/ws").expect("read"),
            ResumeCheckpointLookup::Missing
        );
        storage
            .save_resume_checkpoint(&checkpoint(2), "t")
            .expect("save");
        assert_eq!(
            storage.resume_checkpoint("s", "f1", "/ws").expect("read"),
            ResumeCheckpointLookup::Ready(checkpoint(2))
        );
    }

    #[test]
    fn a_corrupt_checkpoint_is_refused() {
        let mut storage = seeded();
        storage
            .save_resume_checkpoint(&checkpoint(2), "t")
            .expect("save");
        storage
            .conn
            .execute(
                "UPDATE resume_checkpoints SET state_json = '{\"messages\":[1]}'",
                [],
            )
            .expect("damage");
        assert!(unusable(&storage, "f1", "/ws").starts_with("corrupt"));
    }

    #[test]
    fn a_stale_checkpoint_is_refused() {
        let mut storage = seeded();
        storage
            .save_resume_checkpoint(&checkpoint(2), "t")
            .expect("save");
        assert!(unusable(&storage, "f2", "/ws").contains("another build"));
        assert!(unusable(&storage, "f1", "/other").contains("another workspace"));
        storage
            .conn
            .execute("UPDATE events SET payload_json = '{}' WHERE seq = 2", [])
            .expect("change the anchor");
        assert!(unusable(&storage, "f1", "/ws").contains("gone or changed"));
    }

    #[test]
    fn a_checkpoint_past_the_log_is_not_saved() {
        let mut storage = seeded();
        assert!(matches!(
            storage.save_resume_checkpoint(&checkpoint(9), "t"),
            Err(StorageError::NotFound(_))
        ));
    }
}
