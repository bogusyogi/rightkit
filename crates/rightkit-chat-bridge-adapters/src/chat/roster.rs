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

use super::continuity;
use super::deliver_codex::find_thread_by_id;
use super::deliver_codex::list_threads;
use super::deliver_codex::terminal_session_threads;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::roster::*;
use serde_json::Value;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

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

/// The Desktop chat records. With a watch running: the last answer while nothing changed; after a
/// change to known record files, those files alone are re-looked at (no directory walk, no stat of
/// the rest); the folders are walked in full only on a layout change, when `others` changed, once
/// `DESKTOP_BACKSTOP` has passed, or when no watch runs (then every call walks, as before). In any
/// walk an unchanged record (path, length, mtime) is not parsed again.
///
/// The memo is locked to decide and to publish, never across the walk or a record read (the Dell's
/// walk covers 6,000+ records in 7 folders). Listings run one at a time (`DESKTOP_FLIGHT`): a
/// second caller waits for the first, as it waited for the memo before, and then reads its result.
pub fn desktop_scan(others: bool) -> DesktopScan {
    desktop_scan_with(others, desktop_sweep)
}

pub fn desktop_sweep(others: bool) -> (DesktopRows, Vec<DesktopFile>) {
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
    // A session id seen before `/clear`, or a chat between sessions: the Claude registry files
    // and what is remembered of their processes answer for it.
    if continuity::remembers(store, id) {
        let mut sessions = claude_sessions_all(&alive, terminal);
        with_continuity(store, &mut sessions);
        let found = sessions
            .iter()
            .position(|s| s.id == id)
            .or_else(|| sessions.iter().position(|s| continuity::was(s, id)));
        if let Some(at) = found {
            return Some(sessions.swap_remove(at));
        }
    }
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
pub fn registered_claude(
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

/// Note each running Claude chat's `crossSessionInbound` setting when it holds or refuses, so
/// the listing can say so before anything is sent.
fn with_inbound(sessions: &mut [LocalSession]) {
    use super::claude_inbound::{Inbound, of_session};
    for session in sessions.iter_mut().filter(|s| {
        s.kind == "claude" && (s.liveness == "live" || s.raw["desktopIdle"].as_bool() == Some(true))
    }) {
        let inbound = of_session(session);
        if matches!(inbound, Inbound::Hold | Inbound::Refuse)
            && let Some(raw) = session.raw.as_object_mut()
        {
            raw.insert("crossSessionInbound".to_string(), inbound.as_str().into());
        }
    }
}

/// `continuity::annotate` over this computer's Claude session folders.
fn with_continuity(store: &Store, sessions: &mut Vec<LocalSession>) {
    let dirs: Vec<std::path::PathBuf> = super::deliver_claude::sessions_dirs()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect();
    continuity::annotate(store, sessions, &dirs, super::envelope::now_ms());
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
    with_continuity(store, &mut sessions);
    let claude_ms = began.elapsed();
    add_idle_desktop(&mut sessions, store.claude_profiles());
    let desktop_ms = began.elapsed();
    add_codex_threads(
        &mut sessions,
        list_threads(CODEX_THREAD_LIMIT),
        store.terminal_chats(),
    );
    let codex_ms = began.elapsed();
    continuity::drop_superseded(&mut sessions);
    add_hook_harness_sessions(&mut sessions, store, store.terminal_chats());
    let harness_ms = began.elapsed();
    super::antigravity::add_sessions(&mut sessions, store.terminal_chats());
    with_inbound(&mut sessions);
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

/// Every chat on this computer including the terminal chats, whether or not "List terminal chats"
/// is on. For identity checks (the per-chat unlock), which must find a CLI chat the roster hides.
pub fn local_sessions_with_terminal(store: &Store) -> Vec<LocalSession> {
    let alive = live_pids();
    let claude = claude_sessions_all(&alive, true);
    let mut sessions = with_registered(store, claude, &alive);
    with_continuity(store, &mut sessions);
    add_codex_threads(&mut sessions, list_threads(CODEX_THREAD_LIMIT), true);
    add_hook_harness_sessions(&mut sessions, store, true);
    super::antigravity::add_sessions(&mut sessions, true);
    sessions
}

/// The roster tests that set the Desktop memo or the lookup count run one at a time, and so does a
/// test elsewhere whose work runs a real roster sweep over the same process-wide memo.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod lock_fixtures {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;
    use std::sync::mpsc;

    use super::lock_fixtures::serial;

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
