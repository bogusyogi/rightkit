//! The SQL side of rightkit-channel-memory's `memory.*` commands over the channel store's
//! `channel_memory_revisions` table (schema steps 21 and 42). Rules and payloads are that crate's.

use std::borrow::Borrow;
use std::path::Path;

use rightkit_channel_memory::commands::{self, MemoryReads, MemoryStore, MemoryTx, StoredRevision};
use rightkit_channel_memory::protocol::{MemoryRevisionRow, Scope};
use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension, Row};
use rightkit_social_publish::util::{db_err, ChannelLookup};
use serde_json::Value;

use crate::{ChannelStore, Fail};

const INSERT_REVISION: &str = "
INSERT INTO channel_memory_revisions (venture, channel, account, revision, supersedes, author, created_at,
    content_hash, document_json)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";

/// The latest revision when `revision` is NULL, otherwise that revision.
const SELECT_REVISION: &str = "
SELECT revision, supersedes, author, created_at, content_hash, document_json
FROM channel_memory_revisions
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR revision = ?4)
ORDER BY revision DESC LIMIT 1";

const SELECT_HISTORY: &str =
    "SELECT revision, supersedes, author, created_at, content_hash FROM channel_memory_revisions
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 ORDER BY revision DESC";

/// Route one `memory.*` method over `store` under `root`. The store is opened (and so created or migrated) only
/// after the input has been checked.
pub fn dispatch(
    store: &ChannelStore,
    root: &Path,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    commands::dispatch(
        || store.open(root).map(|(conn, _)| MemorySql(conn)),
        method,
        input,
    )
}

/// The open store (`C` = [`Connection`]) or one write transaction of it (`C` = `&Connection`).
struct MemorySql<C>(C);

impl<C: Borrow<Connection>> MemorySql<C> {
    fn conn(&self) -> &Connection {
        self.0.borrow()
    }
}

impl<C: Borrow<Connection>> ChannelLookup for MemorySql<C> {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        let known: i64 = self
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM channels WHERE venture = ?1 AND channel = ?2 AND (?3 IS NULL OR account = ?3)",
                params![venture, channel, account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(known > 0)
    }
}

fn stored_row(r: &Row<'_>) -> rusqlite::Result<StoredRevision> {
    Ok(StoredRevision {
        revision: r.get(0)?,
        supersedes: r.get(1)?,
        author: r.get(2)?,
        created_at: r.get(3)?,
        content_hash: r.get(4)?,
        document_json: r.get(5)?,
    })
}

impl<C: Borrow<Connection>> MemoryReads for MemorySql<C> {
    fn revision(
        &self,
        scope: &Scope,
        revision: Option<i64>,
    ) -> Result<Option<StoredRevision>, Fail> {
        self.conn()
            .query_row(
                SELECT_REVISION,
                params![scope.venture, scope.channel, scope.account, revision],
                stored_row,
            )
            .optional()
            .map_err(db_err)
    }

    fn history(&self, scope: &Scope) -> Result<Vec<MemoryRevisionRow>, Fail> {
        let mut stmt = self.conn().prepare(SELECT_HISTORY).map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok(MemoryRevisionRow {
                    revision: r.get(0)?,
                    supersedes: r.get(1)?,
                    author: r.get(2)?,
                    created_at: r.get(3)?,
                    content_hash: r.get(4)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }
}

impl MemoryTx for MemorySql<&Connection> {
    fn insert_revision(&self, scope: &Scope, row: &StoredRevision) -> Result<(), Fail> {
        self.0
            .execute(
                INSERT_REVISION,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    row.revision,
                    row.supersedes,
                    row.author,
                    row.created_at,
                    row.content_hash,
                    row.document_json
                ],
            )
            .map(|_| ())
            .map_err(db_err)
    }
}

impl MemoryStore for MemorySql<Connection> {
    /// `BEGIN IMMEDIATE`; the transaction rolls back when dropped without the commit.
    fn write_txn(
        &mut self,
        body: &mut dyn FnMut(&dyn MemoryTx) -> Result<(), Fail>,
    ) -> Result<(), Fail> {
        let tx = rightkit_db::write_txn(&mut self.0).map_err(db_err)?;
        body(&MemorySql::<&Connection>(&tx))?;
        tx.commit().map_err(db_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job_table(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "CREATE TABLE publish_jobs (job_id TEXT PRIMARY KEY, status TEXT NOT NULL);",
        )
    }

    const STORE: ChannelStore = ChannelStore {
        db_file: "made-up.sqlite",
        publish_jobs: job_table,
    };

    fn document() -> Value {
        let mut document: Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/channel-memory/valid/kids-cartoon-rev1.json"
        ))
        .unwrap();
        let fields = document.as_object_mut().unwrap();
        for key in ["revision", "createdAt", "proofs", "conflicts"] {
            fields.remove(key);
        }
        fields.insert(
            "scope".into(),
            json!({ "venture": "v", "channel": "c", "account": "a" }),
        );
        document
    }

    fn scope(account: &str) -> Value {
        json!({ "venture": "v", "channel": "c", "account": account })
    }

    fn put(root: &Path, document: &Value, author: &str, expected: i64) -> Result<Value, Fail> {
        dispatch(
            &STORE,
            root,
            "memory.put",
            json!({
                "scope": scope("a"),
                "document": document,
                "author": author,
                "expected_revision": expected,
                "now": "2026-01-02T03:04:05Z",
            }),
        )
    }

    fn read(root: &Path, method: &str) -> Result<Value, Fail> {
        dispatch(&STORE, root, method, json!({ "scope": scope("a") }))
    }

    #[test]
    fn revisions_are_compare_and_swap_and_a_refused_put_stores_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (conn, _) = STORE.open(root.path()).unwrap();
        conn.execute(
            "INSERT INTO channels (venture, channel, account, brand_code, monetised, asset_rights)
             VALUES ('v', 'c', 'a', 'b', 1, 'commercial_safe')",
            [],
        )
        .unwrap();
        let root = root.path();
        let first = document();

        let stored = put(root, &first, "adrian", 0).unwrap();
        assert_eq!(
            (&stored["revision"], &stored["unchanged"]),
            (&json!(1), &json!(false))
        );
        let again = put(root, &first, "adrian", 1).unwrap();
        assert_eq!(
            (&again["revision"], &again["unchanged"]),
            (&json!(1), &json!(true))
        );
        assert_eq!(again["content_hash"], stored["content_hash"]);
        assert_eq!(
            put(root, &first, "adrian", 0).unwrap_err().0,
            "revision_conflict"
        );

        let mut changed = first.clone();
        changed["voice"]["tone"] = json!("plain");
        assert_eq!(
            put(root, &changed, "skill", 1).unwrap_err().0,
            "E_AUTHOR_FORBIDDEN"
        );
        let history = read(root, "memory.history").unwrap();
        assert_eq!(history["revisions"].as_array().unwrap().len(), 1);

        let second = put(root, &changed, "adrian", 1).unwrap();
        assert_eq!(second["revision"], json!(2));
        // A skill may add a lesson: the widened author column (schema step 42) takes it.
        changed["lessons"] = json!([{
            "id": "lesson.one",
            "text": "made up",
            "recordedAt": "2026-01-02T03:04:05Z",
            "source": { "kind": "analytics_export", "ref": "made-up" },
        }]);
        assert_eq!(
            put(root, &changed, "skill", 2).unwrap()["revision"],
            json!(3)
        );

        let history = read(root, "memory.history").unwrap();
        let rows: Vec<_> = history["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["revision"].clone(),
                    r["supersedes"].clone(),
                    r["author"].clone(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (json!(3), json!(2), json!("skill")),
                (json!(2), json!(1), json!("adrian")),
                (json!(1), Value::Null, json!("adrian")),
            ]
        );
        let latest = read(root, "memory.get").unwrap();
        assert_eq!(latest["document"]["voice"]["tone"], json!("plain"));
        assert_eq!(latest["created_at"], json!("2026-01-02T03:04:05Z"));
        assert_eq!(
            read(root, "memory.banned").unwrap()["moves"][0]["applies_to"],
            json!("hook")
        );
        assert_eq!(
            dispatch(
                &STORE,
                root,
                "memory.get",
                json!({ "scope": scope("other") })
            )
            .unwrap_err()
            .0,
            "foreign_scope"
        );
    }

    #[test]
    fn a_refused_input_does_not_create_the_store() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            put(root.path(), &document(), "stranger", 0).unwrap_err().0,
            "bad_input"
        );
        assert!(!STORE.db_path(root.path()).exists());
    }
}
