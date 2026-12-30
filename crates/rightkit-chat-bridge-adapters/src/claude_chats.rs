//! The Claude Desktop Code chats that were running, so they can open again after Desktop is
//! quit by an account switch (`<cli> claude desktop switch`). Quitting Desktop ends every
//! chat's CLI, and Desktop only starts one again when its page is shown. `remember` notes the
//! running Desktop-hosted chats from `~/.claude/sessions/*.json` (owner app calls it now and
//! then); `reopen` shows each of the last running set once with
//! Desktop's own `claude://code/continue?session=local_<id>` link. Showing a chat starts its
//! CLI with `--resume`; nothing is sent to it, so no tokens are used. A chat that was mid-reply
//! at the quit is not shown: Desktop would send it "continue". Notes in docs/claude-account-switch.md.

use crate::chat::roster::claude_sessions_dir;
use crate::chat::roster::claude_sessions_in;
use crate::chat::roster::live_pids;
use rightkit_ai_accounts::sync;
use rightkit_ai_accounts::sync::SyncError;
use rightkit_fs::FileLock;
use rightkit_fs::LockOptions;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

pub const FILE: &str = "claude-open-chats.json";

/// A chat not seen running for this long is forgotten (Desktop's own resume limit).
pub const FORGET_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

/// Chats seen within this long of the newest sighting were running together.
pub const SAME_SET_MS: u64 = 3 * 60 * 1000;

/// A set last seen longer ago than this is not reopened: those chats were closed on purpose,
/// not by a restart. When the account has changed since, the set was ended by the switch
/// (sign out, sign in, then the user's own restart, however long that took) and is reopened
/// for up to a day.
pub const RECENT_MS: u64 = 30 * 60 * 1000;

/// The first chat waits for Desktop to start and sign in; the rest only for their CLI.
pub const FIRST_WAIT: Duration = Duration::from_secs(60);

pub const NEXT_WAIT: Duration = Duration::from_secs(25);

/// After a chat's CLI is up, its page stays shown a moment: a newer link replaces an older
/// one, and a page hidden before its start slot comes round is not started.
pub const DWELL: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenChat {
    /// Desktop's record id, `local_<uuid>`; stable across the CLI's own session ids.
    pub host_session_id: String,
    pub name: String,
    pub cwd: String,
    pub last_seen_ms: u64,
    /// The account Desktop was signed in to when the chat was last seen running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Remembered {
    pub chats: BTreeMap<String, OpenChat>,
}

pub fn default_file() -> Result<PathBuf, SyncError> {
    let backups = sync::default_backups()?;
    Ok(backups.parent().unwrap_or(&backups).join(FILE))
}

/// A missing file is an empty set and an unreadable one an error. A damaged one is set aside as
/// `<name>.damaged`, so its content is kept and remembering goes on.
pub fn load(file: &Path) -> Result<Remembered, SyncError> {
    let io = |e: std::io::Error| SyncError::Io(format!("{}: {e}", file.display()));
    match fs::read(file) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(remembered) => Ok(remembered),
            Err(_) => {
                fs::rename(file, file.with_extension("damaged")).map_err(io)?;
                Ok(Remembered::default())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Remembered::default()),
        Err(e) => Err(io(e)),
    }
}

/// Serializes the read, merge and write of [`remember`] across processes.
pub fn lock_file(file: &Path) -> Result<FileLock, SyncError> {
    let path = file.with_extension("lock");
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| SyncError::Io(format!("{}: {e}", dir.display())))?;
    }
    let options = LockOptions {
        timeout: Duration::from_secs(3),
        poll: Duration::from_millis(10),
        label: String::new(),
    };
    FileLock::acquire(&path, &options)
        .map_err(|e| SyncError::Io(format!("{}: {e}", path.display())))
}

pub fn save(file: &Path, remembered: &Remembered) -> Result<(), SyncError> {
    let io = |e: std::io::Error| SyncError::Io(format!("{}: {e}", file.display()));
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let bytes = serde_json::to_vec_pretty(remembered).expect("remembered chats serialize");
    rightkit_fs::atomic_write(file, &bytes).map_err(|e| io(e.into()))
}

pub fn is_record_id(id: &str) -> bool {
    id.strip_prefix("local_").is_some_and(|rest| {
        (1..=64).contains(&rest.len())
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Desktop-hosted chats running now, by record id.
pub fn running_now() -> Vec<OpenChat> {
    let Some(dir) = claude_sessions_dir() else {
        return Vec::new();
    };
    let alive = live_pids();
    claude_sessions_in(&dir, &alive, false)
        .into_iter()
        // A reused pid was already dropped (its start time differs from the file's).
        .filter(|s| s.entrypoint.as_deref() == Some("claude-desktop"))
        .filter_map(|s| {
            let id = s.raw.get("hostSessionId")?.as_str()?.to_string();
            if !is_record_id(&id) {
                return None;
            }
            Some(OpenChat {
                host_session_id: id,
                name: s.name,
                cwd: s.cwd,
                last_seen_ms: 0,
                account: None,
            })
        })
        .collect()
}

/// Notes the chats running now and forgets ones not seen for a day. Returns what is kept.
pub fn remember(file: &Path, root: Option<&Path>, now_ms: u64) -> Result<Vec<OpenChat>, SyncError> {
    let _lock = lock_file(file)?;
    let mut remembered = load(file)?;
    let account = root.and_then(sync::read_active_account);
    for mut chat in running_now() {
        chat.last_seen_ms = now_ms;
        chat.account = account.clone();
        remembered.chats.insert(chat.host_session_id.clone(), chat);
    }
    remembered
        .chats
        .retain(|_, c| now_ms.saturating_sub(c.last_seen_ms) < FORGET_AFTER_MS);
    save(file, &remembered)?;
    Ok(remembered.chats.into_values().collect())
}

/// Desktop's record of a chat in the signed-in account (any account when that is unknown).
pub fn record(root: &Path, id: &str) -> Option<Value> {
    let sessions = root.join("claude-code-sessions");
    let accounts: Vec<PathBuf> = match sync::read_active_account(root) {
        Some(account) => vec![sessions.join(account)],
        None => fs::read_dir(&sessions)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .collect(),
    };
    accounts.iter().find_map(|account| {
        fs::read_dir(account).ok()?.flatten().find_map(|org| {
            let bytes = fs::read(org.path().join(format!("{id}.json"))).ok()?;
            serde_json::from_slice(&bytes).ok()
        })
    })
}

#[derive(Serialize)]
pub struct ReopenResult {
    /// Chats whose CLI came back, in the order they were shown.
    pub reopened: Vec<OpenChat>,
    /// Shown but no CLI appeared in time.
    pub not_started: Vec<OpenChat>,
    /// Not shown: archived, scheduled, missing from the signed-in account, or after a
    /// chat that never started (Desktop is not taking links).
    pub skipped: Vec<Skipped>,
}

#[derive(Serialize)]
pub struct Skipped {
    #[serde(flatten)]
    pub chat: OpenChat,
    pub reason: &'static str,
}

/// The last set of chats seen running that are not running now, the most recently focused
/// last (it is the page left showing). With `open`, shows each and waits for its CLI.
pub fn reopen(file: &Path, root: &Path, now_ms: u64, open: bool) -> ReopenResult {
    let mut chats: Vec<OpenChat> = load(file).unwrap_or_default().chats.into_values().collect();
    let last = chats.iter().max_by_key(|c| c.last_seen_ms);
    let newest = last.map_or(0, |c| c.last_seen_ms);
    let switched = last
        .and_then(|c| c.account.as_deref())
        .zip(sync::read_active_account(root))
        .is_some_and(|(then, now)| then != now);
    let window = if switched { FORGET_AFTER_MS } else { RECENT_MS };
    if now_ms.saturating_sub(newest) > window {
        chats.clear();
    }
    let running: Vec<String> = running_now()
        .into_iter()
        .map(|c| c.host_session_id)
        .collect();
    let mut result = ReopenResult {
        reopened: Vec::new(),
        not_started: Vec::new(),
        skipped: Vec::new(),
    };
    let mut queue = Vec::new();
    for chat in chats {
        if newest.saturating_sub(chat.last_seen_ms) > SAME_SET_MS
            || running.contains(&chat.host_session_id)
        {
            continue;
        }
        let Some(record) = record(root, &chat.host_session_id) else {
            result.skipped.push(Skipped {
                chat,
                reason: "not in the signed-in account",
            });
            continue;
        };
        if record.get("isArchived").and_then(Value::as_bool) == Some(true) {
            result.skipped.push(Skipped {
                chat,
                reason: "archived",
            });
        } else if record.get("scheduledTaskId").is_some_and(|v| !v.is_null()) {
            result.skipped.push(Skipped {
                chat,
                reason: "scheduled task",
            });
        } else if record
            .get("interruptedByQuitAt")
            .is_some_and(|v| !v.is_null())
        {
            // Desktop sends such a chat "continue" when it is shown, a paid turn; it is left
            // for the owner to open.
            result.skipped.push(Skipped {
                chat,
                reason: "was mid-reply at the quit",
            });
        } else {
            let focused = record
                .get("lastFocusedAt")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            queue.push((focused, chat));
        }
    }
    queue.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut wait = FIRST_WAIT;
    let mut queue = queue.into_iter().map(|(_, chat)| chat);
    for chat in queue.by_ref() {
        if !open {
            result.skipped.push(Skipped {
                chat,
                reason: "dry run",
            });
            continue;
        }
        if !open_link(&chat.host_session_id) || !wait_running(&chat.host_session_id, wait) {
            result.not_started.push(chat);
            break;
        }
        std::thread::sleep(DWELL);
        result.reopened.push(chat);
        wait = NEXT_WAIT;
    }
    // After a chat that did not start, Desktop is not taking links (signed out, links
    // turned off, or not running): the rest are not tried.
    result.skipped.extend(queue.map(|chat| Skipped {
        chat,
        reason: "an earlier chat did not start",
    }));
    result
}

pub fn wait_running(id: &str, within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        // Each poll scans the whole sessions folder, so the interval is kept long.
        std::thread::sleep(Duration::from_secs(2));
        if running_now().iter().any(|c| c.host_session_id == id) {
            return true;
        }
    }
    false
}

/// Desktop's link that shows the chat with record id `id` (`local_<id>`), or `None` when the id is
/// not a record id, so nothing else can reach the handler.
pub fn deep_link(id: &str) -> Option<String> {
    is_record_id(id).then(|| format!("claude://code/continue?session={id}"))
}

/// Desktop's record file for the chat `id` in the default Desktop profile (the one the link
/// reaches), in any account folder. `None` when there is none.
pub fn record_file(id: &str) -> Option<PathBuf> {
    if !is_record_id(id) {
        return None;
    }
    for (root, _, main) in crate::chat::deliver_claude::desktop_chat_roots() {
        if !main {
            continue;
        }
        let Ok(accounts) = fs::read_dir(root.join("claude-code-sessions")) else {
            continue;
        };
        for account in accounts.flatten() {
            let Ok(orgs) = fs::read_dir(account.path()) else {
                continue;
            };
            for org in orgs.flatten() {
                let file = org.path().join(format!("{id}.json"));
                if file.is_file() {
                    return Some(file);
                }
            }
        }
    }
    None
}

/// Hands Desktop its own deep link; the id is checked so nothing else reaches the handler.
pub fn open_link(id: &str) -> bool {
    let Some(url) = deep_link(id) else {
        return false;
    };
    #[cfg(any(target_os = "macos", windows))]
    {
        rightkit_child_process::open_url(&url).is_ok()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = url;
        false
    }
}

/// Whether any reported path (relative to `claude-code-sessions`) is under `account`'s folder.
/// Writes under any other account's folder are the mirror's own and do not count.
pub fn touches_account(names: &[String], account: Option<&str>) -> bool {
    let Some(account) = account else {
        return false;
    };
    names.iter().any(|name| {
        name.split(['\\', '/'])
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case(account))
    })
}

/// Tracks the signed-in Desktop account across observations of its config file.
pub struct AccountWatch {
    pub last: std::sync::Mutex<Option<String>>,
}

impl AccountWatch {
    /// Starts with the account that is signed in now (`None` when Desktop has none).
    pub fn new(current: Option<String>) -> Self {
        Self {
            last: std::sync::Mutex::new(current),
        }
    }

    /// Records the account seen now and returns true when it differs from the one before. The
    /// first account seen (Desktop was not running when watching began) is not a change:
    /// opening Desktop again on the same account reopens nothing. No account now is no
    /// observation.
    pub fn observe(&self, now: Option<String>) -> bool {
        let Some(now) = now else {
            return false;
        };
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = last.as_deref().is_some_and(|old| old != now);
        *last = Some(now);
        changed
    }
}

/// What to do after an account switch: after `settle` (Desktop finishes its own writes to the
/// old folder) run one mirror pass whatever the per-change mirror setting says (#308; that
/// setting governs only the per-change runs), then reopen the chats that were running when
/// `remember_on` (the chat-remember setting).
pub fn run_account_switch(
    settle: Duration,
    remember_on: impl FnOnce() -> bool,
    mirror: impl FnOnce(),
    reopen: impl FnOnce(),
) {
    std::thread::sleep(settle);
    mirror();
    if remember_on() {
        reopen();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remember_sets_a_damaged_file_aside_and_goes_on() {
        let dir = std::env::temp_dir().join(format!("claude-chats-damaged-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE);
        fs::write(&file, b"{").unwrap();

        assert!(remember(&file, None, 0).is_ok());
        assert_eq!(fs::read(file.with_extension("damaged")).unwrap(), b"{");
        let _ = fs::remove_dir_all(&dir);
    }
}
