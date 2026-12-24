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

use std::collections::HashMap;
use std::sync::Arc;

use rightkit_agent_engine_protocol::{ProtocolEvent, TranscriptMessage};

use crate::api::{lock_recover, now_iso, touch_session, DaemonState, LiveSession};

/// A rewind (or redo) command for the engine task (which owns the engine transcript).
pub(crate) struct RewindRequest {
    change: Change,
    /// Gets `None` when nothing was changed.
    resp: tokio::sync::oneshot::Sender<Option<String>>,
}

enum Change {
    /// Drop the last user message.
    LastUser,
    ToPoint(RewindTarget),
    /// Put back what an undo removed, if both histories are as it left them.
    Redo {
        live: Arc<LiveSession>,
        stash: RedoStash,
    },
}

/// Rewind to a point: the prompt as [`select_point`] gave it, and what the cut needs to
/// check it again on the engine task.
struct RewindTarget {
    point: RewindPoint,
    live: Arc<LiveSession>,
    /// Where the removed messages go, kept for redo.
    removed: tokio::sync::oneshot::Sender<RemovedTails>,
}

/// The chosen prompt onward, as removed from each transcript.
struct RemovedTails {
    engine: Vec<TranscriptMessage>,
    live: Vec<TranscriptMessage>,
}

/// Cut `history` and the engine transcript before `point`, or change neither. The engine
/// names its messages itself, so it finds the prompt by text and count: `cut_engine` gets both,
/// counted in `history` as it stands now. A history that changed since the point was selected
/// is refused.
fn cut_both(
    history: &mut Vec<TranscriptMessage>,
    point: &RewindPoint,
    cut_engine: impl FnOnce(&RewindPoint) -> Option<Vec<TranscriptMessage>>,
) -> Option<RemovedTails> {
    let point = select_point(history, point, RewindMode::Conversation).ok()?;
    let position = history
        .iter()
        .position(|message| Some(message.id()) == point.message_id.as_deref())?;
    let engine = cut_engine(&point)?;
    Some(RemovedTails {
        engine,
        live: history.split_off(position),
    })
}

impl RewindRequest {
    /// Legacy `POST /sessions/{id}/rewind`: drop the last user message.
    pub(crate) fn last_user(resp: tokio::sync::oneshot::Sender<Option<String>>) -> Self {
        Self {
            change: Change::LastUser,
            resp,
        }
    }

    /// Run on the engine task: truncate (or restore) the engine transcript and answer.
    pub(crate) fn apply(self, engine: &mut rightkit_agent_engine_core::SessionEngine) {
        let changed = match self.change {
            Change::LastUser => engine.trim_before_last_user(),
            // A prompt the engine has not begun is in the history and not yet in its
            // transcript, so the count would name an older one, or a redo would land after it.
            Change::ToPoint(RewindTarget { live, .. }) | Change::Redo { live, .. }
                if live.prompt_waiting() =>
            {
                None
            }
            Change::ToPoint(target) => {
                let tails = cut_both(
                    &mut lock_recover(&target.live.transcript, "session.transcript"),
                    &target.point,
                    |point| {
                        engine.take_tail_before_user_matching(
                            |content| clean(content) == point.text,
                            point.nth_from_end,
                        )
                    },
                );
                tails.map(|tails| {
                    let _ = target.removed.send(tails);
                    target.point.text
                })
            }
            Change::Redo { live, stash } => stash.restore(
                &mut lock_recover(&live.transcript, "session.transcript"),
                |messages| engine.restore_messages(messages),
            ),
        };
        let _ = self.resp.send(changed);
    }
}

/// What the most recent undo removed, so `POST /sessions/{id}/redo` can put it
/// back. One per session; a new rewind replaces it; a new turn voids it.
struct RedoStash {
    /// Engine-side messages the rewind removed (the chosen prompt onward).
    engine_tail: Vec<TranscriptMessage>,
    /// The same removal from the shared live transcript.
    live_tail: Vec<TranscriptMessage>,
    /// Length of the live transcript right after the undo: a redo is only
    /// valid while it is unchanged, i.e. while no new turn has run.
    live_len_after: usize,
    text: String,
}

impl RedoStash {
    /// Put the removed messages back in `history` and the engine, or change neither: only a
    /// history as the undo left it takes them.
    fn restore(
        self,
        history: &mut Vec<TranscriptMessage>,
        restore_engine: impl FnOnce(Vec<TranscriptMessage>),
    ) -> Option<String> {
        if history.len() != self.live_len_after {
            return None;
        }
        restore_engine(self.engine_tail);
        history.extend(self.live_tail);
        Some(self.text)
    }
}

fn redo_stashes() -> &'static std::sync::Mutex<HashMap<String, RedoStash>> {
    static STASHES: std::sync::OnceLock<std::sync::Mutex<HashMap<String, RedoStash>>> =
        std::sync::OnceLock::new();
    STASHES.get_or_init(Default::default)
}

const SYSTEM_REMINDER_OPEN: &str = "<system-reminder>";
const SYSTEM_REMINDER_CLOSE: &str = "</system-reminder>";

/// The single wrapper for host-injected reminders. Every injection site builds
/// its block here, so `strip_system_reminders` always matches the exact bytes
/// that were appended to the user turn.
pub(crate) fn wrap_system_reminder(body: &str) -> String {
    format!("{SYSTEM_REMINDER_OPEN}\n{body}\n{SYSTEM_REMINDER_CLOSE}")
}

/// Remove host-injected `<system-reminder>…</system-reminder>` blocks, leaving
/// the user's own text. An unclosed block drops the remainder.
pub(crate) fn strip_system_reminders(content: &str) -> String {
    let mut remaining = content;
    let mut out = String::new();
    while let Some(start) = remaining.find(SYSTEM_REMINDER_OPEN) {
        out.push_str(&remaining[..start]);
        let after = &remaining[start + SYSTEM_REMINDER_OPEN.len()..];
        match after.find(SYSTEM_REMINDER_CLOSE) {
            Some(end) => remaining = &after[end + SYSTEM_REMINDER_CLOSE.len()..],
            None => return out,
        }
    }
    out.push_str(remaining);
    out
}

/// What the user typed: provider-only `<system-reminder>` blocks removed.
fn clean(content: &str) -> String {
    strip_system_reminders(content).trim().to_string()
}

/// One prior user prompt of a session, as offered by the rewind picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPoint {
    pub text: String,
    /// Which occurrence of this exact text, counting from the newest (0 = the
    /// latest), so repeated identical prompts stay addressable.
    pub nth_from_end: usize,
    pub created_at: String,
    /// The prompt's message id. A client sends back what the points list gave;
    /// without it, `text` and `created_at` must match exactly one prompt.
    pub message_id: Option<String>,
    /// The prompt list this point was read from (see [`history_revision`]). When
    /// sent, a list that has changed since refuses the rewind.
    pub history_revision: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindMode {
    Conversation,
    Files,
    Both,
}

impl RewindMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Files => "files",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RewindReport {
    /// The chosen prompt, for the composer.
    pub text: String,
    pub conversation_rewound: bool,
    /// Workspace paths restored (create undone, edit reverted, delete recreated).
    pub files_restored: Vec<String>,
    /// `(path, reason)` for files left untouched because they changed since
    /// the agent wrote them (or could not be restored).
    pub file_conflicts: Vec<(String, String)>,
    /// `(shell id, command)` of background commands still running at a file rewind: they are left
    /// alone and what they change is not covered by it.
    pub background_shells_running: Vec<(String, String)>,
    /// The folder that keeps what a file rewind replaced or removed, once it can no longer be
    /// redone.
    pub kept_dir: Option<String>,
}

/// The folder `HistoryStore::kept_dir` names for this session.
fn kept_dir(workspace_root: &str, session_id: &str) -> std::path::PathBuf {
    rightkit_agent_engine_history::HistoryStore::new(
        std::path::Path::new(workspace_root),
        rightkit_agent_config::state_dir_name(),
        session_id,
    )
    .kept_dir()
}

/// The id, text and time of a message the rewind picker offers.
fn rewindable(message: &TranscriptMessage) -> Option<(&str, String, &str)> {
    let TranscriptMessage::User {
        id,
        content,
        created_at,
        pinned: false,
        ..
    } = message
    else {
        return None;
    };
    let text = clean(content);
    (!text.is_empty()).then_some((id.as_str(), text, created_at.as_str()))
}

/// Changes whenever a turn is added to or removed from the history, also one the picker does not
/// offer (a relayed message): a rewind would remove it too.
fn history_revision(messages: &[TranscriptMessage]) -> String {
    let mut rows = String::new();
    for message in messages {
        if let TranscriptMessage::User { id, created_at, .. } = message {
            rows.push_str(&format!("{id}\0{created_at}\n"));
        }
    }
    rightkit_fs::digest::sha256_bytes(rows.as_bytes())
}

/// The one prompt `point` names in `messages`, with its id, `created_at`, count of later
/// identical prompts and history revision taken from `messages`, not from the client. A
/// files-only point whose prompt is no longer held stands as sent, since only its
/// time is used.
fn select_point(
    messages: &[TranscriptMessage],
    point: &RewindPoint,
    mode: RewindMode,
) -> Result<RewindPoint, String> {
    let is_named = |message: &TranscriptMessage| {
        rewindable(message).is_some_and(|(id, text, created_at)| match &point.message_id {
            Some(wanted) => wanted == id,
            None => point.text == text && point.created_at == created_at,
        })
    };
    if mode == RewindMode::Files && !messages.iter().any(is_named) {
        return Ok(point.clone());
    }
    let revision = history_revision(messages);
    if let Some(expected) = &point.history_revision {
        if *expected != revision {
            return Err(
                "The history changed since this list was read. Nothing was changed.".to_string(),
            );
        }
    }
    let mut named = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| is_named(message));
    let refused = || "The history does not hold exactly one such prompt. Nothing was changed.";
    let (Some((position, message)), None) = (named.next(), named.next()) else {
        return Err(refused().to_string());
    };
    let Some((id, text, created_at)) = rewindable(message).filter(|(_, t, _)| *t == point.text)
    else {
        return Err(refused().to_string());
    };
    let nth_from_end = messages[position + 1..]
        .iter()
        .filter(|later| {
            matches!(later, TranscriptMessage::User { content, .. } if clean(content) == text)
        })
        .count();
    Ok(RewindPoint {
        nth_from_end,
        created_at: created_at.to_string(),
        message_id: Some(id.to_string()),
        history_revision: Some(revision),
        text,
    })
}

/// A forked or otherwise dormant session is saved but not live; bring it back before rewinding it
/// (the same resume a new message triggers), so `/rewind` works on a session the TUI just forked.
async fn ensure_live(state: &DaemonState, session_id: &str) {
    if state.get_session(session_id).is_none() {
        let _ = state.resume_session(session_id).await;
    }
}

/// Why a restore of files was refused before it touched one: another session may be writing in
/// the folder (EFX-2, CJ-40).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LeaseRefusal {
    /// The sessions holding a lease on an overlapping folder.
    Held(Vec<String>),
    /// The leases could not be read, so none can be ruled out.
    CheckFailed(String),
}

impl LeaseRefusal {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Held(_) => "workspace_lease_held",
            Self::CheckFailed(_) => "lease_check_failed",
        }
    }

    pub(crate) fn message(&self) -> String {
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

    pub(crate) fn body(&self) -> serde_json::Value {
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
pub(crate) async fn lease_refusal(state: &DaemonState, session_id: &str) -> Option<LeaseRefusal> {
    ensure_live(state, session_id).await;
    let workspace = state.get_session(session_id)?.workspace_root.clone();
    let mut holders = {
        let sessions = lock_recover(&state.sessions, "sessions");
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
    if let Some(storage) = state.storage.as_ref() {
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
pub(crate) async fn rewind_points(
    state: &DaemonState,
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
pub(crate) async fn rewind_to_message(
    state: &DaemonState,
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
    state: &DaemonState,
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
        let target = RewindTarget {
            point: point.clone(),
            live: live.clone(),
            removed: removed_tx,
        };
        live.rewind_tx
            .send(RewindRequest {
                change: Change::ToPoint(target),
                resp: resp_tx,
            })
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
pub(crate) enum RedoRefusal {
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
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::NothingToRedo => "nothing_to_redo",
            Self::TurnSinceUndo => "turn_since_undo",
            Self::TurnRunning => "turn_running",
            Self::Lease(refusal) => refusal.code(),
            Self::Unavailable(_) => "redo_unavailable",
        }
    }

    pub(crate) fn message(&self) -> String {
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
pub(crate) async fn redo_last_undo(
    state: &DaemonState,
    session_id: &str,
) -> Result<RewindReport, RedoRefusal> {
    let (state, session_id) = (state.clone(), session_id.to_string());
    tokio::spawn(async move { redo_now(&state, &session_id).await })
        .await
        .map_err(|error| RedoRefusal::Unavailable(format!("redo task failed: {error}")))?
}

async fn redo_now(state: &DaemonState, session_id: &str) -> Result<RewindReport, RedoRefusal> {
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
        let request = RewindRequest {
            change: Change::Redo {
                live: live.clone(),
                stash,
            },
            resp: resp_tx,
        };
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

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn prompt(id: &str, created_at: &str) -> TranscriptMessage {
        TranscriptMessage::User {
            id: id.to_string(),
            created_at: created_at.to_string(),
            content: "again".to_string(),
            trust: None,
            pinned: false,
            attachments: Vec::new(),
        }
    }

    fn point(message_id: Option<&str>, created_at: &str) -> RewindPoint {
        RewindPoint {
            text: "again".to_string(),
            nth_from_end: 0,
            created_at: created_at.to_string(),
            message_id: message_id.map(str::to_string),
            history_revision: None,
        }
    }

    fn selected(history: &[TranscriptMessage], point: &RewindPoint) -> Option<(usize, String)> {
        select_point(history, point, RewindMode::Both)
            .ok()
            .map(|found| (found.nth_from_end, found.created_at))
    }

    #[test]
    fn a_newer_identical_prompt_does_not_move_the_chosen_one() {
        // Picked when `user-1` was the only prompt: it was the newest then.
        let history = [prompt("user-1", "t1"), prompt("user-2", "t2")];
        let first = Some((1, "t1".to_string()));
        assert_eq!(selected(&history, &point(Some("user-1"), "t1")), first);
        // A client that sends no id is matched by time, and refused on a tie.
        assert_eq!(selected(&history, &point(None, "t1")), first);
        let tied = [prompt("user-1", "t1"), prompt("user-2", "t1")];
        assert_eq!(selected(&tied, &point(None, "t1")), None);
        let mut stale = point(Some("user-1"), "t1");
        stale.history_revision = Some(history_revision(&history[..1]));
        assert_eq!(selected(&history, &stale), None);
    }

    #[test]
    fn the_restore_time_is_the_selected_message_s() {
        let history = [prompt("user-1", "t1")];
        assert_eq!(
            selected(&history, &point(Some("user-1"), "t0")),
            Some((0, "t1".to_string()))
        );
    }

    #[test]
    fn only_a_files_rewind_goes_on_when_the_prompt_is_gone() {
        let history = [prompt("user-2", "t2")];
        let gone = point(Some("user-1"), "t1");
        assert_eq!(
            select_point(&history, &gone, RewindMode::Files),
            Ok(gone.clone())
        );
        assert!(select_point(&history, &gone, RewindMode::Both).is_err());
        assert!(select_point(&history, &gone, RewindMode::Conversation).is_err());
    }

    fn ids(messages: &[TranscriptMessage]) -> Vec<&str> {
        messages.iter().map(TranscriptMessage::id).collect()
    }

    #[test]
    fn a_cut_the_history_has_moved_past_changes_neither_transcript() {
        let mut history = vec![prompt("user-1", "t1"), prompt("user-2", "t2")];
        let chosen = select_point(&history, &point(Some("user-1"), "t1"), RewindMode::Both)
            .expect("the prompt is held once");
        // Another identical prompt is accepted before the engine gets to the cut.
        history.push(prompt("user-3", "t3"));
        let refused = cut_both(&mut history, &chosen, |_| panic!("the engine was cut"));
        assert!(refused.is_none());
        assert_eq!(ids(&history), ["user-1", "user-2", "user-3"]);

        // What the engine no longer holds leaves the history as it was.
        history.truncate(2);
        assert!(cut_both(&mut history, &chosen, |_| None).is_none());
        assert_eq!(ids(&history), ["user-1", "user-2"]);

        // With the history as selected, both are cut at the chosen prompt.
        let removed = cut_both(&mut history, &chosen, |point| {
            assert_eq!(point.nth_from_end, 1);
            Some(vec![prompt("usr-1", "t")])
        })
        .expect("nothing changed");
        assert_eq!(ids(&removed.engine), ["usr-1"]);
        assert_eq!(ids(&removed.live), ["user-1", "user-2"]);
        assert!(history.is_empty());
    }

    #[test]
    fn a_relayed_message_makes_an_older_list_stale() {
        let mut history = vec![prompt("user-1", "t1")];
        let mut chosen = point(Some("user-1"), "t1");
        chosen.history_revision = Some(history_revision(&history));
        assert!(selected(&history, &chosen).is_some());
        let mut relayed = prompt("relay-1", "t2");
        if let TranscriptMessage::User { pinned, .. } = &mut relayed {
            *pinned = true;
        }
        history.push(relayed);
        assert_eq!(selected(&history, &chosen), None);
    }

    #[test]
    fn a_redo_after_another_prompt_changes_neither_transcript() {
        let stash = || RedoStash {
            engine_tail: vec![prompt("usr-2", "t")],
            live_tail: vec![prompt("user-2", "t2")],
            live_len_after: 1,
            text: "again".to_string(),
        };
        let mut history = vec![prompt("user-1", "t1"), prompt("user-3", "t3")];
        let refused = stash().restore(&mut history, |_| panic!("the engine was changed"));
        assert_eq!(refused, None);
        assert_eq!(ids(&history), ["user-1", "user-3"]);

        history.truncate(1);
        let mut engine = Vec::new();
        let restored = stash().restore(&mut history, |messages| engine = messages);
        assert_eq!(restored.as_deref(), Some("again"));
        assert_eq!(ids(&engine), ["usr-2"]);
        assert_eq!(ids(&history), ["user-1", "user-2"]);
    }
}
