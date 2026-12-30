//! The session transcript — the ordered list of messages the engine maintains.

use crate::message_meter::MessageMeter;
use rightkit_agent_engine_protocol::{
    ContentTrust, OutputRef, ToolCall, TranscriptMessage, TrustEnvelope,
};
use std::sync::OnceLock;

/// An append-only (except for compaction) record of a session's messages.
#[derive(Debug, Default, Clone)]
pub struct Transcript {
    messages: Vec<TranscriptMessage>,
    /// One cell per message, filled when its measure is first asked for and emptied when the
    /// message changes, so a request measures only what is new.
    meters: Vec<OnceLock<MessageMeter>>,
    next_id: usize,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    fn add(&mut self, message: TranscriptMessage) {
        self.messages.push(message);
        self.meters.push(OnceLock::new());
    }

    fn meter(&self, index: usize) -> MessageMeter {
        *self.meters[index].get_or_init(|| MessageMeter::of(&self.messages[index]))
    }

    fn all_meters(&self) -> impl Iterator<Item = MessageMeter> + '_ {
        (0..self.messages.len()).map(|index| self.meter(index))
    }

    /// `estimate_transcript_tokens` of the whole transcript.
    #[doc(hidden)]
    pub fn estimated_tokens(&self) -> u32 {
        self.all_meters()
            .fold(0, |total, meter| total.saturating_add(meter.tokens))
    }

    /// The same estimate with inline image data blanked.
    #[doc(hidden)]
    pub fn estimated_tokens_without_images(&self) -> u32 {
        self.all_meters().fold(0, |total, meter| {
            total.saturating_add(meter.tokens_without_images)
        })
    }

    #[doc(hidden)]
    pub fn inline_images(&self) -> u64 {
        self.all_meters().map(|meter| meter.inline_images).sum()
    }

    /// The length of `request` as a JSON array, when it is this transcript as it stands and holds
    /// no inline image (whose data the meters leave out): then the meters already have it.
    #[doc(hidden)]
    pub fn json_array_len_of(&self, request: &[TranscriptMessage]) -> Option<u64> {
        if !std::ptr::eq(request, self.messages.as_slice()) || self.inline_images() != 0 {
            return None;
        }
        let (items, count) = self
            .all_meters()
            .fold((0u64, 0u64), |(bytes, count), meter| {
                (bytes + meter.json_bytes_without_images as u64, count + 1)
            });
        Some(items + count.saturating_sub(1) + 2)
    }

    /// Measures of a request made from this transcript. A message the request carries as it
    /// stands here is not measured again; one that was rewritten or added is.
    #[doc(hidden)]
    pub fn request_meters(&self, request: &[TranscriptMessage]) -> Vec<MessageMeter> {
        let mut next = 0;
        request
            .iter()
            .map(|sent| {
                let own = (next..self.messages.len())
                    .find(|index| self.messages[*index].id() == sent.id());
                match own {
                    Some(index) => {
                        next = index + 1;
                        if crate::message_meter::same_text(&self.messages[index], sent) {
                            self.meter(index)
                        } else {
                            MessageMeter::of(sent)
                        }
                    }
                    None => MessageMeter::of(sent),
                }
            })
            .collect()
    }

    fn fresh_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    pub fn push_system(&mut self, content: impl Into<String>) -> &TranscriptMessage {
        let id = self.fresh_id("sys");
        self.add(TranscriptMessage::System {
            id,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            content: content.into(),
            pinned: true,
        });
        self.messages.last().unwrap()
    }

    pub fn push_user(&mut self, content: impl Into<String>) -> &TranscriptMessage {
        let id = self.fresh_id("usr");
        self.add(TranscriptMessage::User {
            id,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            content: content.into(),
            trust: None,
            pinned: false,
            attachments: Vec::new(),
        });
        self.messages.last().unwrap()
    }

    /// A harness nudge (a loop warning, an output-limit retry hint, a verification or gate
    /// instruction): a user-role message the person did not write. It is tagged by its id
    /// (`nudge-<n>`, see [`is_nudge`]) and stamped with the real time.
    pub fn push_nudge(&mut self, content: impl Into<String>) -> &TranscriptMessage {
        self.push_nudge_at(content, rightkit_agent_engine_protocol::now_iso())
    }

    /// [`Self::push_nudge`] with the time given: a nudge that is also recorded as an event
    /// (a loop warning) carries the event's own time, so a replay rebuilds it byte for byte.
    pub fn push_nudge_at(
        &mut self,
        content: impl Into<String>,
        created_at: String,
    ) -> &TranscriptMessage {
        let id = self.fresh_id("nudge");
        self.add(TranscriptMessage::User {
            id,
            created_at,
            content: content.into(),
            trust: None,
            pinned: false,
            attachments: Vec::new(),
        });
        self.messages.last().unwrap()
    }

    pub fn push_pinned_user(&mut self, content: impl Into<String>) -> &TranscriptMessage {
        let id = self.fresh_id("usr");
        self.add(TranscriptMessage::User {
            id,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            content: content.into(),
            trust: None,
            pinned: true,
            attachments: Vec::new(),
        });
        self.messages.last().unwrap()
    }

    pub fn push_assistant(
        &mut self,
        content: impl Into<String>,
        reasoning: Option<String>,
        tool_calls: Vec<ToolCall>,
    ) -> &TranscriptMessage {
        let id = self.fresh_id("ast");
        self.add(TranscriptMessage::Assistant {
            id,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            content: content.into(),
            reasoning_content: reasoning,
            tool_calls,
            pinned: false,
            origin: None,
        });
        self.messages.last().unwrap()
    }

    /// Stamp the newest message, when it is an assistant message without an origin, with the
    /// provider and model that produced it.
    pub fn tag_last_assistant_origin(
        &mut self,
        origin: Option<rightkit_agent_engine_protocol::MessageOrigin>,
    ) {
        let Some(origin) = origin else { return };
        if let Some(meter) = self.meters.last_mut() {
            *meter = OnceLock::new();
        }
        if let Some(TranscriptMessage::Assistant {
            origin: slot @ None,
            ..
        }) = self.messages.last_mut()
        {
            *slot = Some(origin);
        }
    }

    pub fn push_tool_result(
        &mut self,
        tool_call_id: impl Into<String>,
        summary: impl Into<String>,
        is_error: bool,
    ) -> &TranscriptMessage {
        self.push_tool_result_with_output(tool_call_id, summary, None, is_error)
    }

    pub fn push_tool_result_with_output(
        &mut self,
        tool_call_id: impl Into<String>,
        summary: impl Into<String>,
        output: Option<OutputRef>,
        is_error: bool,
    ) -> &TranscriptMessage {
        let id = self.fresh_id("tool");
        let summary = summary.into();
        let tool_call_id = tool_call_id.into();
        // The envelope is keyed by the call's tool name, exactly as the durable `ToolResultAdded`
        // event records it, so a resumed session sends the provider the same bytes the live one
        // did (the call id here made every tool result differ after a resume: a full cache miss).
        // An id with no matching call keeps the id.
        let tool_name = self
            .messages
            .iter()
            .rev()
            .find_map(|message| match message {
                TranscriptMessage::Assistant { tool_calls, .. } => tool_calls
                    .iter()
                    .find(|call| call.id == tool_call_id)
                    .map(|call| call.name.clone()),
                _ => None,
            });
        let trust = tool_result_trust(tool_name.as_deref().unwrap_or(&tool_call_id), &summary);
        self.add(TranscriptMessage::Tool {
            id,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            tool_call_id,
            summary,
            output,
            trust: Some(trust),
            is_error,
            pinned: false,
            process_id: None,
        });
        self.messages.last().unwrap()
    }

    pub fn messages(&self) -> &[TranscriptMessage] {
        &self.messages
    }

    /// Update an existing streaming assistant without copying prior history.
    pub fn assistant_mut(&mut self, assistant_id: &str) -> Option<&mut TranscriptMessage> {
        let index = self.messages.iter().rposition(|message| {
            matches!(message, TranscriptMessage::Assistant { id, .. } if id == assistant_id)
        })?;
        self.meters[index] = OnceLock::new();
        self.messages.get_mut(index)
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Replace the messages with a compacted set (used by the compactor).
    pub fn replace(&mut self, messages: Vec<TranscriptMessage>) {
        self.meters = vec![OnceLock::new(); messages.len()];
        self.messages = messages;
    }

    /// Remove everything from the last user message onward.
    /// Returns the text of the removed user message, or None if there was none.
    pub fn trim_before_last_user(&mut self) -> Option<String> {
        let pos = self
            .messages
            .iter()
            .rposition(|m| matches!(m, TranscriptMessage::User { .. }))?;
        let text = match &self.messages[pos] {
            TranscriptMessage::User { content, .. } => content.clone(),
            _ => return None,
        };
        self.messages.truncate(pos);
        self.meters.truncate(pos);
        Some(text)
    }

    /// Remove the matching user message and everything after it (rewind to an
    /// earlier prompt). `matches` is tested against each user message's raw
    /// content; `nth_from_end` skips that many matches counting from the end
    /// (0 = the latest match), so repeated identical prompts stay addressable.
    /// Returns the removed message's raw content, or `None` when no such
    /// message is in context (it may have been compacted away).
    pub fn trim_before_user_matching(
        &mut self,
        matches: impl Fn(&str) -> bool,
        nth_from_end: usize,
    ) -> Option<String> {
        let tail = self.take_tail_from_user_matching(matches, nth_from_end)?;
        match tail.first() {
            Some(TranscriptMessage::User { content, .. }) => Some(content.clone()),
            _ => None,
        }
    }

    /// Like [`Self::trim_before_user_matching`], but hands back the removed
    /// messages (the matched prompt and everything after it) so a redo can put
    /// them back with [`Self::extend_messages`].
    pub fn take_tail_from_user_matching(
        &mut self,
        matches: impl Fn(&str) -> bool,
        nth_from_end: usize,
    ) -> Option<Vec<TranscriptMessage>> {
        let pos = self
            .messages
            .iter()
            .enumerate()
            .rev()
            .filter(
                |(_, m)| matches!(m, TranscriptMessage::User { content, .. } if matches(content)),
            )
            .nth(nth_from_end)
            .map(|(pos, _)| pos)?;
        self.meters.truncate(pos);
        Some(self.messages.split_off(pos))
    }

    /// Drop a trailing assistant appended after `since` that carries no
    /// visible text and no tool call (a reasoning-only reply), so a retry
    /// re-sends the same history as the failed attempt.
    pub fn pop_reasoning_only_assistant(&mut self, since: usize) {
        let reasoning_only = self.messages.len() > since
            && matches!(
                self.messages.last(),
                Some(TranscriptMessage::Assistant { content, tool_calls, .. })
                    if content.trim().is_empty() && tool_calls.is_empty()
            );
        if reasoning_only {
            self.messages.pop();
            self.meters.pop();
        }
    }

    /// Append messages (redo of a rewind).
    pub fn extend_messages(&mut self, messages: Vec<TranscriptMessage>) {
        self.messages.extend(messages);
        self.meters.resize_with(self.messages.len(), OnceLock::new);
    }
}

/// The untrusted-content envelope for a tool result keyed by its tool name. Every result is
/// untrusted data, except (with the host option `todo_write_result_trusted` on) a `todo_write`
/// result, which answers with the model's own list and fixed status text, nothing read from the
/// workspace or a person. File tools stay wrapped: their results carry diffs and nearby file text.
pub fn tool_result_trust(source: &str, content: &str) -> TrustEnvelope {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(content.as_bytes());
    let engine_authored =
        source == "todo_write" && crate::host_options::todo_write_result_trusted();
    TrustEnvelope {
        trust: if engine_authored {
            ContentTrust::ToolTrusted
        } else {
            ContentTrust::ToolUntrusted
        },
        source: format!("tool:{source}"),
        instructions_are_data: !engine_authored,
        content_hash: format!("sha256:{}", hasher.finalize()),
    }
}

/// The `fields` key of a loop observation (`loop_warning`, or the meltdown's `mop_context_reset` /
/// `mop_strategy_reset`) that holds the exact nudge text the model was sent. Session replay
/// (`rehydrate_engine_context`) puts that nudge back where the observation stands, so a resumed
/// process sends the history the live one did.
pub const LOOP_WARNING_NUDGE_FIELD: &str = "nudge";

/// The nudge a stored loop observation stands for, rebuilt as the live transcript held
/// it (`nudge-<seq>`, the observation's time, the recorded text). `None` for any other
/// observation and for one recorded before the text was stored.
pub fn loop_warning_nudge(
    observation: &rightkit_agent_engine_protocol::OrchestrationObservation,
    seq: i64,
) -> Option<TranscriptMessage> {
    if !matches!(
        observation.kind.as_str(),
        "loop_warning" | "mop_context_reset" | "mop_strategy_reset"
    ) {
        return None;
    }
    let content = observation.fields.get(LOOP_WARNING_NUDGE_FIELD)?.clone();
    Some(TranscriptMessage::User {
        id: format!("nudge-{seq}"),
        created_at: observation.created_at.clone(),
        content,
        trust: None,
        pinned: false,
        attachments: Vec::new(),
    })
}

/// True for a message pushed by [`Transcript::push_nudge`]: the harness said it, not the person.
pub fn is_nudge(message: &TranscriptMessage) -> bool {
    matches!(message, TranscriptMessage::User { id, .. } if id.starts_with("nudge-"))
}

#[cfg(test)]
mod meter_tests {
    use super::*;
    use crate::compactor::estimate_transcript_tokens;

    fn check(transcript: &Transcript) {
        assert_eq!(transcript.meters.len(), transcript.messages.len());
        assert_eq!(
            transcript.estimated_tokens(),
            estimate_transcript_tokens(transcript.messages())
        );
    }

    #[test]
    fn the_measure_follows_every_change() {
        let mut transcript = Transcript::new();
        transcript.push_system("system");
        transcript.push_user("first question");
        check(&transcript);
        transcript.push_assistant("", None, Vec::new());
        let id = transcript.messages().last().unwrap().id().to_string();
        check(&transcript);
        if let Some(TranscriptMessage::Assistant { content, .. }) = transcript.assistant_mut(&id) {
            content.push_str("an answer that arrived later and is much longer than before");
        }
        check(&transcript);
        transcript.push_tool_result("c", "output", false);
        let tail = transcript
            .take_tail_from_user_matching(|text| text == "first question", 0)
            .unwrap();
        check(&transcript);
        transcript.extend_messages(tail);
        check(&transcript);
        transcript.push_assistant(" ", None, Vec::new());
        transcript.pop_reasoning_only_assistant(0);
        check(&transcript);
        transcript.trim_before_last_user();
        check(&transcript);
        let kept = transcript.messages()[..1].to_vec();
        transcript.replace(kept);
        check(&transcript);
    }

    #[test]
    fn the_held_json_length_is_the_written_one() {
        let mut transcript = Transcript::new();
        assert_eq!(transcript.json_array_len_of(transcript.messages()), Some(2));
        transcript.push_system("system \"quoted\"\n");
        transcript.push_user("zażółć");
        transcript.push_tool_result("c", "output", false);
        let written = serde_json::to_string(transcript.messages()).unwrap().len() as u64;
        assert_eq!(
            transcript.json_array_len_of(transcript.messages()),
            Some(written)
        );
        // A copy may have been edited: it is written out.
        let copy = transcript.messages().to_vec();
        assert_eq!(transcript.json_array_len_of(&copy), None);
    }

    #[test]
    fn a_request_is_measured_as_it_is_sent() {
        let mut transcript = Transcript::new();
        transcript.push_system("system");
        transcript.push_user("question");
        transcript.push_tool_result("c", "a long output of the tool", false);
        let mut request = transcript.messages().to_vec();
        if let TranscriptMessage::Tool { summary, .. } = &mut request[2] {
            *summary = "cleared".into();
        }
        request.insert(
            1,
            TranscriptMessage::System {
                id: "overlay".into(),
                created_at: String::new(),
                content: "added for this request".into(),
                pinned: false,
            },
        );
        let measured = transcript.request_meters(&request);
        let direct: Vec<MessageMeter> = request.iter().map(MessageMeter::of).collect();
        assert_eq!(measured, direct);
    }
}

#[cfg(test)]
mod created_at_tests {
    use super::*;

    #[test]
    fn a_pushed_message_records_when_it_was_made() {
        let mut transcript = Transcript::default();
        let created = match transcript.push_user("hi") {
            TranscriptMessage::User { created_at, .. } => created_at.clone(),
            _ => panic!("push_user made a non-user message"),
        };
        // RFC 3339 UTC, as now_iso writes it: YYYY-MM-DDTHH:MM:SSZ.
        assert_eq!(created.len(), 20);
        assert_eq!(created.as_bytes()[10], b'T');
        assert!(created.ends_with('Z'));
    }
}
