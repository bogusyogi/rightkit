//! Antigravity (Google) chats: where Antigravity keeps them, and how a message reaches one.
//!
//! Desktop & IDE conversations receive messages in their native hooks. Only the CLI can
//! resume a conversation from its own SQLite index. Never try to wake a desktop chat in
//! the CLI or create a different conversation in its place (prana#872).
//!
//! Reaching a CLI chat is `agy --conversation <conversation id> --print <content> --print-timeout 30s
//! --output-format json` (stdin closed), which runs one turn of that conversation with the text and
//! prints `{"conversation_id":…,"status":"SUCCESS","response":…,…}`. The receipt comes from that
//! `status`: `delivered` on `SUCCESS`, and also when agy's wait ran out with `turn still in
//! progress` (the chat has the message and is answering it; the bridge needs the message taken,
//! not the answer: observed 2026-12-02 on the Dell, where a 150 s wait ended that way and the chat
//! had read the message); `refused` on any other status or a non-zero exit (agy's own error text,
//! from stdout or stderr, is carried in the reason), and `unsupported` when agy is not installed. The earlier `agy agentapi send-message` entry only works from inside Antigravity: from
//! outside it fails with `ANTIGRAVITY_LS_ADDRESS is not set` and then `unauthenticated: missing CSRF
//! token` (observed with agy 1.5.20 on the Dell, bogusyogi/pulse#729).

use super::deliver_claude::shim;
use super::deliver_codex::thread_text;
use super::{ChatError, Envelope, LocalSession, Receipt};
use rightkit_child_process::{OwnedCommand, RunOptions};
use rightkit_db::{DbOptions, rusqlite};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The kind of an Antigravity chat in rosters and receipts.
pub const KIND: &str = "antigravity";

/// How many conversations (newest first) are listed.
pub const SESSION_LIMIT: usize = 100;

/// How long agy is told to wait for the turn (`--print-timeout`).
const PRINT_TIMEOUT: &str = "30s";

/// How long the process may run: agy's own wait plus a margin to start and print.
const SEND_TIMEOUT: Duration = Duration::from_secs(50);

/// What agy's error says when its wait ran out while the turn it started is still running.
const TURN_RUNNING: &str = "turn still in progress";
const CAPTURE_CAP: usize = 64 * 1024;

/// The status Antigravity writes while a turn runs.
const RUNNING: &str = "CASCADE_RUN_STATUS_RUNNING";

/// One Antigravity conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgSession {
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Milliseconds since the epoch of its last change (0 when unknown).
    pub updated_ms: u64,
    /// A turn is running now.
    pub running: bool,
}

fn gemini_dir() -> PathBuf {
    crate::chat::account_home().join(".gemini")
}

fn index_paths(root: &Path) -> [PathBuf; 3] {
    ["antigravity-cli", "antigravity", "antigravity-ide"]
        .map(|folder| root.join(folder).join("conversation_summaries.db"))
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Hook,
    Cli,
}

// Only a positive CLI match can start a turn. A duplicated id belongs to the
// desktop hook, as does a registered chat whose index hasn't caught up yet.
fn route(root: &Path, id: &str) -> Route {
    let [cli, desktop, ide] = index_paths(root);
    let contains = |path: &Path| {
        open_index(path)
            .and_then(|db| {
                db.query_row(
                    "SELECT 1 FROM conversation_summaries WHERE conversation_id = ?1 LIMIT 1",
                    [id],
                    |_| Ok(()),
                )
                .ok()
            })
            .is_some()
    };
    if contains(&cli) && !contains(&desktop) && !contains(&ide) {
        Route::Cli
    } else {
        Route::Hook
    }
}

/// The ids `route` sends through the CLI, read once for a whole listing.
fn cli_only_ids(root: &Path) -> std::collections::HashSet<String> {
    let ids = |path: &Path| -> std::collections::HashSet<String> {
        open_index(path)
            .and_then(|db| {
                let mut query = db
                    .prepare("SELECT conversation_id FROM conversation_summaries")
                    .ok()?;
                let rows = query.query_map([], |row| row.get::<_, String>(0)).ok()?;
                Some(rows.flatten().collect())
            })
            .unwrap_or_default()
    };
    let [cli, desktop, ide] = index_paths(root);
    let (desktop, ide) = (ids(&desktop), ids(&ide));
    let mut only = ids(&cli);
    only.retain(|id| !desktop.contains(id) && !ide.contains(id));
    only
}

/// agy's executable, when it is installed where its installer puts it.
pub fn agy_path() -> Option<PathBuf> {
    let home = crate::chat::account_home();
    let candidates = if cfg!(windows) {
        vec![
            home.join("AppData")
                .join("Local")
                .join("agy")
                .join("bin")
                .join("agy.exe"),
        ]
    } else {
        vec![
            home.join(".local").join("bin").join("agy"),
            PathBuf::from("/usr/local/bin/agy"),
            PathBuf::from("/opt/homebrew/bin/agy"),
        ]
    };
    candidates.into_iter().find(|p| p.is_file())
}

/// A conversation id: letters, digits and `-` only (Antigravity uses UUIDs).
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The first workspace folder of a `workspace_uris` JSON array, as a local path.
fn first_workspace(uris: &str) -> String {
    let first = serde_json::from_str::<Vec<String>>(uris)
        .ok()
        .and_then(|list| list.into_iter().next())
        .unwrap_or_default();
    let Some(rest) = first.strip_prefix("file://") else {
        return String::new();
    };
    let decoded = rest.replace("%20", " ");
    if cfg!(windows) {
        // file:///D:/Claude -> D:\Claude
        decoded.trim_start_matches('/').replace('/', "\\")
    } else {
        decoded
    }
}

fn open_index(path: &Path) -> Option<rusqlite::Connection> {
    if !path.is_file() {
        return None;
    }
    let mut options = DbOptions::new(path);
    options.busy_timeout = Duration::from_millis(250);
    options.open_read_only().ok()
}

fn read_index(path: &Path, limit: usize) -> Vec<AgSession> {
    let Some(conn) = open_index(path) else {
        return Vec::new();
    };
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let Ok(mut statement) = conn.prepare(
        "SELECT conversation_id, title, last_modified_time, workspace_uris, status \
         FROM conversation_summaries ORDER BY last_modified_time DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    let rows = statement.query_map([limit], |row| {
        let text = |i: usize| {
            row.get::<_, Option<String>>(i)
                .map(Option::unwrap_or_default)
        };
        Ok((text(0)?, text(1)?, text(2)?, text(3)?, text(4)?))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    rows.flatten()
        .filter(|(id, ..)| valid_id(id))
        .map(|(id, title, modified, uris, status)| AgSession {
            id,
            title: super::envelope::plain_label(&title, 60),
            cwd: first_workspace(&uris),
            updated_ms: super::roster::iso_epoch(&modified)
                .map_or(0, |secs| secs.saturating_mul(1000)),
            running: status == RUNNING,
        })
        .collect()
}

/// The newest `limit` Antigravity conversations from all three indexes, newest first.
pub fn list_sessions(limit: usize) -> Vec<AgSession> {
    list_in(&gemini_dir(), limit)
}

fn list_in(root: &Path, limit: usize) -> Vec<AgSession> {
    let mut merged: Vec<AgSession> = Vec::new();
    for path in index_paths(root) {
        for found in read_index(&path, limit) {
            match merged.iter_mut().find(|s| s.id == found.id) {
                Some(seen) => {
                    if seen.title.trim().is_empty() {
                        seen.title = found.title;
                    }
                    if found.updated_ms > seen.updated_ms {
                        seen.updated_ms = found.updated_ms;
                        seen.running = found.running;
                    }
                    if seen.cwd.is_empty() {
                        seen.cwd = found.cwd;
                    }
                }
                None => merged.push(found),
            }
        }
    }
    merged.sort_by_key(|s| std::cmp::Reverse(s.updated_ms));
    merged.truncate(limit);
    merged
}

/// The roster entry for one conversation: a running turn is "live" and "busy", anything else
/// "stale" and "idle" (the index is the only evidence; there is no process to verify).
pub fn local_session(found: AgSession) -> LocalSession {
    let name = if found.title.trim().is_empty() {
        "Antigravity chat".to_string()
    } else {
        found.title.clone()
    };
    let (liveness, status) = if found.running {
        ("live", "busy")
    } else {
        ("stale", "idle")
    };
    LocalSession {
        raw: serde_json::json!({
            "id": found.id,
            "title": found.title,
            "updated_at_ms": found.updated_ms,
        }),
        id: found.id,
        kind: KIND.to_string(),
        name,
        cwd: found.cwd,
        status: status.to_string(),
        updated_ms: Some(found.updated_ms).filter(|m| *m > 0),
        liveness: liveness.to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
    }
}

/// Add the recent Antigravity conversations to a roster: every running one, and, with `terminal`
/// on, the idle ones changed within the terminal-chat window (like Codex terminal threads).
pub fn add_sessions(sessions: &mut Vec<LocalSession>, terminal: bool) {
    let now_ms = super::envelope::now_ms();
    let by_cli = if agy_path().is_some() {
        cli_only_ids(&gemini_dir())
    } else {
        Default::default()
    };
    for mut found in list_sessions(SESSION_LIMIT) {
        if let Some(beat) = super::codex_hook::hook_harness_activity(KIND, &found.id) {
            let seen_ms = beat.seen_secs.saturating_mul(1000);
            if seen_ms >= found.updated_ms {
                found.running = !beat.ended && beat.age_secs <= 600;
                found.updated_ms = seen_ms;
            }
        }
        // A chat of the app (`register_host`) is already here as a bare registered row: the index
        // says what the chat is doing, the registration only which process has it.
        if let Some(row) = sessions.iter_mut().find(|s| s.id == found.id) {
            if row.kind == KIND && row.pid.is_some() {
                let pid = row.pid;
                *row = local_session(found);
                row.pid = pid;
                row.raw["cliRoute"] = by_cli.contains(&row.id).into();
            }
            continue;
        }
        let recent =
            found.updated_ms > 0 && super::roster::within_terminal_window(found.updated_ms, now_ms);
        if found.running || (terminal && recent) {
            let mut session = local_session(found);
            session.raw["cliRoute"] = by_cli.contains(&session.id).into();
            sessions.push(session);
        }
    }
}

/// The conversation `id` when `add_sessions` would list it (`roster::local_session_by_id`).
pub fn find_session(id: &str, terminal: bool) -> Option<LocalSession> {
    let mut found: Vec<LocalSession> = Vec::new();
    add_sessions(&mut found, terminal);
    found.into_iter().find(|s| s.id == id)
}

/// Records the Antigravity app this command runs under as the process of the chat that
/// `ANTIGRAVITY_CONVERSATION_ID` names, so that a send from that chat goes out as that chat,
/// marked unverified like a Codex chat's (one app runs every conversation). The app is known by its
/// own language server above the caller, and the conversation by its record. Does nothing for a
/// command that runs under `agy` or outside Antigravity; an error is the record's store.
pub fn register_host() -> std::io::Result<()> {
    let Ok(id) = std::env::var("ANTIGRAVITY_CONVERSATION_ID") else {
        return Ok(());
    };
    register_app(&id, None)
}

pub(super) fn register_hook(id: &str, cwd: Option<&str>) -> std::io::Result<()> {
    register_app(id, Some(cwd.unwrap_or_default()))
}

fn register_app(id: &str, hook_cwd: Option<&str>) -> std::io::Result<()> {
    if !valid_id(id) {
        return Ok(());
    }
    let Some(pid) = host_pid() else {
        return Ok(());
    };
    let store = super::store::Store::open_default()?;
    if !store.chat_enabled() || !store.harness_chats(KIND) {
        return Ok(());
    }
    let (name, cwd) = match find_session(id, true) {
        Some(found) => (found.name, found.cwd),
        None => match hook_cwd {
            Some(folder) => ("Antigravity chat".into(), folder.to_string()),
            None => return Ok(()),
        },
    };
    store.register_session(&super::store::RegisteredSession {
        id: id.to_string(),
        kind: KIND.to_string(),
        name,
        cwd,
        pid,
        updated: super::envelope::now_ms(),
    })
}

/// The Antigravity app above this command: the first ancestor whose child is its own language
/// server.
pub(super) fn host_pid() -> Option<u32> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    // An `agy` run by the app is its own chat: nothing above it is looked at.
    let pids: Vec<Pid> = super::caller_ancestors()?
        .iter()
        .take_while(|a| !super::is_agy(&a.name))
        .map(|a| Pid::from_u32(a.pid))
        .collect();
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let exe = |pid: Pid| {
        system
            .process(pid)
            .and_then(|p| p.exe())
            .map(Path::to_path_buf)
    };
    pids.windows(2).find_map(|pair| match pair {
        [server, app] => {
            let expected = language_server_of(&exe(*app)?)?;
            (exe(*server)? == expected).then(|| app.as_u32())
        }
        _ => None,
    })
}

/// Where the app at `app` keeps its language server.
fn language_server_of(app: &Path) -> Option<PathBuf> {
    let name = app.file_name()?.to_str()?;
    if cfg!(windows) {
        return name.eq_ignore_ascii_case("Antigravity.exe").then(|| {
            app.with_file_name("resources")
                .join("bin")
                .join("language_server.exe")
        });
    }
    let macos = app.parent()?;
    let contents = macos.parent()?;
    let bundled = name == "Antigravity"
        && macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && contents.parent()?.file_name()? == "Antigravity.app";
    bundled.then(|| {
        contents
            .join("Resources")
            .join("bin")
            .join("language_server")
    })
}

/// What agy's JSON output says: `(status, error)`, either of which may be absent.
fn agy_verdict(stdout: &[u8]) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(stdout) else {
        return (None, None);
    };
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    (text("status"), text("error").or_else(|| text("message")))
}

/// The variables other chats' harnesses set for the commands they run. The agy turn is a chat of
/// its own, so a sender's `CLAUDE_*`, Codex or hook-harness variable must not reach it: a command
/// the turn runs would otherwise take the sender's chat for its own.
fn foreign_chat_variables() -> Vec<std::ffi::OsString> {
    let mut names: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| {
            let key = name.to_string_lossy();
            key.starts_with("CLAUDE") || key.starts_with("ANTIGRAVITY_")
        })
        .collect();
    names.extend(
        std::iter::once(&"codex")
            .chain(super::codex_hook::HOOK_HARNESSES)
            .map(|kind| std::ffi::OsString::from(super::harness_variable(kind))),
    );
    names
}

/// A desktop or IDE message has exactly one durable copy, in the hook inbox.
/// A disappeared file alone could be an in-flight claim or a failed write.
fn post_to_hook(session: &LocalSession, env: &Envelope) -> Result<Receipt, ChatError> {
    use super::{codex_hook, deliver_hook};
    let id = shim::env_id(env);
    codex_hook::enqueue_hook(KIND, &session.id, id, &thread_text(env)).map_err(ChatError::Io)?;
    if deliver_hook::state_of(KIND, &session.id) == deliver_hook::HookState::Busy {
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(250));
            if codex_hook::hook_emitted(KIND, &session.id, id) {
                return Ok(shim::delivered(
                    "The Antigravity hook emitted the message to this conversation.",
                ));
            }
        }
    }
    Ok(queued_for_hook())
}

// The hook already owns a durable copy. Held is reserved for failed CLI
// pushes that still need the normal chat inbox fallback.
fn queued_for_hook() -> Receipt {
    shim::queued(&super::brand::branded(
        "Queued for this Antigravity conversation's next turn. If hooks are missing, run `@cli@ chat install --antigravity`.",
    ))
}

/// Resume only CLI conversations. A desktop chat may run without agy installed.
pub fn deliver(session: &LocalSession, env: &Envelope) -> Result<Receipt, ChatError> {
    if !valid_id(&session.id) {
        return Ok(shim::refused("This Antigravity chat's id is not valid."));
    }
    if route(&gemini_dir(), &session.id) == Route::Hook {
        return post_to_hook(session, env);
    }
    let Some(agy) = agy_path() else {
        return Ok(shim::unsupported(
            "Antigravity's agy is not installed on this computer, so nothing would read the message.",
        ));
    };
    let args = vec![
        "--conversation".to_string(),
        session.id.clone(),
        "--print".to_string(),
        thread_text(env),
        "--print-timeout".to_string(),
        PRINT_TIMEOUT.to_string(),
        "--output-format".to_string(),
        "json".to_string(),
    ];
    let options = RunOptions::new(SEND_TIMEOUT)
        .stdout_cap(CAPTURE_CAP)
        .stderr_cap(CAPTURE_CAP);
    let mut command = OwnedCommand::new(&agy);
    command.command_mut().args(&args);
    for name in foreign_chat_variables() {
        command.command_mut().env_remove(name);
    }
    match rightkit_child_process::run_command(command, None, &options) {
        Ok(done) if done.timed_out => Ok(shim::unknown(&format!(
            "agy didn't answer within {} seconds; the message may or may not have reached the chat.",
            SEND_TIMEOUT.as_secs()
        ))),
        Ok(done) => {
            let (status, error) = agy_verdict(&done.stdout.bytes);
            if done.status.success() && status.as_deref() == Some("SUCCESS") {
                return Ok(shim::delivered(
                    "Antigravity ran the message as a turn of this chat (status SUCCESS).",
                ));
            }
            if error.as_deref().is_some_and(|e| e.contains(TURN_RUNNING)) {
                return Ok(shim::delivered(
                    "Antigravity started a turn of this chat with the message; agy stopped waiting for its answer.",
                ));
            }
            let stdout = String::from_utf8_lossy(&done.stdout.bytes);
            let stderr = String::from_utf8_lossy(&done.stderr.bytes);
            let why = error
                .or_else(|| (!stdout.trim().is_empty()).then(|| stdout.trim().to_string()))
                .or_else(|| (!stderr.trim().is_empty()).then(|| stderr.trim().to_string()))
                .unwrap_or_default();
            let why = super::envelope::plain_label(why.trim(), 200);
            let state = status.map_or_else(|| "no status".to_string(), |s| format!("status {s}"));
            Ok(cli_failed(&format!("{}; {state}", done.status), &why))
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(shim::unsupported(&format!(
                "Couldn't start agy: {}",
                e.kind()
            )))
        }
        Err(e) => Ok(shim::unknown(&format!("Couldn't watch agy: {}", e.kind()))),
    }
}

fn cli_failed(status: &str, why: &str) -> Receipt {
    shim::held(&format!("agy did not take the message ({status}): {why}"))
}

#[cfg(test)]
mod surface_tests {
    use super::*;

    #[test]
    fn only_a_queued_hook_can_skip_the_inbox_after_an_unsuccessful_push() {
        assert!(super::super::reached_chat(queued_for_hook().state));
        assert!(!super::super::reached_chat(
            cli_failed("error", "conversation unavailable").state
        ));
    }

    #[test]
    fn ide_conversations_are_visible_and_never_resumed_by_the_cli()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!(
            "agy-index-{}-{}",
            std::process::id(),
            super::super::envelope::now_ms()
        ));
        std::fs::create_dir(&root)?;
        for (folder, id) in [
            ("antigravity-ide", "ide"),
            ("antigravity", "desktop"),
            ("antigravity-cli", "cli"),
        ] {
            let dir = root.join(folder);
            std::fs::create_dir(&dir)?;
            let db = DbOptions::new(dir.join("conversation_summaries.db")).open_writer()?;
            db.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, last_modified_time TEXT, workspace_uris TEXT, status TEXT)")?;
            db.execute("INSERT INTO conversation_summaries VALUES (?1, ?1, '2026-12-20 00:00:00+00:00', '[]', 'CASCADE_RUN_STATUS_RUNNING')", [id])?;
        }
        let mut ids: Vec<_> = list_in(&root, 10).into_iter().map(|s| s.id).collect();
        ids.sort();
        assert_eq!(ids, ["cli", "desktop", "ide"]);
        assert_eq!(route(&root, "cli"), Route::Cli);
        for id in ["desktop", "ide", "missing"] {
            assert_eq!(route(&root, id), Route::Hook);
        }
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
