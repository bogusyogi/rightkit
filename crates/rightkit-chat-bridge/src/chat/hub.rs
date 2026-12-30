//! What the host app hub runs for Chat: a heartbeat, a rescan of this
//! computer's chats, replies routed back to linked computers, and the CLI's
//! control requests.
//!
//! Why the hub posts into Claude on behalf of the CLI: a Claude chat accepts a
//! peer message only when the posting process descends from a registered
//! session (one with files in `~/.claude/sessions`). A `<cli>` started by sshd
//! descends from nothing, so its posts are dropped without a word. The hub
//! therefore registers itself there (`<pid>.json` plus a key file, named like
//! Claude's own, entrypoint `pulse-hub`) and the CLI hands local deliveries to
//! it through `control` when it runs. On Windows the chat also checks the auth
//! token, so the CLI can post directly; the hub is registered there too
//! (`pidDomain` windows, its own reply pipe as `messagingSocketPath`) so chats
//! list it and can answer it. On a computer with no host app (the Linux server) the same
//! functions are run by `headless`, started from `<cli> chat bridge-serve`.

use super::ReceiptState;
use super::continuity;
use super::control;
use super::control::Request;
use super::deliver_claude;
use super::deliver_claude::ReplyHub;
use super::deliver_claude::ReplyMessage;
use super::deliver_local_via;
use super::envelope::Envelope;
use super::envelope::Sender;
use super::envelope::Target;
use super::links;
use super::links::Link;
use super::roster;
use super::roster::LocalSession;
use super::store::Store;
pub use rightkit_chat_bridge_adapters::chat::hub::*;
use rightkit_fs::private_cached::PrivateDirCacheLease;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

pub(super) const SESSION_SCAN_EVERY: Duration = Duration::from_secs(5);

/// The longest rest after a sweep. The lane rests at least as long as the last sweep took, so a
/// sweep slower than `SESSION_SCAN_EVERY` is not followed at once by the next: on the Dell a 31 s
/// median sweep with a 5 s rest kept the lane sweeping 86% of the time (bogusyogi/pulse#856).
const SWEEP_REST_MAX: Duration = Duration::from_secs(60);

/// Whether a snapshot this old, from a sweep that took `sweep`, is due for the next sweep.
fn scan_due(age: Duration, sweep: Duration) -> bool {
    age >= SESSION_SCAN_EVERY.max(sweep.min(SWEEP_REST_MAX))
}

/// The longest a snapshot stands while the host watches the session folders and reports no change.
/// A chat whose process died without touching a file, and a chat of a harness whose folder is not
/// watched, are seen at this age.
const SWEEP_UNCHANGED_MAX: Duration = Duration::from_secs(30);

static SESSIONS_WATCHED: AtomicBool = AtomicBool::new(false);

static SESSIONS_CHANGED: AtomicBool = AtomicBool::new(true);

/// The host's folder watch saw a chat's session files change.
pub fn sessions_changed() {
    SESSIONS_CHANGED.store(true, Ordering::SeqCst);
}

/// Whether the host watches the session folders (`false` when its watch ended or could not start).
/// A host that never says so keeps the sweep every `SESSION_SCAN_EVERY`.
pub fn set_sessions_watched(watched: bool) {
    SESSIONS_WATCHED.store(watched, Ordering::SeqCst);
    if !watched {
        sessions_changed();
    }
}

fn sweep_due(age: Duration, sweep: Duration) -> bool {
    scan_due(age, sweep)
        && (age >= SWEEP_UNCHANGED_MAX
            || !SESSIONS_WATCHED.load(Ordering::SeqCst)
            || SESSIONS_CHANGED.load(Ordering::SeqCst))
}

/// Whether the background pass asks the linked computers for their chat lists, which only the
/// hub's page shows. The headless host has no page and turns it off, so it never starts the
/// device-link broker every minute for a list nobody reads.
static POLL_LINKS: AtomicBool = AtomicBool::new(true);

/// The registry entry's name, as other Claude chats list it.
pub fn registered_name() -> &'static str {
    &super::brand::brand().hub_name
}

/// `entrypoint` in the registry entry; the roster hides it.
pub fn entrypoint() -> &'static str {
    &super::brand::brand().hub_entrypoint
}

/// Control requests handled at once; more are answered "busy". A group send hands the hub one
/// delivery per chat at once and stops waiting before they finish, so a whole group fits.
const MAX_CONTROL_WORKERS: usize = 64;

const _: () = assert!(MAX_CONTROL_WORKERS >= super::FANOUT_LIMIT);

/// The longest one poll of the linked computers waits for any link, so a dead link (a name that
/// no longer resolves) cannot hold the page's list for a whole ssh timeout (bogusyogi/pulse#693).
const LINK_POLL_WAIT: Duration = Duration::from_secs(20);

/// The longest one pass over the queued replies posts; the rest wait for the next pass, so one
/// slow link cannot hold every other reply behind it (bogusyogi/pulse#693).
const RETRY_PASS_BUDGET: Duration = Duration::from_secs(20);

/// Posts of one queued reply tried before it is left for the next hub start.
const MAX_REPLY_ATTEMPTS: u32 = 3;

/// How far back reply routes are restored on start.
const ROUTE_WINDOW_MS: u64 = 24 * 60 * 60 * 1000;

/// A parked queued reply: what the day cutoff needs.
#[derive(Clone)]
struct Parked {
    id: String,
    ts: u64,
    device: String,
}

#[derive(Default)]
struct State {
    last_error: Option<String>,
    registered: Option<std::path::PathBuf>,
    key_file: Option<std::path::PathBuf>,
    /// The same registration written into the other Claude profiles' folders.
    extra_files: Vec<std::path::PathBuf>,
    /// What each link answered last (chats, or the error).
    link_state: Vec<StatusLink>,
    /// The chats each link listed last, for the page's list.
    remote_chats: Vec<StatusChat>,
    links_asked: Option<Instant>,
    /// Queued replies being posted right now (by message id).
    outbound_inflight: HashSet<String>,
    /// Post attempts per queued reply.
    outbound_attempts: HashMap<String, u32>,
    /// Queued replies that used up their attempts, by file: read once, and not again
    /// until their day is up.
    outbound_parked: HashMap<std::path::PathBuf, Parked>,
    /// Reply listeners for stored routes were recreated since the hub started.
    listeners_restored: bool,
    /// Reply-route listener keys from the last scan of the routes folder, with the folder's
    /// modification time and when it was scanned; reused while the folder is unchanged.
    route_keys: Option<(Option<std::time::SystemTime>, Instant, Vec<String>)>,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Option<Store>> = OnceLock::new();
    STORE.get_or_init(|| Store::open_default().ok()).as_ref()
}

fn note(error: String) {
    state().last_error = Some(error);
}

/// What the background scan lane (`scan_pass`) last found: this computer's chats, when the sweep
/// that found them ended, and how long it took. Published whole and never changed afterwards, so
/// readers share it without a copy.
pub(super) struct Snapshot {
    pub(super) sessions: Vec<LocalSession>,
    pub(super) at: Instant,
    pub(super) sweep: Duration,
    /// The chat folder of the store it was swept for.
    root: std::path::PathBuf,
}

/// This computer's chats as a caller reads them: the scan lane's last snapshot, or none while the
/// first sweep is still running (then `sessions` is empty and `snapshot` is `None`: scanning).
pub(super) struct LocalChats(Option<Arc<Snapshot>>);

impl LocalChats {
    pub(super) fn sessions(&self) -> &[LocalSession] {
        match &self.0 {
            Some(snapshot) => snapshot.sessions.as_slice(),
            None => &[],
        }
    }

    /// The snapshot, or `None` while the first sweep since the process started is still running.
    pub(super) fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.0.as_ref()
    }

    /// These chats, or [`SCANNING_ANSWER`] before the first snapshot: a caller that answers a person or
    /// proves a sender refuses then, rather than treat "none listed yet" as "no chats".
    pub(super) fn or_scanning(self) -> Result<Self, &'static str> {
        if self.0.is_some() {
            Ok(self)
        } else {
            Err(SCANNING_ANSWER)
        }
    }
}

/// The answer while the hub's first sweep since it started is still running.
pub(super) const SCANNING_ANSWER: &str =
    "scanning: this computer is still listing its chats; try again in a few seconds";

/// The last snapshot. Locked only to take or replace the pointer, never across a sweep.
static SNAPSHOT: Mutex<Option<Arc<Snapshot>>> = Mutex::new(None);

/// The scan lane is sweeping (one sweep at a time in a process).
static SCANNING: AtomicBool = AtomicBool::new(false);

fn current_snapshot() -> Option<Arc<Snapshot>> {
    roster::lock_timed(&SNAPSHOT).clone()
}

fn publish(store: &Store, sessions: Vec<LocalSession>, sweep: Duration) {
    let snapshot = Arc::new(Snapshot {
        sessions,
        at: Instant::now(),
        sweep,
        root: store.root().to_path_buf(),
    });
    *roster::lock_timed(&SNAPSHOT) = Some(snapshot);
}

/// This computer's chats from the scan lane's last snapshot. It never sweeps and never waits for
/// a sweep (bogusyogi/pulse#849): before the first snapshot it answers none (`scanning`). A
/// snapshot that is due (`scan_due`), or none, asks the lane for a sweep, which is a no-op while one
/// runs. `pub(super)`: `chat.peers` (`mesh`) answers from it.
///
/// Before, every `chat.peers`, delivery, receive and reply that met an old scan swept the chat
/// folders itself or waited for the sweep under way, and a sweep can take minutes on a busy disk.
pub(super) fn local_chats(store: &Store) -> LocalChats {
    let snapshot = current_snapshot().filter(|s| s.root.as_path() == store.root());
    if snapshot
        .as_ref()
        .is_none_or(|s| sweep_due(s.at.elapsed(), s.sweep))
    {
        request_scan(store);
    }
    LocalChats(snapshot)
}

/// Which of a chat's ids a caller matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatId {
    /// The roster's session id only (a delivery's target).
    Session,
    /// The session id or a Claude Desktop record id (`is_chat`, a reply's sender).
    SessionOrHost,
}

fn names(chat: &LocalSession, id: &str, by: ChatId) -> bool {
    match by {
        ChatId::Session => chat.id == id,
        ChatId::SessionOrHost => is_chat(chat, id),
    }
}

/// The chat of `sessions` named `id` now, else the one that had that session id before `/clear`.
fn named<'a>(sessions: &'a [LocalSession], id: &str, by: ChatId) -> Option<&'a LocalSession> {
    sessions
        .iter()
        .find(|s| names(s, id, by))
        .or_else(|| sessions.iter().find(|s| continuity::was(s, id)))
}

/// The chat `id` for a caller: from the snapshot when it lists it, else a lookup of that one chat
/// (`roster::local_session_by_id_within`) waited for at most `wait`, never a sweep. A chat started
/// since the last snapshot costs a few small reads; a stalled read costs `wait`, and the caller
/// answers "unknown" for `LookupTimedOut`. In a process that is not the hub (a CLI process, which
/// has no scan lane) the caller sweeps for itself, as before; a post a CLI process took is handed
/// to the running hub instead, which hands back one it cannot find (`chat::receive_posted`).
pub(super) fn local_chat(
    store: &Store,
    id: &str,
    wait: Duration,
    by: ChatId,
) -> Result<Option<LocalSession>, roster::LookupTimedOut> {
    if !HUB_PROCESS.load(Ordering::Acquire) {
        return Ok(named(&roster::local_sessions(store), id, by).cloned());
    }
    hub_chat(store, id, by, |store, id| {
        roster::local_session_by_id_within(store, id, wait)
    })
}

/// Whether the snapshot's row for a Claude chat is older than a `/clear` in it
/// (`continuity::moved`).
fn cleared_since(chat: &LocalSession) -> bool {
    continuity::process_of(chat).is_some() && {
        let dirs: Vec<std::path::PathBuf> = super::deliver_claude::sessions_dirs()
            .into_iter()
            .map(|(dir, _)| dir)
            .collect();
        continuity::moved(chat, &dirs)
    }
}

/// `local_chat` in the hub: the snapshot, else `lookup` of that one chat.
fn hub_chat(
    store: &Store,
    id: &str,
    by: ChatId,
    lookup: impl FnOnce(&Store, &str) -> Result<Option<LocalSession>, roster::LookupTimedOut>,
) -> Result<Option<LocalSession>, roster::LookupTimedOut> {
    if let Some(found) = local_chats(store)
        .sessions()
        .iter()
        .find(|s| names(s, id, by))
        .filter(|s| !cleared_since(s))
    {
        return Ok(Some(found.clone()));
    }
    Ok(lookup(store, id)?.filter(|s| names(s, id, by) || continuity::was(s, id)))
}

/// `local_chat` for a reply's sender (`on_local_reply`, on a thread of its own): a chat the
/// snapshot does not list is looked up within `REPLY_LOOKUP_WAIT`, in one of the roster's lookup
/// slots. With every slot taken, or past the wait, the reply is refused (logged): a slow disk or a
/// burst of frames from unlisted senders costs at most the slots, never a thread per frame.
fn local_chat_waiting(store: &Store, id: &str, by: ChatId) -> Option<LocalSession> {
    match local_chat(store, id, REPLY_LOOKUP_WAIT, by) {
        Ok(found) => found,
        Err(roster::LookupTimedOut) => {
            super::sendlog::event(
                rightkit_logs::Level::Warn,
                "chat.reply.lookup_refused",
                json!({ "waitMs": u64::try_from(REPLY_LOOKUP_WAIT.as_millis()).unwrap_or(u64::MAX) }),
            );
            None
        }
    }
}

/// How long a reply's thread waits for the lookup of a sender the snapshot does not list.
const REPLY_LOOKUP_WAIT: Duration = Duration::from_secs(30);

/// The working folders of this computer's chats as the hub's last scan saw them. Reads the
/// scan already held in memory; it sweeps nothing itself, so a caller may ask every tick.
pub fn local_chat_folders() -> Vec<String> {
    current_snapshot()
        .map(|snapshot| {
            snapshot
                .sessions
                .iter()
                .map(|session| session.cwd.clone())
                .filter(|cwd| !cwd.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// How long the reply listener waits for a lookup of a sender its snapshot does not list.
const KNOWN_LOOKUP_WAIT: Duration = Duration::from_secs(1);

/// Whether `id` is a chat on this computer (for `ReplyHub`). Answered from the snapshot, else a
/// lookup of that one chat within `KNOWN_LOOKUP_WAIT`.
pub fn is_known_local_session(id: &str) -> bool {
    let Some(store) = store() else {
        return false;
    };
    known(
        local_chat(store, id, KNOWN_LOOKUP_WAIT, ChatId::SessionOrHost),
        roster::lookup_room(),
    )
}

/// `is_known_local_session`'s answer. A lookup that did not answer in time lets the reply through
/// only while a lookup slot is free (`room`): `on_local_reply` looks the sender up again in one and
/// relays nothing from a chat it cannot find, so a slow disk does not drop a real chat's reply,
/// and with every slot taken the frame is refused here instead of waiting for one.
fn known(found: Result<Option<LocalSession>, roster::LookupTimedOut>, room: bool) -> bool {
    match found {
        Ok(found) => found.is_some(),
        Err(roster::LookupTimedOut) => room,
    }
}

/// Is `id` this chat? A Claude Desktop chat signs its replies with the Desktop record id
/// (`hostSessionId` in its registry entry, `local_…`), not the session id the roster uses.
fn is_chat(chat: &LocalSession, id: &str) -> bool {
    chat.id == id || chat.raw["hostSessionId"].as_str() == Some(id)
}

// ---- registration ------------------------------------------------------------------

/// Put this process in Claude's session registry so its posts are accepted: in this
/// process's own folder and in every other Claude profile's (`deliver_claude::sessions_dirs`),
/// because a chat in another profile only accepts posts from a session registered in its own
/// folder.
#[cfg(any(unix, windows))]
fn register(alias: &str) {
    let own = super::deliver_claude::sessions_dir();
    register_in(&own, alias, true);
    let own_key = std::fs::canonicalize(&own).unwrap_or(own);
    for (dir, _) in super::deliver_claude::sessions_dirs() {
        if std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone()) != own_key {
            register_in(&dir, alias, false);
        }
    }
}

#[cfg(any(unix, windows))]
fn register_in(dir: &std::path::Path, alias: &str, primary: bool) {
    let dir = dir.to_path_buf();
    // Another profile's folder is used only when that profile exists; it is never created.
    if if primary {
        rightkit_fs::private_cached::ensure_dir(&dir).is_err()
    } else {
        !dir.is_dir()
    } {
        return;
    }
    let pid = std::process::id();
    // Leftovers: an earlier hub that was killed (an install) never unregistered, and a
    // file with this pid could be ours from before. Only entries this hub wrote
    // (`entrypoint` pulse-hub) whose process is gone are removed.
    let mut stale: Vec<u32> = vec![pid];
    if let Ok(listing) = std::fs::read_dir(&dir) {
        for entry in listing.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(value) = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            else {
                continue;
            };
            if value["entrypoint"] == entrypoint()
                && let Some(old) = value["pid"].as_u64().and_then(|p| u32::try_from(p).ok())
                && old != pid
                && !roster::live_pids()(old)
            {
                stale.push(old);
            }
        }
    }
    if let Ok(listing) = std::fs::read_dir(&dir) {
        for entry in listing.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = stale.iter().any(|p| {
                name == format!("{p}.json")
                    || (name.starts_with(&format!("{p}.")) && name.ends_with(".key"))
            });
            if ours {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let now = super::envelope::now_ms();
    #[cfg(unix)]
    let reply_dir = super::deliver_claude::reply_socket_path("hub")
        .to_string_lossy()
        .into_owned();
    #[cfg(windows)]
    let reply_dir = super::deliver_claude::reply_pipe_name("hub");
    #[cfg(unix)]
    let domain = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    // Claude's own entries say `win32:<host>`; match that so readers treat ours alike.
    #[cfg(windows)]
    let domain_owned = format!(
        "win32:{}",
        sysinfo::System::host_name()
            .unwrap_or_else(|_| "pc".to_string())
            .to_lowercase()
    );
    #[cfg(windows)]
    let domain = domain_owned.as_str();
    let json_path = dir.join(format!("{pid}.json"));
    let key_hash = super::random_hex(32);
    let key_path = dir.join(format!("{pid}.{key_hash}.key"));
    let record = json!({
        "pid": pid,
        "sessionId": rightkit_logs::identity::random_uuid(),
        "cwd": crate::chat::account_home().to_string_lossy().into_owned(),
        "startedAt": now,
        "version": format!("{} {}", super::brand::brand().cli, super::brand::brand().app_version),
        "peerProtocol": super::deliver_claude::PEER_PROTOCOL,
        "peerFeatures": [],
        "kind": "interactive",
        "entrypoint": entrypoint(),
        "hostSessionId": format!("{}-hub-{alias}", super::brand::brand().session_prefix),
        "pidDomain": domain,
        "messagingSocketPath": reply_dir,
        "name": registered_name(),
        "nameSince": now,
        "updatedAt": now,
        "status": "idle",
        "statusUpdatedAt": now,
    });
    // No `procStart`: the hub doesn't record a start time, and a reader without one
    // checks only that the pid is running.
    let key = json!({
        "peerToken": super::random_hex(32),
        "pidDomain": domain,
    });
    // Owner-only from creation: the token is never in a file others can read, even briefly.
    let _ = rightkit_fs::atomic_write_with_options(
        &key_path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, key.to_string().as_bytes()),
    );
    if rightkit_fs::atomic_write(&json_path, record.to_string().as_bytes()).is_ok() {
        let mut state = state();
        if primary {
            state.registered = Some(json_path);
            state.key_file = Some(key_path);
        } else {
            // `register` runs again on every tick while the primary write keeps failing; the same
            // two files are listed once, not once per tick (issue #501).
            for path in [json_path, key_path] {
                if !state.extra_files.contains(&path) {
                    state.extra_files.push(path);
                }
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn register(_alias: &str) {}

fn unregister() {
    let (json_path, key_path, extra) = {
        let mut state = state();
        (
            state.registered.take(),
            state.key_file.take(),
            std::mem::take(&mut state.extra_files),
        )
    };
    for path in [json_path, key_path].into_iter().flatten().chain(extra) {
        let _ = std::fs::remove_file(path);
    }
}

/// Chat became active: register and write the first heartbeat.
pub fn start(alias: &str) {
    let alias = super::clean_alias(alias);
    let begun = std::time::Instant::now();
    HUB_PROCESS.store(true, Ordering::Release);
    let cache = PrivateDirCacheLease::acquire();
    register(&alias);
    let registered = begun.elapsed().as_millis();
    {
        let mut st = state();
        st.listeners_restored = false;
        st.route_keys = None;
    }
    progress().alias.clone_from(&alias);
    if let Some(store) = store() {
        let written = {
            let mut gate = gate();
            *gate = Some(cache);
            store.write_relay_status(&alias)
        };
        if let Err(e) = written {
            note(format!("Couldn't write the heartbeat: {e}"));
        }
        let beat = begun.elapsed().as_millis();
        // Restoring the reply listeners and pruning receipts took 7.3 s of a start while chats'
        // replies were refused (bogusyogi/pulse#644). They run on their own thread now: `start`
        // returns after the heartbeat, and the background pass repeats the restore until it
        // has happened. Both calls are idempotent, so the two may overlap.
        let spawned = std::thread::Builder::new()
            .name("chat-start-housekeeping".into())
            .spawn(move || {
                let began = std::time::Instant::now();
                restore_reply_listeners(store);
                let restored = began.elapsed().as_millis();
                super::receipts::prune(store);
                let pruned = began.elapsed().as_millis();
                // A timing record, not a problem: `note` is the user-facing error slot, which an
                // app shows as an error.
                if pruned > 1_000 {
                    crate::chat::sendlog::event(
                        rightkit_logs::Level::Info,
                        "chat.hub.slow_start",
                        json!({
                            "doneMs": u64::try_from(begun.elapsed().as_millis()).unwrap_or(u64::MAX),
                            "registeredMs": u64::try_from(registered).unwrap_or(u64::MAX),
                            "heartbeatMs": u64::try_from(beat).unwrap_or(u64::MAX),
                            "restoreMs": u64::try_from(restored).unwrap_or(u64::MAX),
                            "pruneMs": u64::try_from(pruned.saturating_sub(restored))
                                .unwrap_or(u64::MAX),
                            "offStartPath": true,
                        }),
                    );
                }
            });
        if spawned.is_err() {
            restore_reply_listeners(store);
        }
    }
}

/// Chat went inactive or the hub exits.
pub fn stop() {
    unregister();
    state().listeners_restored = false;
    // Closed first, under the gate, so the heartbeat thread cannot write a beat after the clear.
    progress().last_begin = None;
    let mut gate = gate();
    let cache = gate.take();
    if let Some(store) = store() {
        store.clear_relay_status();
    }
    drop(cache);
}

/// Recreate the reply listener of every reply route from the last 24 hours, so a chat
/// that answers after a hub restart still reaches the socket it was told. Marks itself
/// done once a listener exists (the reply hub may not be set when `start` runs).
fn restore_reply_listeners(store: &Store) {
    if state().listeners_restored {
        return;
    }
    let keys = reply_route_keys(store);
    let mut any = keys.is_empty();
    for key in keys {
        any |= super::deliver_claude::reply_address(&key).is_some();
    }
    if any {
        state().listeners_restored = true;
    }
}

/// The distinct `device:chat` keys of the reply routes from the last 24 hours. The routes
/// folder is rescanned only when its modification time changed (or ten minutes passed, so
/// the window moves on); a route file whose own modification time is older than the window is
/// skipped unopened (a file is never modified before it was created), and at most
/// `ROUTE_SCAN_FILES` of the newest files are opened per scan.
fn reply_route_keys(store: &Store) -> Vec<String> {
    const ROUTE_SCAN_FILES: usize = 1000;
    let dir = store.root().join("reply-routes");
    let folder = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
    if let Some((seen, at, keys)) = &state().route_keys
        && folder.is_some()
        && *seen == folder
        && at.elapsed() < Duration::from_secs(600)
    {
        return keys.clone();
    }
    let since = super::envelope::now_ms().saturating_sub(ROUTE_WINDOW_MS);
    let window_start = std::time::UNIX_EPOCH + Duration::from_millis(since);
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .map(|listing| {
            listing
                .flatten()
                .filter_map(|e| {
                    // Unknown modification time: open it (when in doubt, read).
                    let m = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::now());
                    (m >= window_start).then(|| (m, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    if files.len() > ROUTE_SCAN_FILES {
        eprintln!(
            "{}: {} reply routes in the last 24 hours; reading the newest {ROUTE_SCAN_FILES}",
            super::brand::brand().chat_marker(),
            files.len()
        );
    }
    files.truncate(ROUTE_SCAN_FILES);
    let mut keys: Vec<String> = files
        .iter()
        .filter_map(|(_, path)| std::fs::read(path).ok())
        .filter_map(|bytes| serde_json::from_slice::<super::store::ReplyRoute>(&bytes).ok())
        .filter(|r| r.created_ms >= since)
        .map(|r| format!("{}:{}", r.from_device, r.from_session))
        .collect();
    keys.sort();
    keys.dedup();
    state().route_keys = Some((folder, Instant::now(), keys.clone()));
    keys
}

// ---- heartbeat thread and tick stages ---------------------------------------------------

/// A tick (or a background pass) running this long is logged once, with the stage it is in (T5).
const SLOW_TICK: Duration = Duration::from_secs(30);

/// How often the heartbeat thread looks (the writer itself rewrites at most every 10 s).
const HEARTBEAT_EVERY: Duration = Duration::from_secs(2);

/// The heartbeat thread keeps writing while a tick has begun within this long. A slow or blocked
/// tick (a registry write, a pipe) therefore cannot fake the hub's death, but a tick thread that
/// is gone, or stuck for this long, still lets the beat go stale.
const TICK_PROOF: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Lane {
    began: Option<Instant>,
    stage: &'static str,
    slow_logged: bool,
}

#[derive(Default)]
struct TickProgress {
    alias: String,
    /// The most recent time a tick began: the proof the tick thread is alive.
    last_begin: Option<Instant>,
    /// The foreground tick (`tick`), then the background passes it spawns, one lane each
    /// (`BG_SCAN`, `BG_DELIVERY`, `BG_LINKS`), so a slow pass names itself and never hides another.
    lanes: [Lane; 4],
    withheld_logged: bool,
}

fn progress() -> MutexGuard<'static, TickProgress> {
    static PROGRESS: OnceLock<Mutex<TickProgress>> = OnceLock::new();
    PROGRESS
        .get_or_init(|| Mutex::new(TickProgress::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// An active hub keeps the private-directory trust cache for the heartbeat and its workers.
/// The gate stays locked across writes and the clear so `stop` cannot be followed by a late beat.
fn gate() -> MutexGuard<'static, Option<PrivateDirCacheLease>> {
    static GATE: Mutex<Option<PrivateDirCacheLease>> = Mutex::new(None);
    GATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// One line of `<state>/logs/hub.jsonl`, the format `sendlog` and the engine's `hublog` share.
fn log_event(level: rightkit_logs::Level, event: &str, fields: Value) {
    let Some(dir) = rightkit_app_host::state_root() else {
        return;
    };
    if !rightkit_app_host::setting_bool("hubLog", true) {
        return;
    }
    let mut line = rightkit_logs::EventRecord::new(super::envelope::now_ms() as i64, level, event);
    if let Value::Object(map) = fields {
        for (key, value) in map {
            line = line.with_field(key, value);
        }
    }
    rightkit_logs::JsonlStore::new(dir.join("logs").join("hub.jsonl"), 5 * 1024 * 1024)
        .with_generations(2)
        .with_cross_process_lock()
        .append_best_effort(&line);
}

/// Marks a lane running, and records its stage as it goes; dropping it (also on a panic) marks it
/// done and, if it was logged slow, says it recovered.
struct LaneGuard {
    index: usize,
}

const FG: usize = 0;

/// The sweep of this computer's chats.
const BG_SCAN: usize = 1;

/// Reply listeners, queued replies and receipts.
const BG_DELIVERY: usize = 2;

/// The slow poll of linked computers.
const BG_LINKS: usize = 3;

impl LaneGuard {
    fn begin(index: usize, stage: &'static str) -> Self {
        let mut p = progress();
        if index == FG {
            p.last_begin = Some(Instant::now());
        }
        p.lanes[index] = Lane {
            began: Some(Instant::now()),
            stage,
            slow_logged: false,
        };
        LaneGuard { index }
    }

    fn stage(&self, stage: &'static str) {
        progress().lanes[self.index].stage = stage;
    }
}

impl Drop for LaneGuard {
    fn drop(&mut self) {
        let mut p = progress();
        let was = std::mem::take(&mut p.lanes[self.index]);
        drop(p);
        if was.slow_logged {
            let elapsed = was.began.map_or(0, |at| at.elapsed().as_secs());
            log_event(
                rightkit_logs::Level::Info,
                "chat.tick.recovered",
                json!({ "lane": lane_name(self.index), "last_stage": was.stage, "elapsed_s": elapsed }),
            );
        }
    }
}

fn lane_name(index: usize) -> &'static str {
    match index {
        FG => "foreground",
        BG_SCAN => "background_scan",
        BG_DELIVERY => "background_delivery",
        _ => "background_links",
    }
}

/// Starts the thread that writes the Chat heartbeat on its own timer (T4), once per process.
fn ensure_heartbeat_thread() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("chat-heartbeat".into())
        .spawn(|| {
            loop {
                std::thread::sleep(HEARTBEAT_EVERY);
                heartbeat_pass();
            }
        });
    if spawned.is_err() {
        STARTED.store(false, Ordering::Release);
    }
}

/// One look of the heartbeat thread: log a tick that has run past `SLOW_TICK` (with its stage),
/// then write the beat while a tick has begun recently.
fn heartbeat_pass() {
    let mut slow: Vec<(&'static str, &'static str, u64)> = Vec::new();
    let (alias, proof, withhold_now) = {
        let mut p = progress();
        for (index, lane) in p.lanes.iter_mut().enumerate() {
            if let Some(began) = lane.began
                && !lane.slow_logged
                && began.elapsed() >= SLOW_TICK
            {
                lane.slow_logged = true;
                slow.push((lane_name(index), lane.stage, began.elapsed().as_secs()));
            }
        }
        let proof = p.last_begin.is_some_and(|at| at.elapsed() < TICK_PROOF);
        let withhold_now = !proof && p.last_begin.is_some() && !p.withheld_logged;
        if withhold_now {
            p.withheld_logged = true;
        }
        if proof {
            p.withheld_logged = false;
        }
        (p.alias.clone(), proof, withhold_now)
    };
    for (lane, stage, elapsed) in slow {
        log_event(
            rightkit_logs::Level::Warn,
            "chat.tick.slow",
            json!({ "lane": lane, "stage": stage, "elapsed_s": elapsed }),
        );
    }
    if withhold_now {
        log_event(
            rightkit_logs::Level::Error,
            "chat.heartbeat.withheld",
            json!({ "reason": "no tick began for 300 s", "tick_proof_s": TICK_PROOF.as_secs() }),
        );
    }
    if !proof || alias.is_empty() {
        return;
    }
    let gate = gate();
    if gate.is_none() {
        return;
    }
    if let Some(store) = store()
        && let Err(e) = store.write_relay_status(&alias)
    {
        drop(gate);
        note(format!("Couldn't write the heartbeat: {e}"));
    }
}

/// Every couple of seconds after start and while active: heartbeat first, then (off this thread) the chat
/// rescan, the slow poll of linked computers for the page, and queued reply retries.
/// Nothing here waits on ssh.
pub fn tick(alias: &str) {
    let alias = super::clean_alias(alias);
    let Some(store) = store() else { return };
    // The heartbeat is written by its own thread (`ensure_heartbeat_thread`), so a tick held up
    // below cannot make the hub look dead. The first tick of a stretch writes it at once.
    let first = {
        let mut p = progress();
        let first = p
            .last_begin
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(10));
        p.alias.clone_from(&alias);
        first
    };
    let lane = LaneGuard::begin(FG, "heartbeat");
    {
        let gate = gate();
        if gate.is_none() {
            return;
        }
        if first && let Err(e) = store.write_relay_status(&alias) {
            drop(gate);
            note(format!("Couldn't write the heartbeat: {e}"));
        }
    }
    ensure_heartbeat_thread();
    lane.stage("recover_stale_claims");
    control::recover_stale_claims(store);
    let registered = state().registered.is_some();
    if cfg!(any(unix, windows)) && !registered {
        lane.stage("register");
        register(&alias);
    }
    // The registered pipe has to be listening: a chat that finds the hub in the
    // registry may post to it. (Idempotent; a no-op until the reply hub exists.)
    #[cfg(windows)]
    {
        if state().registered.is_some() {
            lane.stage("reply_address");
            let _ = super::deliver_claude::reply_address("hub");
        }
    }
    lane.stage("spawn_background");
    // Three passes, each on its own thread and each skipped while its last run is still going.
    // They ran one after another in a single thread, so a sweep of every chat that took 30 to 80
    // s held the reply restore, queued replies, receipts and the link poll behind it, and a
    // message waited on all of them (bogusyogi/pulse#693).
    static DELIVERING: AtomicBool = AtomicBool::new(false);
    static LINKING: AtomicBool = AtomicBool::new(false);
    spawn_pass(&SCANNING, "chat-scan", move || scan_pass(store));
    spawn_pass(&DELIVERING, "chat-delivery", move || delivery_pass(store));
    spawn_pass(&LINKING, "chat-links", move || links_pass(store));
}

/// Reply threads running (`start_chat`'s reply listener), at most `REPLY_THREADS_AT_ONCE`.
static REPLY_THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const REPLY_THREADS_AT_ONCE: usize = 64;

/// `work` on a thread of its own while fewer than `cap` such threads run (counted in `running`);
/// `false`, with nothing started, at the cap or when no thread can be spawned.
fn spawn_bounded(
    running: &'static std::sync::atomic::AtomicUsize,
    cap: usize,
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> bool {
    /// Frees its place when the thread ends (or never starts).
    struct Place(&'static std::sync::atomic::AtomicUsize);
    impl Drop for Place {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }
    if running.fetch_add(1, Ordering::AcqRel) >= cap {
        running.fetch_sub(1, Ordering::AcqRel);
        return false;
    }
    let place = Place(running);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _place = place;
            work();
        })
        .is_ok()
}

fn spawn_pass(running: &'static AtomicBool, name: &str, pass: impl FnOnce() + Send + 'static) {
    if running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    /// Frees the lane when its pass ends, a panic included: a lane left marked running would
    /// skip every later pass (for the scan lane, no snapshot ever again) until a restart.
    struct Running {
        running: &'static AtomicBool,
        name: String,
    }
    impl Drop for Running {
        fn drop(&mut self) {
            if std::thread::panicking() {
                crate::chat::sendlog::event(
                    rightkit_logs::Level::Warn,
                    "chat.lane.panicked",
                    json!({ "lane": self.name }),
                );
            }
            self.running.store(false, Ordering::Release);
        }
    }
    let lane = Running {
        running,
        name: name.to_string(),
    };
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _lane = lane;
            pass();
        });
    if spawned.is_err() {
        running.store(false, Ordering::Release);
    }
}

/// The scan lane's sweep for a caller that found the snapshot old or missing (`local_chats`).
fn request_scan(store: &Store) {
    let store = store.clone();
    spawn_pass(&SCANNING, "chat-scan", move || scan_pass(&store));
}

/// The background scan lane: the only caller of `roster::local_sessions` in the hub. It sweeps
/// when the snapshot is due (`scan_due`) or missing and publishes a new one; every other
/// caller reads the snapshot (`local_chats`) or looks one chat up (`local_chat`).
fn scan_pass(store: &Store) {
    if current_snapshot()
        .is_some_and(|s| s.root.as_path() == store.root() && !sweep_due(s.at.elapsed(), s.sweep))
    {
        return;
    }
    let _lane = LaneGuard::begin(BG_SCAN, "local_chats");
    let began = Instant::now();
    SESSIONS_CHANGED.store(false, Ordering::SeqCst);
    let sessions = roster::local_sessions(store);
    publish(store, sessions, began.elapsed());
}

/// Reply listeners, queued replies and receipts: never behind the sweep or the link poll.
fn delivery_pass(store: &Store) {
    let lane = LaneGuard::begin(BG_DELIVERY, "restore_reply_listeners");
    restore_reply_listeners(store);
    lane.stage("retry_outbound");
    retry_outbound(store);
    lane.stage("receipts");
    super::receipts::background(store);
    lane.stage("release_stopped");
    super::release_stopped(store, local_chats(store).sessions());
    lane.stage("wake_parked");
    super::deliver_codex::wake_parked();
}

/// The poll of linked computers for the page: may take as long as ssh does.
fn links_pass(store: &Store) {
    let _lane = LaneGuard::begin(BG_LINKS, "links");
    let due = POLL_LINKS.load(Ordering::Relaxed)
        && state()
            .links_asked
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
    if due {
        state().links_asked = Some(Instant::now());
        let answers = links::list_all_within(store, Some(LINK_POLL_WAIT));
        let mut remote: Vec<StatusChat> = Vec::new();
        for r in &answers {
            if let Ok(listing) = &r.listing {
                remote.extend(listing.chats.iter().map(|c| StatusChat {
                    name: c.name.clone(),
                    kind: c.kind.clone(),
                    status: c.status.clone(),
                    device: r.link.device.clone(),
                    local: false,
                    cwd: c.cwd.clone(),
                    updated_ms: c.updated_ms,
                    liveness: c.liveness.clone(),
                    unread: 0,
                    evicted: 0,
                }));
            }
        }
        let recorded = links::link_status(store);
        let polled: Vec<StatusLink> = answers
            .into_iter()
            .map(|r| {
                let seen = recorded
                    .iter()
                    .find(|s| s.device.eq_ignore_ascii_case(&r.link.device));
                // A computer on the device link has no ssh destination to show.
                let ssh = if super::mesh::mesh_id(&r.link).is_some() {
                    "device link".to_string()
                } else {
                    r.link.ssh.clone()
                };
                StatusLink {
                    last_ok_ms: seen.and_then(|s| s.last_ok_ms),
                    last_error_ms: seen.and_then(|s| s.last_error_ms),
                    device: r.link.device,
                    ssh,
                    chats: r.listing.as_ref().ok().map(|l| l.chats.len()),
                    error: r.listing.err(),
                }
            })
            .collect();
        let mut st = state();
        st.link_state = polled;
        st.remote_chats = remote;
    }
}

// ---- replies -------------------------------------------------------------------------

/// The link a reply to `device` goes over: matched by device id, else by name. There is
/// no "only link" guess: an unmatched reply is reported, not sent to a stranger.
fn link_for(store: &Store, device: &str) -> Option<Link> {
    links::find_by_device_id(store, device).or_else(|| links::find(store, device))
}

/// Serializes queue edits (the outbox is a list the store drains and refills).
fn outbox() -> MutexGuard<'static, ()> {
    static OUTBOX: Mutex<()> = Mutex::new(());
    OUTBOX.lock().unwrap_or_else(|p| p.into_inner())
}

/// False (and noted) when the reply could not be queued, so it will not be retried.
fn queue_reply(store: &Store, env: &Envelope) -> bool {
    let _lock = outbox();
    match store.queue_outbound(env) {
        Ok(()) => true,
        Err(e) => {
            note(format!("Couldn't queue a reply for a retry: {e}"));
            false
        }
    }
}

fn unqueue_reply(store: &Store, id: &str) {
    let _lock = outbox();
    store.remove_outbound(id);
}

/// Whether a reply's receipt is final, so the reply leaves the queue. `unknown` (or a status
/// word that does not parse) is not: the reply may never have arrived, and the receiving
/// computer delivers an id at most once. Unless it says the message was already handled.
fn reply_settled(status: &str, detail: &str) -> bool {
    ReceiptState::parse(status).is_some_and(|state| state != ReceiptState::Unknown)
        || detail.contains(super::DONE_REPEAT)
        || detail.contains(super::MAYBE_REPEAT)
}

/// Post one reply over its link, signed for it (`chat::seal`). Ok means a final receipt came
/// back (so it is not retried, see `reply_settled`). A retry keeps the reply's original time,
/// so the receiver refuses it as expired once it is a day old.
fn post_reply(store: &Store, link: &Link, envelope: &Envelope) -> Result<(), String> {
    let receipt = links::post(link, &super::seal(store, link, envelope.clone()))?;
    let status = receipt["status"].as_str().unwrap_or("");
    let detail = receipt["detail"].as_str().unwrap_or("");
    let settled = reply_settled(status, detail);
    let parsed = ReceiptState::parse(status);
    if settled && parsed != Some(ReceiptState::Refused) {
        store.note_sent(parsed.unwrap_or(ReceiptState::Unknown).as_str());
    }
    if parsed != Some(ReceiptState::Delivered) {
        note(format!("{}: reply {}: {}", link.device, status, detail));
    }
    if settled {
        Ok(())
    } else {
        Err(format!("{}: reply not confirmed: {detail}", link.device))
    }
}

/// Retry queued replies that have no final receipt yet (at most three attempts each, counted
/// in memory; a hub restart starts the count again).
fn retry_outbound(store: &Store) {
    // The queue is read, not emptied: a reply stays in its file until it is sent. Taking every
    // file out and writing back the ones not sent was a forced write per waiting reply on
    // every tick, for as long as it waited.
    // A reply that used up its attempts waits for the day cutoff unopened: it is read once.
    let (pending, parked) = {
        let _lock = outbox();
        let files = store.outbound_paths();
        state()
            .outbound_parked
            .retain(|file, _| files.contains(file));
        let mut pending = Vec::new();
        let mut parked = Vec::new();
        for file in files {
            let known = state().outbound_parked.get(&file).cloned();
            if let Some(entry) = known {
                parked.push(entry);
                continue;
            }
            let Some(env) = store.outbound_at(&file) else {
                continue;
            };
            let tries = state().outbound_attempts.get(&env.id).copied().unwrap_or(0);
            if tries >= MAX_REPLY_ATTEMPTS {
                let entry = Parked {
                    id: env.id.clone(),
                    ts: env.ts,
                    device: env.to.device.clone(),
                };
                state().outbound_parked.insert(file, entry.clone());
                parked.push(entry);
            } else {
                pending.push(env);
            }
        }
        pending.sort_by_key(|env: &Envelope| env.ts);
        (pending, parked)
    };
    // Attempt counts of replies no longer queued (posted, or their file removed) are dropped, so
    // the map holds at most the queued replies, not every reply that ever failed (issue #501).
    {
        let queued: HashSet<String> = pending
            .iter()
            .map(|env| env.id.clone())
            .chain(parked.iter().map(|entry| entry.id.clone()))
            .collect();
        state()
            .outbound_attempts
            .retain(|id, _| queued.contains(id.as_str()));
    }
    let now = super::envelope::now_ms();
    for entry in &parked {
        if now.saturating_sub(entry.ts) > super::ENVELOPE_MAX_AGE_MS {
            note(format!(
                "Gave up sending a reply to {}: it is more than a day old.",
                entry.device
            ));
            unqueue_reply(store, &entry.id);
        }
    }
    let began = Instant::now();
    for env in pending {
        if began.elapsed() >= RETRY_PASS_BUDGET {
            break;
        }
        // The receiver refuses an envelope this old, so it is not sent again.
        if super::envelope::now_ms().saturating_sub(env.ts) > super::ENVELOPE_MAX_AGE_MS {
            note(format!(
                "Gave up sending a reply to {}: it is more than a day old.",
                env.to.device
            ));
            unqueue_reply(store, &env.id);
            continue;
        }
        let skip = {
            let mut st = state();
            let tries = st.outbound_attempts.get(&env.id).copied().unwrap_or(0);
            if st.outbound_inflight.contains(&env.id) || tries >= MAX_REPLY_ATTEMPTS {
                true
            } else {
                st.outbound_attempts.insert(env.id.clone(), tries + 1);
                st.outbound_inflight.insert(env.id.clone());
                false
            }
        };
        if skip {
            continue;
        }
        let result = match link_for(store, &env.to.device) {
            Some(link) => post_reply(store, &link, &env),
            None => Err(format!(
                "No link named {} to send a reply over.",
                env.to.device
            )),
        };
        let mut st = state();
        st.outbound_inflight.remove(&env.id);
        match result {
            Ok(()) => {
                st.outbound_attempts.remove(&env.id);
                drop(st);
                unqueue_reply(store, &env.id);
            }
            Err(e) => {
                let tries = st.outbound_attempts.get(&env.id).copied().unwrap_or(0);
                if tries >= MAX_REPLY_ATTEMPTS {
                    st.last_error = Some(format!("Gave up sending a reply: {e}"));
                }
            }
        }
    }
}

/// `on_local_reply` on a thread of its own, for a reply listener (`ReplyHub`'s `on_reply`): at
/// most `REPLY_THREADS_AT_ONCE` run at once, and a reply past that is refused (logged), so a burst
/// of frames never starts a thread each.
pub fn spawn_local_reply(reply: ReplyMessage) {
    if !spawn_bounded(
        &REPLY_THREADS,
        REPLY_THREADS_AT_ONCE,
        "chat-reply",
        move || on_local_reply(reply),
    ) {
        super::sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.reply.refused_busy",
            json!({ "running": REPLY_THREADS_AT_ONCE }),
        );
    }
}

/// A local chat answered a message it was pushed (`ReplyHub`): send the
/// answer to the chat that wrote, wherever it runs. The chat that wrote is found
/// from the route saved when the message was delivered (by the id the reply answers),
/// else from the address the reply arrived on.
pub fn on_local_reply(reply: ReplyMessage) {
    let Some(store) = store() else { return };
    if let Some(off) = super::chat_off_detail(store) {
        return note(off);
    }
    // This runs on a reply thread (`spawn_local_reply`): a sender the snapshot does not list is
    // looked up in one lookup slot within `REPLY_LOOKUP_WAIT`, and refused past that.
    let Some(from) = local_chat_waiting(store, &reply.from_session_id, ChatId::SessionOrHost)
    else {
        return note(super::brand::branded(
            "A reply came from a chat @product@ does not list here; it was not relayed.",
        ));
    };
    let routed = [reply.in_reply_to.as_deref(), Some(reply.msg_id.as_str())]
        .into_iter()
        .flatten()
        .filter(|id| !id.is_empty())
        .find_map(|id| store.reply_route(id))
        .filter(|r| r.to_session == from.id);
    let notice = routed.as_ref().map(|r| r.notify);
    let (device, session) = match routed {
        Some(route) => (route.from_device, route.from_session),
        None => match reply.peer_key.rsplit_once(':') {
            Some((device, session)) => (device.to_string(), session.to_string()),
            // A reply on a pipe shared by every peer after a hub restart: the one chat that
            // wrote to this chat in the route window. A reply that names a message (a route
            // that is not ours), or a window with more than one writer, cannot say which chat
            // it answers, and is never sent to a guess.
            None => {
                let named = [reply.in_reply_to.as_deref(), Some(reply.msg_id.as_str())]
                    .into_iter()
                    .flatten()
                    .any(|id| !id.is_empty() && store.reply_route(id).is_some());
                let since = super::envelope::now_ms().saturating_sub(ROUTE_WINDOW_MS);
                let mut writers: Vec<(String, String)> = store
                    .reply_routes_since(since)
                    .into_iter()
                    .filter(|r| r.to_session == from.id)
                    .map(|r| (r.from_device, r.from_session))
                    .collect();
                writers.sort();
                writers.dedup();
                match writers.as_slice() {
                    [(device, session)] if !named => (device.clone(), session.clone()),
                    [] => return,
                    _ => {
                        return note(super::brand::branded(
                            "A reply could not be matched to one chat (it names no message \
                             @product@ delivered, and more than one chat wrote to this one); \
                             it was not relayed. Use `@cli@ chat reply <message-id>`.",
                        ));
                    }
                }
            }
        },
    };
    // A native answer to a notify-only message is not relayed: it would wake its sender.
    let since = super::envelope::now_ms().saturating_sub(ROUTE_WINDOW_MS);
    if notice.unwrap_or_else(|| super::only_notices(store, &from.id, &session, since)) {
        return note(super::brand::branded(
            "A reply to a notify-only message was not relayed: its sender expects none.",
        ));
    }
    let alias = store
        .relay_status()
        .map(|s| s.alias)
        .unwrap_or_else(|| "this computer".to_string());
    let mut envelope = match Envelope::new(
        Sender {
            device: alias.clone(),
            session: from.id.clone(),
            name: format!("{} on {}", from.name, alias),
            // The sender's own roster row: `harness_of_chat` swept every chat for it.
            harness: from.kind.clone(),
            device_id: super::local_device_id(store),
        },
        Target {
            device: device.clone(),
            session: session.clone(),
        },
        reply.text,
    ) {
        Ok(envelope) => envelope,
        Err(e) => return note(format!("Couldn't send a reply: {e}")),
    };
    // No user words and not marked verified: the reply listener takes the replying
    // chat from the frame's own `from-session`, and nothing proves which process wrote the
    // frame, so the reply is shown as unverified. (A reply sent with `<cli> chat reply` from
    // inside the chat is proven from its process and carries them.)
    if device == alias {
        match local_chat_waiting(store, &session, ChatId::Session) {
            Some(target) => {
                let receipt = deliver_local_via(store, &target, &envelope, None);
                if receipt.state != ReceiptState::Refused {
                    store.note_sent(receipt.state.as_str());
                }
            }
            None => note("A reply's chat is no longer open.".to_string()),
        }
        return;
    }
    let link = match link_for(store, &device) {
        Some(link) => link,
        None => {
            // The sender's own name for itself can differ from this computer's name for
            // the link: resolve as `<cli> chat reply` does (this runs on the reply's own
            // thread, so a slow ssh listing blocks neither the listener nor deliveries).
            let me = super::Identity {
                alias: alias.clone(),
            };
            let address = match super::reply_address(store, &me, &device, &session) {
                Ok(address) => address,
                Err(why) => {
                    return note(format!(
                        "No link named {device} to send a reply over. {why}"
                    ));
                }
            };
            let Some(link) = address
                .rsplit_once(':')
                .and_then(|(name, _)| links::find(store, name))
            else {
                return note(format!("No link named {device} to send a reply over."));
            };
            envelope.to.device = link.device.clone();
            link
        }
    };
    let queued = queue_reply(store, &envelope);
    state().outbound_inflight.insert(envelope.id.clone());
    let result = post_reply(store, &link, &envelope);
    state().outbound_inflight.remove(&envelope.id);
    match result {
        Ok(()) => unqueue_reply(store, &envelope.id),
        Err(e) if queued => note(format!("Couldn't send a reply (it will be retried): {e}")),
        Err(e) => note(format!("Couldn't send a reply or queue it: {e}")),
    }
}

// ---- control -------------------------------------------------------------------------

/// Counts control requests being handled; the guard frees its slot on drop.
struct WorkerSlot;

static WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Control request threads running: the reader's cap, so a burst never starts a thread each.
static CONTROL_THREADS: AtomicUsize = AtomicUsize::new(0);

/// The answer to a request the hub has no room for.
fn busy_answer() -> Value {
    json!({"ok": true, "status": "unknown", "detail": "hub busy, try again"})
}

impl WorkerSlot {
    fn take() -> Option<WorkerSlot> {
        if WORKERS.fetch_add(1, Ordering::AcqRel) >= MAX_CONTROL_WORKERS {
            WORKERS.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(WorkerSlot)
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One lock per target chat: requests for the same chat run one at a time.
fn session_lock(session: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if map.len() > 256 {
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    map.entry(session.to_string()).or_default().clone()
}

/// Answer a request from the CLI. `deliver` `{session, envelope, reply_socket?}`
/// pushes an envelope into a chat here and returns `{ok, status, detail}`. Refused
/// while Chat is off; at most `MAX_CONTROL_WORKERS` requests run at once (more answer
/// "unknown: hub busy"), and requests for one chat run one at a time. `receive`
/// `{envelope, verdict_ms?}` runs a linked computer's post here (`receive_request`).
pub fn handle_control(request: &Request) -> Value {
    // A delivery holds its message for its chat until all of this is done, keeping it in the
    // chat's inbox below included, so a receive of the same id waits for it (`chat::delivering`).
    let _held = if request.op == "deliver" {
        super::delivering(request)
    } else {
        None
    };
    let value = handle_control_inner(request);
    // A caller that stopped waiting told its sender `queued`: a message kept nowhere goes to the
    // chat's inbox (once) rather than lose it under that claim, and the sender gets the end as a
    // receipt update.
    if request.op == "deliver"
        && let Some(store) = store()
    {
        let status = value["status"].as_str().unwrap_or("");
        let kept = value["ok"].as_bool() == Some(true)
            && matches!(status, "delivered" | "queued" | "sent" | "held");
        report_abandoned(store, request, status, kept);
    }
    value
}

/// Send the sender how a `deliver` its caller stopped waiting for ended (`settle_delivery`).
fn report_abandoned(store: &Store, request: &Request, status: &str, kept: bool) {
    let Some(end) = control::settle_delivery(store, request, status, kept) else {
        return;
    };
    let session = request.args["session"].as_str().unwrap_or("");
    let Some(env) = request.args["envelope"]
        .as_str()
        .and_then(|text| links::decode_envelope_local(text).ok())
    else {
        return;
    };
    super::receipts::final_receipt(store, session, &env, end, "the send was answered queued");
}

fn handle_control_inner(request: &Request) -> Value {
    let Some(store) = store() else {
        return json!({"ok": false, "error": "The chat store is not available."});
    };
    // A post runs every check itself, Chat off included, as it does in a CLI process.
    if request.op == RECEIVE {
        return receive_request(store, request);
    }
    if let Some(detail) = super::chat_off_detail(store) {
        return json!({"ok": true, "status": "refused", "detail": detail});
    }
    let Some(_slot) = WorkerSlot::take() else {
        return busy_answer();
    };
    match request.op.as_str() {
        "deliver" => {
            let session_id = request.args["session"].as_str().unwrap_or("");
            let envelope = match request.args["envelope"]
                .as_str()
                .ok_or_else(|| "missing envelope".to_string())
                .and_then(links::decode_envelope_local)
            {
                Ok(env) => env,
                Err(e) => return json!({"ok": false, "error": format!("Bad request: {e}")}),
            };
            let lock = session_lock(session_id);
            let span = super::trace::start(store, &envelope.id, "hub_session_wait");
            let _turn = lock.lock().unwrap_or_else(|p| p.into_inner());
            span.finish("acquired");
            // A chat the sender just found may be newer than the snapshot: that one chat is
            // looked up before it is refused, as `chat::receive` does, never the whole roster.
            // This worker holds a `WorkerSlot`, so it waits at most `LOOKUP_WAIT`.
            let session = match local_chat(store, session_id, roster::LOOKUP_WAIT, ChatId::Session)
            {
                Ok(Some(session)) => session,
                Ok(None) => {
                    return json!({"ok": true, "status": "refused",
                                      "detail": "That chat isn't open on this computer any more."});
                }
                Err(roster::LookupTimedOut) => {
                    return json!({"ok": true, "status": "unknown",
                                      "detail": "The chat could not be looked up in time on this computer; send it again."});
                }
            };
            let reply_socket = request.args["reply_socket"].as_str();
            let span = super::trace::start(store, &envelope.id, "hub_delivery");
            // The sender process the CLI proved for this local send, bound to the route only once
            // this worker has kept the message (`chat::proven`); a `receive` never carries one.
            let proof = envelope
                .verified
                .then(|| super::request_sender_proof(request))
                .flatten();
            let receipt = super::deliver_local_via_proven(
                store,
                &session,
                &envelope,
                reply_socket,
                proof.as_ref(),
            );
            span.finish(receipt.state.as_str());
            json!({"ok": true, "status": receipt.state.as_str(), "detail": receipt.detail})
        }
        other => json!({"ok": false, "error": format!("{UNKNOWN_REQUEST}: {other}")}),
    }
}

/// The control op a CLI process hands a linked computer's post to (`chat::receive_posted`).
pub(super) const RECEIVE: &str = "receive";

/// How every hub answers an op it does not know, this version and the ones before `receive`.
pub(super) const UNKNOWN_REQUEST: &str = "Unknown request";

/// Answered for a `receive` whose chat this hub cannot find (`receive_request`): the CLI then
/// receives the post itself, sweeping as before. A hub from before `receive` never sends it.
pub(super) const RECEIVE_LOCALLY: &str = "local";

/// `receive`: a linked computer's post that a CLI process here took (`<cli> chat post`, which a
/// sender's ssh retry runs) is received in this process (`chat::receive_found`), so its chat
/// comes from the scan lane's snapshot or a bounded lookup of that one chat (`local_chat`), never a
/// sweep. The chat is found first, and every check then runs here once; the CLI ran none. A chat
/// neither of them finds in time is handed back (`RECEIVE_LOCALLY`) before any check or journal
/// line, and the CLI receives it, sweeping as before: an idle Claude Desktop chat is found only by
/// a sweep (`roster::kept_idle_desktop` answers from the last one), and before the scan lane's
/// first snapshot, or for one listed since its last sweep, this process has none, so refusing it
/// here would lose a message the CLI's own sweep delivers.
/// The envelope is read as one from outside (`links::decode_envelope`): only `mesh::serve` may say
/// it came over the device link. The answer is the receipt with `receipt: true`. It takes no
/// `WorkerSlot`, as the device link's receive takes none: a Claude chat's delivery asks this hub
/// for one (`deliver`), so holding one here as well took two per post. It runs to the end when the
/// CLI has stopped waiting: the CLI then said `unknown`, so nothing is kept for it, and a repeat of
/// the id is answered from the journal and the chat's delivery record.
fn receive_request(store: &Store, request: &Request) -> Value {
    let env = match request.args["envelope"]
        .as_str()
        .ok_or_else(|| "missing envelope".to_string())
        .and_then(links::decode_envelope)
    {
        Ok(env) => env,
        Err(e) => return json!({"ok": false, "error": format!("Bad request: {e}")}),
    };
    let lookup = super::trace::start(store, &env.id, "receiver.lookup");
    let found = local_chat(store, &env.to.session, roster::LOOKUP_WAIT, ChatId::Session);
    lookup.finish(match &found {
        Ok(Some(_)) => "ok",
        Ok(None) => "not_found",
        Err(roster::LookupTimedOut) => "timed_out",
    });
    let Ok(Some(session)) = found else {
        return json!({"ok": true, RECEIVE_LOCALLY: true});
    };
    let verdict = request.args["verdict_ms"].as_u64();
    let receipt = super::receive_found(store, &env, verdict, Some(session));
    json!({"ok": true, "receipt": true, "msg_id": receipt.msg_id,
           "status": receipt.state.as_str(), "detail": receipt.detail})
}

// ---- status ---------------------------------------------------------------------------

#[derive(Debug, Clone, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusLink {
    pub device: String,
    pub ssh: String,
    /// Chats listed there at the last poll, or None when it could not be asked.
    pub chats: Option<usize>,
    pub error: Option<String>,
    /// When the link last answered (ms), when it ever did.
    pub last_ok_ms: Option<u64>,
    /// When the link last failed (ms), when it ever did.
    pub last_error_ms: Option<u64>,
}

/// One chat as the page lists it.
#[derive(Debug, Clone, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusChat {
    pub name: String,
    /// "claude" or "codex".
    pub kind: String,
    /// Claude: busy or idle (live). Codex: active (written to in the last 10 min) or idle.
    pub status: String,
    pub device: String,
    pub local: bool,
    pub cwd: String,
    /// Milliseconds since the epoch of the last activity, when known.
    pub updated_ms: Option<u64>,
    /// "live", "stale" or "unknown".
    pub liveness: String,
    /// Unread messages in this chat's chat inbox (chats here only).
    pub unread: usize,
    /// Messages the inbox size cap dropped before they were read (chats here only).
    pub evicted: u64,
}

/// What the hub's page shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub local_chats: usize,
    pub links: Vec<StatusLink>,
    /// Every chat, here and on linked computers, as `"<name> on <device>"` material.
    pub chats: Vec<StatusChat>,
    pub last_error: Option<String>,
    /// Last send/receive times (ms) and counts; owner app pulses its Send ring on a change.
    pub activity: super::store::Activity,
}

/// A hash of what `status` shows from memory (local chats, linked chats, link results, the last
/// error). The hub's tick compares it before marking the sharing state dirty, so a tick that
/// changed nothing builds and writes nothing. Read-only; it touches no file and starts no process.
pub fn status_fingerprint() -> u64 {
    use std::hash::{Hash, Hasher};
    let snapshot = current_snapshot();
    let state = state();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    snapshot.is_some().hash(&mut hasher);
    for session in snapshot.iter().flat_map(|s| s.sessions.iter()) {
        hash_local_session(session, &mut hasher);
    }
    state.remote_chats.hash(&mut hasher);
    state.link_state.hash(&mut hasher);
    state.last_error.hash(&mut hasher);
    hasher.finish()
}

/// Hashes every field of one local chat, so a change `status` shows always moves the fingerprint.
fn hash_local_session(session: &LocalSession, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    session.id.hash(hasher);
    session.kind.hash(hasher);
    session.name.hash(hasher);
    session.cwd.hash(hasher);
    session.status.hash(hasher);
    session.updated_ms.hash(hasher);
    session.liveness.hash(hasher);
    session.pid.hash(hasher);
    session.messaging_socket.hash(hasher);
    session.peer_protocol.hash(hasher);
    session.entrypoint.hash(hasher);
    session.raw.to_string().hash(hasher);
}

pub fn status() -> Status {
    let alias = store()
        .and_then(|s| s.relay_status())
        .map(|s| s.alias)
        .unwrap_or_else(|| "this computer".to_string());
    // Read from the snapshot with no lock held: each chat's unread count is a file read.
    let snapshot = current_snapshot();
    let sessions = snapshot.as_ref().map_or(&[][..], |s| s.sessions.as_slice());
    let mut chats: Vec<StatusChat> = sessions
        .iter()
        .map(|s| {
            let detail = store()
                .map(|st| st.unread_detail(&s.id))
                .unwrap_or_default();
            StatusChat {
                name: s.name.clone(),
                kind: s.kind.clone(),
                status: s.status.clone(),
                device: alias.clone(),
                local: true,
                cwd: s.cwd.clone(),
                updated_ms: s.updated_ms,
                liveness: s.liveness.clone(),
                unread: detail.unread,
                evicted: detail.evicted,
            }
        })
        .collect();
    let state = state();
    chats.extend(state.remote_chats.iter().cloned());
    Status {
        chats,
        local_chats: sessions.len(),
        links: state.link_state.clone(),
        last_error: state.last_error.clone(),
        activity: store().map(|s| s.activity()).unwrap_or_default(),
    }
}

// ---- what every host runs -------------------------------------------------------------

/// Open the reply listeners, after [`start`].
pub(super) fn open_replies() {
    let on_reply = Arc::new(spawn_local_reply);
    let is_known = Arc::new(|id: &str| is_known_local_session(id));
    let replies = match Store::open_default() {
        Ok(store) => ReplyHub::new_with_store(store, on_reply, is_known),
        Err(_) => ReplyHub::new(on_reply, is_known),
    };
    deliver_claude::set_reply_hub(Some(replies));
}

/// Close the reply listeners, then [`stop`].
pub(super) fn stop_with_replies() {
    deliver_claude::set_reply_hub(None);
    stop();
}

/// The host of a control reader: what [`control_pass`] asks it and tells it.
pub(super) trait ControlHost: Clone + Send + 'static {
    /// The answer to a request whose handler panicked.
    const HANDLER_FAILED: &'static str;

    /// Chat is started; until then the reader only beats.
    fn active(&self) -> bool;
    /// False once another reader took this one's place.
    fn current(&self) -> bool {
        true
    }
    /// The pass begins step 1 (read the requests), 2 (beat) or 3 (hand them out).
    fn stage(&self, _step: usize) {}
    fn handler_panicked(&self) {}
    fn replied(&self) {}
}

/// Why a pass of the control reader failed; the store is then opened again.
pub(super) enum ControlFailure {
    Store,
    Requests(std::io::Error),
}

impl std::fmt::Display for ControlFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlFailure::Store => f.write_str("store did not open"),
            ControlFailure::Requests(error) => write!(f, "requests folder: {error}"),
        }
    }
}

/// One pass of the control reader: claim the CLI's requests and answer each on its own thread,
/// with a handler that panics still answering so the CLI gets an outcome and the claim is
/// released. Claims made before an error are still run; the reader beats only when it read and
/// claimed without error.
pub(super) fn control_pass<H: ControlHost>(
    host: &H,
    store: &mut Option<Store>,
) -> Result<(), ControlFailure> {
    if store.is_none() {
        *store = Store::open_default().ok();
    }
    let open = store.as_ref().ok_or(ControlFailure::Store)?;
    host.stage(1);
    if !host.current() {
        return Ok(());
    }
    if !host.active() {
        host.stage(2);
        control::beat_reader(open);
        return Ok(());
    }
    let taken = control::take_requests(open);
    host.stage(2);
    if taken.error.is_none() {
        control::beat_reader(open);
    }
    host.stage(3);
    for request in taken.requests {
        let (thread_host, thread_store, thread_request) =
            (host.clone(), open.clone(), request.clone());
        let started = spawn_bounded(
            &CONTROL_THREADS,
            MAX_CONTROL_WORKERS,
            "chat-control",
            move || {
                let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_control(&thread_request)
                }))
                .unwrap_or_else(|_| {
                    thread_host.handler_panicked();
                    json!({"ok": false, "error": H::HANDLER_FAILED})
                });
                control::reply(&thread_store, &thread_request.id, &reply);
                thread_host.replied();
            },
        );
        if !started {
            // No thread is free, so the reader answers busy itself, as `handle_control` would.
            if request.op == "deliver" {
                report_abandoned(open, &request, "", false);
            }
            control::reply(open, &request.id, &busy_answer());
            host.replied();
        }
    }
    taken
        .error
        .map_or(Ok(()), |error| Err(ControlFailure::Requests(error)))
}

// ---- headless host --------------------------------------------------------------------

/// Chat's service for a computer with no host app: the Linux server's `<cli> chat bridge-serve`
/// (`cross_user::serve`) runs it, as the same user that runs the Claude chats. It is the app's
/// chat service (`agent_chat::sync`, `start_tick`, `start_control`) over the same functions in
/// this file, nothing parallel: it registers this process in Claude's
/// session registry (`start`), opens the reply listeners (`ReplyHub`), heartbeats and rescans
/// (`tick`), and answers the CLI's control requests (`control::take_requests`, then
/// `handle_control`), so `control::hub_running` is true here and a delivery is posted by this
/// registered process into the chat's live messaging socket, which is what a Claude chat
/// accepts (see the module comment). It follows the Chat switch every two seconds as the app
/// does, and on SIGTERM or SIGINT it stops the reply listeners and removes its registry files
/// and heartbeat before it exits.
#[cfg(target_os = "linux")]
pub mod headless {
    use super::*;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::sync::atomic::AtomicI32;

    /// How often Chat is started or stopped to match the switch, and ticked.
    const SUPERVISE_EVERY: Duration = Duration::from_secs(2);
    /// How often the control reader looks for a request (the CLI's wake-up needs no sockets here:
    /// there is none on Linux, so the folder is read this often; an empty folder costs one
    /// directory read).
    const CONTROL_EVERY: Duration = Duration::from_millis(250);

    /// Chat is started by this host (the switch is on and `start` has run).
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    /// The write end of the signal pipe, read by the handler.
    static SIGNAL_FD: AtomicI32 = AtomicI32::new(-1);
    /// A stop signal arrived: the supervisor starts nothing more while the process exits. Read and
    /// written only while `lifecycle()` is held, so a pass cannot begin after the stop began.
    static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
    /// Consecutive panicking passes of the control reader after which the process is restarted.
    const CONTROL_PANICS_FATAL: u32 = 5;

    /// Held by the supervisor for each whole pass (start, stop, learn, tick) and by the signal
    /// thread for the whole shutdown, so a tick cannot re-register or rewrite the heartbeat after
    /// the stop has unregistered it, and a signal cannot run between a start's register and its
    /// reply listener. Lock order: this first, then the hub's own `state()`, `gate()` and
    /// `progress()` inside the functions called under it. Nothing the hub does under those (the
    /// heartbeat thread, the chat-tick thread, reply and request threads) ever takes this lock, so
    /// there is no cycle. It is not held while the supervisor sleeps.
    fn lifecycle() -> MutexGuard<'static, ()> {
        static LIFECYCLE: Mutex<()> = Mutex::new(());
        LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The service cannot go on in a state nobody can name (a panic in a start, a stop or a tick
    /// leaves the registration, the reply listeners and the heartbeat in an unknown mix): say so
    /// and abort, which systemd's `Restart=on-failure` turns into a fresh start; the dead hub's
    /// entries are removed by the next `register`, and the heartbeat goes stale in 30 s.
    fn fatal(what: &str) -> ! {
        eprintln!(
            "{}: {what}; restarting the chat service",
            super::super::brand::brand().chat_marker()
        );
        std::process::abort()
    }

    /// Start the chat service and return at once; its threads run for the life of the process.
    /// Fails (and starts nothing) only when its threads or the signal pipe cannot be made; the
    /// caller goes on without it, and every delivery then takes the route of a computer with no
    /// hub (`chat::deliver_here_by_route`).
    pub fn run() -> Result<(), String> {
        // This computer's name exactly as Chat names it with no hub running (`local_identity`),
        // so starting the service does not rename it to its peers.
        let alias = crate::chat::default_alias();
        POLL_LINKS.store(false, Ordering::Relaxed);
        stop_on_signal()?;
        let supervisor_alias = alias.clone();
        std::thread::Builder::new()
            .name("chat-service".into())
            .spawn(move || supervise(&supervisor_alias))
            .map_err(|e| format!("could not start the chat service thread: {e}"))?;
        std::thread::Builder::new()
            .name("chat-control".into())
            .spawn(control_loop)
            .map_err(|e| format!("could not start the chat control thread: {e}"))?;
        Ok(())
    }

    /// Start or stop Chat to match the switch (`Store::chat_enabled`, `agent_chat::sync`), and tick
    /// it while it runs. The store is opened once and kept, as the app's loops do. Each pass runs
    /// under `lifecycle()` and inside `catch_unwind` (as the app's reader does); a panic in
    /// a pass leaves the service in an unknown state, so it ends the process (`fatal`) instead of
    /// leaving a process that heartbeats with nothing behind it.
    fn supervise(alias: &str) {
        let mut store: Option<Store> = None;
        // Where the chats' messaging sockets live, learnt from the registry; looked for on each
        // pass until found (a computer with no chat running at start learns it when one appears).
        let mut learned = false;
        loop {
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = lifecycle();
                if SHUTTING_DOWN.load(Ordering::Acquire) {
                    return false;
                }
                if store.is_none() {
                    store = Store::open_default().ok();
                }
                if !learned {
                    learned = deliver_claude::learn_chat_socket_dir();
                }
                let want = store.as_ref().is_some_and(Store::chat_enabled);
                let active = ACTIVE.load(Ordering::Acquire);
                if want && !active {
                    start_chat(alias);
                } else if !want && active {
                    stop_chat();
                }
                if ACTIVE.load(Ordering::Acquire) {
                    tick(alias);
                }
                true
            }));
            match pass {
                Ok(true) => {}
                Ok(false) => return,
                Err(_) => fatal("the chat service pass panicked"),
            }
            std::thread::sleep(SUPERVISE_EVERY);
        }
    }

    /// `agent_chat::sync`'s start: register, then the reply listener.
    fn start_chat(alias: &str) {
        start(alias);
        open_replies();
        ACTIVE.store(true, Ordering::Release);
    }

    /// `agent_chat::sync`'s stop: close the reply listeners, remove the registration.
    fn stop_chat() {
        stop_with_replies();
        ACTIVE.store(false, Ordering::Release);
    }

    #[derive(Clone)]
    struct Reader;

    impl ControlHost for Reader {
        const HANDLER_FAILED: &'static str = "The chat service failed while handling this request; nothing is known to have been sent.";

        fn active(&self) -> bool {
            ACTIVE.load(Ordering::Acquire)
        }
    }

    /// Claim and answer the CLI's control requests (`control_pass`). While Chat is not started the
    /// reader only beats, so the CLI sees the reader alive and nothing is claimed. Each pass is guarded as the app's reader is: a panic
    /// is logged, the store is reopened and the loop goes on, because a pass keeps no state but
    /// the store (claims it left are recovered by the tick, `control::recover_stale_claims`). A
    /// reader that panics five passes running cannot be recovered by retrying, and one that is
    /// dead while the heartbeat stays fresh would make every delivery wait 15 s and end unknown,
    /// so then the process restarts (`fatal`).
    fn control_loop() {
        let mut store: Option<Store> = None;
        let mut panics = 0u32;
        loop {
            std::thread::sleep(CONTROL_EVERY);
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                control_pass(&Reader, &mut store)
            }));
            match pass {
                Ok(result) => {
                    panics = 0;
                    if let Err(failure) = result {
                        if let ControlFailure::Requests(_) = &failure {
                            note(failure.to_string());
                        }
                        store = None;
                    }
                }
                Err(_) => {
                    panics += 1;
                    eprintln!(
                        "{}: the chat control reader panicked ({panics})",
                        super::super::brand::brand().chat_marker()
                    );
                    note("panic in the control reader".to_string());
                    store = None;
                    if panics >= CONTROL_PANICS_FATAL {
                        fatal("the chat control reader keeps panicking");
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }

    /// The handler only writes a byte to the pipe, which is all a signal handler may safely do;
    /// the thread reading the other end does the shutdown.
    extern "C" fn on_signal(_: libc::c_int) {
        let fd = SIGNAL_FD.load(Ordering::Relaxed);
        if fd >= 0 {
            let byte = 1u8;
            // SAFETY: write(2) is async-signal-safe; it reads one byte of a live local.
            unsafe {
                libc::write(fd, std::ptr::from_ref(&byte).cast(), 1);
            }
        }
    }

    /// On SIGTERM (systemd's stop) or SIGINT: stop the reply listeners, remove the registry files
    /// and heartbeat, and exit 0. A kill that cannot be caught leaves the files; the next start
    /// removes a dead hub's entries (`register_in`), and the heartbeat goes stale in 30 s, so
    /// nothing then claims the hub is running.
    fn stop_on_signal() -> Result<(), String> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: pipe2 fills the two descriptors of a live array.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(format!(
                "could not make the signal pipe: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: fds[0] was just made and nothing else owns it.
        let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        SIGNAL_FD.store(fds[1], Ordering::Relaxed);
        std::thread::Builder::new()
            .name("chat-signal".into())
            .spawn(move || {
                let mut byte = [0u8; 1];
                if reader.read_exact(&mut byte).is_ok() {
                    // Waits for the pass in progress (a start or a tick) to end, then no pass
                    // begins again: the supervisor reads the flag under the same lock. A stop
                    // that panics still ends the process, or the handler would swallow SIGTERM.
                    let _held = lifecycle();
                    SHUTTING_DOWN.store(true, Ordering::Release);
                    if ACTIVE.load(Ordering::Acquire) {
                        let _ = std::panic::catch_unwind(stop_chat);
                    }
                    std::process::exit(0);
                }
            })
            .map_err(|e| format!("could not start the signal thread: {e}"))?;
        for signal in [libc::SIGTERM, libc::SIGINT] {
            // SAFETY: `on_signal` is async-signal-safe (above); the handler is installed once,
            // before the service's threads exist beyond the reader of the pipe.
            unsafe {
                libc::signal(
                    signal,
                    on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
                );
            }
        }
        Ok(())
    }
}

/// The scan lane held for a test: no sweep runs or publishes while a test holds it, and tests
/// that set the snapshot run one at a time.
#[cfg(test)]
pub(super) mod test_lane {
    use super::*;

    static SERIAL: Mutex<()> = Mutex::new(());

    /// Clears the snapshot and frees the lane on drop, whatever the test's outcome.
    pub(in crate::chat) struct Lane {
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Lane {
        fn drop(&mut self) {
            *roster::lock_timed(&SNAPSHOT) = None;
            SCANNING.store(false, Ordering::Release);
        }
    }

    /// Takes the lane (after any sweep under way ends) with no snapshot published.
    pub(in crate::chat) fn hold() -> Lane {
        let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let began = Instant::now();
        while SCANNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            assert!(
                began.elapsed() < Duration::from_secs(120),
                "a sweep held the scan lane"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        *roster::lock_timed(&SNAPSHOT) = None;
        Lane { _serial: serial }
    }

    /// Publishes `sessions` for `store` as the scan lane would.
    pub(in crate::chat) fn publish_for(store: &Store, sessions: Vec<LocalSession>) {
        publish(store, sessions, Duration::from_secs(1));
    }

    pub(in crate::chat) fn chat(id: &str) -> LocalSession {
        LocalSession {
            id: id.to_string(),
            kind: "claude".to_string(),
            name: format!("test chat {id}"),
            cwd: String::new(),
            status: "idle".to_string(),
            updated_ms: None,
            liveness: "live".to_string(),
            pid: None,
            messaging_socket: None,
            peer_protocol: None,
            entrypoint: None,
            raw: json!({ "hostSessionId": format!("local_{id}") }),
        }
    }

    pub(in crate::chat) fn store(name: &str) -> Store {
        Store::new(&std::env::temp_dir().join(format!("chat-{name}-{}", std::process::id())))
    }
}

#[cfg(test)]
mod reply_receipt_tests {
    use super::{reply_settled, retry_outbound};
    use crate::chat::store::read_fault_fixtures::{Scratch, message};

    #[test]
    fn a_queued_reply_stays_until_it_is_a_day_old() {
        let (_scratch, store) = Scratch::new("retry");
        let fresh = message();
        let mut old = message();
        old.ts = 0;
        store.queue_outbound(&fresh).expect("queued");
        store.queue_outbound(&old).expect("queued");
        // No link to either, so nothing is posted.
        retry_outbound(&store);
        let left: Vec<String> = store.outbound().into_iter().map(|e| e.id).collect();
        assert_eq!(left, vec![fresh.id]);
    }

    #[test]
    fn a_reply_with_an_unknown_receipt_stays_queued() {
        assert!(!reply_settled(
            "unknown",
            "the message may have been delivered"
        ));
        assert!(!reply_settled("a new word", ""));
        assert!(!reply_settled(
            "unknown",
            &format!("This message {}", super::super::IN_PROGRESS_REPEAT)
        ));
        assert!(reply_settled(
            "unknown",
            &format!("This message {}.", super::super::DONE_REPEAT)
        ));
        assert!(reply_settled(
            "unknown",
            &format!("This message {}.", super::super::MAYBE_REPEAT)
        ));
        assert!(reply_settled("delivered", ""));
        assert!(reply_settled("refused", "expired"));
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::test_lane::{chat, hold, publish_for, store};
    use super::*;

    #[test]
    fn callers_answer_from_the_snapshot_at_once_while_a_sweep_runs() {
        let store = store("snapshot");
        let _lane = hold();
        let began = Instant::now();
        let before = local_chats(&store);
        assert!(before.snapshot().is_none(), "no snapshot yet: scanning");
        assert!(before.sessions().is_empty());
        assert_eq!(
            local_chats(&store).or_scanning().err(),
            Some(SCANNING_ANSWER)
        );
        publish(&store, vec![chat("abc")], Duration::from_secs(90));
        let after = local_chats(&store);
        assert_eq!(after.sessions().len(), 1);
        assert!(
            after
                .snapshot()
                .is_some_and(|s| s.sweep == Duration::from_secs(90))
        );
        assert!(names(
            &after.sessions()[0],
            "local_abc",
            ChatId::SessionOrHost
        ));
        assert!(!names(&after.sessions()[0], "local_abc", ChatId::Session));
        assert!(after.or_scanning().is_ok());
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_slow_sweep_rests_as_long_as_it_took_and_never_more_than_a_minute() {
        let s = Duration::from_secs;
        assert!(!scan_due(s(4), Duration::from_millis(179)));
        assert!(scan_due(s(5), Duration::from_millis(179)));
        assert!(!scan_due(s(5), s(31)));
        assert!(!scan_due(s(30), s(31)));
        assert!(scan_due(s(31), s(31)));
        assert!(!scan_due(s(59), s(123)));
        assert!(scan_due(s(60), s(123)));
    }

    #[test]
    fn a_chat_the_snapshot_lists_is_answered_from_it_and_one_it_does_not_is_looked_up() {
        let store = store("lookup");
        let _lane = hold();
        publish_for(&store, vec![chat("abc")]);
        let listed = hub_chat(&store, "abc", ChatId::Session, |_, _| {
            panic!("a listed chat is not looked up")
        });
        assert_eq!(listed.map(|c| c.map(|c| c.id)), Ok(Some("abc".to_string())));
        let found = hub_chat(&store, "xyz", ChatId::Session, |_, id| Ok(Some(chat(id))));
        assert_eq!(found.map(|c| c.map(|c| c.id)), Ok(Some("xyz".to_string())));
        let host = hub_chat(&store, "local_xyz", ChatId::SessionOrHost, |_, _| {
            Ok(Some(chat("xyz")))
        });
        assert_eq!(host.map(|c| c.map(|c| c.id)), Ok(Some("xyz".to_string())));
        let wrong = hub_chat(&store, "local_xyz", ChatId::Session, |_, _| {
            Ok(Some(chat("xyz")))
        });
        assert_eq!(wrong.map(|c| c.is_some()), Ok(false));
        let slow = hub_chat(&store, "xyz", ChatId::Session, |_, _| {
            Err(roster::LookupTimedOut)
        });
        assert!(slow.is_err());
    }

    #[test]
    fn a_new_snapshot_reaches_the_next_caller_without_a_lookup() {
        let store = store("next");
        let _lane = hold();
        publish_for(&store, vec![chat("abc")]);
        let missing = hub_chat(&store, "def", ChatId::Session, |_, _| Ok(None));
        assert_eq!(missing.map(|c| c.is_some()), Ok(false));
        publish_for(&store, vec![chat("abc"), chat("def")]);
        assert_eq!(local_chats(&store).sessions().len(), 2);
        let listed = hub_chat(&store, "def", ChatId::Session, |_, _| {
            panic!("the new snapshot lists it")
        });
        assert_eq!(listed.map(|c| c.map(|c| c.id)), Ok(Some("def".to_string())));
    }

    #[test]
    fn a_timed_out_lookup_lets_a_reply_through_only_while_a_slot_is_free() {
        assert!(known(Ok(Some(chat("abc"))), false));
        assert!(!known(Ok(None), true));
        assert!(known(Err(roster::LookupTimedOut), true));
        assert!(!known(Err(roster::LookupTimedOut), false));
    }

    #[test]
    fn past_the_cap_no_reply_thread_starts_and_a_freed_place_is_reused() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::sync::mpsc;
        static RUNNING: AtomicUsize = AtomicUsize::new(0);
        static RAN: AtomicBool = AtomicBool::new(false);
        let (release, released) = mpsc::channel::<()>();
        let released = Arc::new(Mutex::new(released));
        for _ in 0..2 {
            let released = Arc::clone(&released);
            assert!(spawn_bounded(&RUNNING, 2, "test-reply", move || {
                let _ = released
                    .lock()
                    .map(|r| r.recv_timeout(Duration::from_secs(30)));
            }));
        }
        assert!(!spawn_bounded(&RUNNING, 2, "test-reply", || RAN
            .store(true, Ordering::SeqCst)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!RAN.load(Ordering::SeqCst), "a refused reply thread ran");
        drop(release);
        let began = Instant::now();
        while RUNNING.load(Ordering::Acquire) > 0 {
            assert!(
                began.elapsed() < Duration::from_secs(10),
                "the places were not freed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let (done, finished) = mpsc::channel();
        assert!(spawn_bounded(&RUNNING, 2, "test-reply", move || {
            let _ = done.send(());
        }));
        assert!(finished.recv_timeout(Duration::from_secs(10)).is_ok());
    }
}
