//! Rewind to an earlier user message (Claude-Code style `Esc Esc`).
//!
//! Three restorations, chosen by the caller:
//!
//! - **conversation**: the active context is truncated to just before the
//!   chosen prompt (the engine transcript and the shared live transcript);
//!   the prompt text is handed back so the client can put it in the composer.
//!   The durable event journal is append-only and is never edited: a
//!   `humanSteeringInjected` event with `injectedBy = "rewind"` is appended as
//!   the rewind marker.
//! - **files**: every file the rewound turns changed is restored from the
//!   `crates/history` snapshots the engine's write path wrote (sessions rules
//!   40 and 41) to its content before the first rewound turn. A file another
//!   process changed since is left alone and reported as a conflict.
//! - **both**.

pub use rightkit_agent_server_session::reminders::strip_system_reminders;
pub use rightkit_agent_server_session::rewind::RewindRequest;
use rightkit_agent_server_session::rewind::{
    history_revision, rewindable, select_point, RedoStash, RemovedTails,
};
use std::collections::HashMap;

use rightkit_agent_engine_protocol::{ProtocolEvent, TranscriptMessage};
use rightkit_agent_server_state::session_control::SessionControl;

use crate::api::{lock_recover, now_iso, touch_session};

fn redo_stashes() -> &'static std::sync::Mutex<HashMap<String, RedoStash>> {
    static STASHES: std::sync::OnceLock<std::sync::Mutex<HashMap<String, RedoStash>>> =
        std::sync::OnceLock::new();
    STASHES.get_or_init(Default::default)
}

pub use rightkit_agent_server_contract::rewind::{RewindMode, RewindPoint, RewindReport};

/// The folder `HistoryStore::kept_dir` names for this session.
pub(crate) fn kept_dir(workspace_root: &str, session_id: &str) -> std::path::PathBuf {
    rightkit_agent_engine_history::HistoryStore::new(
        std::path::Path::new(workspace_root),
        rightkit_agent_config::state_dir_name(),
        session_id,
    )
    .kept_dir()
}

/// A forked or otherwise dormant session is saved but not live; bring it back before rewinding it
/// (the same resume a new message triggers), so `/rewind` works on a session the TUI just forked.
async fn ensure_live(state: &SessionControl, session_id: &str) {
    if state.get_session(session_id).is_none() {
        let _ = state.resume_session(session_id).await;
    }
}

/// Why a restore of files was refused before it touched one: another session may be writing in
/// the folder (EFX-2, CJ-40).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseRefusal {
    /// The sessions holding a lease on an overlapping folder.
    Held(Vec<String>),
    /// The leases could not be read, so none can be ruled out.
    CheckFailed(String),
}

impl LeaseRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Held(_) => "workspace_lease_held",
            Self::CheckFailed(_) => "lease_check_failed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Held(holders) => format!(
                "Refused ({}): session {} holds a lease on this folder. No file was changed; retry after it is released.",
                self.code(),
                holders.join(", ")
            ),
            Self::CheckFailed(error) => format!(
                "Refused ({}): leases could not be checked ({error}). No file was changed.",
                self.code()
            ),
        }
    }

    pub fn body(&self) -> serde_json::Value {
        let holders: &[String] = match self {
            Self::Held(holders) => holders,
            Self::CheckFailed(_) => &[],
        };
        serde_json::json!({
            "code": self.code(),
            "error": self.code(),
            "message": self.message(),
            "holderSessionId": holders.first(),
            "holderSessionIds": holders,
        })
    }
}

/// True when one folder is the other or lies inside it, on a path-component boundary.
fn folders_overlap(a: &std::path::Path, b: &std::path::Path) -> bool {
    let normalized = |path: &std::path::Path| {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if cfg!(any(windows, target_os = "macos")) {
            std::path::PathBuf::from(path.to_string_lossy().to_lowercase())
        } else {
            path
        }
    };
    let (a, b) = (normalized(a), normalized(b));
    a.starts_with(&b) || b.starts_with(&a)
}

/// The sessions other than `session_id` among `live` (id, workspace root, turn running) whose
/// running turn is in a folder that overlaps `workspace`.
fn busy_in_folder<'a>(
    session_id: &str,
    workspace: &str,
    live: impl Iterator<Item = (&'a str, &'a str, bool)>,
) -> Vec<String> {
    live.filter(|(id, root, active)| {
        *active
            && *id != session_id
            && folders_overlap(std::path::Path::new(workspace), std::path::Path::new(root))
    })
    .map(|(id, _, _)| id.to_string())
    .collect()
}

/// Whether another session holds a lease on a folder overlapping the one `session_id` works in.
/// A session holds one while its turn runs there, or while an unexpired, unrevoked capability
/// lease of it names such a folder. `None` when nothing does.
pub(crate) async fn lease_refusal(
    state: &SessionControl,
    session_id: &str,
) -> Option<LeaseRefusal> {
    ensure_live(state, session_id).await;
    let workspace = state.get_session(session_id)?.workspace_root.clone();
    let mut holders = {
        let sessions = lock_recover(state.sessions(), "sessions");
        busy_in_folder(
            session_id,
            &workspace,
            sessions.iter().map(|(id, live)| {
                (
                    id.as_str(),
                    live.workspace_root.as_str(),
                    live.live_turn_handle.is_active(),
                )
            }),
        )
    };
    if let Some(storage) = state.storage() {
        let canonical = std::fs::canonicalize(&workspace)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| workspace.clone());
        match storage.lock().await.list_workspace_leases_overlapping(
            &canonical,
            session_id,
            &crate::api_drivers::unix_key(0),
        ) {
            Ok(leases) => holders.extend(leases.into_iter().map(|lease| lease.session_id)),
            Err(error) => return Some(LeaseRefusal::CheckFailed(error.to_string())),
        }
    }
    holders.sort();
    holders.dedup();
    (!holders.is_empty()).then_some(LeaseRefusal::Held(holders))
}

/// Prior user prompts of `session_id`, oldest first.
pub async fn rewind_points(
    state: &SessionControl,
    session_id: &str,
) -> Result<Vec<RewindPoint>, String> {
    ensure_live(state, session_id).await;
    let live = state
        .get_session(session_id)
        .ok_or_else(|| format!("session '{session_id}' not found"))?;
    let transcript = lock_recover(&live.transcript, "session.transcript");
    let revision = history_revision(&transcript);
    let mut rows: Vec<(&str, String, &str)> = transcript.iter().filter_map(rewindable).collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut points = Vec::with_capacity(rows.len());
    while let Some((id, text, created_at)) = rows.pop() {
        let nth = seen.entry(text.clone()).or_default();
        points.push(RewindPoint {
            text,
            nth_from_end: *nth,
            created_at: created_at.to_string(),
            message_id: Some(id.to_string()),
            history_revision: Some(revision.clone()),
        });
        *nth += 1;
    }
    points.reverse();
    Ok(points)
}

/// Restore the session to just before `point` (see the module docs). It runs on a task of its
/// own, so a client that goes away cannot leave the cut without its marker and redo stash.
pub async fn rewind_to_message(
    state: &SessionControl,
    session_id: &str,
    point: &RewindPoint,
    mode: RewindMode,
) -> Result<RewindReport, String> {
    let (state, session_id, point) = (state.clone(), session_id.to_string(), point.clone());
    tokio::spawn(async move { rewind_now(&state, &session_id, &point, mode).await })
        .await
        .map_err(|error| format!("rewind task failed: {error}"))?
}

async fn rewind_now(
    state: &SessionControl,
    session_id: &str,
    point: &RewindPoint,
    mode: RewindMode,
) -> Result<RewindReport, String> {
    ensure_live(state, session_id).await;
    let live = state
        .get_session(session_id)
        .ok_or_else(|| format!("session '{session_id}' not found"))?;
    if live.live_turn_handle.is_active() {
        return Err("A turn is running; stop it before rewinding.".to_string());
    }
    if mode != RewindMode::Conversation {
        if let Some(refusal) = lease_refusal(state, session_id).await {
            return Err(refusal.message());
        }
    }
    // The named prompt, as the history holds it now.
    let point = select_point(
        &lock_recover(&live.transcript, "session.transcript"),
        point,
        mode,
    )?;
    touch_session(&live);
    let mut report = RewindReport {
        text: point.text.clone(),
        ..RewindReport::default()
    };

    let mut engine_tail: Vec<TranscriptMessage> = Vec::new();
    let mut live_tail: Vec<TranscriptMessage> = Vec::new();
    // Conversation first: if the prompt is no longer in context nothing else
    // has been touched yet.
    if matches!(mode, RewindMode::Conversation | RewindMode::Both) {
        let (resp_tx, resp_rx) = tokio::sync::oneshot::channel::<Option<String>>();
        let (removed_tx, removed_rx) = tokio::sync::oneshot::channel::<RemovedTails>();
        live.rewind_tx
            .send(RewindRequest::to_point(
                point.clone(),
                live.clone(),
                removed_tx,
                resp_tx,
            ))
            .await
            .map_err(|_| "The session engine is not accepting rewinds.".to_string())?;
        let (Some(_), Ok(removed)) = (resp_rx.await.unwrap_or(None), removed_rx.await) else {
            return Err(
                "That message is no longer in the active context (compacted or already rewound), \
                 or a new prompt arrived. Nothing was changed."
                    .to_string(),
            );
        };
        engine_tail = removed.engine;
        live_tail = removed.live;
        report.conversation_rewound = true;
        // Append-only journal: record the rewind, never delete history.
        let preview: String = point.text.chars().take(80).collect();
        let marker = serde_json::json!({
            "rewind": {
                "mode": mode.as_str(),
                "messageCreatedAt": point.created_at,
                "nthFromEnd": point.nth_from_end,
            }
        });
        live.conduit
            .emit(|seq| ProtocolEvent::HumanSteeringInjected {
                session_id: session_id.to_string(),
                seq,
                created_at: now_iso(),
                injected_by: "rewind".to_string(),
                content_preview: format!("rewind to: {preview}"),
                text: Some(marker.to_string()),
            });
    }

    if matches!(mode, RewindMode::Files | RewindMode::Both) {
        // Sessions rule 40: restore from the history snapshots the engine's
        // write path wrote, every file the rewound turns changed back to its
        // content before the first rewound turn. What could not be restored is
        // reported by name, never skipped in silence.
        let Some(cutoff_ns) = rightkit_agent_engine_history::rfc3339_utc_to_ns(&point.created_at)
        else {
            return Err(format!(
                "The rewind point has no usable timestamp ({:?}); no file was touched.",
                point.created_at
            ));
        };
        rightkit_agent_coding_tools::shell::settle_background_file_tracking(session_id).await;
        let changed_since =
            rightkit_agent_coding_tools::shell::background_changes_since_turn(session_id).await;
        let workspace_root = live.workspace_root.clone();
        let session = session_id.to_string();
        let restored = tokio::task::spawn_blocking(move || {
            rightkit_agent_engine_history::HistoryStore::new(
                std::path::Path::new(&workspace_root),
                rightkit_agent_config::state_dir_name(),
                &session,
            )
            .restore_since(std::path::Path::new(&workspace_root), cutoff_ns)
        })
        .await
        .map_err(|error| format!("file restore task failed: {error}"))?;
        rightkit_agent_coding_tools::shell::rebase_background_file_tracking(session_id).await;
        report.files_restored = restored.restored;
        report.file_conflicts = restored.failed;
        report.kept_dir = (!report.files_restored.is_empty()).then(|| {
            kept_dir(&live.workspace_root, session_id)
                .display()
                .to_string()
        });
        for path in changed_since {
            let path = path.to_string_lossy().into_owned();
            let named = report.files_restored.contains(&path)
                || report.file_conflicts.iter().any(|(name, _)| *name == path);
            if !named {
                report.file_conflicts.push((
                    path,
                    "changed after the last turn, by you or by a command running in the background; left as it is"
                        .to_string(),
                ));
            }
        }
        let mut running: Vec<(String, String)> =
            lock_recover(&live.background_shells, "session.background_shells")
                .iter()
                .filter(|(_, shell)| {
                    shell.status()
                        == rightkit_agent_coding_tools::background_shell::BgStatus::Running
                })
                .map(|(id, shell)| (id.clone(), shell.command.clone()))
                .collect();
        running.sort();
        report.background_shells_running = running;
    } else {
        // A conversation-only rewind must not leave an older file stash that a
        // redo would apply to the wrong state.
        let workspace_root = live.workspace_root.clone();
        let session = session_id.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            rightkit_agent_engine_history::HistoryStore::new(
                std::path::Path::new(&workspace_root),
                rightkit_agent_config::state_dir_name(),
                &session,
            )
            .discard_redo()
        })
        .await;
    }
    // Keep what this undo removed so `redo` can put it back (one per session).
    let live_len_after = lock_recover(&live.transcript, "session.transcript").len();
    lock_recover(redo_stashes(), "redo stashes").insert(
        session_id.to_string(),
        RedoStash {
            engine_tail,
            live_tail,
            live_len_after,
            text: point.text.clone(),
        },
    );
    Ok(report)
}

/// Why a redo was refused. Both map to HTTP 409 with a stable `error` code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedoRefusal {
    /// No undo is waiting to be redone.
    NothingToRedo,
    /// A new turn has run since the undo, so it can no longer be redone.
    TurnSinceUndo,
    /// A turn is running right now.
    TurnRunning,
    /// Another session holds a lease on an overlapping folder.
    Lease(LeaseRefusal),
    /// The session or its engine is gone.
    Unavailable(String),
}

impl RedoRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NothingToRedo => "nothing_to_redo",
            Self::TurnSinceUndo => "turn_since_undo",
            Self::TurnRunning => "turn_running",
            Self::Lease(refusal) => refusal.code(),
            Self::Unavailable(_) => "redo_unavailable",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Lease(refusal) => refusal.message(),
            Self::NothingToRedo => "There is no undo to redo.".to_string(),
            Self::TurnSinceUndo => {
                "A new turn has run since the undo, so it can no longer be redone.".to_string()
            }
            Self::TurnRunning => "A turn is running; stop it before redoing.".to_string(),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

/// Re-apply the most recent undo: the removed messages go back into the engine
/// and the shared transcript, and the files return to the state the undo
/// replaced (see `HistoryStore::redo_since`). Refused once a new turn has run.
/// Runs on a task of its own, as [`rewind_to_message`] does.
pub async fn redo_last_undo(
    state: &SessionControl,
    session_id: &str,
) -> Result<RewindReport, RedoRefusal> {
    let (state, session_id) = (state.clone(), session_id.to_string());
    tokio::spawn(async move { redo_now(&state, &session_id).await })
        .await
        .map_err(|error| RedoRefusal::Unavailable(format!("redo task failed: {error}")))?
}

async fn redo_now(state: &SessionControl, session_id: &str) -> Result<RewindReport, RedoRefusal> {
    ensure_live(state, session_id).await;
    let live = state
        .get_session(session_id)
        .ok_or_else(|| RedoRefusal::Unavailable(format!("session '{session_id}' not found")))?;
    if live.live_turn_handle.is_active() {
        return Err(RedoRefusal::TurnRunning);
    }
    // A redo writes files too.
    if let Some(refusal) = lease_refusal(state, session_id).await {
        return Err(RedoRefusal::Lease(refusal));
    }
    let stash = {
        let mut stashes = lock_recover(redo_stashes(), "redo stashes");
        let Some(stash) = stashes.remove(session_id) else {
            return Err(RedoRefusal::NothingToRedo);
        };
        stash
    };
    let text = stash.text.clone();
    let conversation = !stash.engine_tail.is_empty();
    let restored = if conversation {
        let (resp_tx, resp_rx) = tokio::sync::oneshot::channel::<Option<String>>();
        let request = RewindRequest::redo(live.clone(), stash, resp_tx);
        live.rewind_tx.send(request).await.map_err(|_| {
            RedoRefusal::Unavailable("The session engine is not accepting redo.".into())
        })?;
        resp_rx
            .await
            .map_err(|_| RedoRefusal::Unavailable("The session engine did not answer.".into()))?
    } else {
        // An undo of files alone needs no engine, but a turn since then voids it as well.
        stash.restore(
            &mut lock_recover(&live.transcript, "session.transcript"),
            |_| (),
        )
    };
    if restored.is_none() {
        // The stash is spent: a later turn made the undone state unreachable.
        let workspace_root = live.workspace_root.clone();
        let session = session_id.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            rightkit_agent_engine_history::HistoryStore::new(
                std::path::Path::new(&workspace_root),
                rightkit_agent_config::state_dir_name(),
                &session,
            )
            .discard_redo()
        })
        .await;
        return Err(RedoRefusal::TurnSinceUndo);
    }
    touch_session(&live);
    let mut report = RewindReport {
        text: text.clone(),
        conversation_rewound: conversation,
        ..RewindReport::default()
    };
    let workspace_root = live.workspace_root.clone();
    let session = session_id.to_string();
    let redone = tokio::task::spawn_blocking(move || {
        rightkit_agent_engine_history::HistoryStore::new(
            std::path::Path::new(&workspace_root),
            rightkit_agent_config::state_dir_name(),
            &session,
        )
        .redo_since()
    })
    .await
    .map_err(|error| RedoRefusal::Unavailable(format!("file redo task failed: {error}")))?;
    rightkit_agent_coding_tools::shell::rebase_background_file_tracking(session_id).await;
    report.files_restored = redone.restored;
    report.file_conflicts = redone.failed;
    let kept = kept_dir(&live.workspace_root, session_id);
    report.kept_dir = kept.is_dir().then(|| kept.display().to_string());
    let preview: String = text.chars().take(80).collect();
    live.conduit
        .emit(|seq| ProtocolEvent::HumanSteeringInjected {
            session_id: session_id.to_string(),
            seq,
            created_at: now_iso(),
            injected_by: "redo".to_string(),
            content_preview: format!("redo: {preview}"),
            text: Some(
                serde_json::json!({"redo": {"filesRestored": report.files_restored.len()}})
                    .to_string(),
            ),
        });
    Ok(report)
}

#[cfg(test)]
mod missing_session_tests {
    use super::*;
    use crate::scratch_state::scratch_daemon;

    #[tokio::test]
    async fn rewind_redo_and_points_of_a_missing_session_are_refused() {
        let state = scratch_daemon().session_control();
        let id = "rewind-absent";
        let missing = format!("session '{id}' not found");
        assert_eq!(rewind_points(&state, id).await.err(), Some(missing.clone()));
        let point = RewindPoint {
            text: "prompt".to_string(),
            nth_from_end: 0,
            created_at: now_iso(),
            message_id: None,
            history_revision: None,
        };
        assert_eq!(
            rewind_to_message(&state, id, &point, RewindMode::Conversation)
                .await
                .err(),
            Some(missing.clone())
        );
        assert_eq!(
            redo_last_undo(&state, id).await.err(),
            Some(RedoRefusal::Unavailable(missing))
        );
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    #[test]
    fn a_running_turn_in_an_overlapping_folder_holds_a_lease() {
        let live = [
            ("owner", "/w/repo", true),
            ("same", "/w/repo", true),
            ("inside", "/w/repo/sub", true),
            ("outside", "/w/repo-two", true),
            ("idle", "/w/repo", false),
        ];
        assert_eq!(
            busy_in_folder("owner", "/w/repo", live.into_iter()),
            ["same", "inside"]
        );
        let refusal = LeaseRefusal::Held(vec!["same".to_string()]);
        assert_eq!(refusal.body()["code"], "workspace_lease_held");
        assert_eq!(refusal.body()["holderSessionId"], "same");
    }
}
