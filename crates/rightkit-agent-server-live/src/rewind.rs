//! Engine-side rewind commands and atomic transcript changes.
use crate::live_session::LiveSession;
use rightkit_agent_engine_protocol::TranscriptMessage;
use rightkit_agent_server_contract::rewind::{RewindMode, RewindPoint};
use rightkit_agent_server_log::lock_recover;
use rightkit_agent_server_session::reminders::strip_system_reminders;
use std::sync::Arc;
/// A rewind (or redo) command for the engine task (which owns the engine transcript).
pub struct RewindRequest {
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
pub struct RemovedTails {
    pub engine: Vec<TranscriptMessage>,
    pub live: Vec<TranscriptMessage>,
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
    /// Queue an exact rewind and return both tails to the caller for redo.
    pub fn to_point(
        point: RewindPoint,
        live: Arc<LiveSession>,
        removed: tokio::sync::oneshot::Sender<RemovedTails>,
        resp: tokio::sync::oneshot::Sender<Option<String>>,
    ) -> Self {
        Self {
            change: Change::ToPoint(RewindTarget {
                point,
                live,
                removed,
            }),
            resp,
        }
    }

    /// Restore a previously removed pair of transcript tails.
    pub fn redo(
        live: Arc<LiveSession>,
        stash: RedoStash,
        resp: tokio::sync::oneshot::Sender<Option<String>>,
    ) -> Self {
        Self {
            change: Change::Redo { live, stash },
            resp,
        }
    }

    /// Legacy `POST /sessions/{id}/rewind`: drop the last user message.
    pub fn last_user(resp: tokio::sync::oneshot::Sender<Option<String>>) -> Self {
        Self {
            change: Change::LastUser,
            resp,
        }
    }

    /// Run on the engine task: truncate (or restore) the engine transcript and answer.
    pub fn apply(self, engine: &mut rightkit_agent_engine_core::SessionEngine) {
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
pub struct RedoStash {
    /// Engine-side messages the rewind removed (the chosen prompt onward).
    pub engine_tail: Vec<TranscriptMessage>,
    /// The same removal from the shared live transcript.
    pub live_tail: Vec<TranscriptMessage>,
    /// Length of the live transcript right after the undo: a redo is only
    /// valid while it is unchanged, i.e. while no new turn has run.
    pub live_len_after: usize,
    pub text: String,
}

impl RedoStash {
    /// Put the removed messages back in `history` and the engine, or change neither: only a
    /// history as the undo left it takes them.
    pub fn restore(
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

/// What the user typed: provider-only `<system-reminder>` blocks removed.
fn clean(content: &str) -> String {
    strip_system_reminders(content).trim().to_string()
}

/// The id, text and time of a message the rewind picker offers.
pub fn rewindable(message: &TranscriptMessage) -> Option<(&str, String, &str)> {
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
pub fn history_revision(messages: &[TranscriptMessage]) -> String {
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
pub fn select_point(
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
