//! A Claude chat across `/clear`: the process stays, its session id changes, and for a while its
//! registry file may not list it. The chat folder remembers which process (pid and start time)
//! each listed session id ran in, so that a listing
//! * names a chat's earlier session ids beside its current one (`Former`), and
//! * keeps a chat whose process still runs but which no registry file lists ("between
//!   sessions"): a message to it is held and handed over once it is listed again.
//!
//! Only the same process with the same start is ever the same chat, never a title or a folder.

use super::Store;
use super::deliver_claude::key_start;
use super::deliver_claude::read_json;
use super::deliver_claude::text_of;
use super::roster::LocalSession;
use super::roster::listed_identity;
use super::roster::pid_running;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

const STATE: &str = "claude-processes.json";

/// How long a chat that no registry file lists stays listed as between sessions.
pub const BETWEEN_LIMIT_MS: u64 = 30 * 60_000;

/// The most session ids remembered; the oldest go first.
const LIMIT: usize = 500;

/// An earlier session id of the process a listed chat runs in, with the name it had then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Former {
    pub session: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    pid: u32,
    start: String,
    #[serde(default)]
    domain: Option<String>,
    name: String,
    cwd: String,
    #[serde(default)]
    account: String,
    #[serde(default)]
    entrypoint: Option<String>,
    first_ms: u64,
    /// When the process was first found running with no listed chat.
    #[serde(default)]
    missing_ms: Option<u64>,
}

type Table = BTreeMap<String, Seen>;

/// The process a listed Claude chat runs in: its pid and recorded start.
pub fn process_of(session: &LocalSession) -> Option<(u32, String)> {
    if session.kind != "claude" {
        return None;
    }
    let start = key_start(&session.raw)?;
    Some((session.pid?, start))
}

/// The earlier session ids of this chat's process (`annotate`).
pub fn former(session: &LocalSession) -> Vec<Former> {
    serde_json::from_value(session.raw["formerSessions"].clone()).unwrap_or_default()
}

/// Whether `id` is an earlier session id of this chat.
pub fn was(session: &LocalSession, id: &str) -> bool {
    former(session)
        .iter()
        .any(|f| f.session.eq_ignore_ascii_case(id))
}

/// Whether this row is a chat between sessions: nothing can be pushed to it now.
pub fn between(session: &LocalSession) -> bool {
    session.raw["betweenSessions"].as_bool() == Some(true)
}

/// Whether `id` is a session id remembered here.
pub fn remembers(store: &Store, id: &str) -> bool {
    store
        .read_state::<Table>(STATE)
        .is_some_and(|table| table.contains_key(id))
}

fn running(pid: u32, start: &str, domain: Option<&str>) -> bool {
    // `listed_identity` is remembered for a minute: whether the process still runs is asked now.
    pid_running(pid) && listed_identity(pid, Some(start), domain) == Some(true)
}

/// Whether some registry file of `pid` names one of these session ids: the listing left that chat
/// out on purpose (its entrypoint, its age, the terminal-chat setting), so it is not between
/// sessions.
fn still_registered(dirs: &[PathBuf], pid: u32, ids: &[&String]) -> bool {
    dirs.iter()
        .filter_map(|dir| read_json(&dir.join(format!("{pid}.json"))))
        .filter_map(|value| text_of(&value["sessionId"]))
        .any(|id| ids.contains(&&id))
}

/// Whether an earlier listing's row is out of date: no registry file of its process names its
/// session id any more (`/clear` came after the listing), so it has to be looked up again.
pub fn moved(session: &LocalSession, dirs: &[PathBuf]) -> bool {
    !between(session)
        && process_of(session).is_some_and(|(pid, _)| !still_registered(dirs, pid, &[&session.id]))
}

/// Brings `table` up to date with the listed chats and the running processes.
fn update(table: &mut Table, sessions: &[LocalSession], dirs: &[PathBuf], now_ms: u64) {
    table.retain(|_, seen| running(seen.pid, &seen.start, seen.domain.as_deref()));
    for session in sessions {
        let Some((pid, start)) = process_of(session) else {
            continue;
        };
        let domain = text_of(&session.raw["pidDomain"]);
        if between(session) || !running(pid, &start, domain.as_deref()) {
            continue;
        }
        let first_ms = table
            .get(&session.id)
            .filter(|seen| seen.pid == pid && seen.start == start)
            .map_or(now_ms, |seen| seen.first_ms);
        table.insert(
            session.id.clone(),
            Seen {
                pid,
                start,
                domain,
                name: session.name.clone(),
                cwd: session.cwd.clone(),
                account: session.account(),
                entrypoint: session.entrypoint.clone(),
                first_ms,
                missing_ms: None,
            },
        );
    }
    while table.len() > LIMIT {
        let Some(oldest) = table
            .iter()
            .min_by_key(|(_, seen)| seen.first_ms)
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        table.remove(&oldest);
    }
    // Processes that run with no listed chat: from when.
    let listed: Vec<u32> = sessions.iter().filter_map(|s| s.pid).collect();
    let processes: Vec<u32> = table.values().map(|seen| seen.pid).collect();
    for pid in processes {
        if listed.contains(&pid) {
            continue;
        }
        let ids: Vec<&String> = table
            .iter()
            .filter(|(_, seen)| seen.pid == pid)
            .map(|(id, _)| id)
            .collect();
        if still_registered(dirs, pid, &ids) {
            continue;
        }
        for seen in table.values_mut().filter(|seen| seen.pid == pid) {
            seen.missing_ms.get_or_insert(now_ms);
        }
    }
}

/// Every id of `pid`'s process, oldest first.
fn ids_of<'a>(table: &'a Table, pid: u32, start: &str) -> Vec<(&'a String, &'a Seen)> {
    let mut ids: Vec<(&String, &Seen)> = table
        .iter()
        .filter(|(_, seen)| seen.pid == pid && seen.start == start)
        .collect();
    ids.sort_by_key(|(_, seen)| seen.first_ms);
    ids
}

fn set_former(session: &mut LocalSession, ids: &[(&String, &Seen)]) {
    let former: Vec<Former> = ids
        .iter()
        .filter(|(id, _)| **id != session.id)
        .map(|(id, seen)| Former {
            session: (*id).clone(),
            name: seen.name.clone(),
        })
        .collect();
    if !former.is_empty() && session.raw.is_object() {
        session.raw["formerSessions"] = serde_json::json!(former);
    }
}

/// Remembers the listed Claude chats, names each one's earlier session ids, and adds the chats
/// between sessions. `dirs` are the Claude session folders the chats were listed from. A table that
/// cannot be written leaves the listing as this pass saw it.
pub fn annotate(store: &Store, sessions: &mut Vec<LocalSession>, dirs: &[PathBuf], now_ms: u64) {
    let before: Table = store.read_state(STATE).unwrap_or_default();
    let mut table = before.clone();
    update(&mut table, sessions, dirs, now_ms);
    if table != before {
        // Under the file's lock, from what is there now: another process may have written.
        let _ = store.update_state(STATE, |current: &mut Table| {
            update(current, sessions, dirs, now_ms);
            table = current.clone();
        });
    }
    for session in sessions.iter_mut() {
        if let Some((pid, start)) = process_of(session) {
            set_former(session, &ids_of(&table, pid, &start));
        }
    }
    let mut waiting: Vec<(u32, String)> = table
        .values()
        .filter(|seen| {
            seen.missing_ms
                .is_some_and(|at| now_ms.saturating_sub(at) <= BETWEEN_LIMIT_MS)
        })
        .map(|seen| (seen.pid, seen.start.clone()))
        .collect();
    waiting.sort();
    waiting.dedup();
    for (pid, start) in waiting {
        let ids = ids_of(&table, pid, &start);
        let Some((id, seen)) = ids.last().copied() else {
            continue;
        };
        if sessions.iter().any(|s| s.pid == Some(pid) || &s.id == id) {
            continue;
        }
        let mut row = LocalSession {
            id: id.clone(),
            kind: "claude".to_string(),
            name: seen.name.clone(),
            cwd: seen.cwd.clone(),
            status: "unknown".to_string(),
            updated_ms: seen.missing_ms,
            liveness: "live".to_string(),
            pid: Some(pid),
            messaging_socket: None,
            peer_protocol: None,
            entrypoint: seen.entrypoint.clone(),
            raw: serde_json::json!({
                "betweenSessions": true,
                "procStart": Value::String(start.clone()),
                "pidDomain": seen.domain,
                "pulseAccount": seen.account,
            }),
        };
        set_former(&mut row, &ids);
        sessions.push(row);
    }
}

/// Drops a `stale` row (Claude Desktop's record of an idle chat) for a session id that a running
/// chat had before: it is that chat, not another one.
pub fn drop_superseded(sessions: &mut Vec<LocalSession>) {
    let earlier: Vec<String> = sessions
        .iter()
        .flat_map(former)
        .map(|f| f.session)
        .collect();
    sessions.retain(|s| !(s.kind == "claude" && s.liveness == "stale" && earlier.contains(&s.id)));
}
