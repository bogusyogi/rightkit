//! The one grant record (Grants decision, 7 December 2026, rightkit#2126): what each caller may do,
//! held here and nowhere else. A grant names the caller's permission level, the scopes it may act in,
//! the tool patterns it may call and the skills enabled for it, and it is revocable. Every change is
//! reported to the [`GrantJournal`]s as a content-free [`GrantEvent`].
//!
//! Other crates read grants through [`GrantView`] and never keep their own copy: the agent gateway
//! keeps pairing, keys and transport, and its levels and scopes are views of these grants.
//! [`Toolbox::allow_grant`](crate::Toolbox::allow_grant) applies a grant's tool patterns to a toolbox.
//!
//! The record lives in the host's database; `SqliteGrants` (feature `grants-sqlite`) stores it in
//! the tables of [`GRANTS_SCHEMA`] on a connection the host passes in.

use serde::Serialize;
use std::sync::Arc;

/// A skill enabled for a caller, pinned to one version and content digest. It grants no tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillGrant {
    pub skill: String,
    pub version: u32,
    pub digest: String,
    pub enabled_at: i64,
}

/// One caller's grant. Lists are sorted and free of duplicates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Grant {
    pub caller: String,
    /// The caller's permission level, as its host names it (for example `read` or `act`).
    pub level: String,
    /// What it may act in (accounts, folders).
    pub scopes: Vec<String>,
    /// The tool patterns it may call (`*`, `prefix*` or an exact name).
    pub tools: Vec<String>,
    pub skills: Vec<SkillGrant>,
    pub granted_at: i64,
    pub revoked_at: Option<i64>,
}

impl Grant {
    /// A revoked grant allows nothing.
    pub fn is_active(&self) -> bool {
        self.revoked_at.is_none()
    }

    /// True when the grant is active and lists `scope`.
    pub fn allows_scope(&self, scope: &str) -> bool {
        self.is_active() && self.scopes.iter().any(|s| s == scope)
    }
}

/// Read-only access to the grant record. This is the only way another crate sees a grant.
pub trait GrantView {
    /// The caller's grant, revoked or not; `None` when it has never been granted.
    fn grant(&self, caller: &str) -> Result<Option<Grant>, String>;
    /// Every grant, oldest first.
    fn grants(&self) -> Result<Vec<Grant>, String>;
}

/// What changed in a grant. Carries ids, names and counts only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum GrantChange {
    Created { level: String },
    Level { level: String },
    Scopes { count: usize },
    Tools { count: usize },
    SkillEnabled { skill: String, version: u32 },
    SkillDisabled { skill: String },
    Revoked,
}

/// One change to the grant record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrantEvent {
    pub caller: String,
    pub at: i64,
    #[serde(flatten)]
    pub change: GrantChange,
}

impl GrantEvent {
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

/// Receives every grant change.
pub trait GrantJournal: Send + Sync {
    fn record(&self, event: &GrantEvent);
}

/// The grant journals a store reports to.
#[derive(Clone, Default)]
pub struct GrantJournals(Vec<Arc<dyn GrantJournal>>);

impl GrantJournals {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, journal: Arc<dyn GrantJournal>) -> &mut Self {
        self.0.push(journal);
        self
    }

    pub fn record(&self, caller: &str, at: i64, change: GrantChange) {
        let event = GrantEvent {
            caller: caller.to_string(),
            at,
            change,
        };
        for journal in &self.0 {
            journal.record(&event);
        }
    }
}

impl std::fmt::Debug for GrantJournals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GrantJournals({})", self.0.len())
    }
}

/// Control characters and the invisible or direction-changing ones a grant entry must not carry.
fn invisible_or_control(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{00AD}'
                | '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

fn visible(value: &str, max: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max && !value.chars().any(invisible_or_control)
}

/// Check a caller id: 1 to 128 visible characters.
pub fn check_caller(caller: &str) -> Result<(), String> {
    if visible(caller, 128) {
        Ok(())
    } else {
        Err("caller must be 1 to 128 visible characters".into())
    }
}

/// Check a level name: 1 to 32 visible characters.
pub fn check_level(level: &str) -> Result<(), String> {
    if visible(level, 32) {
        Ok(())
    } else {
        Err("level must be 1 to 32 visible characters".into())
    }
}

/// Check and normalise a list of scopes or tool patterns: each 1 to `max` visible characters;
/// returned sorted without duplicates.
pub fn normalise_list(items: &[String], what: &str, max: usize) -> Result<Vec<String>, String> {
    if items.iter().any(|item| !visible(item, max)) {
        return Err(format!("{what} must be 1 to {max} visible characters"));
    }
    let mut out = items.to_vec();
    out.sort();
    out.dedup();
    Ok(out)
}

/// Check a skill id and digest.
pub fn check_skill(skill: &str, digest: &str) -> Result<(), String> {
    if !visible(skill, 128) {
        return Err("skill id must be 1 to 128 visible characters".into());
    }
    if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("skill digest must be 64 hexadecimal characters".into());
    }
    Ok(())
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The tables of the grant record. The host runs these once (each is `IF NOT EXISTS`).
pub const GRANTS_SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS tool_grants(caller TEXT PRIMARY KEY NOT NULL, level TEXT NOT NULL, granted_at INTEGER NOT NULL, revoked_at INTEGER)",
    "CREATE TABLE IF NOT EXISTS tool_grant_scopes(caller TEXT NOT NULL, scope TEXT NOT NULL, PRIMARY KEY(caller, scope))",
    "CREATE TABLE IF NOT EXISTS tool_grant_tools(caller TEXT NOT NULL, pattern TEXT NOT NULL, PRIMARY KEY(caller, pattern))",
    "CREATE TABLE IF NOT EXISTS tool_grant_skills(caller TEXT NOT NULL, skill TEXT NOT NULL, version INTEGER NOT NULL, digest TEXT NOT NULL, enabled_at INTEGER NOT NULL, PRIMARY KEY(caller, skill))",
];

#[cfg(feature = "grants-sqlite")]
pub use sqlite::SqliteGrants;

#[cfg(feature = "grants-sqlite")]
mod sqlite {
    use super::{
        check_caller, check_level, check_skill, normalise_list, now_ms, Grant, GrantChange,
        GrantJournals, GrantView, SkillGrant, GRANTS_SCHEMA,
    };
    use rightkit_db::rusqlite::{params, Connection, OptionalExtension};

    /// The grant record in the host's SQLite database. Writes run in one transaction each.
    pub struct SqliteGrants<'c> {
        conn: &'c Connection,
        journals: GrantJournals,
    }

    impl<'c> SqliteGrants<'c> {
        pub fn new(conn: &'c Connection) -> Self {
            Self {
                conn,
                journals: GrantJournals::new(),
            }
        }

        /// Report every change to `journals`.
        pub fn with_journals(mut self, journals: GrantJournals) -> Self {
            self.journals = journals;
            self
        }

        /// Create the tables of [`GRANTS_SCHEMA`] if they are missing.
        pub fn ensure_schema(&self) -> Result<(), String> {
            for ddl in GRANTS_SCHEMA {
                self.conn
                    .execute(ddl, [])
                    .map_err(|e| format!("grant schema: {e}"))?;
            }
            Ok(())
        }

        fn exists(&self, caller: &str) -> Result<bool, String> {
            let row: Option<i64> = self
                .conn
                .query_row(
                    "SELECT 1 FROM tool_grants WHERE caller = ?1",
                    [caller],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| format!("grant: {e}"))?;
            Ok(row.is_some())
        }

        /// Create the caller's grant at `level` with no scopes, tools or skills.
        /// Refused if the caller already has a grant.
        pub fn create(&self, caller: &str, level: &str) -> Result<(), String> {
            check_caller(caller)?;
            check_level(level)?;
            if self.exists(caller)? {
                return Err("caller already has a grant".into());
            }
            let at = now_ms();
            self.conn
                .execute(
                    "INSERT INTO tool_grants(caller, level, granted_at) VALUES(?1, ?2, ?3)",
                    params![caller, level, at],
                )
                .map_err(|e| format!("create grant: {e}"))?;
            self.journals.record(
                caller,
                at,
                GrantChange::Created {
                    level: level.to_string(),
                },
            );
            Ok(())
        }

        /// Copy a whole grant in, keeping its times (for a one-time migration from another table).
        /// Refused if the caller already has a grant.
        pub fn import(&self, grant: &Grant) -> Result<(), String> {
            check_caller(&grant.caller)?;
            check_level(&grant.level)?;
            let scopes = normalise_list(&grant.scopes, "scope", 256)?;
            let tools = normalise_list(&grant.tools, "tool pattern", 128)?;
            for s in &grant.skills {
                check_skill(&s.skill, &s.digest)?;
            }
            if self.exists(&grant.caller)? {
                return Err("caller already has a grant".into());
            }
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("import grant: {e}"))?;
            tx.execute(
                "INSERT INTO tool_grants(caller, level, granted_at, revoked_at) VALUES(?1, ?2, ?3, ?4)",
                params![grant.caller, grant.level, grant.granted_at, grant.revoked_at],
            )
            .map_err(|e| format!("import grant: {e}"))?;
            for s in &scopes {
                tx.execute(
                    "INSERT INTO tool_grant_scopes(caller, scope) VALUES(?1, ?2)",
                    params![grant.caller, s],
                )
                .map_err(|e| format!("import grant: {e}"))?;
            }
            for t in &tools {
                tx.execute(
                    "INSERT INTO tool_grant_tools(caller, pattern) VALUES(?1, ?2)",
                    params![grant.caller, t],
                )
                .map_err(|e| format!("import grant: {e}"))?;
            }
            for s in &grant.skills {
                tx.execute(
                    "INSERT OR REPLACE INTO tool_grant_skills(caller, skill, version, digest, enabled_at) VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![grant.caller, s.skill, s.version, s.digest, s.enabled_at],
                )
                .map_err(|e| format!("import grant: {e}"))?;
            }
            tx.commit().map_err(|e| format!("import grant: {e}"))?;
            self.journals.record(
                &grant.caller,
                now_ms(),
                GrantChange::Created {
                    level: grant.level.clone(),
                },
            );
            Ok(())
        }

        /// Set the caller's level.
        pub fn set_level(&self, caller: &str, level: &str) -> Result<(), String> {
            check_level(level)?;
            let n = self
                .conn
                .execute(
                    "UPDATE tool_grants SET level = ?2 WHERE caller = ?1",
                    params![caller, level],
                )
                .map_err(|e| format!("set level: {e}"))?;
            if n == 0 {
                return Err("no such grant".into());
            }
            self.journals.record(
                caller,
                now_ms(),
                GrantChange::Level {
                    level: level.to_string(),
                },
            );
            Ok(())
        }

        fn replace_list(
            &self,
            caller: &str,
            table: &str,
            column: &str,
            items: &[String],
        ) -> Result<(), String> {
            let tx = self
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("set {column}: {e}"))?;
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM tool_grants WHERE caller = ?1",
                    [caller],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| format!("set {column}: {e}"))?;
            if exists.is_none() {
                return Err("no such grant".into());
            }
            tx.execute(&format!("DELETE FROM {table} WHERE caller = ?1"), [caller])
                .map_err(|e| format!("set {column}: {e}"))?;
            for item in items {
                tx.execute(
                    &format!("INSERT OR IGNORE INTO {table}(caller, {column}) VALUES(?1, ?2)"),
                    params![caller, item],
                )
                .map_err(|e| format!("set {column}: {e}"))?;
            }
            tx.commit().map_err(|e| format!("set {column}: {e}"))
        }

        /// Replace the caller's scopes.
        pub fn set_scopes(&self, caller: &str, scopes: &[String]) -> Result<(), String> {
            let scopes = normalise_list(scopes, "scope", 256)?;
            self.replace_list(caller, "tool_grant_scopes", "scope", &scopes)?;
            self.journals.record(
                caller,
                now_ms(),
                GrantChange::Scopes {
                    count: scopes.len(),
                },
            );
            Ok(())
        }

        /// Replace the caller's tool patterns.
        pub fn set_tools(&self, caller: &str, tools: &[String]) -> Result<(), String> {
            let tools = normalise_list(tools, "tool pattern", 128)?;
            self.replace_list(caller, "tool_grant_tools", "pattern", &tools)?;
            self.journals
                .record(caller, now_ms(), GrantChange::Tools { count: tools.len() });
            Ok(())
        }

        /// Enable `skill` at `version`, pinned to `digest`, replacing an earlier row for it.
        /// Refused for a revoked or missing grant. Adds no tool.
        pub fn enable_skill(
            &self,
            caller: &str,
            skill: &str,
            version: u32,
            digest: &str,
        ) -> Result<(), String> {
            check_skill(skill, digest)?;
            let active: Option<i64> = self
                .conn
                .query_row(
                    "SELECT 1 FROM tool_grants WHERE caller = ?1 AND revoked_at IS NULL",
                    [caller],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| format!("enable skill: {e}"))?;
            if active.is_none() {
                return Err("no such grant".into());
            }
            let at = now_ms();
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO tool_grant_skills(caller, skill, version, digest, enabled_at) VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![caller, skill, version, digest, at],
                )
                .map_err(|e| format!("enable skill: {e}"))?;
            self.journals.record(
                caller,
                at,
                GrantChange::SkillEnabled {
                    skill: skill.to_string(),
                    version,
                },
            );
            Ok(())
        }

        /// Disable `skill`. Idempotent.
        pub fn disable_skill(&self, caller: &str, skill: &str) -> Result<(), String> {
            let n = self
                .conn
                .execute(
                    "DELETE FROM tool_grant_skills WHERE caller = ?1 AND skill = ?2",
                    params![caller, skill],
                )
                .map_err(|e| format!("disable skill: {e}"))?;
            if n > 0 {
                self.journals.record(
                    caller,
                    now_ms(),
                    GrantChange::SkillDisabled {
                        skill: skill.to_string(),
                    },
                );
            }
            Ok(())
        }

        /// Revoke the grant: it allows nothing from now on. Idempotent; keeps the first time.
        pub fn revoke(&self, caller: &str) -> Result<(), String> {
            let at = now_ms();
            let n = self
                .conn
                .execute(
                    "UPDATE tool_grants SET revoked_at = COALESCE(revoked_at, ?2) WHERE caller = ?1",
                    params![caller, at],
                )
                .map_err(|e| format!("revoke grant: {e}"))?;
            if n == 0 {
                return Err("no such grant".into());
            }
            self.journals.record(caller, at, GrantChange::Revoked);
            Ok(())
        }

        fn list(&self, sql: &str, caller: &str) -> Result<Vec<String>, String> {
            let mut st = self.conn.prepare(sql).map_err(|e| format!("grant: {e}"))?;
            let rows = st
                .query_map([caller], |r| r.get::<_, String>(0))
                .map_err(|e| format!("grant: {e}"))?;
            rows.map(|r| r.map_err(|e| format!("grant: {e}"))).collect()
        }

        fn skills(&self, caller: &str) -> Result<Vec<SkillGrant>, String> {
            let mut st = self
                .conn
                .prepare(
                    "SELECT skill, version, digest, enabled_at FROM tool_grant_skills WHERE caller = ?1 ORDER BY skill",
                )
                .map_err(|e| format!("grant skills: {e}"))?;
            let rows = st
                .query_map([caller], |r| {
                    Ok(SkillGrant {
                        skill: r.get(0)?,
                        version: r.get(1)?,
                        digest: r.get(2)?,
                        enabled_at: r.get(3)?,
                    })
                })
                .map_err(|e| format!("grant skills: {e}"))?;
            rows.map(|r| r.map_err(|e| format!("grant skills: {e}")))
                .collect()
        }

        fn complete(
            &self,
            caller: String,
            level: String,
            granted_at: i64,
            revoked_at: Option<i64>,
        ) -> Result<Grant, String> {
            let scopes = self.list(
                "SELECT scope FROM tool_grant_scopes WHERE caller = ?1 ORDER BY scope",
                &caller,
            )?;
            let tools = self.list(
                "SELECT pattern FROM tool_grant_tools WHERE caller = ?1 ORDER BY pattern",
                &caller,
            )?;
            let skills = self.skills(&caller)?;
            Ok(Grant {
                caller,
                level,
                scopes,
                tools,
                skills,
                granted_at,
                revoked_at,
            })
        }
    }

    type Head = (String, String, i64, Option<i64>);

    impl GrantView for SqliteGrants<'_> {
        fn grant(&self, caller: &str) -> Result<Option<Grant>, String> {
            let head: Option<Head> = self
                .conn
                .query_row(
                    "SELECT caller, level, granted_at, revoked_at FROM tool_grants WHERE caller = ?1",
                    [caller],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| format!("grant: {e}"))?;
            match head {
                Some((caller, level, granted_at, revoked_at)) => {
                    Ok(Some(self.complete(caller, level, granted_at, revoked_at)?))
                }
                None => Ok(None),
            }
        }

        fn grants(&self) -> Result<Vec<Grant>, String> {
            let heads: Vec<Head> = {
                let mut st = self
                    .conn
                    .prepare(
                        "SELECT caller, level, granted_at, revoked_at FROM tool_grants ORDER BY granted_at, rowid",
                    )
                    .map_err(|e| format!("grants: {e}"))?;
                let rows = st
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .map_err(|e| format!("grants: {e}"))?;
                rows.map(|r| r.map_err(|e| format!("grants: {e}")))
                    .collect::<Result<_, _>>()?
            };
            heads
                .into_iter()
                .map(|(caller, level, granted_at, revoked_at)| {
                    self.complete(caller, level, granted_at, revoked_at)
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_checked_sorted_and_deduplicated() {
        let got = normalise_list(
            &["b".to_string(), "a".to_string(), "b".to_string()],
            "scope",
            8,
        );
        assert_eq!(got, Ok(vec!["a".to_string(), "b".to_string()]));
        assert!(normalise_list(&[String::new()], "scope", 8).is_err());
        assert!(normalise_list(&["a\u{200B}".to_string()], "scope", 8).is_err());
        assert!(normalise_list(&["123456789".to_string()], "scope", 8).is_err());
    }

    #[test]
    fn skills_need_a_hex_digest() {
        assert!(check_skill("notes", &"a".repeat(64)).is_ok());
        assert!(check_skill("notes", "abc").is_err());
        assert!(check_skill("", &"a".repeat(64)).is_err());
    }

    #[test]
    fn a_revoked_grant_allows_no_scope() {
        let mut grant = Grant {
            caller: "agent-1".into(),
            level: "read".into(),
            scopes: vec!["inbox".into()],
            tools: vec!["mail.*".into()],
            skills: vec![],
            granted_at: 1,
            revoked_at: None,
        };
        assert!(grant.allows_scope("inbox"));
        assert!(!grant.allows_scope("drafts"));
        grant.revoked_at = Some(2);
        assert!(!grant.is_active());
        assert!(!grant.allows_scope("inbox"));
    }

    #[test]
    fn events_are_content_free_json() {
        let event = GrantEvent {
            caller: "agent-1".into(),
            at: 5,
            change: GrantChange::Tools { count: 2 },
        };
        assert_eq!(
            event.to_value(),
            serde_json::json!({"caller": "agent-1", "at": 5, "change": "tools", "count": 2})
        );
        let revoked = GrantEvent {
            caller: "agent-1".into(),
            at: 6,
            change: GrantChange::Revoked,
        };
        assert_eq!(
            revoked.to_value(),
            serde_json::json!({"caller": "agent-1", "at": 6, "change": "revoked"})
        );
    }

    #[cfg(feature = "grants-sqlite")]
    mod sqlite_store {
        use super::super::*;
        use rightkit_db::rusqlite::Connection;
        use std::sync::Mutex;

        #[derive(Default)]
        struct Seen(Mutex<Vec<serde_json::Value>>);
        impl GrantJournal for Seen {
            fn record(&self, event: &GrantEvent) {
                self.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(event.to_value());
            }
        }

        #[test]
        fn one_record_read_set_and_revoke() -> Result<(), String> {
            let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
            let seen = Arc::new(Seen::default());
            let mut journals = GrantJournals::new();
            journals.add(seen.clone());
            let store = SqliteGrants::new(&conn).with_journals(journals);
            store.ensure_schema()?;
            store.ensure_schema()?;
            assert_eq!(store.grant("agent-1")?, None);
            store.create("agent-1", "read")?;
            assert!(store.create("agent-1", "read").is_err());
            store.set_level("agent-1", "act")?;
            store.set_scopes("agent-1", &["work".into(), "home".into(), "work".into()])?;
            store.set_tools("agent-1", &["mail.*".into()])?;
            let digest = "ab".repeat(32);
            store.enable_skill("agent-1", "triage", 2, &digest)?;
            let grant = store.grant("agent-1")?.ok_or("missing grant")?;
            assert_eq!(grant.level, "act");
            assert_eq!(grant.scopes, vec!["home".to_string(), "work".to_string()]);
            assert_eq!(grant.tools, vec!["mail.*".to_string()]);
            assert_eq!(grant.skills.len(), 1);
            assert!(grant.is_active());
            store.disable_skill("agent-1", "triage")?;
            store.disable_skill("agent-1", "triage")?;
            store.revoke("agent-1")?;
            let first = store.grant("agent-1")?.ok_or("missing grant")?.revoked_at;
            store.revoke("agent-1")?;
            let again = store.grant("agent-1")?.ok_or("missing grant")?.revoked_at;
            assert!(first.is_some());
            assert_eq!(first, again);
            assert!(store.enable_skill("agent-1", "triage", 2, &digest).is_err());
            assert!(store.set_level("nobody", "read").is_err());
            assert!(store.set_tools("nobody", &[]).is_err());
            assert_eq!(store.grants()?.len(), 1);
            let changes: Vec<String> = seen
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|v| v["change"].as_str().unwrap_or("").to_string())
                .collect();
            assert_eq!(
                changes,
                vec![
                    "created",
                    "level",
                    "scopes",
                    "tools",
                    "skill_enabled",
                    "skill_disabled",
                    "revoked",
                    "revoked"
                ]
            );
            Ok(())
        }

        #[test]
        fn import_keeps_times_and_refuses_a_second_copy() -> Result<(), String> {
            let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
            let store = SqliteGrants::new(&conn);
            store.ensure_schema()?;
            let grant = Grant {
                caller: "agent-2".into(),
                level: "read".into(),
                scopes: vec!["b".into(), "a".into()],
                tools: vec!["notes.read".into()],
                skills: vec![SkillGrant {
                    skill: "summarise".into(),
                    version: 1,
                    digest: "cd".repeat(32),
                    enabled_at: 7,
                }],
                granted_at: 3,
                revoked_at: Some(9),
            };
            store.import(&grant)?;
            assert!(store.import(&grant).is_err());
            let back = store.grant("agent-2")?.ok_or("missing grant")?;
            assert_eq!(back.granted_at, 3);
            assert_eq!(back.revoked_at, Some(9));
            assert_eq!(back.scopes, vec!["a".to_string(), "b".to_string()]);
            assert_eq!(back.skills, grant.skills);
            Ok(())
        }
    }
}
