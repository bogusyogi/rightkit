//! Agent registry: several named agents, each with a pairing key stored only as a SHA-256 hash,
//! a permission level and a scope list. All functions take a connection, so the caller picks
//! the gated writer or reader. Nothing here returns a key hash.
//!
//! The host owns the schema: `agents(id, name, key_hash, profile, created_at, revoked_at)` and
//! `agent_accounts(agent_id, account_id)` (one row per allowed scope).

use crate::gate::Level;
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use rightkit_fs::digest::sha256_bytes;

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
    conn.execute(
        "INSERT INTO agents(id, name, key_hash, profile, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            name,
            hash_key(&key),
            P::LOWEST.as_str(),
            crate::now_ms()
        ],
    )
    .map_err(|e| format!("create agent: {e}"))?;
    Ok((id, key))
}

fn scopes_of(conn: &Connection, agent_id: &str) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare("SELECT account_id FROM agent_accounts WHERE agent_id = ?1 ORDER BY account_id")
        .map_err(|e| format!("agent accounts: {e}"))?;
    let rows = st
        .query_map([agent_id], |r| r.get::<_, String>(0))
        .map_err(|e| format!("agent accounts: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("agent accounts: {e}")))
        .collect()
}

type Row = (String, String, String, String, i64, Option<i64>);

fn read_rows(conn: &Connection, filter_id: Option<&str>) -> Result<Vec<Row>, String> {
    let mut st = conn
        .prepare(
            "SELECT id, name, key_hash, profile, created_at, revoked_at FROM agents
             WHERE (?1 IS NULL OR id = ?1) ORDER BY created_at, rowid",
        )
        .map_err(|e| format!("agents: {e}"))?;
    let rows = st
        .query_map([filter_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .map_err(|e| format!("agents: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("agents: {e}")))
        .collect()
}

fn to_agent<P: Level>(conn: &Connection, row: Row) -> Result<Agent<P>, String> {
    let (id, name, _hash, profile, created_at, revoked_at) = row;
    let profile = P::parse(&profile).ok_or("unknown profile in registry")?;
    let scopes = scopes_of(conn, &id)?;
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

/// Only the app's own settings call this; no request path does.
pub fn set_profile<P: Level>(conn: &Connection, id: &str, profile: P) -> Result<(), String> {
    let n = conn
        .execute(
            "UPDATE agents SET profile = ?2 WHERE id = ?1",
            params![id, profile.as_str()],
        )
        .map_err(|e| format!("set profile: {e}"))?;
    if n == 0 {
        return Err("no such agent".into());
    }
    Ok(())
}

/// Replace the agent's allowed scopes.
pub fn set_scopes(conn: &Connection, id: &str, scopes: &[String]) -> Result<(), String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("set accounts: {e}"))?;
    let exists: Option<i64> = tx
        .query_row("SELECT 1 FROM agents WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("set accounts: {e}"))?;
    if exists.is_none() {
        return Err("no such agent".into());
    }
    tx.execute("DELETE FROM agent_accounts WHERE agent_id = ?1", [id])
        .map_err(|e| format!("set accounts: {e}"))?;
    for a in scopes {
        tx.execute(
            "INSERT OR IGNORE INTO agent_accounts(agent_id, account_id) VALUES(?1, ?2)",
            params![id, a],
        )
        .map_err(|e| format!("set accounts: {e}"))?;
    }
    tx.commit().map_err(|e| format!("set accounts: {e}"))
}

/// Revoke: the key stops working at once. Idempotent; keeps the first time.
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
        Some(row) if row.5.is_some() => Ok(Verified::Revoked {
            id: row.0,
            name: row.1,
        }),
        Some(row) => Ok(Verified::Agent(to_agent(conn, row)?)),
    }
}

/// The host's table of the tools each agent may use, one row per tool name. The host creates it
/// next to `agents` and `agent_accounts`; an agent with no row may use no tool.
pub const AGENT_TOOLS_DDL: &str = "CREATE TABLE IF NOT EXISTS agent_tools(\
agent_id TEXT NOT NULL, tool TEXT NOT NULL, PRIMARY KEY(agent_id, tool))";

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

/// Replace the tools the agent may use. Needs [`AGENT_TOOLS_DDL`]'s table.
pub fn set_tools(conn: &Connection, id: &str, tools: &[String]) -> Result<(), String> {
    for t in tools {
        if t.is_empty() || t.chars().count() > 128 || t.chars().any(invisible_or_control) {
            return Err("tool name must be 1 to 128 visible characters".into());
        }
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("set tools: {e}"))?;
    let exists: Option<i64> = tx
        .query_row("SELECT 1 FROM agents WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("set tools: {e}"))?;
    if exists.is_none() {
        return Err("no such agent".into());
    }
    tx.execute("DELETE FROM agent_tools WHERE agent_id = ?1", [id])
        .map_err(|e| format!("set tools: {e}"))?;
    for t in tools {
        tx.execute(
            "INSERT OR IGNORE INTO agent_tools(agent_id, tool) VALUES(?1, ?2)",
            params![id, t],
        )
        .map_err(|e| format!("set tools: {e}"))?;
    }
    tx.commit().map_err(|e| format!("set tools: {e}"))
}

/// The tools the agent may use, sorted.
pub fn tools_of(conn: &Connection, id: &str) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare("SELECT tool FROM agent_tools WHERE agent_id = ?1 ORDER BY tool")
        .map_err(|e| format!("agent tools: {e}"))?;
    let rows = st
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(|e| format!("agent tools: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("agent tools: {e}")))
        .collect()
}

/// The host's table of the skill versions enabled for each agent. One row per agent and skill:
/// the enabled version and the digest pinned when the owner enabled it. A row grants no tool; the
/// agent's own tool list ([`AGENT_TOOLS_DDL`]) is the only grant.
pub const AGENT_SKILLS_DDL: &str = "CREATE TABLE IF NOT EXISTS agent_skills(agent_id TEXT NOT NULL, skill TEXT NOT NULL, version INTEGER NOT NULL, digest TEXT NOT NULL, enabled_at INTEGER NOT NULL, PRIMARY KEY(agent_id, skill))";

/// A skill enabled for an agent, pinned to one version and digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnabledSkill {
    pub skill: String,
    pub version: u32,
    pub digest: String,
    pub enabled_at: i64,
}

/// Enable `skill` at `version` for the agent, pinned to `digest`, replacing any earlier row for
/// that skill (a changed version is a new enablement the owner makes). Needs
/// [`AGENT_SKILLS_DDL`]'s table. Adds no tool.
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
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM agents WHERE id = ?1 AND revoked_at IS NULL",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("enable skill: {e}"))?;
    if exists.is_none() {
        return Err("no such agent".into());
    }
    conn.execute(
        "INSERT OR REPLACE INTO agent_skills(agent_id, skill, version, digest, enabled_at)          VALUES(?1, ?2, ?3, ?4, ?5)",
        params![id, skill, version, digest, crate::now_ms()],
    )
    .map_err(|e| format!("enable skill: {e}"))?;
    Ok(())
}

/// Disable `skill` for the agent. Idempotent.
pub fn disable_skill(conn: &Connection, id: &str, skill: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM agent_skills WHERE agent_id = ?1 AND skill = ?2",
        params![id, skill],
    )
    .map_err(|e| format!("disable skill: {e}"))?;
    Ok(())
}

/// The skills enabled for the agent, sorted by skill id.
pub fn skills_of(conn: &Connection, id: &str) -> Result<Vec<EnabledSkill>, String> {
    let mut st = conn
        .prepare(
            "SELECT skill, version, digest, enabled_at FROM agent_skills              WHERE agent_id = ?1 ORDER BY skill",
        )
        .map_err(|e| format!("agent skills: {e}"))?;
    let rows = st
        .query_map([id], |r| {
            Ok(EnabledSkill {
                skill: r.get(0)?,
                version: r.get(1)?,
                digest: r.get(2)?,
                enabled_at: r.get(3)?,
            })
        })
        .map_err(|e| format!("agent skills: {e}"))?;
    rows.map(|r| r.map_err(|e| format!("agent skills: {e}")))
        .collect()
}
