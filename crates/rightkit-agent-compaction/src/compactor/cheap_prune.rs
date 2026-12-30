// Mechanisms 3 + 5 (book §P2-3, 3-3 and 3-5): cheap-first escalation and
// tag-based retention.
//
// submodule -- shares its module scope, no
// mod/use headers of its own. `repos/cli/swe-agent/.../history_processors.py`
// (the book's cited prior art for mechanism 5) does not exist in this
// workspace, so this is implemented from the book's prose description, not
// read from source.

/// Non-model pruning strategy tried before summarization. Implementors
/// operate on a transcript snapshot and return the pruned messages; they
/// MUST NOT call a model -- that is what makes this "cheap".
use super::*;

pub trait CheapPruner: Send + Sync {
    fn prune(&self, messages: &[TranscriptMessage]) -> Vec<TranscriptMessage>;
}

/// Estimate transcript size through the SAME meter mechanism 3 requires be
/// used both before and after pruning, so the escalation decision is an
/// apples-to-apples remeasurement rather than two different estimators.
/// Reuses TokenBudgetSummarizer's deterministic chars/4 estimator over each
/// message's formatted line (mechanism 4's existing meter).
pub fn estimate_transcript_tokens(messages: &[TranscriptMessage]) -> u32 {
    messages
        .iter()
        .map(|message| {
            // The provider is sent a call's arguments whole: a session that writes files is mostly
            // arguments, and would look small without them.
            let unseen: usize = match message {
                TranscriptMessage::Assistant { tool_calls, .. } => tool_calls
                    .iter()
                    .map(|call| {
                        let shown =
                            truncate_utf8(&call.arguments_json, MAX_CALL_ARGUMENT_BYTES).len();
                        call.arguments_json[shown..].chars().count()
                    })
                    .sum(),
                _ => 0,
            };
            TokenBudgetSummarizer::estimate_tokens(&format_message_for_summarizer(message))
                .saturating_add((unseen as f64 / CHARS_PER_TOKEN).ceil() as u32)
        })
        .fold(0u32, |acc, tokens| acc.saturating_add(tokens))
}

/// Estimated size of `messages` as the summarizer is shown them, with long arguments cut.
pub(crate) fn estimate_summarizer_tokens(messages: &[TranscriptMessage]) -> u32 {
    messages
        .iter()
        .map(|m| TokenBudgetSummarizer::estimate_tokens(&format_message_for_summarizer(m)))
        .fold(0u32, |acc, tokens| acc.saturating_add(tokens))
}

/// Outcome of a cheap-first escalation decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscalationOutcome {
    /// Pruning alone relieved pressure below the trigger; no model call was
    /// made.
    PrunedNoEscalation {
        tokens_before: u32,
        tokens_after: u32,
    },
    /// Pruning did not relieve pressure; the caller must summarize.
    EscalateToSummarizer { tokens_after: u32 },
}

impl Compactor {
    /// Mechanism 3 (cheap-first escalation). Runs pruner first, remeasures
    /// through estimate_transcript_tokens (the same meter used before
    /// pruning), and only signals escalation to a summarization call if
    /// pruning did not bring the transcript back under trigger_tokens.
    pub fn cheap_first_escalate(
        &self,
        messages: &[TranscriptMessage],
        pruner: &dyn CheapPruner,
        trigger_tokens: u32,
    ) -> (Vec<TranscriptMessage>, EscalationOutcome) {
        let tokens_before = estimate_transcript_tokens(messages);
        let pruned = pruner.prune(messages);
        let tokens_after = estimate_transcript_tokens(&pruned);
        let outcome = if tokens_after <= trigger_tokens {
            EscalationOutcome::PrunedNoEscalation {
                tokens_before,
                tokens_after,
            }
        } else {
            EscalationOutcome::EscalateToSummarizer { tokens_after }
        };
        (pruned, outcome)
    }
}

/// Mechanism 5 (tag-based retention). TranscriptMessage carries no first-
/// class tag field (that would be a rightkit_agent_engine_protocol change, outside
/// this lane's owned files), so retention here is keyed by message id: any
/// id present in always_keep_ids is protected from cheap pruning / elision
/// regardless of age, mirroring swe-agent's always_keep_output_for_tags.
/// Callers populate always_keep_ids from whatever tags they assign
/// (task-spec turn, the latest user-intent turn, open-obligation markers).
///
/// A message already marked pinned is always-keep independent of this set
/// -- this function is strictly additive to the existing pinned invariant.
pub fn is_always_keep(
    message: &TranscriptMessage,
    always_keep_ids: &std::collections::HashSet<String>,
) -> bool {
    if is_pinned(message) {
        return true;
    }
    let id = message_identity(message).0;
    always_keep_ids.contains(id)
}

/// Reference CheapPruner for mechanism 5: drops non-protected Tool
/// messages (the "ls/grep chatter" category) while never eliding anything
/// whose id is in always_keep_ids or that is already pinned -- the task
/// spec, user intent, and open obligations this lane must never compact away.
pub struct TagAwarePruner {
    pub always_keep_ids: std::collections::HashSet<String>,
}

impl CheapPruner for TagAwarePruner {
    fn prune(&self, messages: &[TranscriptMessage]) -> Vec<TranscriptMessage> {
        messages
            .iter()
            .filter(|message| {
                is_always_keep(message, &self.always_keep_ids)
                    || !matches!(message, TranscriptMessage::Tool { .. })
            })
            .cloned()
            .collect()
    }
}
