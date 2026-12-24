mod backfill;
pub(crate) use backfill::*;
mod label_refresh;
pub(crate) use label_refresh::*;
mod outbox;
pub(crate) use outbox::*;
// Background sync scheduler. A single tokio task polls the connected accounts on
// a fixed cadence, claims a per-account
// lease in sync_state so a scheduled pass never collides with another holder, and
// reuses the exact fetch+apply path the manual Sync button uses.
//
// Besides pulling mail it writes to Gmail: queued label changes
// (`drain_pending_ops`) and outbox sends (`sync/outbox.rs`).
//
// Concurrency rule: the DB mutex is NEVER held across the network await. Each
// pass reads creds + claims the lease under a brief lock, runs the fetch with no
// lock held, then applies results under another brief lock. (A std MutexGuard is
// !Send and must not cross an await point.)
use crate::{db, gmail};
use std::time::Instant;
const SLOW_SYNC_STEP_MS: u128 = 250;
/// Housekeeping: drop snoozes whose time has passed (they already reappear via
/// the time filter; this just keeps the table + Snoozed view tidy) and return
/// them so each can be announced.
pub(crate) fn take_due_snoozes(app: &crate::engine_api::StateRef) -> Vec<db::DueSnooze> {
    let repos = crate::runtime::repos::build_repos(app.clone());
    // Best effort: the next pass takes them again.
    repos.write.take_due_snoozes().unwrap_or_else(|e| {
        if !crate::db_gate::is_locked_error(&e) {
            crate::write_perf_diag(&format!("SYNC purge_snoozes_failed reason={e}"));
        }
        Vec::new()
    })
}
pub(crate) const MAX_PENDING_OP_ATTEMPTS: i64 = 5;
/// 5xx answers after which a queued change is given up on like a refused one, so that it stops holding back its
/// thread's later changes. Far above the refusals' cap: an outage of Google's must not drop changes.
pub(crate) const MAX_PENDING_OP_SERVER_FAILURES: u32 = 300;
const PENDING_OP_BATCH: i64 = 50;
/// Replay durable offline mutations that were queued when the network was down.
/// Runs each poll pass after send retries. For each account, fetches due ops,
/// resolves message ids, calls the Gmail API, and removes on success / bumps on
/// failure. No DB lock is held across the network await.
pub async fn drain_pending_ops(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
) {
    drain_pending_ops_with(
        app,
        |account_id| {
            crate::credential_store::read_named(&crate::credential_store::oauth_name(account_id))
        },
        move |refresh: String, ids: Vec<String>, add: Vec<String>, remove: Vec<String>| async move {
            let add: Vec<&str> = add.iter().map(String::as_str).collect();
            let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
            gmail::modify_labels(client_id, client_secret, &refresh, &ids, &add, &remove).await
        },
    )
    .await
}
/// [`drain_pending_ops`] with the token lookup and the Gmail call passed in.
pub(crate) async fn drain_pending_ops_with<F>(
    app: &crate::engine_api::StateRef,
    refresh_of: impl Fn(&str) -> Option<String>,
    send: impl Fn(String, Vec<String>, Vec<String>, Vec<String>) -> F,
) where
    F: std::future::Future<Output = Result<(), String>>,
{
    let repos = crate::runtime::repos::build_repos(app.clone());
    // Snapshot the account list via the read repo. The writer repo is not
    // touched in this section; everything below is per-op.
    let accounts: Vec<String> = match repos.read.list_accounts() {
        Ok(v) => v.into_iter().map(|a| a.id).collect(),
        Err(_) => return,
    };
    for account_id in accounts {
        let Some(refresh) = refresh_of(&account_id) else {
            continue;
        };
        // Snapshot due ops via the read repo. The writer side is only
        // touched on the per-op apply path below.
        let ops: Vec<crate::db::PendingOpRow> =
            match repos
                .read
                .pending_ops_due(&account_id, MAX_PENDING_OP_ATTEMPTS, PENDING_OP_BATCH)
            {
                Ok(v) => v,
                Err(_) => continue,
            };
        // Resolve all thread→message-id mappings in ONE read lock before
        // the loop so the per-op network await does not require re-locking.
        let thread_msg_map: std::collections::HashMap<String, Vec<String>> = {
            let mut map = std::collections::HashMap::new();
            let distinct_threads: Vec<String> = ops
                .iter()
                .map(|o| o.thread_id.clone())
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            for tid in distinct_threads {
                let ids = match repos.read.read_thread_message_ids(&account_id, &tid) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                map.insert(tid, ids);
            }
            map
        };
        // Threads with an older change Gmail did not take: their later ones wait behind it, or
        // the older one, replayed afterwards, would undo them.
        let mut held = std::collections::HashSet::new();
        for op in ops {
            if held.contains(&op.thread_id) {
                continue;
            }
            // Dispatch by op_class — only label_modify is handled here; unknown
            // classes are logged and skipped (not drained) so future op types
            // can be added without accidentally executing them as label mutations.
            match op.op_class.as_str() {
                "label_modify" => {}
                other => {
                    let ts_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let path = crate::diagnostics_log_path();
                    rightkit_logs::JsonlStore::new(&path, crate::logs::MAX_DIAGNOSTICS_BYTES)
                        .append_best_effort(
                            &rightkit_logs::EventRecord::new(
                                ts_ms,
                                rightkit_logs::Level::Warn,
                                "pending_op_unknown_class",
                            )
                            .with_field("op_class", serde_json::json!(other))
                            .with_field("op_id", serde_json::json!(op.id)),
                        );
                    continue;
                }
            }
            // Look up pre-resolved message ids — no lock needed here.
            // An op that names its messages applies to those only, not the whole thread.
            let target = if op.message_ids.is_empty() {
                op_target(&thread_msg_map, &op.thread_id)
            } else {
                OpTarget::Apply(&op.message_ids)
            };
            let msg_ids = match target {
                // The thread could not be read: keep the op for the next pass.
                OpTarget::Retry => continue,
                // Thread no longer exists locally; drop the orphaned op.
                OpTarget::Orphan => {
                    // No remote effect: a row that stays is dropped on a later pass.
                    if let Err(e) = repos.write.pending_ops_remove(&op.id) {
                        crate::write_perf_diag(&format!(
                            "SYNC pending_op_remove_failed op={} reason={e}",
                            op.id
                        ));
                    }
                    continue;
                }
                OpTarget::Apply(ids) => ids.clone(),
            };
            // Remote call — NO lock held.
            let result = send(
                refresh.clone(),
                msg_ids,
                op.add_labels.clone(),
                op.rem_labels.clone(),
            )
            .await;
            match result {
                Ok(()) => {
                    if let Err(e) = repos.write.pending_ops_remove(&op.id) {
                        crate::write_perf_diag(&format!(
                            "SYNC pending_op_remove_failed op={} reason={e}",
                            op.id
                        ));
                        // The row will be replayed. Later changes of this account wait, so
                        // the replay cannot undo one of them.
                        break;
                    }
                }
                Err(e) => {
                    crate::write_perf_diag(&format!(
                        "SYNC label_modify_failed op={} max_attempts={MAX_PENDING_OP_ATTEMPTS} reason={}",
                        op.id,
                        // The class or status only: the rest is Google's response body.
                        e.split(':').next().unwrap_or_default()
                    ));
                    // Only a refusal of this change uses up one of its attempts. Being offline,
                    // throttled or signed out says nothing about the change: it stays queued.
                    let failure = op_failure(&e);
                    if failure == OpFailure::Account {
                        break;
                    }
                    held.insert(op.thread_id.clone());
                    // A 5xx uses up no attempt until there have been too many, then all of them.
                    let attempts = match failure {
                        OpFailure::Server if !server_failures_spent(&repos, &op.id) => continue,
                        OpFailure::Server => MAX_PENDING_OP_ATTEMPTS,
                        _ => 1,
                    };
                    if let Err(e) =
                        (0..attempts).try_for_each(|_| repos.write.pending_ops_bump_attempt(&op.id))
                    {
                        crate::write_perf_diag(&format!(
                            "SYNC pending_op_bump_failed op={} reason={e}",
                            op.id
                        ));
                        // The attempt cannot be counted: stop this account until a later pass.
                        break;
                    }
                }
            }
        }
    }
}
/// Counts one more 5xx for a queued change and says whether it has now had too many. A count that cannot be kept
/// leaves the change queued.
fn server_failures_spent(repos: &crate::runtime::repos::sqlite::SqliteRepos, op_id: &str) -> bool {
    let key = format!("pending_op_server_failures:{op_id}");
    let counted = repos.settings.setting_get(&key).and_then(|seen| {
        let count = seen.and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
        let count = count.saturating_add(1);
        let kept = repos.settings.setting_set(&key, &count.to_string());
        kept.map(|()| count)
    });
    match counted {
        Ok(count) => count >= MAX_PENDING_OP_SERVER_FAILURES,
        Err(e) => {
            crate::write_perf_diag(&format!(
                "SYNC pending_op_count_failed op={op_id} reason={e}"
            ));
            false
        }
    }
}
/// Why Gmail did not take a queued label change, read from the text of a `GoogleError`.
#[derive(Debug, PartialEq, Eq)]
enum OpFailure {
    /// Offline, throttled or signed out: every change of this account waits for a later pass.
    Account,
    /// Google failed on its side (5xx): this change and its thread's later ones wait, the
    /// other threads go on. Given up on after [`MAX_PENDING_OP_SERVER_FAILURES`].
    Server,
    /// Google refused this change.
    Refused,
}
fn op_failure(error: &str) -> OpFailure {
    let class = error.split(':').next().unwrap_or_default();
    match class {
        "rate limited"
        | "transient error"
        | "outcome unknown"
        | "auth failed (re-consent required)" => OpFailure::Account,
        // Gmail also throttles with a 403 whose body names the limit (`userRateLimitExceeded`).
        "http 403" if error.contains("ateLimitExceeded") => OpFailure::Account,
        _ if class.starts_with("http 5") => OpFailure::Server,
        _ => OpFailure::Refused,
    }
}
/// What a queued op applies to. A thread missing from `map` failed to read;
/// only a successful empty read means the thread is gone.
#[derive(Debug, PartialEq, Eq)]
enum OpTarget<'a> {
    Retry,
    Orphan,
    Apply(&'a Vec<String>),
}

fn op_target<'a>(
    map: &'a std::collections::HashMap<String, Vec<String>>,
    thread_id: &str,
) -> OpTarget<'a> {
    match map.get(thread_id) {
        None => OpTarget::Retry,
        Some(ids) if ids.is_empty() => OpTarget::Orphan,
        Some(ids) => OpTarget::Apply(ids),
    }
}

/// Brief-lock snapshot of client creds + account ids.
pub fn snapshot_creds_and_accounts(
    app: &crate::engine_api::StateRef,
) -> Option<(String, String, Vec<String>)> {
    // Read the Google creds from the existing helper (the settings table
    // is the source; `repos.settings` will replace it in a later phase).
    let state = app.app_state();
    let read = crate::db_gate::with_writer_gated(state, |conn| {
        Ok(crate::engine_api::creds::read_creds_from_conn(conn))
    });
    let (client_id, client_secret) = match read {
        Ok(creds) => creds?,
        Err(e) => {
            if !crate::db_gate::is_locked_error(&e) {
                crate::write_perf_diag(&format!("SYNC creds_snapshot_failed reason={e}"));
            }
            return None;
        }
    };
    // Account ids come from the read repo.
    let repos = crate::runtime::repos::build_repos(app.clone());
    let ids = repos
        .read
        .list_accounts()
        .map(|v| v.into_iter().map(|a| a.id).collect())
        .unwrap_or_default();
    Some((client_id, client_secret, ids))
}
