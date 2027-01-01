//! What a session leaves in the daemon's memory when it stops being live, and when a session nobody
//! uses may be put to sleep.
//!
//! A session is held by more than its entry in the live map: registries in the engine and tools
//! crates are keyed by session id, and one of them (the compaction coordinator) keeps the session's
//! provider client and tool registry. [`release_when_ended`] empties them once the engine task is
//! over, however the session ended: put to sleep, killed, archived, restarted or deleted.

use crate::api::{lock_recover, now_millis, DaemonState, LiveSession};
use rightkit_agent_policy::{PermissionMode, RuleSource, RuleStore};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Release `session_id`'s state once the session was `removed` and `ended`, the task that watches
/// its engine, is over.
pub(crate) fn release_when_ended(
    state: DaemonState,
    session_id: String,
    ended: tokio::task::JoinHandle<()>,
    mut removed: tokio::sync::watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let _ = ended.await;
        // An engine can also end by failing, and leaves a session that is still live.
        let _ = removed.wait_for(|removed| *removed).await;
        // Stopping a tunnel may block, so not on an async worker.
        let released =
            tokio::task::spawn_blocking(move || release_unless_live(&state, &session_id)).await;
        if matches!(released, Ok(true)) {
            return_free_pages_after_enough_releases();
        }
    });
}

/// Empty every session-keyed registry of `session_id`. Does nothing (`false`) when a session with
/// that id is live again: it uses the same registries.
fn release_unless_live(state: &DaemonState, session_id: &str) -> bool {
    crate::api::while_no_session_is_created(|| {
        if lock_recover(&state.sessions, "sessions").contains_key(session_id) {
            return false;
        }
        rightkit_agent_engine_core::retire_session_compaction_state(session_id);
        rightkit_agent_coding_tools::session_memory::release_session(session_id);
        rightkit_agent_engine_core::file_collision::FileCollisionGuard::global()
            .release_session(session_id);
        crate::api::forget_session_context(session_id);
        crate::api::forget_told_session_state(session_id);
        crate::signals::forget_session_questions(session_id);
        rightkit_agent_server_session::steering::retire_delivered_steering_queue(session_id);
        crate::approval_binding::forget_session(session_id);
        crate::completion_tests::forget_session(session_id);
        lock_recover(
            &state.session_plugin_unloads,
            "state.session_plugin_unloads",
        )
        .remove(session_id);
        lock_recover(
            &state.mutation_journal_reports,
            "state.mutation_journal_reports",
        )
        .remove(session_id);
        lock_recover(&state.lineage_budgets, "lineage_budgets")
            .retain(|_, budget| budget.strong_count() > 0);
        last_in_use().remove(session_id);
        true
    })
}

/// Why `session` may not be put to sleep now, or `None` when nothing needs it. Called with the live
/// map locked, so the count of its holders cannot grow meanwhile: whoever works with a session (a
/// request, an event stream, a workflow step, a vendor driver) holds it.
pub fn in_use(session: &Arc<LiveSession>) -> Option<&'static str> {
    use rightkit_agent_coding_tools::background_shell::BgStatus;
    let id = session.id.as_str();
    if session.live_turn_handle.is_active()
        || session.prompt_waiting()
        || session.inference_active_requests.load(Ordering::Acquire) > 0
    {
        return Some("a turn is running or waiting");
    }
    if session.conduit.human_subscriber_count() > 0
        || crate::api_clients::supervisor_attached_client_count(id) > 0
    {
        return Some("a client is attached");
    }
    if Arc::strong_count(session) > 1 {
        return Some("something else is working with it");
    }
    if !lock_recover(&session.pending_approvals, "session.pending_approvals").is_empty()
        || !lock_recover(&session.pending_questions, "session.pending_questions").is_empty()
        || !lock_recover(&session.pending_plans, "session.pending_plans").is_empty()
        || !lock_recover(
            &session.pending_elicitations,
            "session.pending_elicitations",
        )
        .is_empty()
        || !lock_recover(
            &session.pending_credential_requests,
            "session.pending_credential_requests",
        )
        .is_empty()
    {
        return Some("it waits for an answer");
    }
    if !lock_recover(&session.cancel_tokens, "session.cancel_tokens").is_empty() {
        return Some("a tool is running");
    }
    if lock_recover(&session.background_shells, "session.background_shells")
        .values()
        .any(|shell| matches!(shell.status(), BgStatus::Running))
    {
        return Some("a background command is running");
    }
    // A store that is locked is being used.
    if session
        .browser_sessions
        .try_lock()
        .map_or(true, |open| !open.is_empty())
    {
        return Some("a browser is open");
    }
    if lock_recover(&session.driver_kind, "session.driver_kind").as_str() != "native" {
        return Some("a vendor driver runs it");
    }
    if rightkit_agent_coding_tools::async_inbox::pending_count(id) > 0
        || rightkit_agent_server_session::steering::has_undelivered_steering(id)
    {
        return Some("it has messages it has not read");
    }
    if session.conduit.persistence_failure().is_some() {
        return Some("its history could not be stored");
    }
    let stored = session.persistence_state.snapshot();
    if session.storage.is_none()
        || stored.last_error.is_some()
        || stored.last_persisted_seq < stored.last_published_seq
    {
        return Some("its history is not all stored");
    }
    // What a resume does not bring back, and must not: it was given to this session, by a person.
    if crate::daemon_state::session_config_granted(id) || mode_of(session) == PermissionMode::Bypass
    {
        return Some("it has a grant that a resume does not restore");
    }
    if holds_credentials(id) {
        return Some("it holds credentials or a tunnel");
    }
    None
}

fn holds_credentials(session_id: &str) -> bool {
    use rightkit_agent_coding_tools::{context, tunnel};
    context::cloudflare_credential(session_id).is_some()
        || context::flyio_credential(session_id).is_some()
        || tunnel::TunnelRegistry::new()
            .names()
            .into_iter()
            .any(|provider| tunnel::tunnel_credential(session_id, provider).is_some())
}

fn mode_of(session: &LiveSession) -> PermissionMode {
    session
        .permission_mode_tx
        .as_ref()
        .map_or(PermissionMode::Ask, |mode| *mode.borrow())
}

/// When each session was last seen in use, in milliseconds since the epoch. A session's update time
/// is that of its last message, so without this a long turn's session would count as idle since the
/// turn began.
pub fn last_in_use() -> MutexGuard<'static, HashMap<String, u128>> {
    static LAST: OnceLock<Mutex<HashMap<String, u128>>> = OnceLock::new();
    LAST.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// [`in_use`], remembered: the time counts as activity.
pub fn in_use_now(session: &Arc<LiveSession>) -> bool {
    let Some(reason) = in_use(session) else {
        return false;
    };
    tracing::debug!(session_id = %session.id, reason, "the session is in use");
    last_in_use().insert(session.id.clone(), now_millis());
    true
}

pub fn last_in_use_ms(session_id: &str) -> Option<u128> {
    last_in_use().get(session_id).copied()
}

/// What a sleeping session gets back when this daemon wakes it: it was given in this daemon's life
/// and nothing took it away. A daemon restart loses it, as before.
struct Slept {
    mode: PermissionMode,
    grants: RuleStore,
}

fn slept() -> MutexGuard<'static, HashMap<String, Slept>> {
    static SLEPT: OnceLock<Mutex<HashMap<String, Slept>>> = OnceLock::new();
    SLEPT
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only the rules given for the session itself; the user's and the project's are read again.
fn session_grants(rules: &RuleStore) -> RuleStore {
    let mut grants = rules.clone();
    for index in (0..grants.all_rules().len()).rev() {
        if grants.all_rules()[index].source != RuleSource::Session {
            grants.remove_at(index);
        }
    }
    grants
}

/// Take the whole tree out of the live map, or none of it when any of its sessions is in use.
pub fn put_to_sleep(
    state: &impl crate::session_control::DaemonHandle,
    ids: &[String],
) -> Result<(), String> {
    let state = crate::session_control::Daemon::daemon(state);
    let asleep: Vec<Arc<LiveSession>> = {
        let mut sessions = lock_recover(&state.sessions, "sessions");
        for id in ids {
            if let Some(reason) = sessions.get(id).and_then(in_use) {
                return Err(format!("session {id} stays: {reason}"));
            }
        }
        ids.iter().filter_map(|id| sessions.remove(id)).collect()
    };
    for session in &asleep {
        let grants = session_grants(&lock_recover(
            &session.permission_rules,
            "session.permission_rules",
        ));
        slept().insert(
            session.id.clone(),
            Slept {
                mode: mode_of(session),
                grants,
            },
        );
        session.mark_removed();
        if let Some(store) = state.storage.clone() {
            // The time of its last activity stays: falling asleep is not one, and lists sort by it.
            let updated_at = lock_recover(&session.updated_at, "session.updated_at").clone();
            let id = session.id.clone();
            tokio::spawn(async move {
                let store = store.lock().await;
                if let Err(error) = store.update_session_status(&id, "dormant", &updated_at) {
                    tracing::warn!(session_id = %id, %error, "idle eviction status update failed");
                }
            });
        }
    }
    Ok(())
}

/// The mode a waking session goes on in: the one it fell asleep in, when that is still the one
/// stored for it. A resume alone would lower every mode but Plan to Ask.
pub(crate) fn woken_mode(
    session_id: &str,
    stored: Option<PermissionMode>,
) -> Option<PermissionMode> {
    let mode = slept().get(session_id).map(|slept| slept.mode)?;
    (mode != PermissionMode::Bypass && stored == Some(mode)).then_some(mode)
}

/// Give a waking session the grants it fell asleep with, on top of the rules read for it now.
pub(crate) fn restore_grants(session: &LiveSession) {
    let Some(slept) = slept().remove(&session.id) else {
        return;
    };
    let mut rules = lock_recover(&session.permission_rules, "session.permission_rules");
    let mut merged = slept.grants;
    for rule in rules.all_rules() {
        merged.add(rule.clone());
    }
    *rules = merged;
}

/// The session was killed, archived or deleted: it never wakes with what it had.
pub fn forget_slept(session_id: &str) {
    slept().remove(session_id);
}

/// Sessions released before free pages are handed back to the system.
const RELEASES_PER_TRIM: usize = 8;

/// The allocator keeps freed pages of small blocks for itself, so releasing sessions alone does not
/// lower the daemon's resident size. Runs once after a batch, some seconds later, when the engines
/// of the batch are gone.
fn return_free_pages_after_enough_releases() {
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    static SCHEDULED: AtomicBool = AtomicBool::new(false);
    if RELEASED.fetch_add(1, Ordering::AcqRel) + 1 < RELEASES_PER_TRIM
        || SCHEDULED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let released = RELEASED.swap(0, Ordering::AcqRel);
        SCHEDULED.store(false, Ordering::Release);
        if tokio::task::spawn_blocking(return_free_pages)
            .await
            .unwrap_or(false)
        {
            tracing::info!(
                released,
                "returned free memory of ended sessions to the system"
            );
        }
    });
}

/// Return freed memory to the system while sessions stay live. The pools keep the pages between two
/// blocks in use however much of them is free: 40 sessions that edited a file showed 291 MB, 168 MB
/// once trimmed. Looks at the process's size every two seconds and trims after it grew by 32 MB.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn return_free_pages_as_memory_grows() {
    const GROWTH: u64 = 32 * 1024 * 1024;
    tokio::spawn(async {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut smallest = u64::MAX;
        loop {
            ticker.tick().await;
            let Some(size) = resident_bytes() else { return };
            smallest = smallest.min(size);
            if size - smallest >= GROWTH {
                let _ = tokio::task::spawn_blocking(return_free_pages).await;
                smallest = resident_bytes().unwrap_or(size);
            }
        }
    });
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn return_free_pages_as_memory_grows() {}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn resident_bytes() -> Option<u64> {
    let sizes = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = sizes.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: `sysconf` takes an integer and reads a constant of the system.
    let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    pages.checked_mul(page)
}

/// Keep glibc from holding freed memory: blocks of 128 KiB and more go back when freed, and what the
/// pools keep goes back through [`return_free_pages_as_memory_grows`]. The number of pools is left
/// alone: a limit of two made 16 tasks at once a quarter slower. Call before the worker threads
/// start. A variable the person set for glibc is left in charge.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn bound_allocator(one_task: bool) {
    const LARGE_BLOCK: libc::c_int = 128 * 1024;
    let mut settings = vec![
        (
            libc::M_MMAP_THRESHOLD,
            LARGE_BLOCK,
            "MALLOC_MMAP_THRESHOLD_",
        ),
        (
            libc::M_TRIM_THRESHOLD,
            LARGE_BLOCK,
            "MALLOC_TRIM_THRESHOLD_",
        ),
    ];
    if one_task {
        settings.push((libc::M_ARENA_MAX, 2, "MALLOC_ARENA_MAX"));
    }
    for (setting, value, variable) in settings {
        if std::env::var_os(variable).is_none() {
            // SAFETY: `mallopt` takes two integers and only changes allocator settings.
            unsafe { libc::mallopt(setting, value) };
        }
    }
}

/// Other allocators have no such settings.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn bound_allocator(_one_task: bool) {}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn return_free_pages() -> bool {
    // SAFETY: `malloc_trim` takes no pointer, may be called from any thread and only releases
    // memory the allocator holds as free.
    unsafe { libc::malloc_trim(0) != 0 }
}

/// Other allocators return pages themselves or offer no such call.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn return_free_pages() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionDecision, Rule};

    fn daemon_with(id: &str) -> DaemonState {
        let _ = rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
        let storage =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        let root = std::env::temp_dir().to_string_lossy().to_string();
        state.create_session(id, None, &root, "sleeper", None);
        state
    }

    async fn unused(state: &DaemonState, id: &str) -> Option<&'static str> {
        // Creation's own background work holds or writes the session for a moment.
        let mut reason = None;
        for _ in 0..200 {
            reason = lock_recover(&state.sessions, "sessions")
                .get(id)
                .and_then(in_use);
            if reason.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        reason
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_unused_session_sleeps_and_its_conduit_is_freed() {
        let id = "release-unused";
        let state = daemon_with(id);
        assert_eq!(unused(&state, id).await, None);
        let conduit = Arc::downgrade(&state.get_session(id).expect("live").conduit);
        assert_eq!(put_to_sleep(&state, &[id.to_string()]), Ok(()));
        assert!(state.get_session(id).is_none());
        for _ in 0..500 {
            if conduit.strong_count() == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("something still holds the conduit of a session that ended");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_waits_or_is_held_stays() {
        let id = "release-held";
        let state = daemon_with(id);
        assert_eq!(unused(&state, id).await, None);
        let held = state.get_session(id).expect("live");
        assert!(put_to_sleep(&state, &[id.to_string()]).is_err());
        let (answer, _waiting) = tokio::sync::oneshot::channel();
        lock_recover(&held.pending_questions, "test").insert("q".to_string(), answer);
        drop(held);
        assert_eq!(
            put_to_sleep(&state, &[id.to_string()]),
            Err(format!("session {id} stays: it waits for an answer"))
        );
        assert!(state.get_session(id).is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_live_session_is_not_released() {
        let id = "release-live";
        let state = daemon_with(id);
        assert!(!release_unless_live(&state, id));
        lock_recover(&state.sessions, "sessions").remove(id);
        assert!(release_unless_live(&state, id));
    }

    #[test]
    fn only_the_sessions_own_rules_are_kept_for_waking() {
        let mut rules = RuleStore::new();
        rules.add(Rule::session_command_grant("shell", "cargo test"));
        rules.add(Rule::new(
            "shell(ls)",
            PermissionDecision::Allow,
            RuleSource::Project,
        ));
        rules.grant_session_payload("abc");
        let kept = session_grants(&rules);
        assert_eq!(kept.all_rules().len(), 1);
        assert_eq!(kept.all_rules()[0].source, RuleSource::Session);
        assert!(kept.has_session_payload_grant("abc"));
    }

    #[test]
    fn a_woken_session_keeps_its_mode_only_while_it_is_the_stored_one() {
        let sleep = |id: &str, mode| {
            slept().insert(
                id.to_string(),
                Slept {
                    mode,
                    grants: RuleStore::new(),
                },
            )
        };
        sleep("woken", PermissionMode::AutoSafe);
        assert_eq!(
            woken_mode("woken", Some(PermissionMode::AutoSafe)),
            Some(PermissionMode::AutoSafe)
        );
        assert_eq!(woken_mode("woken", Some(PermissionMode::Ask)), None);
        assert_eq!(
            woken_mode("never-slept", Some(PermissionMode::AutoSafe)),
            None
        );
        sleep("bypassed", PermissionMode::Bypass);
        assert_eq!(woken_mode("bypassed", Some(PermissionMode::Bypass)), None);
        forget_slept("woken");
        assert_eq!(woken_mode("woken", Some(PermissionMode::AutoSafe)), None);
    }
}
