//! Which chats can be messaged: live Claude chats read from
//! `~/.claude/sessions/*.json`, registered chats (and Claude without a session
//! file), the most recent Codex threads from
//! the Codex state database (`deliver_codex`), the recent Muse sessions from Muse's own
//! index (`muse`, while the setting `muse` is on), and the chats linked computers list over
//! ssh. A peer is shown as `"<chat title> on <device>"`.
//!
//! App chats (Claude Desktop, the IDE extension, Codex Desktop) are listed while they
//! live. Terminal chats (an interactive `claude` CLI session, an interactive Codex CLI
//! thread) are listed too, but only while active: activity within `TERMINAL_CHAT_WINDOW`
//! (6 hours), and only while the setting `terminalChats` (default on) is on. The terminal
//! leaves session files behind for days; an older one is not a chat anyone is in. Exception:
//! on Linux a live Claude terminal chat with a messaging socket stays listed however old (see
//! `listed_entrypoint`); it is then a stale recipient, sent to only with `--even-if-stale`.

use super::ChatError;
use super::capability::{self, Capability};
use super::deliver_claude::{start_identity, text_of};
use super::deliver_codex::{
    ChatState, CodexThread, DiscoveryError, chat_state_of, find_thread_by_id, list_threads,
    prime_rollout_paths, terminal_session_threads,
};
use super::deliver_hook::{self, HookState};
use super::harness;
use super::links::RemoteChats;
use super::muse::{self, MuseSession};
use super::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One chat as a linked computer lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub session: String,
    pub name: String,
    /// "claude", "codex", "muse", "antigravity" or a registered hook harness.
    pub kind: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub status: String,
    /// Milliseconds since the epoch of the chat's last activity, when known.
    #[serde(default)]
    pub updated_ms: Option<u64>,
    /// "live" (process identity verified), "stale" or "unknown" (no way to tell).
    #[serde(default = "unknown_liveness")]
    pub liveness: String,
    /// What a message does to this chat while it is idle (`wake_word`): "wake", "queue" or "".
    #[serde(default)]
    pub wake: String,
    /// The Claude account the chat belongs to, by the host app's name for it; "" when this
    /// computer has chats of one account only. Shown beside the name, never part of it.
    #[serde(default)]
    pub account: String,
    /// What may really be done with the chat; absent from a computer that does not say.
    #[serde(default)]
    pub capability: Option<Capability>,
}

/// The liveness of a chat on a linked computer that could not be asked now: its row is
/// the last listing that computer answered with (see `RemoteChats::cached`).
pub const LIVENESS_UNREACHABLE: &str = "unreachable";

fn unknown_liveness() -> String {
    "unknown".to_string()
}

/// A chat on this computer, with what a delivery needs to reach it.
#[derive(Debug, Clone, Serialize)]
pub struct LocalSession {
    pub id: String,
    /// "claude", "codex" or "muse".
    pub kind: String,
    pub name: String,
    pub cwd: String,
    pub status: String,
    pub updated_ms: Option<u64>,
    /// "live" (process and its start time verified), "stale" or "unknown".
    pub liveness: String,
    pub pid: Option<u32>,
    /// Claude's per-chat inbox socket (named pipe on Windows), when it has one.
    pub messaging_socket: Option<String>,
    pub peer_protocol: Option<u64>,
    pub entrypoint: Option<String>,
    /// The whole session file (or registration) as read.
    pub raw: Value,
}

/// The three idle-wake switches (`Store::codex_wake_idle`, `claude_wake_idle`, `muse_wake_idle`),
/// read once for a whole listing. A store that cannot be opened reads as every switch off.
#[derive(Debug, Clone, Copy, Default)]
pub struct WakeSwitches {
    pub codex: bool,
    pub claude: bool,
    pub muse: bool,
}

impl WakeSwitches {
    pub fn current() -> WakeSwitches {
        Store::open_default()
            .map(|store| WakeSwitches {
                codex: store.codex_wake_idle(),
                claude: store.claude_wake_idle(),
                muse: store.muse_wake_idle(),
            })
            .unwrap_or_default()
    }
}

/// What a message does to `session` while the chat is idle, per harness: "wake" when the host app starts
/// a turn in it (its switch is on and the host app has a way to), "queue" when the message waits
/// for the chat's next prompt or tool call (the switch is off, the chat is in a Claude profile
/// The host app cannot open, or the harness has no supported wake entry: Muse, Claude B), "" for a chat
/// that is not idle. It is the roster's promise, not a receipt: delivery still looks again, and
/// never wakes a chat its owner stopped or an app may hold.
pub fn wake_word(session: &LocalSession, switches: &WakeSwitches) -> &'static str {
    let wakes = |on: bool| if on { "wake" } else { "queue" };
    match session.kind.as_str() {
        "claude" if session.raw["desktopIdle"].as_bool() == Some(true) => {
            wakes(switches.claude && session.raw["desktopWakeable"].as_bool() == Some(true))
        }
        "codex" if session.status == "idle" && session.liveness == "stale" => wakes(switches.codex),
        muse::KIND if session.status == "idle" && session.liveness == "stale" => {
            wakes(switches.muse && muse::muse_wake_command().is_some())
        }
        _ => "",
    }
}

impl LocalSession {
    pub fn entry(&self) -> RosterEntry {
        self.entry_with(&WakeSwitches::current())
    }

    /// `entry` with the wake switches already read.
    pub fn entry_with(&self, switches: &WakeSwitches) -> RosterEntry {
        RosterEntry {
            session: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            cwd: self.cwd.clone(),
            status: self.status.clone(),
            updated_ms: self.updated_ms,
            liveness: self.liveness.clone(),
            wake: wake_word(self, switches).to_string(),
            account: self.account(),
            capability: Some(capability::of(self, switches)),
        }
    }

    /// The account label `claude_sessions_all` and `add_idle_desktop` recorded in `raw`.
    pub fn account(&self) -> String {
        self.raw["pulseAccount"].as_str().unwrap_or("").to_string()
    }
}

/// A chat that can be messaged, here or on a linked computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Peer {
    /// What `<cli> chat send` accepts: the session id here, `<device>:<session>` elsewhere.
    pub id: String,
    pub session: String,
    pub name: String,
    /// `"<chat title> on <device>"`.
    pub display: String,
    /// The computer the chat runs on: this one's alias, or a link's device name.
    pub device: String,
    pub device_alias: String,
    pub local: bool,
    pub kind: String,
    pub cwd: String,
    pub status: String,
    pub updated_ms: Option<u64>,
    /// "live", "stale", "unknown" or "unreachable" (a linked computer that could not be
    /// asked now; the row is its last listing); for a Codex chat see `codex_session`.
    pub liveness: String,
    /// When the row was last seen, for an "unreachable" row (ms since the epoch).
    pub last_seen_ms: Option<u64>,
    /// What a message does to this chat while it is idle: "wake", "queue" or "" (`wake_word`).
    pub wake: String,
    /// The Claude account label (see `RosterEntry::account`).
    pub account: String,
    /// See `RosterEntry::capability`; absent for a row that is only a name.
    pub capability: Option<Capability>,
}

/// How recently a terminal chat must have been active to be listed: 6 hours. A documented
/// constant, not a setting (docs/settings.md, "List terminal chats active in the last 6
/// hours" is the switch).
pub const TERMINAL_CHAT_WINDOW: Duration = Duration::from_secs(6 * 3600);

/// Whether `updated_ms` (milliseconds since the epoch of a chat's last activity) is within
/// `TERMINAL_CHAT_WINDOW` of `now_ms`. A stamp more than a minute ahead of the clock is not
/// believable and is not recent.
pub(super) fn within_terminal_window(updated_ms: u64, now_ms: u64) -> bool {
    let window = u64::try_from(TERMINAL_CHAT_WINDOW.as_millis()).unwrap_or(u64::MAX);
    updated_ms <= now_ms.saturating_add(60_000) && now_ms.saturating_sub(updated_ms) <= window
}

/// `~/.claude/sessions` (or `$CLAUDE_CONFIG_DIR/sessions`).
pub fn claude_sessions_dir() -> Option<PathBuf> {
    Some(super::deliver_claude::sessions_dir())
}

/// A check for whether a process id is running. Each id the list asks about is checked on its
/// own and remembered for this list: enumerating every process on the machine (sysinfo) was a
/// third of the Dell engine's idle CPU, run every few seconds for a few dozen ids.
pub fn live_pids() -> impl Fn(u32) -> bool {
    let seen = std::cell::RefCell::new(std::collections::HashMap::<u32, bool>::new());
    move |pid| {
        *seen
            .borrow_mut()
            .entry(pid)
            .or_insert_with(|| pid_running(pid))
    }
}

#[cfg(unix)]
fn pid_running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn pid_running(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked, used for one query and closed.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let running =
            GetExitCodeProcess(handle, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(handle);
        running
    }
}

fn title_for(name: &str, cwd: &str, fallback: &str) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    Path::new(cwd)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

thread_local! {
    /// Time this thread spent waiting for the roster's process-wide locks since it last asked
    /// (`take_lock_wait`): a sweep logs it, so a slow sweep says whether it waited on another.
    static LOCK_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// `lock`, recovered from poisoning, with the wait added to this thread's `LOCK_WAIT`. The shared
/// state a sweep and a delivery both use (the Desktop memo, the process answers, Codex discovery,
/// the known Codex databases, the hub's snapshot) is locked through this, and none of it is held
/// across a file, process or database read: state is read under the lock, the read runs after it
/// is released, and the result is published under it again.
pub(super) fn lock_timed<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    let began = Instant::now();
    let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let waited = began.elapsed();
    LOCK_WAIT.with(|total| total.set(total.get().saturating_add(waited)));
    guard
}

/// The lock wait this thread has gathered since the last call, and start again from zero.
pub(super) fn take_lock_wait() -> Duration {
    LOCK_WAIT.with(|total| total.replace(Duration::ZERO))
}

/// `start_identity`, remembered for a minute for the same pid, recorded start and domain.
///
/// On a Mac the answer comes from running `ps`, and the hub lists the chats every few seconds:
/// one process start per Claude chat per listing. A pid with the same recorded start cannot
/// change its answer while that process lives; the minute bounds the case where it died and
/// the pid went to another process. Delivery asks afresh and never comes through here.
fn listed_identity(pid: u32, recorded: Option<&str>, domain: Option<&str>) -> Option<bool> {
    struct Known {
        pid: u32,
        recorded: Option<String>,
        domain: Option<String>,
        at: Instant,
        answer: Option<bool>,
    }
    static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());
    let same = |k: &Known| {
        k.pid == pid && k.recorded.as_deref() == recorded && k.domain.as_deref() == domain
    };
    let fresh = Duration::from_secs(60);
    {
        let known = lock_timed(&KNOWN);
        if let Some(k) = known.iter().find(|k| same(k) && k.at.elapsed() < fresh) {
            return k.answer;
        }
    }
    // The process query runs with no lock held: a slow `ps` or OpenProcess for one chat never
    // holds another caller's lookup behind it.
    let answer = start_identity(pid, recorded, domain);
    let mut known = lock_timed(&KNOWN);
    known.retain(|k| !same(k) && k.at.elapsed() < fresh);
    known.push(Known {
        pid,
        recorded: recorded.map(str::to_string),
        domain: domain.map(str::to_string),
        at: Instant::now(),
        answer,
    });
    answer
}

/// A Claude session file's entrypoint decides whether it is a chat to list:
/// * Claude Desktop and the IDE extension (`claude-vscode`) are app chats: always listed
///   (a file without the key is an older Claude's and is kept).
/// * The terminal (`cli`) is listed only when `terminal` is on, the session is `interactive`
///   or a background job (`bg`) that is not a `spare` (a job Claude Code keeps warm with no
///   chat in it yet), and its newest `statusUpdatedAt` / `updatedAt` is within `TERMINAL_CHAT_WINDOW`. On Linux
///   (the headless server, no host app) a terminal chat older than the window stays listed
///   while its process is alive and its messaging socket still exists (`old_terminal_chat_kept`):
///   the server's chats are terminal chats, often idle for days, and a chat that is not listed
///   cannot be messaged at all. It is listed with its real last-activity time, so the
///   `stale_recipient` rule (`is_stale_recipient`) and `--even-if-stale` apply to it.
/// * Anything else is not a chat: SDK and non-interactive sessions, the Pulse hub's own
///   registration (`pulse-hub`, which Claude needs to accept its posts) and `cc-post`.
fn listed_entrypoint(value: &Value, terminal: bool, now_ms: u64) -> bool {
    match value.get("entrypoint").and_then(Value::as_str) {
        None | Some("claude-desktop" | "claude-vscode") => true,
        Some("cli") => {
            terminal
                && terminal_kind_listed(value)
                && ["statusUpdatedAt", "updatedAt"]
                    .iter()
                    .filter_map(|k| value.get(*k).and_then(Value::as_u64))
                    .max()
                    .is_some_and(|ms| {
                        within_terminal_window(ms, now_ms)
                            || (ms <= now_ms.saturating_add(60_000)
                                && old_terminal_chat_kept(value))
                    })
        }
        Some(_) => false,
    }
}

fn terminal_kind_listed(value: &Value) -> bool {
    match value.get("kind").and_then(Value::as_str) {
        Some("interactive") => true,
        Some("bg") => value.get("spare").and_then(Value::as_bool) != Some(true),
        _ => false,
    }
}

/// Whether a terminal chat older than `TERMINAL_CHAT_WINDOW` is still listed: only on Linux, where
/// there is no host app and the chats are terminal chats, and only while its registry entry
/// names a messaging socket that exists as a socket and its pid still belongs to the process the
/// entry was written for (`pid_reused`). The caller has not yet checked that the process is
/// alive (`parse_claude` does, right after). A Claude killed without cleanup leaves its entry and
/// socket file, so the socket alone would list a dead chat for ever once an unrelated process
/// takes its pid; the start time closes that. Nothing is opened or connected here, the path is
/// only looked at.
#[cfg(target_os = "linux")]
fn old_terminal_chat_kept(value: &Value) -> bool {
    use std::os::unix::fs::FileTypeExt;
    value
        .get("messagingSocketPath")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .and_then(|path| std::fs::symlink_metadata(path).ok())
        .is_some_and(|meta| meta.file_type().is_socket())
        && !pid_reused(value)
}

/// How much later than the entry's `startedAt` a process may have started and still be its
/// owner. The entry is written after the process starts, so the true gap is about zero or
/// negative; the rest is the one-second resolution of the boot time and a wall clock that was
/// stepped since boot. A reused pid belongs to a process that started after the old chat died,
/// and this check runs only for chats idle over six hours, so two minutes loses no live chat and
/// no real reuse.
#[cfg(target_os = "linux")]
const PID_REUSE_TOLERANCE_MS: u64 = 120_000;

/// True when the process now holding the entry's pid started clearly after the entry says the
/// chat did, so the pid was reused. Anything that cannot be read or compared (no `startedAt`, no
/// `/proc` data) is not proof of reuse: the chat stays listed on the strength of its socket.
#[cfg(target_os = "linux")]
fn pid_reused(value: &Value) -> bool {
    let (Some(pid), Some(started)) = (
        value
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok()),
        value.get("startedAt").and_then(Value::as_u64),
    ) else {
        return false;
    };
    // Milliseconds since the epoch; a value that small is seconds.
    let started_ms = if started < 100_000_000_000 {
        started.saturating_mul(1000)
    } else {
        started
    };
    process_started_ms(pid)
        .is_some_and(|actual| actual > started_ms.saturating_add(PID_REUSE_TOLERANCE_MS))
}

/// When process `pid` started, in milliseconds since the epoch, from `/proc/<pid>/stat` (field 22,
/// clock ticks after boot) and the boot time in `/proc/stat`. None when either cannot be read.
#[cfg(target_os = "linux")]
fn process_started_ms(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) may hold spaces and parentheses: fields resume after the last
    // `)`, field 3 first, so field 22 is the 20th after it.
    let after = &stat[stat.rfind(')')? + 1..];
    let ticks: u64 = after.split_whitespace().nth(19)?.parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|hz| *hz > 0)?;
    let boot: u64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok())?;
    Some(
        boot.saturating_mul(1000)
            .saturating_add(ticks.saturating_mul(1000) / hz),
    )
}

#[cfg(not(target_os = "linux"))]
fn old_terminal_chat_kept(_value: &Value) -> bool {
    false
}

fn parse_claude(
    value: Value,
    alive: &dyn Fn(u32) -> bool,
    terminal: bool,
    now_ms: u64,
) -> Option<LocalSession> {
    let pid = u32::try_from(value.get("pid")?.as_u64()?).ok()?;
    // Checked before the process: a stale terminal file costs no process lookup.
    if !listed_entrypoint(&value, terminal, now_ms) {
        return None;
    }
    if !alive(pid) {
        return None;
    }
    // A reused pid is not this chat: the process must have started when the file says.
    let recorded_start = text_of(&value["procStart"]);
    let domain = text_of(&value["pidDomain"]);
    let liveness = match listed_identity(pid, recorded_start.as_deref(), domain.as_deref()) {
        Some(true) => "live",
        Some(false) => return None,
        None => "unknown",
    };
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let id = text("sessionId").filter(|s| !s.is_empty())?;
    let cwd = text("cwd").unwrap_or_default();
    let name = title_for(&text("name").unwrap_or_default(), &cwd, "Claude chat");
    Some(LocalSession {
        id,
        kind: "claude".to_string(),
        name,
        cwd,
        status: text("status").unwrap_or_else(|| "unknown".to_string()),
        updated_ms: ["statusUpdatedAt", "updatedAt"]
            .iter()
            .find_map(|k| value.get(*k).and_then(Value::as_u64)),
        liveness: liveness.to_string(),
        pid: Some(pid),
        messaging_socket: text("messagingSocketPath").filter(|s| !s.is_empty()),
        peer_protocol: value.get("peerProtocol").and_then(Value::as_u64),
        entrypoint: text("entrypoint"),
        raw: value,
    })
}

type RegistryCache = HashMap<std::path::PathBuf, (std::time::SystemTime, u64, Value)>;

fn claude_registry_cache() -> std::sync::MutexGuard<'static, RegistryCache> {
    static CACHE: std::sync::OnceLock<Mutex<RegistryCache>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// One Claude registry file's JSON, parsed again only when its (mtime, length) changed.
/// Liveness and recency are still judged on every listing from the cached value.
fn claude_registry_value(entry: &std::fs::DirEntry) -> Option<Value> {
    let path = entry.path();
    let stamp = entry
        .metadata()
        .ok()
        .and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((m, l)) = stamp
        && let Some((cm, cl, value)) = claude_registry_cache().get(&path)
        && (*cm, *cl) == (m, l)
    {
        return Some(value.clone());
    }
    let value: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    if let Some((m, l)) = stamp {
        claude_registry_cache().insert(path, (m, l, value.clone()));
    }
    Some(value)
}

/// Live Claude chats described by the `*.json` files in `dir`. `terminal` adds the
/// interactive terminal chats active within `TERMINAL_CHAT_WINDOW` (see `listed_entrypoint`).
pub fn claude_sessions_in(
    dir: &Path,
    alive: &dyn Fn(u32) -> bool,
    terminal: bool,
) -> Vec<LocalSession> {
    let now_ms = super::envelope::now_ms();
    // The files this listing saw: a cached file not among them is gone, so the cache cannot
    // grow (no second stat per cached file on every listing).
    let mut seen: std::collections::HashSet<PathBuf> = Default::default();
    let mut sessions: Vec<LocalSession> = std::fs::read_dir(dir)
        .map(|listing| {
            listing
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| {
                    seen.insert(e.path());
                    claude_registry_value(&e)
                })
                .filter_map(|value| parse_claude(value, alive, terminal, now_ms))
                .collect()
        })
        .unwrap_or_default();
    claude_registry_cache().retain(|p, _| p.parent() != Some(dir) || seen.contains(p));
    sessions.sort_by(|a, b| a.id.cmp(&b.id));
    // One session id can have two files (a resumed chat's old file, still alive): one row.
    keep_newest(sessions, |s| s.id.clone(), |s| s.updated_ms)
}

/// One row per `key`, the one with the newest `updated` (the first one on a tie). Rows keep
/// the order of their first occurrence.
fn keep_newest<T, K: Eq + Hash>(
    rows: Vec<T>,
    key: impl Fn(&T) -> K,
    updated: impl Fn(&T) -> Option<u64>,
) -> Vec<T> {
    let mut at: HashMap<K, usize> = HashMap::new();
    let mut out: Vec<T> = Vec::with_capacity(rows.len());
    for row in rows {
        let k = key(&row);
        if let Some(&i) = at.get(&k) {
            if updated(&row).unwrap_or(0) > updated(&out[i]).unwrap_or(0) {
                out[i] = row;
            }
            continue;
        }
        at.insert(k, out.len());
        out.push(row);
    }
    out
}

/// Every chat on this computer: live Claude chats from disk, plus live chats
/// registered that disk discovery did not already list.
pub fn local_sessions_in(
    store: &Store,
    claude_dir: Option<&Path>,
    alive: &dyn Fn(u32) -> bool,
) -> Vec<LocalSession> {
    local_sessions_in_with(store, claude_dir, alive, store.terminal_chats())
}

/// `local_sessions_in` with the terminal chats forced on or off, whatever the roster setting says.
pub fn local_sessions_in_with(
    store: &Store,
    claude_dir: Option<&Path>,
    alive: &dyn Fn(u32) -> bool,
    terminal: bool,
) -> Vec<LocalSession> {
    let sessions = claude_dir
        .map(|dir| claude_sessions_in(dir, alive, terminal))
        .unwrap_or_default();
    with_registered(store, sessions, alive)
}

/// Live Claude chats from every Claude profile folder on this computer
/// (`deliver_claude::sessions_dirs`, #350). A chat in another profile carries the profile in its
/// name ("the host app VM (Claude B)"); a chat found in two folders is listed once.
pub fn claude_sessions_all(alive: &dyn Fn(u32) -> bool, terminal: bool) -> Vec<LocalSession> {
    let mut sessions: Vec<(LocalSession, Option<String>)> = Vec::new();
    for (dir, label) in super::deliver_claude::sessions_dirs() {
        // The account this folder is signed in to, so a running or terminal chat names it.
        let account = dir
            .parent()
            .and_then(rightkit_ai_accounts::names::account_of_config);
        for mut session in claude_sessions_in(&dir, alive, terminal) {
            if let Some(label) = &label {
                session.name = format!("{} ({label})", session.name);
            }
            // A session id in two profile folders is one chat: the newest copy wins, with the
            // account and recency of that copy. The first folder read is not the newest, and the
            // folder read first depends on which process lists (the hub, ssh, a terminal), so
            // keeping it made a linked computer's row show another account and an older age.
            match sessions.iter().position(|(s, _)| s.id == session.id) {
                Some(at) => {
                    if session.updated_ms.unwrap_or(0) > sessions[at].0.updated_ms.unwrap_or(0) {
                        sessions[at] = (session, account.clone());
                    }
                }
                None => sessions.push((session, account.clone())),
            }
        }
    }
    // With more than one account's chats on this computer, each chat names its account.
    let several = sessions
        .iter()
        .filter_map(|(_, account)| account.as_deref())
        .collect::<std::collections::HashSet<_>>()
        .len()
        > 1;
    sessions
        .into_iter()
        .map(|(mut session, account)| {
            if several && let Some(account) = account {
                set_account(
                    &mut session,
                    &rightkit_ai_accounts::desktop::account_label(&account),
                );
            }
            session
        })
        .collect()
}

/// Records the account label on a chat (in `raw`, so no constructor changes): listings show it
/// beside the name, and it is never part of the name a send matches.
fn set_account(session: &mut LocalSession, label: &str) {
    if !session.raw.is_object() {
        session.raw = serde_json::json!({});
    }
    session.raw["pulseAccount"] = Value::String(label.to_string());
}

/// `sessions` plus the live chats registered with the host app that disk discovery did not list.
fn with_registered(
    store: &Store,
    mut sessions: Vec<LocalSession>,
    alive: &dyn Fn(u32) -> bool,
) -> Vec<LocalSession> {
    for registered in store.registered_sessions() {
        if !alive(registered.pid) || sessions.iter().any(|s| s.id == registered.id) {
            continue;
        }
        sessions.push(registered_row(&registered));
    }
    sessions
}

/// How many idle Claude Desktop chats (newest first) are listed.
const IDLE_DESKTOP_LIMIT: usize = 100;

/// What the idle-chat listing keeps of one Desktop chat record.
#[derive(Clone)]
struct DesktopRecord {
    host: String,
    cli: String,
    cwd: String,
    title: String,
    last_activity: Option<u64>,
    /// The account folder the record sits under (its id).
    account: String,
}

/// (mtime, length, parsed record, when it was last fully parsed).
type DesktopCache = std::collections::HashMap<
    std::path::PathBuf,
    (
        std::time::SystemTime,
        u64,
        Option<DesktopRecord>,
        std::time::Instant,
    ),
>;

/// A live Desktop session rewrites its record every few seconds, and a full parse skips the whole
/// message cache (up to ~300 KB). A record that only grew or was touched is not parsed again for
/// this long; the fields the roster uses (ids, cwd, title, archived/scheduled flags) change
/// rarely, and `last_activity` is taken from the new mtime meanwhile. A deferred change is never
/// lost: the cache keeps the last parsed stamp and re-arms the sweep until the full parse runs,
/// so a rename, archive or schedule change shows at most this long (plus one debounce) late.
const DESKTOP_REPARSE_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

fn desktop_cache() -> std::sync::MutexGuard<'static, DesktopCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<DesktopCache>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// One Desktop chat record, parsed only when its (mtime, length) changed since the last refresh
/// `None` when unreadable, archived, scheduled or missing its ids. `meta` is the file's
/// metadata, from the directory listing (full sweep) or a stat of just this file (a refresh).
fn desktop_record(path: &std::path::Path, meta: &std::fs::Metadata) -> Option<DesktopRecord> {
    let Some(stamp) = meta.modified().ok().map(|m| (m, meta.len())) else {
        // No readable stamp: the record is not judged, and no older answer for it is kept.
        desktop_cache().remove(path);
        return None;
    };
    if let Some((m, l, rec, parsed)) = desktop_cache().get_mut(path) {
        if (*m, *l) == stamp {
            return rec.clone();
        }
        // Changed, but only forward and only recently parsed: reuse the fields, advance the
        // activity time to the new mtime. A shrunk or replaced file (older mtime, shorter) and a
        // record that was not a chat (None: it may have been unarchived) are parsed in full.
        if rec.is_some()
            && stamp.0 >= *m
            && stamp.1 >= *l
            && parsed.elapsed() < DESKTOP_REPARSE_AFTER
        {
            if let Some(r) = rec.as_mut()
                && r.last_activity.is_some()
                && let Ok(ms) = stamp.0.duration_since(std::time::UNIX_EPOCH)
            {
                r.last_activity = r.last_activity.max(Some(ms.as_millis() as u64));
            }
            // The cached stamp stays the last fully parsed one, so every later look still sees
            // the change and parses in full once DESKTOP_REPARSE_AFTER has passed; queueing this
            // one record makes that happen even if the file is not touched again (no watch event).
            desktop_touched().insert(path.to_path_buf());
            return rec.clone();
        }
    }
    // A record untouched for 30 days is not a chat anyone is coming back to: not read at all.
    // The Dell has 6,000+ records (~950 MB, some 300 KB each), so this and the typed read below
    // keep the first sweep after a start from parsing every one in full.
    if meta
        .modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age > std::time::Duration::from_secs(30 * 86_400))
    {
        desktop_cache().insert(
            path.to_path_buf(),
            (stamp.0, stamp.1, None, std::time::Instant::now()),
        );
        return None;
    }
    /// Only the fields the roster uses; the rest of the record (its message cache) is skipped
    /// by the parser without being built.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RecordFields {
        session_id: Option<String>,
        cli_session_id: Option<String>,
        cwd: Option<String>,
        title: Option<String>,
        last_activity_at: Option<u64>,
        is_archived: Option<bool>,
        scheduled_task_id: Option<serde::de::IgnoredAny>,
    }
    let nonempty = |v: Option<String>| v.filter(|s| !s.is_empty());
    let rec = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<RecordFields>(&bytes).ok())
        .and_then(|value| {
            if value.is_archived == Some(true) || value.scheduled_task_id.is_some() {
                return None;
            }
            Some(DesktopRecord {
                host: nonempty(value.session_id)?,
                cli: nonempty(value.cli_session_id)?,
                cwd: value.cwd.unwrap_or_default(),
                title: value.title.unwrap_or_default(),
                last_activity: value.last_activity_at,
                account: path
                    .parent()
                    .and_then(std::path::Path::parent)
                    .and_then(|dir| dir.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            })
        });
    desktop_cache().insert(
        path.to_path_buf(),
        (stamp.0, stamp.1, rec.clone(), std::time::Instant::now()),
    );
    rec
}

/// The idle Claude Desktop Code chats: Desktop keeps one record per chat,
/// `<data folder>/claude-code-sessions/<account>/<org>/local_<uuid>.json`, whether or not the chat's
/// CLI is running. A chat with no running process has no registry file and no pipe, so the
/// process-based listing never saw it. Each one the signed-in account has, not archived or
/// scheduled and not already listed as running, is added as a `stale` chat with status `idle`. Its
/// id is the CLI session id; `raw` carries Desktop's record id (`hostSessionId`) so a send can
/// wake it (`deliver_claude::wake_idle_desktop`). `others` adds the data folders of the other
/// Claude profiles (Claude B); only the default folder's Desktop takes the `claude://` link a
/// wake uses, so a chat elsewhere is listed but marked not wakeable.
pub fn add_idle_desktop(sessions: &mut Vec<LocalSession>, others: bool) {
    let mut idle: Vec<LocalSession> = Vec::new();
    let scan = desktop_scan(others);
    let several = several_accounts(&scan);
    // The scan is newest first, so the listing stops at the limit instead of building a row for
    // every record (the Dell has thousands) only to cut the list after sorting; a record skipped
    // as already listed depends only on earlier rows, so the cut list is the same.
    for (root, label, main, rec) in scan.iter() {
        if idle.len() >= IDLE_DESKTOP_LIMIT {
            break;
        }
        let (host, cli) = (rec.host.as_str(), rec.cli.as_str());
        if sessions
            .iter()
            .chain(idle.iter())
            .any(|s| s.id == cli || s.raw["hostSessionId"].as_str() == Some(host))
        {
            continue;
        }
        idle.push(idle_desktop_row(
            root,
            label.as_deref(),
            *main,
            rec,
            several,
        ));
    }
    idle.sort_by_key(|a| std::cmp::Reverse(a.updated_ms));
    idle.truncate(IDLE_DESKTOP_LIMIT);
    *lock_timed(&IDLE_LISTED) = Some(std::sync::Arc::new(idle.clone()));
    sessions.extend(idle);
}

/// The idle Desktop chats the last `add_idle_desktop` listed (at most `IDLE_DESKTOP_LIMIT`, none
/// already running): what `kept_idle_desktop` answers from, so a lookup reaches no idle chat the
/// listing leaves out.
static IDLE_LISTED: Mutex<Option<std::sync::Arc<Vec<LocalSession>>>> = Mutex::new(None);

/// With more than one account's chats on this computer, each chat names its account.
fn several_accounts(scan: &DesktopRows) -> bool {
    scan.iter()
        .map(|(_, _, _, rec)| rec.account.as_str())
        .filter(|a| !a.is_empty())
        .collect::<std::collections::HashSet<_>>()
        .len()
        > 1
}

/// One idle Desktop chat as the roster lists it (`add_idle_desktop`).
fn idle_desktop_row(
    root: &Path,
    label: Option<&str>,
    main: bool,
    rec: &DesktopRecord,
    several_accounts: bool,
) -> LocalSession {
    let cwd = rec.cwd.as_str();
    let mut name = title_for(&rec.title, cwd, "Chat");
    if let Some(label) = label {
        name = format!("{name} ({label})");
    }
    let account = if several_accounts && !rec.account.is_empty() {
        rightkit_ai_accounts::desktop::account_label(&rec.account)
    } else {
        String::new()
    };
    LocalSession {
        id: rec.cli.clone(),
        kind: "claude".to_string(),
        name,
        cwd: cwd.to_string(),
        status: "idle".to_string(),
        updated_ms: rec.last_activity,
        liveness: "stale".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: Some("claude-desktop".to_string()),
        raw: serde_json::json!({
            "hostSessionId": rec.host,
            "desktopIdle": true,
            "desktopWakeable": main,
            "desktopRoot": root.to_string_lossy(),
            "pulseAccount": account,
        }),
    }
}

/// The idle Desktop chat `id` (its CLI session id or Desktop's record id) as the last Desktop
/// listing (`add_idle_desktop`) listed it: one of the `IDLE_DESKTOP_LIMIT` newest idle chats, as
/// the sweep and `chat.peers` list them, never an older record of the kept scan. Reads nothing
/// from disk: no folder walk, no record parse.
fn kept_idle_desktop(id: &str) -> Option<LocalSession> {
    let listed = lock_timed(&IDLE_LISTED)
        .as_ref()
        .map(std::sync::Arc::clone)?;
    listed
        .iter()
        .find(|s| s.id == id || s.raw["hostSessionId"].as_str() == Some(id))
        .cloned()
}

/// Set by the folder watch (engine) when the folder layout may have changed (a record or folder
/// appeared, went or moved, the watch lost events): the next listing walks the folders again.
static DESKTOP_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// A folder watch is running, so an unchanged folder needs no directory sweep.
static DESKTOP_WATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Slow backstop: with a watch running, the folders are still walked this often.
const DESKTOP_BACKSTOP: std::time::Duration = std::time::Duration::from_secs(120);
/// A watch-flagged change is looked at at most this often (active Desktop sessions flag one every
/// few seconds, so while Desktop is busy this is the rate: over the Dell's 6,000+ records a walk
/// every 10 s was a large share of its idle CPU, #449). The idle list has no liveness of its own
/// (running chats come from the registry files), so it only lags new, renamed or reordered idle
/// chats by this much.
const DESKTOP_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(30);
/// More queued record changes than this and the folders are walked instead (an overflowing watch).
const DESKTOP_TOUCHED_LIMIT: usize = 4096;

type DesktopRows = Vec<(PathBuf, Option<String>, bool, DesktopRecord)>;
/// Shared, so a listing that finds the folders unchanged takes a pointer, not a copy of every record.
type DesktopScan = std::sync::Arc<DesktopRows>;

/// One record file the last full walk saw (chat or not), with the data folder it sits under.
struct DesktopFile {
    path: PathBuf,
    root: PathBuf,
    label: Option<String>,
    main: bool,
}

struct DesktopMemo {
    others: bool,
    /// When the folders were last walked in full (the backstop's clock).
    walked: std::time::Instant,
    /// When `scan` was last produced, by a walk or a refresh (the debounce's clock).
    scanned: std::time::Instant,
    /// Every record file of the last walk, in walk order. Shared, so a refresh reads it after the
    /// memo's lock is released.
    files: std::sync::Arc<Vec<DesktopFile>>,
    scan: DesktopScan,
}

/// The last Desktop listing (`desktop_scan`). Locked only to read or publish it, never across the
/// folder walk or a record read.
static DESKTOP_MEMO: Mutex<Option<DesktopMemo>> = Mutex::new(None);

/// One Desktop listing at a time (`desktop_scan_with`): held from taking the pending changes to
/// publishing the result, so a walk never publishes over a newer refresh or walk and a refresh
/// never drops changes it took. The memo itself stays free meanwhile.
static DESKTOP_FLIGHT: Mutex<()> = Mutex::new(());

/// Record files the watch reported changed (or whose deferred re-parse is due) since the last
/// listing: a listing re-looks at just these, not at every record in the folders.
fn desktop_touched() -> std::sync::MutexGuard<'static, std::collections::HashSet<PathBuf>> {
    static TOUCHED: std::sync::OnceLock<Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    TOUCHED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// The folder watch reports the folder layout may have changed: the next listing walks again.
pub fn mark_desktop_dirty() {
    DESKTOP_DIRTY.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The folder watch reports a change at `path`. A record file (`local_*.json`) is re-looked at
/// alone: a record already known is stat-ed and re-parsed only if its (mtime, length) moved, and
/// one not known, or gone, makes the next listing walk the folders. `modify_only` is a content or
/// metadata change (not a create, delete or move): a change to a folder itself adds no record, so
/// it is ignored. A create, delete or move of anything else that is not a side file (no `.` in its
/// name: an account or org folder, a uuid) walks the folders; temporary files beside a record do not.
pub fn mark_desktop_path(path: &std::path::Path, modify_only: bool) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.starts_with("local_") && name.ends_with(".json") {
        let mut touched = desktop_touched();
        touched.insert(path.to_path_buf());
        if touched.len() > DESKTOP_TOUCHED_LIMIT {
            touched.clear();
            mark_desktop_dirty();
        }
    } else if !modify_only && !name.contains('.') {
        mark_desktop_dirty();
    }
}

/// Whether a folder watch is running (`false` when it ended or could not start).
pub fn set_desktop_watched(watched: bool) {
    DESKTOP_WATCHED.store(watched, std::sync::atomic::Ordering::SeqCst);
    if !watched {
        mark_desktop_dirty();
    }
}

/// The Desktop chat records. With a watch running: the last answer while nothing changed; after a
/// change to known record files, those files alone are re-looked at (no directory walk, no stat of
/// the rest); the folders are walked in full only on a layout change, when `others` changed, once
/// `DESKTOP_BACKSTOP` has passed, or when no watch runs (then every call walks, as before). In any
/// walk an unchanged record (path, length, mtime) is not parsed again.
///
/// The memo is locked to decide and to publish, never across the walk or a record read (the Dell's
/// walk covers 6,000+ records in 7 folders). Listings run one at a time (`DESKTOP_FLIGHT`): a
/// second caller waits for the first, as it waited for the memo before, and then reads its result.
fn desktop_scan(others: bool) -> DesktopScan {
    desktop_scan_with(others, desktop_sweep)
}

/// `desktop_scan`, with `walk` walking the folders (`desktop_sweep`).
fn desktop_scan_with(
    others: bool,
    walk: impl FnOnce(bool) -> (DesktopRows, Vec<DesktopFile>),
) -> DesktopScan {
    use std::sync::atomic::Ordering::SeqCst;
    /// What the memo says to do, decided under its lock and done after it is released.
    enum Plan {
        Refresh(std::sync::Arc<Vec<DesktopFile>>, Vec<PathBuf>),
        Walk,
    }
    let _flight = lock_timed(&DESKTOP_FLIGHT);
    let plan = {
        let memo = lock_timed(&DESKTOP_MEMO);
        // Taken before anything is looked at: a change that lands during this listing sets them
        // again and is seen by the next one.
        let dirty = DESKTOP_DIRTY.swap(false, SeqCst);
        let touched: Vec<PathBuf> = desktop_touched().drain().collect();
        match memo.as_ref() {
            Some(m) if DESKTOP_WATCHED.load(SeqCst) && m.others == others => {
                let pending = dirty || !touched.is_empty();
                if !pending && m.walked.elapsed() < DESKTOP_BACKSTOP {
                    return std::sync::Arc::clone(&m.scan);
                }
                if pending && m.scanned.elapsed() < DESKTOP_DEBOUNCE {
                    // Too soon: keep the changes so they are looked at once the debounce passes.
                    if dirty {
                        mark_desktop_dirty();
                    }
                    desktop_touched().extend(touched);
                    return std::sync::Arc::clone(&m.scan);
                }
                if !dirty && m.walked.elapsed() < DESKTOP_BACKSTOP {
                    Plan::Refresh(std::sync::Arc::clone(&m.files), touched)
                } else {
                    Plan::Walk
                }
            }
            _ => Plan::Walk,
        }
    };
    // A touched record that is new or gone makes the refresh give up: fall through to the walk.
    if let Plan::Refresh(files, touched) = &plan
        && let Some(rows) = desktop_refresh(files, touched)
    {
        let scan = std::sync::Arc::new(rows);
        let mut memo = lock_timed(&DESKTOP_MEMO);
        // `DESKTOP_FLIGHT` keeps any other listing out, so the memo is still the walk refreshed.
        if let Some(m) = memo.as_mut()
            && std::sync::Arc::ptr_eq(&m.files, files)
        {
            m.scan = std::sync::Arc::clone(&scan);
            m.scanned = std::time::Instant::now();
        } else {
            // Not published: its changes are looked at again by the next listing.
            desktop_touched().extend(touched.iter().cloned());
        }
        return scan;
    }
    let (rows, files) = walk(others);
    let scan = std::sync::Arc::new(rows);
    let now = std::time::Instant::now();
    *lock_timed(&DESKTOP_MEMO) = Some(DesktopMemo {
        others,
        walked: now,
        scanned: now,
        files: std::sync::Arc::new(files),
        scan: std::sync::Arc::clone(&scan),
    });
    scan
}

/// The listing after a change to some known record files: each touched one is stat-ed and, if its
/// stamp moved, parsed again (`desktop_record`); every other record keeps its cached answer, with
/// no stat. `None` when a touched path is not a known record file or cannot be stat-ed (a new or
/// deleted record): the layout changed, and only a walk can say how.
fn desktop_refresh(files: &[DesktopFile], touched: &[PathBuf]) -> Option<DesktopRows> {
    for path in touched {
        if !files.iter().any(|f| f.path == *path) {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        desktop_record(path, &meta);
    }
    Some(desktop_rows(files))
}

/// The rows for `files` from the record cache, newest first, one per chat (the same chat is
/// recorded under several account/org folders: listed once, newest kept).
fn desktop_rows(files: &[DesktopFile]) -> DesktopRows {
    let mut found: DesktopRows = {
        let cache = desktop_cache();
        files
            .iter()
            .filter_map(|f| match cache.get(&f.path) {
                Some((_, _, Some(rec), _)) => {
                    Some((f.root.clone(), f.label.clone(), f.main, rec.clone()))
                }
                _ => None,
            })
            .collect()
    };
    found.sort_by_key(|(_, _, _, rec)| std::cmp::Reverse(rec.last_activity));
    let mut cli_seen: std::collections::HashSet<String> = Default::default();
    found.retain(|(_, _, _, rec)| cli_seen.insert(rec.cli.clone()));
    found
}

fn desktop_sweep(others: bool) -> (DesktopRows, Vec<DesktopFile>) {
    let mut files: Vec<DesktopFile> = Vec::new();
    for (root, label, main) in super::deliver_claude::desktop_chat_roots() {
        if !main && !others {
            continue;
        }
        // Every account folder (any signed-in account), not only `lastKnownAccountUuid`:
        // a slot's chats may sit under an account the config no longer names.
        let Ok(accounts) = std::fs::read_dir(root.join("claude-code-sessions")) else {
            continue;
        };
        let orgs: Vec<std::fs::DirEntry> = accounts
            .flatten()
            .filter_map(|a| std::fs::read_dir(a.path()).ok())
            .flat_map(|d| d.flatten())
            .collect();
        for org in orgs {
            let Ok(records) = std::fs::read_dir(org.path()) else {
                continue;
            };
            let org_path = org.path();
            let mut seen: std::collections::HashSet<std::path::PathBuf> = Default::default();
            for record in records.flatten() {
                let file = record.file_name().to_string_lossy().into_owned();
                if !file.starts_with("local_") || !file.ends_with(".json") {
                    continue;
                }
                let path = record.path();
                // Seen before it is judged: a record that is not a chat (archived, scheduled, older
                // than 30 days) is cached as such, and must stay cached. Marking only the chats
                // let the `retain` below drop those entries every sweep, so each sweep read and
                // parsed every archived record in full again (#444: the Dell's ~290 MB per sweep).
                seen.insert(path.clone());
                if let Ok(meta) = record.metadata() {
                    desktop_record(&path, &meta);
                } else {
                    desktop_cache().remove(&path);
                }
                files.push(DesktopFile {
                    path,
                    root: root.clone(),
                    label: label.clone(),
                    main,
                });
            }
            desktop_cache()
                .retain(|path, _| path.parent() != Some(org_path.as_path()) || seen.contains(path));
        }
    }
    (desktop_rows(&files), files)
}

/// How many Codex threads (newest first, not archived) are listed.
pub const CODEX_THREAD_LIMIT: usize = 100;

/// How many of the newest Codex threads have their rollout file read for their liveness
/// (the rest are judged by their hook heartbeat alone; a rollout tail is up to 512 KiB).
const CODEX_ROLLOUT_LIMIT: usize = 20;

/// A Codex thread as a chat here. Codex keeps no registry of open chats, so liveness comes
/// from the same evidence delivery uses (`deliver_codex::chat_state_of`): the Codex hook's
/// last run for the thread and, when `inspect`, the last lifecycle event in its rollout.
/// A running turn is "live" with status "busy"; a chat between turns (a run ended, the last
/// turn finished, stopped by its owner, or no tool run for ten minutes) is "stale", the
/// roster's closest word for "not running anything" (it has no "idle" liveness), with
/// status "idle"; "unknown" only when there is neither a hook run nor a readable rollout,
/// and then the status only says how recently the thread was written.
fn codex_session(thread: CodexThread, inspect: bool) -> LocalSession {
    let (liveness, observed) = match chat_state_of(&thread.id, inspect) {
        ChatState::Busy => ("live", Some("busy")),
        ChatState::Stopped | ChatState::Idle | ChatState::Quiet => ("stale", Some("idle")),
        ChatState::Unknown => ("unknown", None),
    };
    let status = if thread.archived {
        "archived".to_string()
    } else {
        observed.map_or_else(|| codex_status(thread.updated_ms), str::to_string)
    };
    LocalSession {
        name: title_for(&thread.name, "", "Codex chat"),
        raw: serde_json::json!({
            "id": thread.id,
            "thread_name": thread.name,
            "updated_at": thread.updated_at,
            "updated_at_ms": thread.updated_ms,
            "archived": thread.archived,
        }),
        id: thread.id,
        kind: "codex".to_string(),
        cwd: thread.cwd,
        status,
        updated_ms: Some(thread.updated_ms).filter(|m| *m > 0 && !in_future(*m)),
        liveness: liveness.to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
    }
}

/// Add the Codex threads in `threads` that are not already listed. App threads always; an
/// interactive terminal thread (`CodexThread::terminal`) only when `terminal` is on and the
/// thread was written within `TERMINAL_CHAT_WINDOW` (the rollout's write time is the one
/// recency Codex records; the hook heartbeat only follows a turn that wrote it).
pub fn add_codex_threads(
    sessions: &mut Vec<LocalSession>,
    threads: Vec<CodexThread>,
    terminal: bool,
) {
    let now_ms = super::envelope::now_ms();
    // One pass: the threads that will be listed and have their rollout read, decided first, so
    // their rollout paths come from one database query instead of one open per chat.
    let listed = |thread: &CodexThread| {
        !sessions.iter().any(|s| s.id == thread.id)
            && !(thread.terminal
                && !(terminal && within_terminal_window(thread.updated_ms, now_ms)))
    };
    let inspected: Vec<&str> = threads
        .iter()
        .enumerate()
        .filter(|(rank, thread)| *rank < CODEX_ROLLOUT_LIMIT && listed(thread))
        .map(|(_, thread)| thread.id.as_str())
        .collect();
    prime_rollout_paths(&inspected);
    for (rank, thread) in threads.into_iter().enumerate() {
        if sessions.iter().any(|s| s.id == thread.id) {
            continue;
        }
        if thread.terminal && !(terminal && within_terminal_window(thread.updated_ms, now_ms)) {
            continue;
        }
        sessions.push(codex_session(thread, rank < CODEX_ROLLOUT_LIMIT));
    }
    // A thread a running `codex resume <id>` terminal session has open is a terminal chat
    // whatever created it: a thread begun by `codex exec` and resumed in the TUI has source
    // `exec`, which the list above never selects. The terminal setting applies;
    // the 6-hour window does not, since a running session is live whenever it last wrote.
    if terminal {
        for id in terminal_session_threads(false) {
            if sessions.iter().any(|s| s.id == id) {
                continue;
            }
            if let Ok(Some(thread)) = find_thread_by_id(&id)
                && !thread.archived
            {
                sessions.push(codex_session(thread, true));
            }
        }
    }
}

/// The Codex thread with exactly this id (archived ones too), whether or not it is
/// among the recent threads the roster lists. `Ok(None)` when it does not exist.
pub fn resolve_exact_codex(id: &str) -> Result<Option<LocalSession>, DiscoveryError> {
    Ok(find_thread_by_id(id)?.map(|thread| codex_session(thread, true)))
}

/// A hook harness's session (Muse's or a registered one's) as a chat here: the session's name and
/// folder from the harness's own record, the process from its registration (`pid`) when the hook
/// has registered it. Its liveness comes from the hook's last run (`apply_hook_state`).
fn hook_session(kind: &str, found: MuseSession, pid: Option<u32>) -> LocalSession {
    let mut label = kind.to_string();
    if let Some(first) = label.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    LocalSession {
        name: title_for(&found.title, &found.cwd, &format!("{label} chat")),
        raw: serde_json::json!({
            "id": found.id,
            "title": found.title,
            "updated_at_ms": found.updated_ms,
        }),
        id: found.id,
        kind: kind.to_string(),
        cwd: found.cwd,
        status: "unknown".to_string(),
        updated_ms: Some(found.updated_ms).filter(|m| *m > 0 && !in_future(*m)),
        liveness: "unknown".to_string(),
        pid,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
    }
}

/// What the hook's last run says about a hook harness's chat (Muse or another): a run going is "live" and "busy"; between
/// turns or quiet is "stale" and "idle" (the roster's word for not running anything, as for Codex);
/// "unknown" with only how recently Muse wrote the session when the hook never ran for it.
fn apply_hook_state(session: &mut LocalSession) {
    let (liveness, status) = match deliver_hook::state_of(&session.kind, &session.id) {
        HookState::Busy => ("live", "busy".to_string()),
        HookState::Idle | HookState::Quiet => ("stale", "idle".to_string()),
        HookState::Unknown => (
            "unknown",
            codex_status(session.updated_ms.unwrap_or_default()),
        ),
    };
    session.liveness = liveness.to_string();
    session.status = status;
}

/// Hook-harness chats: Muse and every registered harness (`harness::kinds`, #434). With a
/// harness's switch off none of its chats is listed (registered ones included). With it on, the
/// chats its hook registered (already in `sessions` while their process lives) are kept and joined
/// by the harness's recent sessions, so a chat that has not run the hook yet still shows. A
/// session found only on disk is listed like a Codex terminal thread: only with `terminal` on and
/// active within `TERMINAL_CHAT_WINDOW` (the hook's registration is the evidence of a chat that is
/// open). Liveness comes from the hook's heartbeat for every such chat.
pub fn add_hook_harness_sessions(sessions: &mut Vec<LocalSession>, store: &Store, terminal: bool) {
    let mut kinds = harness::kinds(store);
    for s in sessions.iter() {
        if super::codex_hook::valid_hook_harness(&s.kind) && !kinds.contains(&s.kind) {
            kinds.push(s.kind.clone());
        }
    }
    let now_ms = super::envelope::now_ms();
    for kind in &kinds {
        let enabled = store.harness_chats(kind);
        sessions.retain(|s| enabled || s.kind != *kind);
        let found_sessions = if enabled {
            harness::list(store, kind, muse::SESSION_LIMIT)
        } else {
            Vec::new()
        };
        for mut found in found_sessions {
            let registered = sessions
                .iter()
                .find(|s| s.id == found.id && s.kind == *kind)
                .map(|s| s.pid);
            if registered.is_none() {
                let recent =
                    found.updated_ms > 0 && within_terminal_window(found.updated_ms, now_ms);
                if !(terminal && recent) || sessions.iter().any(|s| s.id == found.id) {
                    continue;
                }
            }
            // The index or folder walk may not know a live chat's name or folder (Muse's index
            // leaves them empty for some sessions): the hook's registration record supplies them,
            // so the chat is listed by name rather than as a generic "Muse chat".
            if found.title.trim().is_empty() || found.cwd.is_empty() {
                let record = store
                    .registered_session(&found.id)
                    .filter(|r| r.kind == *kind);
                if let Some(record) = record {
                    if found.title.trim().is_empty() {
                        found.title = record.name;
                    }
                    if found.cwd.is_empty() {
                        found.cwd = record.cwd;
                    }
                }
            }
            sessions.retain(|s| s.id != found.id);
            let mut session = hook_session(kind, found, registered.flatten());
            // A registered harness's chats are listed from their transcripts, so they can be read.
            if kind != muse::KIND {
                session.raw["history"] = Value::Bool(true);
            }
            sessions.push(session);
        }
    }
    for session in sessions
        .iter_mut()
        .filter(|s| super::codex_hook::valid_hook_harness(&s.kind))
    {
        apply_hook_state(session);
    }
}

/// The hook-harness chat with exactly this id (Muse first), whether or not it is among the recent
/// ones; harnesses whose switch is off are not searched.
pub fn resolve_exact_hook(store: &Store, id: &str) -> Option<LocalSession> {
    harness::kinds(store)
        .into_iter()
        .filter(|kind| store.harness_chats(kind))
        .find_map(|kind| {
            let mut session = hook_session(&kind, harness::find(store, &kind, id)?, None);
            apply_hook_state(&mut session);
            Some(session)
        })
}

/// One chat of this computer by its exact id (or a Claude Desktop record id, `hostSessionId`),
/// read from that chat's own sources only: the Claude registry files, its hook harness, its host
/// app registration, the Desktop listing already kept in memory, its Codex thread by id and the
/// Antigravity index. It never walks the Desktop record folders, lists the Codex threads or reads
/// every registration, so it costs a few small reads where `local_sessions` costs a sweep.
/// The same listing rules apply (terminal window, harness switches, archived threads are not
/// chats); `None` when no source lists the id. The caller holds no lock while it runs.
pub fn local_session_by_id(store: &Store, id: &str) -> Option<LocalSession> {
    if id.is_empty() {
        return None;
    }
    let alive = live_pids();
    let terminal = store.terminal_chats();
    let now_ms = super::envelope::now_ms();
    if let Some(session) = registered_claude(id, &alive, terminal, now_ms) {
        return Some(session);
    }
    let registered = store.registered_session(id).filter(|r| alive(r.pid));
    if let Some(mut session) = resolve_exact_hook(store, id) {
        let own = registered.as_ref().filter(|r| r.kind == session.kind);
        let recent = session
            .updated_ms
            .is_some_and(|ms| within_terminal_window(ms, now_ms));
        if own.is_some() || (terminal && recent) {
            // As `add_hook_harness_sessions`: the registration supplies a name or folder the
            // harness's own record leaves empty.
            if let Some(record) = own {
                session.pid = Some(record.pid);
                if session.cwd.is_empty() {
                    session.cwd.clone_from(&record.cwd);
                }
                let title = session.raw["title"]
                    .as_str()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or(&record.name)
                    .to_string();
                session.name = title_for(&title, &session.cwd, &session.name);
            }
            return Some(session);
        }
    }
    if let Some(record) = registered {
        let hook = super::codex_hook::valid_hook_harness(&record.kind);
        if !hook || store.harness_chats(&record.kind) {
            let mut session = registered_row(&record);
            if record.kind == super::antigravity::KIND {
                // As the listing: the index's row, held by the registered process.
                let mut found = vec![session];
                super::antigravity::add_sessions(&mut found, terminal);
                return found.into_iter().next();
            }
            if hook {
                apply_hook_state(&mut session);
            }
            return Some(session);
        }
    }
    if let Some(session) = kept_idle_desktop(id) {
        return Some(session);
    }
    if let Ok(Some(thread)) = find_thread_by_id(id)
        && !thread.archived
    {
        // As the listing: an app thread, or a terminal one only with the setting on and within
        // its window. An exec run, a sub-agent or a review thread is never a chat. (An app thread
        // past `CODEX_THREAD_LIMIT` is found here, as `resolve_exact_codex` finds it for a send.)
        let listed = thread.app
            || (thread.terminal
                && terminal
                && (within_terminal_window(thread.updated_ms, now_ms)
                    || terminal_session_threads(false).iter().any(|t| t == id)));
        if listed {
            return Some(codex_session(thread, true));
        }
    }
    super::antigravity::find_session(id, terminal)
}

/// The Claude registry entry naming `id` (its session id, or Desktop's record id), judged as
/// `claude_sessions_all` judges it; of copies in several profile folders, the newest.
fn registered_claude(
    id: &str,
    alive: &dyn Fn(u32) -> bool,
    terminal: bool,
    now_ms: u64,
) -> Option<LocalSession> {
    let mut best: Option<LocalSession> = None;
    for (dir, label) in super::deliver_claude::sessions_dirs() {
        let Ok(listing) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in listing.flatten() {
            if !entry.path().extension().is_some_and(|x| x == "json") {
                continue;
            }
            let Some(value) = claude_registry_value(&entry) else {
                continue;
            };
            let named = ["sessionId", "hostSessionId"]
                .iter()
                .any(|key| value.get(*key).and_then(Value::as_str) == Some(id));
            if !named {
                continue;
            }
            let Some(mut session) = parse_claude(value, alive, terminal, now_ms) else {
                continue;
            };
            if let Some(label) = &label {
                session.name = format!("{} ({label})", session.name);
            }
            let newer = best
                .as_ref()
                .is_none_or(|b| session.updated_ms.unwrap_or(0) > b.updated_ms.unwrap_or(0));
            if newer {
                best = Some(session);
            }
        }
    }
    best
}

/// A chat registered with the host app, as `with_registered` lists it.
fn registered_row(registered: &super::store::RegisteredSession) -> LocalSession {
    LocalSession {
        name: title_for(&registered.name, &registered.cwd, "Chat"),
        id: registered.id.clone(),
        kind: registered.kind.clone(),
        cwd: registered.cwd.clone(),
        status: "unknown".to_string(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        pid: Some(registered.pid),
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::to_value(registered).unwrap_or(Value::Null),
    }
}

/// A lookup of one chat (`local_session_by_id_within`) did not answer within its wait. Whether
/// the chat exists is not known: the caller answers "unknown" (send again), never "not open".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookupTimedOut;

/// How long a caller in the hub waits for a lookup of one chat its snapshot does not list.
pub const LOOKUP_WAIT: Duration = Duration::from_secs(2);

/// At most this many lookups run at once in a process, the ones past their caller's wait
/// included; one more is answered `LookupTimedOut` at once rather than start another thread
/// behind a stalled disk.
const LOOKUPS_AT_ONCE: usize = 8;

static LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `local_session_by_id`, waited for at most `wait`. The lookup runs on its own thread, so a
/// stalled read (a disk stall, a slow process query) costs the caller `wait` and no more; the
/// thread finishes on its own and its answer is dropped.
pub fn local_session_by_id_within(
    store: &Store,
    id: &str,
    wait: Duration,
) -> Result<Option<LocalSession>, LookupTimedOut> {
    let (store, owned) = (store.clone(), id.to_string());
    let began = Instant::now();
    let found = run_within(wait, move || local_session_by_id(&store, &owned));
    if found.is_err() {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        super::sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.roster.lookup_slow",
            serde_json::json!({
                "waitMs": ms(wait),
                "elapsedMs": ms(began.elapsed()),
                "running": LOOKUPS.load(std::sync::atomic::Ordering::Acquire),
            }),
        );
    }
    found
}

/// Whether a lookup slot is free now (`hub::is_known_local_session`).
pub(super) fn lookup_room() -> bool {
    LOOKUPS.load(std::sync::atomic::Ordering::Acquire) < LOOKUPS_AT_ONCE
}

/// `work` on a thread of its own, its answer waited for at most `wait` (`LOOKUPS_AT_ONCE` bounds
/// the threads still running).
fn run_within<T: Send + 'static>(
    wait: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, LookupTimedOut> {
    use std::sync::atomic::Ordering;
    /// Frees its lookup's place when the thread ends (or never starts).
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            LOOKUPS.fetch_sub(1, Ordering::AcqRel);
        }
    }
    if LOOKUPS.fetch_add(1, Ordering::AcqRel) >= LOOKUPS_AT_ONCE {
        LOOKUPS.fetch_sub(1, Ordering::AcqRel);
        return Err(LookupTimedOut);
    }
    let slot = Slot;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("chat-lookup".into())
        .spawn(move || {
            let _slot = slot;
            let _ = tx.send(work());
        });
    if spawned.is_err() {
        return Err(LookupTimedOut);
    }
    rx.recv_timeout(wait).map_err(|_| LookupTimedOut)
}

/// A stamp more than a minute ahead of this computer's clock is not believable.
fn in_future(updated_ms: u64) -> bool {
    updated_ms > super::envelope::now_ms() + 60_000
}

/// Codex keeps no registry of open chats, so this only says how recently a thread was
/// written: "recent" within the last ten minutes, otherwise "idle". A future timestamp
/// is never "recent". Neither word says the chat is open or waiting (see `liveness`).
pub fn codex_status(updated_ms: u64) -> String {
    let now = super::envelope::now_ms();
    let recent = updated_ms > 0 && updated_ms <= now + 60_000 && now <= updated_ms + 10 * 60 * 1000;
    if recent {
        "recent".to_string()
    } else {
        "idle".to_string()
    }
}

/// Seconds since the epoch of an ISO-8601 `YYYY-MM-DDTHH:MM:SS…` UTC stamp.
pub(super) fn iso_epoch(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let num = |a: usize, z: usize| text.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, s) = (
        num(0, 4)?,
        num(5, 7)?,
        num(8, 10)?,
        num(11, 13)?,
        num(14, 16)?,
        num(17, 19)?,
    );
    let date = rightkit_time::Date::new(y, mo.try_into().ok()?, d.try_into().ok()?)?;
    let days = date.days_since_epoch();
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// `local_sessions_in` for this computer's real folders, plus the most recent
/// Codex threads from `~/.codex/session_index.jsonl`.
pub fn local_sessions(store: &Store) -> Vec<LocalSession> {
    let began = Instant::now();
    let _ = take_lock_wait();
    let alive = live_pids();
    let alive_ms = began.elapsed();
    let claude = claude_sessions_all(&alive, store.terminal_chats());
    let mut sessions = with_registered(store, claude, &alive);
    let claude_ms = began.elapsed();
    add_idle_desktop(&mut sessions, store.claude_profiles());
    let desktop_ms = began.elapsed();
    add_codex_threads(
        &mut sessions,
        list_threads(CODEX_THREAD_LIMIT),
        store.terminal_chats(),
    );
    let codex_ms = began.elapsed();
    add_hook_harness_sessions(&mut sessions, store, store.terminal_chats());
    let harness_ms = began.elapsed();
    super::antigravity::add_sessions(&mut sessions, store.terminal_chats());
    let total = began.elapsed();
    let lock_wait = take_lock_wait();
    if total >= SLOW_SWEEP {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.roster.slow",
            serde_json::json!({
                "totalMs": ms(total),
                "processesMs": ms(alive_ms),
                "claudeMs": ms(claude_ms.saturating_sub(alive_ms)),
                "desktopMs": ms(desktop_ms.saturating_sub(claude_ms)),
                "codexMs": ms(codex_ms.saturating_sub(desktop_ms)),
                "harnessMs": ms(harness_ms.saturating_sub(codex_ms)),
                "antigravityMs": ms(total.saturating_sub(harness_ms)),
                "lockWaitMs": ms(lock_wait),
                "sessions": sessions.len(),
            }),
        );
    }
    sessions
}

/// A roster sweep this slow is logged with the time each source took (`chat.roster.slow`), so a
/// stall of the hub's `local_chats` stage names its slow source (bogusyogi/pulse#693).
const SLOW_SWEEP: Duration = Duration::from_secs(2);

/// Every chat on this computer including the terminal chats, whether or not "List terminal chats"
/// is on. For identity checks (the per-chat unlock), which must find a CLI chat the roster hides.
pub fn local_sessions_with_terminal(store: &Store) -> Vec<LocalSession> {
    let alive = live_pids();
    let claude = claude_sessions_all(&alive, true);
    let mut sessions = with_registered(store, claude, &alive);
    add_codex_threads(&mut sessions, list_threads(CODEX_THREAD_LIMIT), true);
    add_hook_harness_sessions(&mut sessions, store, true);
    super::antigravity::add_sessions(&mut sessions, true);
    sessions
}

pub fn local_entries(sessions: &[LocalSession]) -> Vec<RosterEntry> {
    let switches = WakeSwitches::current();
    sessions.iter().map(|s| s.entry_with(&switches)).collect()
}

fn display(name: &str, alias: &str) -> String {
    format!("{name} on {alias}")
}

/// Local chats plus what each linked computer listed, each labelled with its
/// computer. A link that cannot be asked now contributes its last good listing (`cached`),
/// marked "unreachable"; a link with no listing at all contributes nothing. One chat (a
/// device and a session id) is one peer: when it is listed more than once, the newest
/// `updated_ms` gives the row.
pub fn merge(local: &[LocalSession], local_alias: &str, remotes: &[RemoteChats]) -> Vec<Peer> {
    merge_with(local, local_alias, remotes, &Default::default())
}

/// `merge`, with `listed_live_elsewhere`: Claude sessions a linked computer last listed live
/// (`links::live_sessions_elsewhere`, the kept listings), so a stale local row is hidden also
/// when that computer did not answer in this command or is not among `remotes`.
pub fn merge_with(
    local: &[LocalSession],
    local_alias: &str,
    remotes: &[RemoteChats],
    listed_live_elsewhere: &std::collections::BTreeSet<String>,
) -> Vec<Peer> {
    let switches = WakeSwitches::current();
    // A Claude Desktop chat whose environment is another computer (Desktop's SSH environments) is
    // listed here from Desktop's record and there from its running process, under the same session
    // id. Only the process there can take a message (its hook runs there, #483), so a local row that
    // is not live gives way to a linked computer that answered now and lists that session.
    let elsewhere: std::collections::BTreeSet<&str> = remotes
        .iter()
        .filter_map(|r| r.listing.as_ref().ok())
        .flat_map(|listing| listing.chats.iter())
        .filter(|entry| entry.kind == "claude")
        .map(|entry| entry.session.as_str())
        .chain(listed_live_elsewhere.iter().map(String::as_str))
        .collect();
    let mut peers: Vec<Peer> = local
        .iter()
        .filter(|s| {
            !(s.kind == "claude" && s.liveness != "live" && elsewhere.contains(s.id.as_str()))
        })
        .map(|s| Peer {
            wake: wake_word(s, &switches).to_string(),
            id: s.id.clone(),
            session: s.id.clone(),
            name: s.name.clone(),
            display: display(&s.name, local_alias),
            device: local_alias.to_string(),
            device_alias: local_alias.to_string(),
            local: true,
            kind: s.kind.clone(),
            cwd: s.cwd.clone(),
            status: s.status.clone(),
            updated_ms: s.updated_ms,
            liveness: s.liveness.clone(),
            last_seen_ms: None,
            account: s.account(),
            capability: Some(capability::of(s, &switches)),
        })
        .collect();
    for remote in remotes {
        let (chats, last_seen_ms) = match (&remote.listing, &remote.cached) {
            (Ok(listing), _) => (listing.chats.as_slice(), None),
            (Err(_), Some(cached)) => (cached.listing.chats.as_slice(), Some(cached.last_seen_ms)),
            (Err(_), None) => continue,
        };
        for entry in chats {
            peers.push(Peer {
                id: format!("{}:{}", remote.link.device, entry.session),
                session: entry.session.clone(),
                name: entry.name.clone(),
                display: display(&entry.name, &remote.link.device),
                device: remote.link.device.clone(),
                device_alias: remote.link.device.clone(),
                local: false,
                kind: entry.kind.clone(),
                cwd: entry.cwd.clone(),
                status: entry.status.clone(),
                updated_ms: entry.updated_ms,
                liveness: if last_seen_ms.is_some() {
                    LIVENESS_UNREACHABLE.to_string()
                } else {
                    entry.liveness.clone()
                },
                last_seen_ms,
                wake: entry.wake.clone(),
                account: entry.account.clone(),
                capability: if last_seen_ms.is_some() {
                    entry.capability.clone().map(Capability::unreachable)
                } else {
                    entry.capability.clone()
                },
            });
        }
    }
    keep_newest(
        peers,
        |p| (p.device.to_lowercase(), p.session.clone()),
        |p| p.updated_ms,
    )
}

fn matches_tier(tier: usize, p: &Peer, wanted: &str) -> bool {
    match tier {
        0 => p.id.to_lowercase() == wanted,
        1 => p.session.to_lowercase() == wanted,
        2 => p.display.to_lowercase() == wanted || p.name.to_lowercase() == wanted,
        // A part of a display name is for a fragment the user typed ("swift"). A full address
        // ("<title> on <device>") that matched nothing is never read as a fragment of another
        // chat's name: it is refused.
        _ => !wanted.contains(" on ") && p.display.to_lowercase().contains(wanted),
    }
}

/// The peer a user or chat meant: exact id, then session id, then title or
/// "title on device", then a part of the display name (a fragment, never a full
/// "title on device" address). More than one match is an error that lists them (never picked between, except when exactly
/// one is live and the rest are stale: `resolve_routed`). A name that matches nothing is
/// refused, never read as some other chat.
pub fn resolve(peers: &[Peer], query: &str) -> Result<Peer, ChatError> {
    resolve_routed(peers, query).map(|(peer, _)| peer)
}

/// `resolve`, and the sentence to put in the receipt when the name matched several chats and
/// exactly one of them is live (the others stale): the message goes to the live one and says so.
/// Any other name that matches more than one chat is `ChatError::Ambiguous`.
pub fn resolve_routed(peers: &[Peer], query: &str) -> Result<(Peer, Option<String>), ChatError> {
    match resolve_exact(peers, query) {
        // A name copied from a listing carries its ` [Claude A]` label: match without it, and
        // never a chat listed under another account.
        Err(first @ ChatError::NotFound(_)) => {
            let stripped = strip_account_label(query);
            if stripped == query {
                return Err(first);
            }
            let of_account: Vec<Peer> = peers
                .iter()
                .filter(|p| p.account.is_empty() || query.contains(&format!(" [{}]", p.account)))
                .cloned()
                .collect();
            resolve_exact(&of_account, &stripped).map_err(|e| match e {
                ChatError::Ambiguous { .. } => e,
                _ => first,
            })
        }
        other => other,
    }
}

/// How long ago `updated_ms` was, in words ("5 h ago"), or "unknown".
pub fn age_words(updated_ms: Option<u64>, now_ms: u64) -> String {
    let Some(at) = updated_ms else {
        return "unknown".to_string();
    };
    let minutes = now_ms.saturating_sub(at) / 60_000;
    match minutes {
        0..=59 => format!("{minutes} min ago"),
        60..=2879 => format!("{} h ago", minutes / 60),
        _ => format!("{} d ago", minutes / 1440),
    }
}

/// A recently active idle Codex, Antigravity or hook-harness (Muse) chat can receive queued
/// messages. Their roster uses "stale" for a finished turn too. Keep refusing old chats and those
/// without a believable timestamp.
pub fn is_stale_recipient(peer: &Peer, now_ms: u64) -> bool {
    let window = u64::try_from(TERMINAL_CHAT_WINDOW.as_millis()).unwrap_or(u64::MAX);
    let idle_kind = peer.kind == "codex"
        || peer.kind == super::antigravity::KIND
        || super::codex_hook::valid_hook_harness(&peer.kind);
    if idle_kind && peer.status == "idle" && peer.liveness == "stale" {
        return !peer
            .updated_ms
            .is_some_and(|at| within_terminal_window(at, now_ms));
    }
    peer.liveness == "stale"
        || peer
            .updated_ms
            .is_some_and(|at| now_ms.saturating_sub(at) > window)
}

/// One chat as a receipt or an error names it: title, computer, id, harness, liveness, last
/// activity.
pub fn describe(peer: &Peer, now_ms: u64) -> String {
    format!(
        "{} (id {}, {}, {}, last active {})",
        peer.display,
        peer.id,
        peer.kind,
        peer.liveness,
        age_words(peer.updated_ms, now_ms)
    )
}

/// `query` without ` [..]` account labels (`the host app VM [Claude A] on mac` is `the host app VM on mac`).
fn strip_account_label(query: &str) -> String {
    let mut out = String::new();
    let mut rest = query;
    while let Some(open) = rest.find(" [") {
        let Some(close) = rest[open..].find(']') else {
            break;
        };
        out.push_str(&rest[..open]);
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn resolve_exact(peers: &[Peer], query: &str) -> Result<(Peer, Option<String>), ChatError> {
    let wanted = query.trim().to_lowercase();
    if wanted.is_empty() {
        return Err(ChatError::Invalid("who should it go to?".into()));
    }
    for tier in 0..4 {
        let hits: Vec<&Peer> = peers
            .iter()
            .filter(|p| matches_tier(tier, p, &wanted))
            .collect();
        match hits.len() {
            0 => continue,
            1 => return Ok((hits[0].clone(), None)),
            _ => {
                // Never a guess between chats that answer to one name: the
                // candidates are listed and the sender picks by id or "<title> on <device>". The
                // one exception: exactly one is live and every other is stale.
                let now = super::envelope::now_ms();
                let live: Vec<&&Peer> = hits.iter().filter(|p| p.liveness == "live").collect();
                if let [only] = live.as_slice()
                    && hits
                        .iter()
                        .all(|p| p.liveness == "live" || p.liveness == "stale")
                {
                    let note = format!(
                        "\"{query}\" matched {} chats; {} is the only live one, so it went there",
                        hits.len(),
                        describe(only, now)
                    );
                    return Ok(((**only).clone(), Some(note)));
                }
                let candidates: Vec<serde_json::Value> = hits
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "chat": p.display, "id": p.id, "machine": p.device,
                            "harness": p.kind, "liveness": p.liveness,
                            "lastActivityMs": p.updated_ms,
                            "lastActivity": age_words(p.updated_ms, now),
                        })
                    })
                    .collect();
                let listed: Vec<String> = hits.iter().map(|p| describe(p, now)).collect();
                return Err(ChatError::Ambiguous {
                    detail: format!(
                        "\"{query}\" matches more than one chat: {}. Send to \"<chat> on <device>\" or the chat id",
                        listed.join("; ")
                    ),
                    candidates,
                });
            }
        }
    }
    // Nothing matched: refuse and list the chats on the named device (or all, capped) so the
    // sender picks one rather than guessing.
    let device = wanted.rsplit_once(" on ").map(|(_, d)| d.trim());
    let mut near: Vec<String> = peers
        .iter()
        .filter(|p| device.is_none_or(|d| p.device.eq_ignore_ascii_case(d)))
        .take(8)
        .map(|p| format!("{} ({})", p.display, p.id))
        .collect();
    if near.is_empty() {
        return Err(ChatError::NotFound(query.to_string()));
    }
    near.sort();
    let scope = match device {
        Some(d) => format!("known chats on {d}"),
        None => "known chats".to_string(),
    };
    Err(ChatError::NotFound(format!(
        "\"{query}\"; {scope}: {}",
        near.join(", ")
    )))
}

#[cfg(test)]
pub(super) mod lock_tests {
    use super::*;
    use std::sync::mpsc;

    /// The tests here that set the Desktop memo or the lookup count, one at a time. A test
    /// elsewhere in the unit binary whose work runs a real roster sweep (`local_sessions`, which
    /// walks the folders over the same process-wide memo) takes this guard too, so the sweep
    /// never runs while one of these tests has the memo swapped for its own.
    static SERIAL: Mutex<()> = Mutex::new(());

    pub(in crate::chat) fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn record(cli: &str) -> DesktopRecord {
        DesktopRecord {
            host: format!("local_{cli}"),
            cli: cli.to_string(),
            cwd: String::new(),
            title: "a chat".to_string(),
            last_activity: Some(1),
            account: String::new(),
        }
    }

    /// Puts `memo` in place with the folder watch on, and puts back what was there on drop.
    struct Memo {
        watched: bool,
        before: Option<DesktopMemo>,
    }

    impl Memo {
        fn set(memo: DesktopMemo) -> Memo {
            let before = lock_timed(&DESKTOP_MEMO).replace(memo);
            let watched = DESKTOP_WATCHED.swap(true, std::sync::atomic::Ordering::SeqCst);
            Memo { watched, before }
        }
    }

    impl Drop for Memo {
        fn drop(&mut self) {
            *lock_timed(&DESKTOP_MEMO) = self.before.take();
            DESKTOP_WATCHED.store(self.watched, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn memo(scan: DesktopRows, files: Vec<DesktopFile>, scanned_ago: Duration) -> DesktopMemo {
        let now = Instant::now();
        DesktopMemo {
            others: false,
            walked: now,
            scanned: now.checked_sub(scanned_ago).unwrap_or(now),
            files: std::sync::Arc::new(files),
            scan: std::sync::Arc::new(scan),
        }
    }

    #[test]
    fn a_refresh_publishes_its_listing_for_the_next_caller() {
        let _serial = serial();
        let dir = std::env::temp_dir().join(format!("chat-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp folder");
        let path = dir.join("local_refresh.json");
        std::fs::write(&path, "{}").expect("a record file");
        let file = DesktopFile {
            path: path.clone(),
            root: dir.clone(),
            label: None,
            main: true,
        };
        let ago = DESKTOP_DEBOUNCE + Duration::from_secs(1);
        let _memo = Memo::set(memo(Vec::new(), vec![file], ago));
        let old = lock_timed(&DESKTOP_MEMO)
            .as_ref()
            .map(|m| std::sync::Arc::clone(&m.scan));
        DESKTOP_DIRTY.store(false, std::sync::atomic::Ordering::SeqCst);
        desktop_touched().clear();
        desktop_touched().insert(path.clone());
        let refreshed = desktop_scan_with(false, |_| panic!("a refresh walks no folder"));
        assert!(
            !old.is_some_and(|old| std::sync::Arc::ptr_eq(&old, &refreshed)),
            "refreshed"
        );
        let kept = lock_timed(&DESKTOP_MEMO)
            .as_ref()
            .map(|m| std::sync::Arc::clone(&m.scan));
        assert!(
            kept.is_some_and(|kept| std::sync::Arc::ptr_eq(&kept, &refreshed)),
            "the memo holds the refreshed listing"
        );
        let next = desktop_scan_with(false, |_| panic!("an unchanged memo walks no folder"));
        assert!(
            std::sync::Arc::ptr_eq(&next, &refreshed),
            "the next caller reads it"
        );
        desktop_cache().remove(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_listed_idle_chat_is_found_by_either_of_its_ids_and_an_unlisted_one_is_not() {
        let _serial = serial();
        let row = (PathBuf::from("desktop"), None, true, record("cli-idle-1"));
        let _memo = Memo::set(memo(vec![row], Vec::new(), Duration::ZERO));
        DESKTOP_DIRTY.store(false, std::sync::atomic::Ordering::SeqCst);
        desktop_touched().clear();
        let mut sessions = Vec::new();
        add_idle_desktop(&mut sessions, false);
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            kept_idle_desktop("cli-idle-1").map(|s| s.id),
            Some("cli-idle-1".to_string())
        );
        assert!(kept_idle_desktop("local_cli-idle-1").is_some());
        assert!(kept_idle_desktop("cli-idle-2").is_none());
    }

    #[test]
    fn with_every_lookup_slot_taken_a_lookup_is_refused_and_never_runs() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let _serial = serial();
        /// Gives the slots back whatever the outcome.
        struct Taken;
        impl Drop for Taken {
            fn drop(&mut self) {
                LOOKUPS.fetch_sub(LOOKUPS_AT_ONCE, Ordering::AcqRel);
            }
        }
        LOOKUPS.fetch_add(LOOKUPS_AT_ONCE, Ordering::AcqRel);
        let taken = Taken;
        assert!(!lookup_room());
        static RAN: AtomicBool = AtomicBool::new(false);
        let got = run_within(Duration::from_secs(5), || RAN.store(true, Ordering::SeqCst));
        assert_eq!(got, Err(LookupTimedOut));
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !RAN.load(Ordering::SeqCst),
            "a refused lookup started its work"
        );
        drop(taken);
        assert!(lookup_room());
    }

    #[test]
    fn the_desktop_memo_is_free_while_the_folders_are_walked() {
        let _serial = serial();
        let mut free_during_walk = false;
        let scan = desktop_scan_with(false, |_| {
            // Retried: another test's sweep may hold it for a moment; held by this caller, it
            // would never be free.
            free_during_walk = (0..200).any(|_| {
                let free = DESKTOP_MEMO.try_lock().is_ok();
                if !free {
                    std::thread::sleep(Duration::from_millis(5));
                }
                free
            });
            (Vec::new(), Vec::new())
        });
        assert!(free_during_walk, "the memo was locked across the walk");
        assert!(scan.is_empty());
    }

    #[test]
    fn a_lookup_past_its_wait_answers_timed_out_at_once() {
        let _serial = serial();
        let (release, released) = mpsc::channel::<()>();
        let began = Instant::now();
        let got = run_within(Duration::from_millis(100), move || {
            let _ = released.recv_timeout(Duration::from_secs(30));
            1
        });
        assert_eq!(got, Err(LookupTimedOut));
        assert!(began.elapsed() < Duration::from_secs(5));
        drop(release);
        assert_eq!(run_within(Duration::from_secs(5), || 7), Ok(7));
    }

    #[test]
    fn a_lock_wait_is_counted_for_the_waiting_thread() {
        static HELD: Mutex<()> = Mutex::new(());
        let (locked, is_locked) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = HELD.lock().unwrap_or_else(|p| p.into_inner());
            let _ = locked.send(());
            std::thread::sleep(Duration::from_millis(200));
        });
        let _ = is_locked.recv_timeout(Duration::from_secs(5));
        let _ = take_lock_wait();
        drop(lock_timed(&HELD));
        assert!(take_lock_wait() >= Duration::from_millis(100));
        assert_eq!(take_lock_wait(), Duration::ZERO);
        let _ = holder.join();
    }
}

#[cfg(test)]
mod sdk_listing_tests {
    #[test]
    fn an_sdk_session_is_never_listed_as_an_external_chat() {
        let entry =
            serde_json::json!({"entrypoint": "sdk-cli", "kind": "interactive", "updatedAt": 1000});
        assert!(!super::listed_entrypoint(&entry, true, 1000));
    }
}
