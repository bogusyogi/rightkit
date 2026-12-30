//! The typed rule ledger (`rules`): standing instructions the user gave explicitly.
//!
//! Append-only. Each change adds a revision row that names the user event it came from; the current
//! rule is its newest revision. The store refuses a change whose source is not a
//! `userMessageSubmitted` event carrying `user` trust, so tool output, assistant text and compaction
//! summaries have no way in whatever a caller does.

use crate::error::{Result, StorageError};
use crate::Storage;
use rightkit_db::rusqlite::{self, Connection, OptionalExtension};

/// `session_id` is the session that created the rule and is carried by every revision, so deleting a
/// session removes the rules it created. Deleting a session that only revised or revoked another
/// session's rule keeps that revision (dropping it would bring a revoked rule back) and removes the
/// quoted message.
const USER_RULES_SQL: &str = "CREATE TABLE IF NOT EXISTS user_rules (\
    owner             TEXT NOT NULL, \
    rule_no           INTEGER NOT NULL, \
    revision          INTEGER NOT NULL, \
    session_id        TEXT NOT NULL, \
    scope             TEXT NOT NULL CHECK (scope IN ('session', 'workspace')), \
    status            TEXT NOT NULL CHECK (status IN ('active', 'revoked')), \
    text              TEXT NOT NULL, \
    source_session_id TEXT NOT NULL, \
    source_seq        INTEGER NOT NULL, \
    source_text       TEXT NOT NULL, \
    created_at        TEXT NOT NULL, \
    PRIMARY KEY (owner, rule_no, revision)\
);\
CREATE TRIGGER IF NOT EXISTS user_rules_session_deleted AFTER DELETE ON sessions BEGIN \
    DELETE FROM user_rules WHERE session_id = old.id; \
    UPDATE user_rules SET source_text = '' WHERE source_session_id = old.id; \
END;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserRuleScope {
    /// In force for the session it was given in.
    Session,
    /// In force for every session of the same workspace.
    Workspace,
}

impl UserRuleScope {
    fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Workspace => "workspace",
        }
    }
}

/// One revision of one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRuleRow {
    /// The workspace the ids are unique in, or the session when it has no workspace.
    pub owner: String,
    pub rule_no: i64,
    pub revision: i64,
    pub session_id: String,
    pub scope: UserRuleScope,
    pub active: bool,
    pub text: String,
    pub source_session_id: String,
    pub source_seq: i64,
    /// The sentence of the user message that made this change.
    pub source_text: String,
    pub created_at: String,
}

impl UserRuleRow {
    /// The id shown to the user and the model.
    pub fn id(&self) -> String {
        format!("r{}", self.rule_no)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserRuleChange {
    Create {
        scope: UserRuleScope,
        text: String,
        source_text: String,
    },
    Revise {
        rule_no: i64,
        text: String,
        source_text: String,
    },
    Revoke {
        rule_no: i64,
        source_text: String,
    },
}

const COLUMNS: &str = "owner, rule_no, revision, session_id, scope, status, text, \
    source_session_id, source_seq, source_text, created_at";

fn map_rule(row: &rusqlite::Row<'_>) -> rusqlite::Result<UserRuleRow> {
    Ok(UserRuleRow {
        owner: row.get(0)?,
        rule_no: row.get(1)?,
        revision: row.get(2)?,
        session_id: row.get(3)?,
        scope: if row.get::<_, String>(4)? == "workspace" {
            UserRuleScope::Workspace
        } else {
            UserRuleScope::Session
        },
        active: row.get::<_, String>(5)? == "active",
        text: row.get(6)?,
        source_session_id: row.get(7)?,
        source_seq: row.get(8)?,
        source_text: row.get(9)?,
        created_at: row.get(10)?,
    })
}

/// The newest revision of every rule `session_id` is under, revoked ones included, oldest rule first.
fn current(conn: &Connection, owner: &str, session_id: &str) -> Result<Vec<UserRuleRow>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM user_rules AS r \
         WHERE r.owner = ?1 AND (r.scope = 'workspace' OR r.session_id = ?2) \
           AND r.revision = (SELECT MAX(n.revision) FROM user_rules AS n \
                             WHERE n.owner = r.owner AND n.rule_no = r.rule_no) \
         ORDER BY r.rule_no ASC"
    );
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(error) if error.to_string().contains("no such table") => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let rows = stmt.query_map(rusqlite::params![owner, session_id], map_rule)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn insert(conn: &Connection, row: &UserRuleRow) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO user_rules ({COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
        ),
        rusqlite::params![
            row.owner,
            row.rule_no,
            row.revision,
            row.session_id,
            row.scope.as_str(),
            if row.active { "active" } else { "revoked" },
            row.text,
            row.source_session_id,
            row.source_seq,
            row.source_text,
            row.created_at,
        ],
    )?;
    Ok(())
}

/// Whether the stored event at `seq` is a message the user wrote.
fn is_user_message(conn: &Connection, session_id: &str, seq: i64) -> Result<bool> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload_json FROM events \
             WHERE session_id = ?1 AND seq = ?2 AND kind = 'userMessageSubmitted'",
            rusqlite::params![session_id, seq],
            |row| row.get(0),
        )
        .optional()?;
    Ok(payload
        .and_then(|payload| serde_json::from_str::<serde_json::Value>(&payload).ok())
        .is_some_and(|event| event["trust"]["trust"].as_str() == Some("user")))
}

impl Storage {
    /// Apply the changes one user message makes, all or none. Returns the revisions written. A
    /// message applied before changes nothing, so a retried admission is safe. A revise or revoke of
    /// a rule that is not active for the session, and a create that repeats an active rule, are
    /// skipped.
    pub fn apply_user_rule_changes(
        &mut self,
        owner: &str,
        session_id: &str,
        source_seq: i64,
        changes: &[UserRuleChange],
        created_at: &str,
    ) -> Result<Vec<UserRuleRow>> {
        if changes.is_empty() {
            return Ok(Vec::new());
        }
        self.conn.execute_batch(USER_RULES_SQL)?;
        let tx = rightkit_db::write_txn(&mut self.conn)?;
        if !is_user_message(&tx, session_id, source_seq)? {
            return Err(StorageError::NotFound(format!(
                "user message {source_seq} of session {session_id}: a rule change needs one"
            )));
        }
        let applied: i64 = tx.query_row(
            "SELECT count(*) FROM user_rules WHERE source_session_id = ?1 AND source_seq = ?2",
            rusqlite::params![session_id, source_seq],
            |row| row.get(0),
        )?;
        if applied > 0 {
            return Ok(Vec::new());
        }
        // Secrets never reach disk (A195), here as in the event log.
        let clean = |text: &str| {
            rightkit_agent_engine_protocol::secret_scan::redact_irreversible(text).into_owned()
        };
        let mut written = Vec::new();
        for change in changes {
            let now = current(&tx, owner, session_id)?;
            let next = match change {
                UserRuleChange::Create {
                    scope,
                    text,
                    source_text,
                } => {
                    let text = clean(text);
                    if now.iter().any(|rule| {
                        rule.active && rule.scope == *scope && rule.text.eq_ignore_ascii_case(&text)
                    }) {
                        continue;
                    }
                    let rule_no: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(rule_no), 0) + 1 FROM user_rules WHERE owner = ?1",
                        [owner],
                        |row| row.get(0),
                    )?;
                    UserRuleRow {
                        owner: owner.to_string(),
                        rule_no,
                        revision: 1,
                        session_id: session_id.to_string(),
                        scope: *scope,
                        active: true,
                        text,
                        source_session_id: session_id.to_string(),
                        source_seq,
                        source_text: clean(source_text),
                        created_at: created_at.to_string(),
                    }
                }
                UserRuleChange::Revise {
                    rule_no,
                    source_text,
                    ..
                }
                | UserRuleChange::Revoke {
                    rule_no,
                    source_text,
                } => {
                    let Some(rule) = now
                        .into_iter()
                        .find(|rule| rule.active && rule.rule_no == *rule_no)
                    else {
                        continue;
                    };
                    let (active, text) = match change {
                        UserRuleChange::Revise { text, .. } => (true, clean(text)),
                        _ => (false, rule.text.clone()),
                    };
                    UserRuleRow {
                        revision: rule.revision + 1,
                        active,
                        text,
                        source_session_id: session_id.to_string(),
                        source_seq,
                        source_text: clean(source_text),
                        created_at: created_at.to_string(),
                        ..rule
                    }
                }
            };
            insert(&tx, &next)?;
            written.push(next);
        }
        tx.commit()?;
        Ok(written)
    }

    /// The newest revision of every rule the session is under, revoked ones included.
    pub fn user_rules(&self, owner: &str, session_id: &str) -> Result<Vec<UserRuleRow>> {
        current(&self.conn, owner, session_id)
    }
}

impl crate::StoragePool {
    /// [`Storage::user_rules`] through the read pool, without the writer lock.
    pub fn user_rules(&self, owner: &str, session_id: &str) -> Result<Vec<UserRuleRow>> {
        let conn = self.get()?;
        current(&conn, owner, session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_event(trust: &str) -> String {
        serde_json::json!({
            "$kind": "userMessageSubmitted",
            "text": "always use tabs",
            "trust": { "trust": trust, "source": "daemon.postMessage" },
        })
        .to_string()
    }

    fn storage() -> Storage {
        let mut storage = Storage::open_in_memory().expect("storage");
        for session in ["a", "b"] {
            for _ in 0..4 {
                storage
                    .append_event(session, "userMessageSubmitted", &user_event("user"))
                    .expect("append");
            }
        }
        storage
    }

    fn create(scope: UserRuleScope, text: &str) -> UserRuleChange {
        UserRuleChange::Create {
            scope,
            text: text.into(),
            source_text: text.into(),
        }
    }

    fn active(storage: &Storage, session: &str) -> Vec<String> {
        storage
            .user_rules("/ws", session)
            .expect("rules")
            .into_iter()
            .filter(|rule| rule.active)
            .map(|rule| format!("{}.{} {}", rule.id(), rule.revision, rule.text))
            .collect()
    }

    #[test]
    fn a_rule_is_created_revised_and_revoked_with_its_source() {
        let mut storage = storage();
        storage
            .apply_user_rule_changes(
                "/ws",
                "a",
                1,
                &[create(UserRuleScope::Session, "use tabs")],
                "t",
            )
            .expect("create");
        assert_eq!(active(&storage, "a"), ["r1.1 use tabs"]);
        storage
            .apply_user_rule_changes(
                "/ws",
                "a",
                2,
                &[UserRuleChange::Revise {
                    rule_no: 1,
                    text: "use spaces".into(),
                    source_text: "change rule r1 to use spaces".into(),
                }],
                "t",
            )
            .expect("revise");
        assert_eq!(active(&storage, "a"), ["r1.2 use spaces"]);
        let revoked = storage
            .apply_user_rule_changes(
                "/ws",
                "a",
                3,
                &[UserRuleChange::Revoke {
                    rule_no: 1,
                    source_text: "revoke rule r1".into(),
                }],
                "t",
            )
            .expect("revoke");
        assert_eq!((revoked[0].revision, revoked[0].source_seq), (3, 3));
        assert!(active(&storage, "a").is_empty());
        assert_eq!(storage.user_rules("/ws", "a").expect("rules").len(), 1);
    }

    #[test]
    fn a_change_without_a_user_message_behind_it_is_refused() {
        let mut storage = storage();
        let tool = storage
            .append_event("a", "toolResultAdded", &user_event("user"))
            .expect("append");
        let relayed = storage
            .append_event("a", "userMessageSubmitted", &user_event("toolUntrusted"))
            .expect("append");
        for seq in [tool, relayed, 99] {
            assert!(storage
                .apply_user_rule_changes(
                    "/ws",
                    "a",
                    seq,
                    &[create(UserRuleScope::Session, "x")],
                    "t"
                )
                .is_err());
        }
        assert!(active(&storage, "a").is_empty());
    }

    #[test]
    fn a_retried_message_changes_nothing() {
        let mut storage = storage();
        let change = [create(UserRuleScope::Session, "use tabs")];
        assert_eq!(
            storage
                .apply_user_rule_changes("/ws", "a", 1, &change, "t")
                .expect("first")
                .len(),
            1
        );
        assert!(storage
            .apply_user_rule_changes("/ws", "a", 1, &change, "t")
            .expect("again")
            .is_empty());
        // The same rule in a later message is not stored twice.
        assert!(storage
            .apply_user_rule_changes("/ws", "a", 2, &change, "t")
            .expect("repeat")
            .is_empty());
    }

    #[test]
    fn a_session_rule_stays_in_its_session_and_a_workspace_rule_does_not() {
        let mut storage = storage();
        storage
            .apply_user_rule_changes(
                "/ws",
                "a",
                1,
                &[
                    create(UserRuleScope::Session, "session rule"),
                    create(UserRuleScope::Workspace, "workspace rule"),
                ],
                "t",
            )
            .expect("create");
        assert_eq!(active(&storage, "b"), ["r2.1 workspace rule"]);
        // Session b cannot revoke a rule it is not under.
        assert!(storage
            .apply_user_rule_changes(
                "/ws",
                "b",
                1,
                &[UserRuleChange::Revoke {
                    rule_no: 1,
                    source_text: "revoke rule r1".into()
                }],
                "t"
            )
            .expect("skip")
            .is_empty());
        assert_eq!(active(&storage, "a").len(), 2);
    }

    #[test]
    fn a_revoked_rule_is_still_revoked_after_a_reopen() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("rules.sqlite");
        {
            let mut storage = Storage::open(&path).expect("open");
            for _ in 0..2 {
                storage
                    .append_event("a", "userMessageSubmitted", &user_event("user"))
                    .expect("append");
            }
            storage
                .apply_user_rule_changes(
                    "/ws",
                    "a",
                    1,
                    &[create(UserRuleScope::Session, "use tabs")],
                    "t",
                )
                .expect("create");
            storage
                .apply_user_rule_changes(
                    "/ws",
                    "a",
                    2,
                    &[UserRuleChange::Revoke {
                        rule_no: 1,
                        source_text: "revoke rule r1".into(),
                    }],
                    "t",
                )
                .expect("revoke");
        }
        let storage = Storage::open(&path).expect("reopen");
        assert!(active(&storage, "a").is_empty());
        assert!(!storage.user_rules("/ws", "a").expect("rules")[0].active);
    }
}
