//! Agent registry: several named agents, each with a pairing key stored only as a SHA-256 hash.
//! All functions take a connection, so the caller picks the gated writer or reader. Nothing here
//! returns a key hash.
//!
//! This crate keeps pairing, keys and transport. What an agent may do (its level, scopes, tools
//! and enabled skills) is a view of its grant in `rightkit-agent-tools`, the one grant record
//! (Grants decision, 7 December 2026, rightkit#2126): the agent id is the grant's caller, and every
//! setter here writes through to that grant. Nothing about access is stored in this crate's rows.
//!
//! The host owns the `agents(id, name, key_hash, created_at, revoked_at)` table and runs
//! [`migrate_to_grants`] once at start-up, after its own schema: it creates the grant tables
//! (`rightkit_agent_tools::grants::GRANTS_SCHEMA`), moves any earlier `profile` column and
//! `agent_accounts`, `agent_tools` and `agent_skills` rows into grants, and drops them.

use crate::gate::Level;
use rightkit_agent_tools::grants::{Grant, GrantView, SkillGrant, SqliteGrants};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use rightkit_fs::digest::sha256_bytes;

pub use rightkit_agent_tools::grants::GRANTS_SCHEMA;

/// An agent as the gate sees it. No key, no hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent<P> {
    pub id: String,
    pub name: String,
    pub profile: P,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
    /// What it may act in (accounts, folders), sorted.
    pub scopes: Vec<String>,
}

/// Result of presenting a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verified<P> {
    Agent(Agent<P>),
    /// Key matched an agent that has been revoked.
    Revoked {
        id: String,
        name: String,
    },
    Unknown,
}

pub fn hash_key(key: &str) -> String {
    sha256_bytes(key.as_bytes())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("random: {e}"))?;
    Ok(b)
}

/// Control characters and the invisible or direction-changing ones (zero-width, bidi
/// overrides, soft hyphen, line and paragraph separators) a name or header must not carry.
pub fn invisible_or_control(c: char) -> bool {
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

/// Create an agent at level [`Level::LOWEST`] with no scopes. Returns the new id and the
/// pairing key. The key is shown once and never stored.
pub fn create_agent<P: Level>(conn: &Connection, name: &str) -> Result<(String, String), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("agent name must be 1 to 80 characters".into());
    }
    if name.chars().any(invisible_or_control) {
        return Err("agent name must not contain control or invisible characters".into());
    }
    let key = rightkit_crypto::base64url_encode(&random_bytes::<32>()?);
    let id = rightkit_crypto::base64url_encode(&random_bytes::<12>()?);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("create agent: {e}"))?;
    tx.execute(
        "INSERT INTO agents(id, name, key_hash, created_at) VALUES(?1, ?2, ?3, ?4)",
        params![id, name, hash_key(&key), crate::now_ms()],
    )
    .map_err(|e| format!("create agent: {e}"))?;
    SqliteGrants::new(&tx).create(&id, P::LOWEST.as_str())?;
    tx.commit().map_err(|e| format!("create agent: {e}"))?;
    Ok((id, key))
}

/// The agent's grant (the view this crate reads access from). An agent with no grant has none.
fn grant_of(conn: &Connection, agent_id: &str) -> Result<Option<Grant>, String> {
    SqliteGrants::new(conn).grant(agent_id)
}

fn require_agent(conn: &Connection, id: &str) -> Result<(), String> {
    let exists: Option<i64> = conn
        .query_row("SELECT 1 FROM agents WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("agents: {e}"))?;
    if exists.is_none() {
        return Err("no such agent".into());
    }
    Ok(())
}

/// The agent's grant, created at [`Level::LOWEST`] if the agent has none yet.
fn ensure_grant<P: Level>(conn: &Connection, id: &str) -> Result<(), String> {
    require_agent(conn, id)?;
    let store = SqliteGrants::new(conn);
    if store.grant(id)?.is_none() {
        store.create(id, P::LOWEST.as_str())?;
    }
    Ok(())
}

type Row = (String, String, String, i64, Option<i64>);

fn read_rows(conn: &Connection, filter_id: Option<&str>) -> Result<Vec<Row>, String> {
    let mut st = conn
        .prepare(
            "SELECT id, name, key_hash, created_at, revoked_at FROM agents
             WHERE (?1 IS NULL OR id = ?1) ORDER BY created_at, rowid",
        )
        .map_err(|e| format!("agents: {e}"))?;
    let rows = st
        .query_map([filter_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|e| format!("agents: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("agents: {e}")))
        .collect()
}

fn to_agent<P: Level>(conn: &Connection, row: Row) -> Result<Agent<P>, String> {
    let (id, name, _hash, created_at, revoked_at) = row;
    // An agent with no grant is at the lowest level with no scopes.
    let (profile, scopes) = match grant_of(conn, &id)? {
        Some(g) => (
            P::parse(&g.level).ok_or("unknown level in the agent's grant")?,
            g.scopes,
        ),
        None => (P::LOWEST, Vec::new()),
    };
    Ok(Agent {
        id,
        name,
        profile,
        created_at,
        revoked_at,
        scopes,
    })
}

/// All agents, oldest first. Never includes a key or hash.
pub fn list_agents<P: Level>(conn: &Connection) -> Result<Vec<Agent<P>>, String> {
    read_rows(conn, None)?
        .into_iter()
        .map(|r| to_agent(conn, r))
        .collect()
}

pub fn get_agent<P: Level>(conn: &Connection, id: &str) -> Result<Option<Agent<P>>, String> {
    match read_rows(conn, Some(id))?.into_iter().next() {
        Some(r) => Ok(Some(to_agent(conn, r)?)),
        None => Ok(None),
    }
}

/// Set the agent's level in its grant. Only the app's own settings call this; no request path does.
pub fn set_profile<P: Level>(conn: &Connection, id: &str, profile: P) -> Result<(), String> {
    ensure_grant::<P>(conn, id)?;
    SqliteGrants::new(conn).set_level(id, profile.as_str())
}

/// Replace the agent's allowed scopes in its grant.
pub fn set_scopes(conn: &Connection, id: &str, scopes: &[String]) -> Result<(), String> {
    require_agent(conn, id)?;
    let store = SqliteGrants::new(conn);
    if store.grant(id)?.is_none() {
        return Err("the agent has no grant; run migrate_to_grants".into());
    }
    store.set_scopes(id, scopes)
}

/// Revoke: the key stops working at once and the grant allows nothing. Idempotent; keeps the
/// first time.
pub fn revoke(conn: &Connection, id: &str) -> Result<(), String> {
    let n = conn
        .execute(
            "UPDATE agents SET revoked_at = COALESCE(revoked_at, ?2) WHERE id = ?1",
            params![id, crate::now_ms()],
        )
        .map_err(|e| format!("revoke: {e}"))?;
    if n == 0 {
        return Err("no such agent".into());
    }
    let store = SqliteGrants::new(conn);
    if store.grant(id)?.is_some() {
        store.revoke(id)?;
    }
    Ok(())
}

/// Check a presented key against every stored hash in constant time per hash.
/// The loop never exits early on a match, so timing does not reveal which row.
pub fn verify_key<P: Level>(conn: &Connection, key: &str) -> Result<Verified<P>, String> {
    let presented = hash_key(key);
    let mut hit: Option<Row> = None;
    for row in read_rows(conn, None)? {
        if rightkit_crypto::ct_eq(presented.as_bytes(), row.2.as_bytes()) {
            hit = Some(row);
        }
    }
    match hit {
        None => Ok(Verified::Unknown),
        Some(row) if row.4.is_some() => Ok(Verified::Revoked {
            id: row.0,
            name: row.1,
        }),
        Some(row) => Ok(Verified::Agent(to_agent(conn, row)?)),
    }
}

/// One agent's isolation identity: relative names for its own files, processes and private
/// memory, which the host resolves under its own data root. No path is stored or returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub agent_id: String,
    pub files: String,
    pub processes: String,
    pub memory: String,
}

/// The isolation identity of agent `agent_id`. Derived, never stored, so it cannot drift from the
/// agent row; the names come from a hash of the id (lowercase hex, safe on case-insensitive
/// file systems) and two agents never share one.
pub fn isolation_of(agent_id: &str) -> Isolation {
    let key: String = rightkit_fs::digest::sha256_bytes(agent_id.as_bytes())
        .chars()
        .take(32)
        .collect();
    Isolation {
        agent_id: agent_id.to_string(),
        files: format!("agents/{key}/files"),
        processes: format!("agents/{key}/processes"),
        memory: format!("agents/{key}/memory"),
    }
}

/// Replace the tools the agent may use, in its grant. An agent with no tool may use none.
pub fn set_tools(conn: &Connection, id: &str, tools: &[String]) -> Result<(), String> {
    for t in tools {
        if t.is_empty() || t.chars().count() > 128 || t.chars().any(invisible_or_control) {
            return Err("tool name must be 1 to 128 visible characters".into());
        }
    }
    require_agent(conn, id)?;
    let store = SqliteGrants::new(conn);
    if store.grant(id)?.is_none() {
        return Err("the agent has no grant; run migrate_to_grants".into());
    }
    store.set_tools(id, tools)
}

/// The tools the agent may use, sorted (a revoked agent's key no longer verifies, so the gate
/// never reaches this for it).
pub fn tools_of(conn: &Connection, id: &str) -> Result<Vec<String>, String> {
    Ok(grant_of(conn, id)?.map(|g| g.tools).unwrap_or_default())
}

/// The 0.3 table of each agent's tools. Tools now live in the agent's grant; a host that still
/// creates this table has it moved and dropped by [`migrate_to_grants`].
#[deprecated(
    since = "0.4.0",
    note = "tools live in the agent's grant; run migrate_to_grants"
)]
pub const AGENT_TOOLS_DDL: &str = "CREATE TABLE IF NOT EXISTS agent_tools(\
agent_id TEXT NOT NULL, tool TEXT NOT NULL, PRIMARY KEY(agent_id, tool))";

/// The 0.3 table of each agent's enabled skills. Skills now live in the agent's grant; a host
/// that still creates this table has it moved and dropped by [`migrate_to_grants`].
#[deprecated(
    since = "0.4.0",
    note = "skills live in the agent's grant; run migrate_to_grants"
)]
pub const AGENT_SKILLS_DDL: &str = "CREATE TABLE IF NOT EXISTS agent_skills(agent_id TEXT NOT NULL, skill TEXT NOT NULL, version INTEGER NOT NULL, digest TEXT NOT NULL, enabled_at INTEGER NOT NULL, PRIMARY KEY(agent_id, skill))";

/// A skill enabled for an agent, pinned to one version and digest. It grants no tool; the
/// agent's own tool list is the only grant of tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnabledSkill {
    pub skill: String,
    pub version: u32,
    pub digest: String,
    pub enabled_at: i64,
}

impl From<SkillGrant> for EnabledSkill {
    fn from(s: SkillGrant) -> Self {
        Self {
            skill: s.skill,
            version: s.version,
            digest: s.digest,
            enabled_at: s.enabled_at,
        }
    }
}

/// Enable `skill` at `version` for the agent, pinned to `digest`, replacing any earlier
/// enablement of that skill (a changed version is a new enablement the owner makes). Refused for
/// a revoked agent. Adds no tool.
pub fn enable_skill(
    conn: &Connection,
    id: &str,
    skill: &str,
    version: u32,
    digest: &str,
) -> Result<(), String> {
    if skill.is_empty() || skill.chars().count() > 128 || skill.chars().any(invisible_or_control) {
        return Err("skill id must be 1 to 128 visible characters".into());
    }
    if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("skill digest must be 64 hexadecimal characters".into());
    }
    let active: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM agents WHERE id = ?1 AND revoked_at IS NULL",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("enable skill: {e}"))?;
    if active.is_none() {
        return Err("no such agent".into());
    }
    SqliteGrants::new(conn)
        .enable_skill(id, skill, version, digest)
        .map_err(|e| {
            if e == "no such grant" {
                "no such agent".to_string()
            } else {
                e
            }
        })
}

/// Disable `skill` for the agent. Idempotent.
pub fn disable_skill(conn: &Connection, id: &str, skill: &str) -> Result<(), String> {
    SqliteGrants::new(conn).disable_skill(id, skill)
}

/// The skills enabled for the agent, sorted by skill id.
pub fn skills_of(conn: &Connection, id: &str) -> Result<Vec<EnabledSkill>, String> {
    Ok(grant_of(conn, id)?
        .map(|g| g.skills.into_iter().map(EnabledSkill::from).collect())
        .unwrap_or_default())
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    let row: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("migrate grants: {e}"))?;
    Ok(row.is_some())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut st = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("migrate grants: {e}"))?;
    let names = st
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("migrate grants: {e}"))?;
    for name in names {
        if name.map_err(|e| format!("migrate grants: {e}"))? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn old_list(conn: &Connection, sql: &str, id: &str) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare(sql)
        .map_err(|e| format!("migrate grants: {e}"))?;
    let rows = st
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(|e| format!("migrate grants: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("migrate grants: {e}")))
        .collect()
}

fn old_skills(conn: &Connection, id: &str) -> Result<Vec<SkillGrant>, String> {
    let mut st = conn
        .prepare(
            "SELECT skill, version, digest, enabled_at FROM agent_skills WHERE agent_id = ?1 ORDER BY skill",
        )
        .map_err(|e| format!("migrate grants: {e}"))?;
    let rows = st
        .query_map([id], |r| {
            Ok(SkillGrant {
                skill: r.get(0)?,
                version: r.get(1)?,
                digest: r.get(2)?,
                enabled_at: r.get(3)?,
            })
        })
        .map_err(|e| format!("migrate grants: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("migrate grants: {e}")))
        .collect()
}

/// What [`migrate_to_grants`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantMigration {
    /// Agents whose access moved into a new grant.
    pub moved: usize,
    /// Agents that already had a grant (left as they are).
    pub kept: usize,
    /// Old tables and columns dropped.
    pub dropped: Vec<String>,
}

/// Run once at start-up, on the writer, after the host's own schema. Creates the grant tables,
/// gives every agent a grant carrying exactly the access it had (the `profile` column and its
/// `agent_accounts`, `agent_tools` and `agent_skills` rows, with their times), then drops those
/// tables and the column so no access is stored outside the grant record. An agent with no old
/// level gets [`Level::LOWEST`]. Safe to run again, and to rerun after an interrupted run: agents
/// that already have a grant are skipped, and the drops happen last.
pub fn migrate_to_grants<P: Level>(conn: &Connection) -> Result<GrantMigration, String> {
    let store = SqliteGrants::new(conn);
    store.ensure_schema()?;
    let has_profile = column_exists(conn, "agents", "profile")?;
    let has_accounts = table_exists(conn, "agent_accounts")?;
    let has_tools = table_exists(conn, "agent_tools")?;
    let has_skills = table_exists(conn, "agent_skills")?;
    let mut out = GrantMigration::default();
    let rows: Vec<(String, String, i64, Option<i64>)> = {
        let sql = if has_profile {
            "SELECT id, profile, created_at, revoked_at FROM agents ORDER BY created_at, rowid"
        } else {
            "SELECT id, NULL, created_at, revoked_at FROM agents ORDER BY created_at, rowid"
        };
        let mut st = conn
            .prepare(sql)
            .map_err(|e| format!("migrate grants: {e}"))?;
        let mapped = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?
                        .unwrap_or_else(|| P::LOWEST.as_str().to_string()),
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(|e| format!("migrate grants: {e}"))?;
        mapped
            .map(|r| r.map_err(|e| format!("migrate grants: {e}")))
            .collect::<Result<_, _>>()?
    };
    for (id, level, created_at, revoked_at) in rows {
        if store.grant(&id)?.is_some() {
            out.kept += 1;
            continue;
        }
        if P::parse(&level).is_none() {
            return Err(format!("migrate grants: agent {id} has an unknown level"));
        }
        let scopes = if has_accounts {
            old_list(
                conn,
                "SELECT account_id FROM agent_accounts WHERE agent_id = ?1 ORDER BY account_id",
                &id,
            )?
        } else {
            Vec::new()
        };
        let tools = if has_tools {
            old_list(
                conn,
                "SELECT tool FROM agent_tools WHERE agent_id = ?1 ORDER BY tool",
                &id,
            )?
        } else {
            Vec::new()
        };
        let skills = if has_skills {
            old_skills(conn, &id)?
        } else {
            Vec::new()
        };
        store.import(&Grant {
            caller: id,
            level,
            scopes,
            tools,
            skills,
            granted_at: created_at,
            revoked_at,
        })?;
        out.moved += 1;
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("migrate grants: {e}"))?;
    for (present, table) in [
        (has_accounts, "agent_accounts"),
        (has_tools, "agent_tools"),
        (has_skills, "agent_skills"),
    ] {
        if present {
            tx.execute(&format!("DROP TABLE {table}"), [])
                .map_err(|e| format!("migrate grants: drop {table}: {e}"))?;
            out.dropped.push(table.to_string());
        }
    }
    if has_profile {
        tx.execute("ALTER TABLE agents DROP COLUMN profile", [])
            .map_err(|e| format!("migrate grants: drop agents.profile: {e}"))?;
        out.dropped.push("agents.profile".to_string());
    }
    tx.commit().map_err(|e| format!("migrate grants: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum P {
        Read,
        Act,
    }

    impl Level for P {
        const LOWEST: Self = P::Read;
        fn as_str(self) -> &'static str {
            match self {
                P::Read => "read",
                P::Act => "act",
            }
        }
        fn parse(s: &str) -> Option<Self> {
            match s {
                "read" => Some(P::Read),
                "act" => Some(P::Act),
                _ => None,
            }
        }
    }

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn old_schema() -> Result<Connection, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE agents(id TEXT PRIMARY KEY, name TEXT NOT NULL, key_hash TEXT NOT NULL,
               profile TEXT NOT NULL CHECK(profile IN ('read','act')), created_at INTEGER NOT NULL, revoked_at INTEGER);
             CREATE TABLE agent_accounts(agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
               account_id TEXT NOT NULL, PRIMARY KEY(agent_id, account_id));
             CREATE TABLE agent_tools(agent_id TEXT NOT NULL, tool TEXT NOT NULL, PRIMARY KEY(agent_id, tool));
             CREATE TABLE agent_skills(agent_id TEXT NOT NULL, skill TEXT NOT NULL, version INTEGER NOT NULL,
               digest TEXT NOT NULL, enabled_at INTEGER NOT NULL, PRIMARY KEY(agent_id, skill));
             INSERT INTO agents VALUES('a1', 'one', 'h1', 'act', 10, NULL);
             INSERT INTO agents VALUES('a2', 'two', 'h2', 'read', 20, 25);
             INSERT INTO agent_accounts VALUES('a1', 'work'), ('a1', 'home'), ('a2', 'home');
             INSERT INTO agent_tools VALUES('a1', 'mail.search'), ('a1', 'mail.thread');
             INSERT INTO agent_skills VALUES('a1', 'triage', 3, '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef', 15);",
        )
        .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    /// One agent's whole access as the gateway reads it.
    type Access = (Agent<P>, Vec<String>, Vec<EnabledSkill>);

    fn snapshot(conn: &Connection) -> Result<Vec<Access>, String> {
        list_agents::<P>(conn)?
            .into_iter()
            .map(|a| {
                let tools = tools_of(conn, &a.id)?;
                let skills = skills_of(conn, &a.id)?;
                Ok((a, tools, skills))
            })
            .collect()
    }

    #[test]
    fn migration_keeps_every_agents_access_and_drops_the_old_store() -> Result<(), String> {
        let conn = old_schema()?;
        let first = migrate_to_grants::<P>(&conn)?;
        assert_eq!(first.moved, 2);
        assert_eq!(first.kept, 0);
        assert_eq!(
            first.dropped,
            vec![
                "agent_accounts",
                "agent_tools",
                "agent_skills",
                "agents.profile"
            ]
        );
        let after = snapshot(&conn)?;
        assert_eq!(after.len(), 2);
        let (a1, tools, skills) = &after[0];
        assert_eq!(a1.id, "a1");
        assert_eq!(a1.profile, P::Act);
        assert_eq!(a1.scopes, vec!["home".to_string(), "work".to_string()]);
        assert_eq!(a1.created_at, 10);
        assert_eq!(a1.revoked_at, None);
        assert_eq!(
            tools,
            &vec!["mail.search".to_string(), "mail.thread".to_string()]
        );
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].version, 3);
        assert_eq!(skills[0].digest, DIGEST);
        assert_eq!(skills[0].enabled_at, 15);
        let (a2, tools2, _) = &after[1];
        assert_eq!(a2.profile, P::Read);
        assert_eq!(a2.scopes, vec!["home".to_string()]);
        assert_eq!(a2.revoked_at, Some(25));
        assert!(tools2.is_empty());
        assert!(!table_exists(&conn, "agent_accounts")?);
        assert!(!column_exists(&conn, "agents", "profile")?);
        let again = migrate_to_grants::<P>(&conn)?;
        assert_eq!(again.moved, 0);
        assert_eq!(again.kept, 2);
        assert!(again.dropped.is_empty());
        assert_eq!(snapshot(&conn)?, after);
        Ok(())
    }

    #[test]
    fn setters_write_through_to_the_grant() -> Result<(), String> {
        let conn = old_schema()?;
        migrate_to_grants::<P>(&conn)?;
        let (id, _key) = create_agent::<P>(&conn, "three")?;
        let agent = get_agent::<P>(&conn, &id)?.ok_or("missing agent")?;
        assert_eq!(agent.profile, P::Read);
        assert!(agent.scopes.is_empty());
        set_profile(&conn, &id, P::Act)?;
        set_scopes(&conn, &id, &["work".to_string()])?;
        set_tools(&conn, &id, &["notes.read".to_string()])?;
        enable_skill(&conn, &id, "triage", 1, DIGEST)?;
        let grant = SqliteGrants::new(&conn)
            .grant(&id)?
            .ok_or("missing grant")?;
        assert_eq!(grant.level, "act");
        assert_eq!(grant.scopes, vec!["work".to_string()]);
        assert_eq!(grant.tools, vec!["notes.read".to_string()]);
        assert_eq!(grant.skills.len(), 1);
        disable_skill(&conn, &id, "triage")?;
        assert!(skills_of(&conn, &id)?.is_empty());
        revoke(&conn, &id)?;
        revoke(&conn, &id)?;
        let grant = SqliteGrants::new(&conn)
            .grant(&id)?
            .ok_or("missing grant")?;
        assert!(!grant.is_active());
        assert!(enable_skill(&conn, &id, "triage", 1, DIGEST).is_err());
        assert!(set_scopes(&conn, "nobody", &[]).is_err());
        assert!(set_profile(&conn, "nobody", P::Act).is_err());
        Ok(())
    }

    #[test]
    fn a_fresh_host_needs_no_old_tables() -> Result<(), String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE agents(id TEXT PRIMARY KEY, name TEXT NOT NULL, key_hash TEXT NOT NULL,
               created_at INTEGER NOT NULL, revoked_at INTEGER);",
        )
        .map_err(|e| e.to_string())?;
        let done = migrate_to_grants::<P>(&conn)?;
        assert_eq!(done, GrantMigration::default());
        let (id, key) = create_agent::<P>(&conn, "fresh")?;
        match verify_key::<P>(&conn, &key)? {
            Verified::Agent(a) => assert_eq!(a.id, id),
            other => return Err(format!("unexpected {other:?}")),
        }
        Ok(())
    }
}
