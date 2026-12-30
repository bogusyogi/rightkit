//! Session rehydration — rebuild a transcript from the persisted event log so a
//! session's history survives a daemon restart (session-lifecycle P2).
//!
//! The event log (written by `spawn_event_persister`) is the source of truth.
//! This fold handles a superset of events compared to the live conduit consumer
//! in `api.rs`:
//!
//! - `UserMessageSubmitted` is handled here but not in the live fold, because
//!   the live session records user messages directly in `post_message()` before
//!   the engine runs.
//!
//! - `SessionCompacted` adds the same inline marker used by the live fold. It
//!   never clears the human-facing transcript: context compaction and visible
//!   conversation history are separate concerns.
//!
//! These are not unintentional duplications: the two paths serve genuinely
//! different purposes (incremental live update vs. full reconstruction).

use rightkit_agent_engine_core::compactor::MemoryBlockProvider;
use rightkit_agent_engine_protocol::{ProtocolEvent, TranscriptMessage};
use rightkit_agent_engine_storage::EventRow;

/// Decode one persisted row using the row's session and sequence as the
/// authoritative identity. Rehydration is a trust boundary: a payload from a
/// different session must not enter the requested transcript, and constant
/// message ids must not be allowed to collide after restart.
fn decode_row_event(row: &EventRow) -> Option<ProtocolEvent> {
    let mut event = serde_json::from_str::<ProtocolEvent>(&row.payload_json).ok()?;
    if event.session_id() != row.session_id {
        return None;
    }
    event.canonicalize_identity(row.seq);
    Some(event)
}

/// Decode only canonical semantic replay truth. Live projection events may be
/// persisted for diagnostics/catch-up compatibility, but they are never inputs
/// to transcript, provider-context, or task reconstruction.
fn decode_row_durable_event(row: &EventRow) -> Option<ProtocolEvent> {
    decode_row_event(row).filter(ProtocolEvent::is_durable_fact)
}

/// Visible-transcript fold. One copy of the logic serves `rehydrate_transcript`
/// and `rehydrate_for_resume`; `push` takes each decoded event by value.
pub(crate) struct TranscriptFold {
    out: Vec<TranscriptMessage>,
    rewound_tail: Option<Vec<TranscriptMessage>>,
}

impl TranscriptFold {
    pub(crate) fn new() -> Self {
        Self {
            out: Vec::new(),
            rewound_tail: None,
        }
    }

    /// Whether the visible fold reads this event at all. Call-start and
    /// approval events carry the large call arguments and are ignored by it.
    fn uses(event: &ProtocolEvent) -> bool {
        matches!(
            event,
            ProtocolEvent::UserMessageSubmitted { .. }
                | ProtocolEvent::AssistantMessageCompleted { .. }
                | ProtocolEvent::ToolResultAdded { .. }
                | ProtocolEvent::SessionCompacted { .. }
                | ProtocolEvent::SessionContextFolded { .. }
                | ProtocolEvent::HumanSteeringInjected { .. }
        )
    }

    pub(crate) fn push(&mut self, seq: i64, event: ProtocolEvent) {
        match event {
            ProtocolEvent::UserMessageSubmitted {
                text,
                created_at,
                trust,
                attachments,
                ..
            } => self.out.push(TranscriptMessage::user_with_attachments(
                format!("user-{}", seq),
                created_at,
                text,
                trust,
                false,
                attachments,
            )),
            ProtocolEvent::AssistantMessageCompleted { message, .. } => self.out.push(message),
            ProtocolEvent::ToolResultAdded { result, .. } => self.out.push(result),
            ProtocolEvent::SessionCompacted {
                summary,
                dropped_count,
                created_at,
                ..
            } => {
                self.out.push(TranscriptMessage::Compact {
                    id: format!("compact-{}", seq),
                    created_at,
                    summary,
                    dropped_count,
                    pinned: false,
                });
            }
            ProtocolEvent::SessionContextFolded {
                start_marker,
                end_marker,
                fold,
                ..
            } => {
                apply_context_fold(&mut self.out, &start_marker, &end_marker, fold);
            }
            // A message typed while the turn ran is part of the chat: without it a resumed
            // session had never been told.
            ProtocolEvent::HumanSteeringInjected {
                injected_by,
                text: Some(text),
                created_at,
                ..
            } if matches!(injected_by.as_str(), "steer" | "reprompt") => {
                self.out.push(TranscriptMessage::user_with_attachments(
                    format!("user-{seq}"),
                    created_at,
                    text,
                    None,
                    false,
                    Vec::new(),
                ));
            }
            ProtocolEvent::HumanSteeringInjected {
                injected_by, text, ..
            } => apply_rewind_marker(
                &mut self.out,
                &mut self.rewound_tail,
                &injected_by,
                text.as_deref(),
            ),
            _ => {}
        }
    }

    pub(crate) fn finish(self) -> Vec<TranscriptMessage> {
        self.out
    }
}

/// Fold persisted events (in seq order) into a transcript.
pub fn rehydrate_transcript(events: &[EventRow]) -> Vec<TranscriptMessage> {
    let mut fold = TranscriptFold::new();
    for row in events {
        let Some(ev) = decode_row_durable_event(row) else {
            continue;
        };
        fold.push(row.seq, ev);
    }
    fold.finish()
}

/// Replay a persisted rewind or redo marker so a rebuilt transcript matches the
/// live one: a rewind drops the chosen prompt and everything after it (kept for
/// a redo), a redo puts that tail back. A marker whose prompt is gone changes
/// nothing, so corrupt events fail closed.
/// The message a rewind mark names by its time. The engine marks with the time on its own copy,
/// taken after the server stored the message: when a second ticks between the two, no stored
/// message has that time, so the last one shortly before it is meant. Without this a turn the
/// provider refused came back with the next run, about one time in thirty.
fn marked_message(messages: &[TranscriptMessage], target: &str) -> Option<usize> {
    let at = |wanted: &dyn Fn(&str) -> bool| {
        messages.iter().rposition(|message| {
            matches!(
                message,
                TranscriptMessage::User { created_at, pinned: false, .. } if wanted(created_at)
            )
        })
    };
    let seconds =
        |time: &str| rightkit_time::DateTime::parse_rfc3339(time).map(|time| time.unix_seconds());
    at(&|time| time == target).or_else(|| {
        let marked = seconds(target)?;
        at(&|time| seconds(time).is_some_and(|time| (0..=5).contains(&(marked - time))))
    })
}

fn apply_rewind_marker(
    messages: &mut Vec<TranscriptMessage>,
    stash: &mut Option<Vec<TranscriptMessage>>,
    injected_by: &str,
    text: Option<&str>,
) {
    match injected_by {
        "rewind" => {
            let Some(target) = text
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|marker| {
                    marker["rewind"]["messageCreatedAt"]
                        .as_str()
                        .map(str::to_string)
                })
            else {
                return;
            };
            let Some(position) = marked_message(messages, &target) else {
                return;
            };
            *stash = Some(messages.split_off(position));
        }
        "redo" => {
            if let Some(tail) = stash.take() {
                messages.extend(tail);
            }
        }
        _ => {}
    }
}

/// The facts of a stored log a resume needs besides the rebuilt messages. Numbers only, so a copy
/// can be kept for the last point a checkpoint may be taken at.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeTotals {
    rows: usize,
    latest_known_cost_usd: f64,
    last_superseding_seq: Option<i64>,
}

impl ResumeTotals {
    /// The totals after `count` more rows, the last of them at `last_seq`, each of which settles a
    /// partial reply.
    pub fn with_appended(self, count: i64, last_seq: i64) -> Self {
        let Ok(count @ 1..) = usize::try_from(count) else {
            return self;
        };
        Self {
            rows: self.rows + count,
            last_superseding_seq: Some(last_seq),
            ..self
        }
    }
}

/// `bounded_resume`: everything the two passes of a resume had built when the log stood at one
/// seq. It is only ever taken where every call the log opened has its result, so nothing whose
/// outcome is open or unknown is inside it: such a call is always in the tail, which is read and
/// settled exactly as before.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeState {
    totals: ResumeTotals,
    emitted_ids: std::collections::HashSet<String>,
    /// Answered calls the log holds no call fact for.
    orphan_answers: std::collections::HashSet<String>,
    context: Vec<TranscriptMessage>,
    context_rewound: Option<Vec<TranscriptMessage>>,
    native_reasoning: std::collections::HashMap<String, serde_json::Value>,
    visible: Vec<TranscriptMessage>,
    visible_rewound: Option<Vec<TranscriptMessage>>,
    /// The checklist as the log stood at the checkpoint: the tail alone may hold no `todo_write`.
    task_graph: Vec<rightkit_agent_engine_protocol::TaskNode>,
    task_graph_is_todo: bool,
    accepted_todos: Option<AcceptedTodoSnapshot>,
}

/// [`ResumeState`] written from the fold's own buffers, without copying the messages.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ResumeStateView<'a> {
    totals: ResumeTotals,
    emitted_ids: std::collections::BTreeSet<&'a str>,
    orphan_answers: std::collections::BTreeSet<&'a str>,
    context: &'a [TranscriptMessage],
    context_rewound: Option<&'a [TranscriptMessage]>,
    native_reasoning: std::collections::BTreeMap<&'a str, &'a serde_json::Value>,
    visible: &'a [TranscriptMessage],
    visible_rewound: Option<&'a [TranscriptMessage]>,
    task_graph: &'a [rightkit_agent_engine_protocol::TaskNode],
    task_graph_is_todo: bool,
    accepted_todos: Option<&'a AcceptedTodoSnapshot>,
}

/// A usable checkpoint and the seq it was taken at.
pub struct ResumePoint {
    pub through_seq: i64,
    pub state: ResumeState,
}

impl ResumePoint {
    fn answered_call_ids(&self) -> std::collections::HashSet<String> {
        self.state
            .emitted_ids
            .union(&self.state.orphan_answers)
            .cloned()
            .collect()
    }
}

/// Names the build and layout of a stored [`ResumeState`]. Another build may fold the same events into
/// other messages, so its state is not used. `server` is the version of the server crate, which the fold also
/// depends on. Raise the number when the layout or the fold changes.
pub fn resume_state_format(server: &str) -> String {
    format!("{server}+{}/3", env!("CARGO_PKG_VERSION"))
}

/// What resume learns from one page-by-page read of a stored log before it
/// rebuilds anything (audit M12). It holds ids, seqs and the calls still
/// unsettled, never the rows, so its size does not follow the log's.
pub struct ResumeScan {
    session_id: String,
    pub rows: usize,
    pub last_seq: Option<i64>,
    pub latest_known_cost_usd: f64,
    pub last_superseding_seq: Option<i64>,
    pub interrupted_effects: crate::invocations::InterruptedEffectScan,
    answered_call_ids: std::collections::HashSet<String>,
    undecodable_seqs: Vec<i64>,
    /// Calls and approval requests still without a result.
    open_call_ids: std::collections::HashSet<String>,
    /// The last turn end at which a checkpoint may be taken, with the totals up to it.
    checkpoint_at: Option<(i64, ResumeTotals)>,
}

impl ResumeScan {
    /// A scan of the rows after a checkpoint, as if it had read the ones before it too.
    pub fn after(session_id: &str, point: &ResumePoint) -> Self {
        let answered = point.answered_call_ids();
        let totals = point.state.totals;
        Self {
            rows: totals.rows,
            last_seq: Some(point.through_seq),
            latest_known_cost_usd: totals.latest_known_cost_usd,
            last_superseding_seq: totals.last_superseding_seq,
            interrupted_effects: crate::invocations::InterruptedEffectScan::after_settled(
                answered.clone(),
            ),
            answered_call_ids: answered,
            ..Self::new(session_id)
        }
    }

    pub fn totals(&self) -> ResumeTotals {
        ResumeTotals {
            rows: self.rows,
            latest_known_cost_usd: self.latest_known_cost_usd,
            last_superseding_seq: self.last_superseding_seq,
        }
    }

    /// Every row so far was understood and every call has its result.
    fn is_settled(&self) -> bool {
        self.undecodable_seqs.is_empty()
            && self.open_call_ids.is_empty()
            && self.interrupted_effects.nothing_open()
    }

    /// The last seq a checkpoint may be taken at, and the totals there.
    pub fn checkpoint_at(&self) -> Option<(i64, ResumeTotals)> {
        self.checkpoint_at
    }

    pub fn has_undecodable_rows(&self) -> bool {
        !self.undecodable_seqs.is_empty()
    }

    pub fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            rows: 0,
            last_seq: None,
            latest_known_cost_usd: 0.0,
            last_superseding_seq: None,
            interrupted_effects: Default::default(),
            answered_call_ids: Default::default(),
            undecodable_seqs: Vec::new(),
            open_call_ids: Default::default(),
            checkpoint_at: None,
        }
    }

    /// A row that is no event of this session: damage or a newer build's, unless compaction wrote it
    /// for storage's own use. No checkpoint may pass the former.
    fn note_undecodable(&mut self, row: &EventRow) {
        if !rightkit_agent_engine_storage::is_compaction_bookkeeping(&row.kind, &row.payload_json) {
            self.undecodable_seqs.push(row.seq);
        }
    }

    /// Feed one row (spill stubs already restored), in seq order. Each payload
    /// is decoded once.
    pub fn note(&mut self, row: &EventRow) {
        self.rows += 1;
        self.last_seq = Some(row.seq);
        if supersedes_partial_reply(&row.kind) {
            self.last_superseding_seq = Some(row.seq);
        }
        let Ok(raw) = serde_json::from_str::<ProtocolEvent>(&row.payload_json) else {
            self.note_undecodable(row);
            return;
        };
        if let ProtocolEvent::UsageUpdated {
            cost_usd,
            cost_known: true,
            ..
        } = &raw
        {
            if cost_usd.is_finite() && *cost_usd >= 0.0 {
                self.latest_known_cost_usd = *cost_usd;
            }
        }
        self.interrupted_effects
            .note(&self.session_id, row.seq, &raw);
        if raw.session_id() != row.session_id {
            self.note_undecodable(row);
            return;
        }
        let mut event = raw;
        event.canonicalize_identity(row.seq);
        if !event.is_durable_fact() {
            return;
        }
        match event {
            ProtocolEvent::ToolResultAdded {
                result: TranscriptMessage::Tool { tool_call_id, .. },
                ..
            } => {
                self.open_call_ids.remove(&tool_call_id);
                self.answered_call_ids.insert(tool_call_id);
            }
            ProtocolEvent::ToolCallStarted { call, .. }
            | ProtocolEvent::ToolApprovalRequested { call, .. } => {
                if !self.answered_call_ids.contains(&call.id) {
                    self.open_call_ids.insert(call.id);
                }
            }
            ProtocolEvent::SessionTurnFinished { .. } if self.is_settled() => {
                self.checkpoint_at = Some((row.seq, self.totals()));
            }
            _ => {}
        }
    }

    /// Calls that resume settled after the scan count as answered too, as they
    /// would if their recovery results had been read with the log.
    pub fn note_settled(&mut self, call_ids: &[String]) {
        self.answered_call_ids.extend(call_ids.iter().cloned());
    }

    /// Seqs of rows that cannot be decoded as protocol events for this session
    /// (corrupt JSON, a foreign session's payload, or an oversized spill stub).
    /// The compaction projection record is a legitimate non-protocol row and the
    /// final row of the log, `final_seq`, anchors the persisted high-water mark,
    /// so neither is ever reported. Callers copy the reported rows to quarantine
    /// but keep them in the live log, because a newer build may decode them
    /// (audit M1).
    pub fn undecodable_seqs(&self, final_seq: Option<i64>) -> Vec<i64> {
        self.undecodable_seqs
            .iter()
            .copied()
            .filter(|seq| Some(*seq) != final_seq)
            .collect()
    }

    pub fn into_answered_call_ids(self) -> std::collections::HashSet<String> {
        self.answered_call_ids
    }
}

/// Rebuild the visible transcript and the model context for a resume, fed one
/// row at a time so each payload is freed as soon as it is folded and a page
/// of rows is all that is held besides what is rebuilt (audit M12). Folds and
/// their inputs are the same as `rehydrate_transcript` and
/// `rehydrate_engine_context`; a row that does not decode is skipped by both.
/// `answered_call_ids` comes from a `ResumeScan` of the same log.
pub type AcceptedTodoSnapshot = (
    String,
    Option<Vec<rightkit_agent_engine_protocol::TaskNode>>,
);
enum PendingResumeTodo {
    Tasks(Vec<rightkit_agent_engine_protocol::TaskNode>),
    Oversized,
    Ambiguous,
}

pub struct ResumeFold<'a> {
    context: EngineContextFold<'a>,
    transcript: TranscriptFold,
    task_scope: &'a str,
    latest_task_graph: Vec<rightkit_agent_engine_protocol::TaskNode>,
    latest_graph_has_builtin_todo_shape: bool,
    // Rebuild only from actual durable start and result facts, never the UI graph.
    pending_todos: std::collections::BTreeMap<String, PendingResumeTodo>,
    latest_accepted_todos: Option<AcceptedTodoSnapshot>,
    pub last_seq: Option<i64>,
}

impl<'a> ResumeFold<'a> {
    pub fn new(
        answered_call_ids: std::collections::HashSet<String>,
        session_id: &'a str,
        workspace_root: &'a std::path::Path,
        memory_block_provider: Option<std::sync::Arc<dyn MemoryBlockProvider>>,
    ) -> Self {
        Self {
            context: EngineContextFold::new(
                answered_call_ids,
                session_id,
                workspace_root,
                memory_block_provider,
            ),
            transcript: TranscriptFold::new(),
            task_scope: session_id,
            latest_task_graph: Vec::new(),
            latest_graph_has_builtin_todo_shape: false,
            pending_todos: Default::default(),
            latest_accepted_todos: None,
            last_seq: None,
        }
    }

    /// A fold that goes on after a checkpoint. `answered_call_ids` comes from
    /// [`ResumeScan::after`] of the same point.
    pub fn after(
        answered_call_ids: std::collections::HashSet<String>,
        session_id: &'a str,
        workspace_root: &'a std::path::Path,
        memory_block_provider: Option<std::sync::Arc<dyn MemoryBlockProvider>>,
        point: ResumePoint,
    ) -> Self {
        let ResumePoint { through_seq, state } = point;
        let mut fold = Self::new(
            answered_call_ids,
            session_id,
            workspace_root,
            memory_block_provider,
        );
        fold.last_seq = Some(through_seq);
        fold.context.last_seq = Some(through_seq);
        fold.context.messages = state.context;
        fold.context.rewound_tail = state.context_rewound;
        for native in state.native_reasoning.values() {
            rightkit_llm::agent_providers::reasoning_store::restore(native);
        }
        fold.context.native_reasoning = state.native_reasoning;
        fold.context.emitted_ids = state.emitted_ids;
        fold.transcript.out = state.visible;
        fold.transcript.rewound_tail = state.visible_rewound;
        fold.latest_task_graph = state.task_graph;
        fold.latest_graph_has_builtin_todo_shape = state.task_graph_is_todo;
        fold.latest_accepted_todos = state.accepted_todos;
        fold
    }

    /// The state to store as a checkpoint at the last row pushed, or `None` while a call is open.
    pub fn state_json(&self, totals: ResumeTotals) -> Result<Option<String>, String> {
        self.state_json_with(totals, usize::MAX)
    }

    fn state_json_with(
        &self,
        totals: ResumeTotals,
        visible_limit: usize,
    ) -> Result<Option<String>, String> {
        if !self.context.pending_calls.is_empty() {
            return Ok(None);
        }
        let visible = &self.transcript.out;
        let view = ResumeStateView {
            totals,
            emitted_ids: self
                .context
                .emitted_ids
                .iter()
                .map(String::as_str)
                .collect(),
            orphan_answers: self
                .context
                .answered_call_ids
                .difference(&self.context.emitted_ids)
                .map(String::as_str)
                .collect(),
            context: &self.context.messages,
            context_rewound: self.context.rewound_tail.as_deref(),
            // Without the ones a summary has since replaced.
            native_reasoning: self
                .context
                .messages
                .iter()
                .chain(self.context.rewound_tail.iter().flatten())
                .filter_map(|message| self.context.native_reasoning.get_key_value(message.id()))
                .map(|(id, native)| (id.as_str(), native))
                .collect(),
            visible: &visible[visible.len().saturating_sub(visible_limit)..],
            visible_rewound: self.transcript.rewound_tail.as_deref(),
            task_graph: &self.latest_task_graph,
            task_graph_is_todo: self.latest_graph_has_builtin_todo_shape,
            accepted_todos: self.latest_accepted_todos.as_ref(),
        };
        serde_json::to_string(&view)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    pub fn push(&mut self, row: EventRow) {
        self.last_seq = Some(row.seq);
        self.context.note_row(row.seq);
        let Some(event) = decode_row_durable_event(&row) else {
            return;
        };
        drop(row);
        self.observe_settled_todo(&event);
        let event = match event {
            ProtocolEvent::TaskGraphUpdated {
                session_id,
                summary,
                tasks,
                ..
            } => {
                if session_id == self.task_scope {
                    // Match only the shape of the pinned built-in's graph emitter.
                    // This is never proof that the proposed tasks were accepted.
                    self.latest_graph_has_builtin_todo_shape = !tasks.is_empty()
                        && summary == format!("{} todos", tasks.len())
                        && tasks.iter().enumerate().all(|(index, task)| {
                            task.category == "todo" && task.id == format!("todo-{index}")
                        });
                    self.latest_task_graph = tasks;
                }
                return;
            }
            other => other,
        };
        if TranscriptFold::uses(&event) {
            self.transcript
                .push(self.last_seq.unwrap_or_default(), event.clone());
        }
        self.context.push(self.last_seq.unwrap_or_default(), event);
    }

    fn observe_settled_todo(&mut self, event: &ProtocolEvent) {
        match event {
            ProtocolEvent::ToolCallStarted { call, .. } => {
                // ID collisions before settlement are ambiguous, so neither
                // proposal can become a recovered plan.
                if let Some(slot) = self.pending_todos.get_mut(&call.id) {
                    *slot = PendingResumeTodo::Ambiguous;
                    return;
                }
                if call.name != "todo_write" {
                    return;
                }
                if self.pending_todos.len() >= 128 {
                    self.pending_todos.clear();
                    self.latest_accepted_todos = None;
                    return;
                }
                let planned = if call.arguments_json.len() > 32 * 1024 {
                    PendingResumeTodo::Oversized
                } else if let Ok(args) =
                    serde_json::from_str::<serde_json::Value>(&call.arguments_json)
                {
                    let tasks =
                        rightkit_agent_coding_tools::todo_write::task_nodes_from_args(&args, "t");
                    if tasks.is_empty() {
                        PendingResumeTodo::Ambiguous
                    } else {
                        PendingResumeTodo::Tasks(tasks)
                    }
                } else {
                    PendingResumeTodo::Ambiguous
                };
                self.pending_todos.insert(call.id.clone(), planned);
            }
            ProtocolEvent::ToolResultAdded {
                result:
                    TranscriptMessage::Tool {
                        tool_call_id,
                        is_error,
                        ..
                    },
                ..
            } => {
                let pending = self.pending_todos.remove(tool_call_id);
                if !is_error {
                    match pending {
                        Some(PendingResumeTodo::Tasks(tasks)) => {
                            self.latest_accepted_todos = Some((tool_call_id.clone(), Some(tasks)));
                        }
                        Some(PendingResumeTodo::Oversized) => {
                            self.latest_accepted_todos = Some((tool_call_id.clone(), None));
                        }
                        Some(PendingResumeTodo::Ambiguous) => {
                            self.latest_accepted_todos = None;
                        }
                        None => {}
                    }
                }
            }
            ProtocolEvent::UserMessageSubmitted { .. }
            | ProtocolEvent::SessionTurnFinished { .. } => {
                self.pending_todos.clear();
            }
            ProtocolEvent::HumanSteeringInjected { injected_by, .. }
                if matches!(injected_by.as_str(), "rewind" | "redo") =>
            {
                // A reversible history edit isn't a current task authority.
                self.pending_todos.clear();
                self.latest_accepted_todos = None;
            }
            _ => {}
        }
    }

    pub fn finish(
        self,
    ) -> (
        Vec<TranscriptMessage>,
        Vec<TranscriptMessage>,
        Vec<rightkit_agent_engine_protocol::TaskNode>,
        Option<AcceptedTodoSnapshot>,
    ) {
        let mut ui_tasks = self.latest_task_graph;
        if self.latest_graph_has_builtin_todo_shape {
            if let Some((_, Some(accepted))) = &self.latest_accepted_todos {
                // Some pre-fix batches recorded rejected proposed todos in the
                // generic UI graph. Restore only independently accepted facts
                // for that view, without rewriting the raw journal.
                ui_tasks.clone_from(accepted);
            }
        }
        (
            self.transcript.finish(),
            self.context.finish(),
            ui_tasks,
            self.latest_accepted_todos,
        )
    }
}

/// Model-context fold behind `rehydrate_engine_context` and `rehydrate_for_resume`.
pub(crate) struct EngineContextFold<'a> {
    answered_call_ids: std::collections::HashSet<String>,
    session_id: &'a str,
    workspace_root: &'a std::path::Path,
    memory_block_provider: Option<std::sync::Arc<dyn MemoryBlockProvider>>,
    messages: Vec<TranscriptMessage>,
    rewound_tail: Option<Vec<TranscriptMessage>>,
    // Durable call facts (`ToolCallStarted` / `ToolApprovalRequested`) whose
    // retained results have not yet replayed. The native engine publishes
    // only a final tool-free `AssistantMessageCompleted`, so these facts are
    // the sole source of the call records the provider needs ahead of each
    // `function_call_output`. Unanswered real call facts remain pending for
    // interrupted-call repair; replay never invents a successful result.
    pending_calls: Vec<rightkit_agent_engine_protocol::ToolCall>,
    pending_ids: std::collections::HashSet<String>,
    emitted_ids: std::collections::HashSet<String>,
    /// The provider's own form of the thinking, by message id, for the next checkpoint.
    native_reasoning: std::collections::HashMap<String, serde_json::Value>,
    /// The last reply recorded made no calls, so the answer event after it repeats it.
    answer_recorded: bool,
    last_seq: Option<i64>,
}

impl<'a> EngineContextFold<'a> {
    pub(crate) fn new(
        answered_call_ids: std::collections::HashSet<String>,
        session_id: &'a str,
        workspace_root: &'a std::path::Path,
        memory_block_provider: Option<std::sync::Arc<dyn MemoryBlockProvider>>,
    ) -> Self {
        Self {
            answered_call_ids,
            session_id,
            workspace_root,
            memory_block_provider,
            messages: Vec::new(),
            rewound_tail: None,
            pending_calls: Vec::new(),
            pending_ids: std::collections::HashSet::new(),
            emitted_ids: std::collections::HashSet::new(),
            native_reasoning: Default::default(),
            answer_recorded: false,
            last_seq: None,
        }
    }

    /// Called for EVERY row, decodable or not: the `replay-pending-<seq>` anchor
    /// is the last row of the whole log.
    pub(crate) fn note_row(&mut self, seq: i64) {
        self.last_seq = Some(seq);
    }

    pub(crate) fn push(&mut self, seq: i64, event: ProtocolEvent) {
        match event {
            ProtocolEvent::UserMessageSubmitted {
                seq: user_seq,
                text,
                created_at,
                trust,
                attachments,
                ..
            } => {
                // The engine sent this turn with a reminder keyed to the event's own
                // timestamp and the session state it told then; rebuild that exact
                // content so a resumed session keeps the provider's cached prefix
                // byte-identical.
                let told =
                    crate::reminders::told_session_state_at(self.session_id, user_seq, &created_at);
                let reminder = crate::reminders::user_turn_reminder_with_state_at(
                    &created_at,
                    &[],
                    told.as_deref(),
                );
                let wrapped = trust.as_ref().map_or_else(
                    || text.clone(),
                    |trust| trust.boundary_wrapped_content(&text),
                );
                let content = crate::reminders::decorate_user_payload_with_system_reminder(
                    &wrapped, &reminder,
                );
                self.answer_recorded = false;
                self.messages.push(TranscriptMessage::user_with_attachments(
                    format!("user-{}", seq),
                    created_at,
                    content,
                    trust,
                    false,
                    attachments,
                ))
            }
            ProtocolEvent::ToolCallStarted { call, .. }
            | ProtocolEvent::ToolApprovalRequested { call, .. } => {
                // An approval request and the subsequent dispatch start both
                // carry the same call; record it once.
                if !self.pending_ids.contains(&call.id) && !self.emitted_ids.contains(&call.id) {
                    self.pending_ids.insert(call.id.clone());
                    self.pending_calls.push(call);
                }
            }
            ProtocolEvent::AssistantStepRecorded {
                message,
                native_reasoning,
                ..
            } => {
                // The reply as it was sent: its calls are declared here, not from their call facts.
                if let TranscriptMessage::Assistant { tool_calls, .. } = &message {
                    self.answer_recorded = tool_calls.is_empty();
                    for call in tool_calls {
                        self.pending_ids.remove(&call.id);
                        self.emitted_ids.insert(call.id.clone());
                    }
                    self.pending_calls
                        .retain(|call| !tool_calls.iter().any(|sent| sent.id == call.id));
                }
                if let Some(native) = native_reasoning {
                    rightkit_llm::agent_providers::reasoning_store::restore(&native);
                    self.native_reasoning
                        .insert(message.id().to_string(), native);
                }
                self.messages.push(message);
            }
            ProtocolEvent::AssistantMessageCompleted { message, .. } => {
                // The answer the user saw; the reply it was taken from may be here already.
                if !std::mem::take(&mut self.answer_recorded) {
                    self.messages.push(message);
                }
            }
            ProtocolEvent::ToolResultAdded { result, .. } => {
                // Declare every recorded, result-backed call ahead of the
                // first retained output. Parallel calls share one assistant
                // envelope; serial calls each get their own. An orphan output
                // with no durable call fact stays an orphan — nothing is
                // invented for it.
                let (declared, deferred): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut self.pending_calls)
                        .into_iter()
                        .partition(|call| self.answered_call_ids.contains(&call.id));
                self.pending_calls = deferred;
                self.pending_ids = self
                    .pending_calls
                    .iter()
                    .map(|call| call.id.clone())
                    .collect();
                if !declared.is_empty() {
                    for call in &declared {
                        self.emitted_ids.insert(call.id.clone());
                    }
                    self.messages.push(TranscriptMessage::Assistant {
                        id: rightkit_agent_engine_protocol::ids::assistant_message_id(seq),
                        created_at: result.created_at().to_string(),
                        content: String::new(),
                        reasoning_content: None,
                        tool_calls: declared,
                        pinned: false,
                        origin: None,
                    });
                }
                self.messages.push(result);
            }
            ProtocolEvent::SessionCompacted {
                summary,
                dropped_count,
                created_at,
                retained_turns,
                ..
            } => {
                let mut transcript = rightkit_agent_engine_core::transcript::Transcript::new();
                transcript.replace(std::mem::take(&mut self.messages));
                let keep_recent = retained_turns as usize;
                let compactor = rightkit_agent_engine_core::Compactor::new(0, keep_recent);
                let compactor = match self.memory_block_provider.clone() {
                    Some(provider) => compactor.with_memory_block_provider(provider),
                    None => compactor,
                };
                compactor.replay_authoritative_boundary(
                    &mut transcript,
                    format!("compact-{}", seq),
                    created_at,
                    summary,
                    dropped_count,
                    self.session_id,
                    self.workspace_root,
                );
                self.messages = transcript.messages().to_vec();
            }
            ProtocolEvent::SessionContextFolded {
                start_marker,
                end_marker,
                fold,
                ..
            } => {
                apply_context_fold(&mut self.messages, &start_marker, &end_marker, fold);
            }
            ProtocolEvent::OrchestrationObservationRecorded { observation, .. } => {
                // A loop warning the model was sent as a message: put it back where the live
                // transcript had it (between the tool results that tripped it and the next call).
                if let Some(nudge) =
                    rightkit_agent_engine_core::transcript::loop_warning_nudge(&observation, seq)
                {
                    self.messages.push(nudge);
                }
            }
            ProtocolEvent::HumanSteeringInjected {
                injected_by,
                text: Some(text),
                created_at,
                ..
            } if matches!(
                injected_by.as_str(),
                "steer" | "reprompt" | "background_shell"
            ) =>
            {
                if let Some(content) =
                    rightkit_agent_engine_core::replayed_interjection(&injected_by, &text)
                {
                    self.messages.push(TranscriptMessage::user_with_attachments(
                        format!("user-{seq}"),
                        created_at,
                        content,
                        None,
                        false,
                        Vec::new(),
                    ));
                }
            }
            ProtocolEvent::HumanSteeringInjected {
                injected_by, text, ..
            } => {
                apply_rewind_marker(
                    &mut self.messages,
                    &mut self.rewound_tail,
                    &injected_by,
                    text.as_deref(),
                );
                if injected_by == "rewind" {
                    // Calls started in the rewound turns must not resurface as pending.
                    self.pending_calls.clear();
                    self.pending_ids.clear();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn finish(mut self) -> Vec<TranscriptMessage> {
        if !self.pending_calls.is_empty() {
            // A started/requested call without a durable result remains uncertain.
            // Retain its real call fact so the engine's dangling-call repair emits
            // an interrupted error before the resumed provider request.
            self.messages.push(TranscriptMessage::Assistant {
                id: format!("replay-pending-{}", self.last_seq.unwrap_or(0)),
                created_at: rightkit_agent_engine_protocol::now_iso(),
                content: String::new(),
                reasoning_content: None,
                tool_calls: self.pending_calls,
                pinned: false,
                origin: None,
            });
        }
        self.messages
    }
}

/// Apply a persisted fold boundary. Returns false rather than mutating when
/// either marker is missing or out of order, so corrupt events fail closed.
pub fn apply_context_fold(
    messages: &mut Vec<TranscriptMessage>,
    start_marker: &str,
    end_marker: &str,
    fold: TranscriptMessage,
) -> bool {
    let contains = |message: &TranscriptMessage, marker: &str| match message {
        TranscriptMessage::User { content, .. } | TranscriptMessage::System { content, .. } => {
            content.contains(marker)
        }
        _ => false,
    };
    let Some(start) = messages
        .iter()
        .position(|message| contains(message, start_marker))
    else {
        return false;
    };
    let Some(end) = messages
        .iter()
        .enumerate()
        .skip(start + 1)
        .find_map(|(index, message)| contains(message, end_marker).then_some(index))
    else {
        return false;
    };
    messages.splice(start..end, [fold]);
    true
}

/// Latest task-graph snapshot reconstructed from the event log (the last
/// `TaskGraphUpdated` wins, mirroring the live consumer).
pub fn rehydrate_tasks(events: &[EventRow]) -> Vec<rightkit_agent_engine_protocol::TaskNode> {
    let mut tasks = Vec::new();
    for row in events {
        if let Some(ProtocolEvent::TaskGraphUpdated { tasks: t, .. }) =
            decode_row_durable_event(row)
        {
            tasks = t;
        }
    }
    tasks
}

/// Whether a stored row of this kind settles the turn a partial-reply snapshot belongs to.
pub(crate) fn supersedes_partial_reply(kind: &str) -> bool {
    matches!(
        kind,
        "assistantMessageCompleted"
            | "toolCallStarted"
            | "toolApprovalRequested"
            | "toolResultAdded"
            | "sessionTurnFinished"
            | "runInterrupted"
            | "runFailed"
            | "budgetExceeded"
            | "userMessageSubmitted"
    )
}

#[cfg(test)]
mod bounded_resume_tests {
    use super::*;
    use rightkit_agent_engine_protocol::{AssistantMessagePhase, ToolCall};

    fn row(kind: &str, event: &ProtocolEvent, seq: i64) -> EventRow {
        EventRow {
            session_id: "s".into(),
            seq,
            kind: kind.into(),
            payload_json: serde_json::to_string(event).expect("event json"),
            created_at: "0".into(),
        }
    }

    fn at(seq: i64) -> String {
        format!("2026-01-01T00:00:{seq:02}Z")
    }

    fn user(seq: i64, text: &str) -> EventRow {
        let event = ProtocolEvent::UserMessageSubmitted {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            text: text.into(),
            nonce: None,
            trust: None,
            attachments: Vec::new(),
        };
        row("userMessageSubmitted", &event, seq)
    }

    fn started(seq: i64, id: &str) -> EventRow {
        let event = ProtocolEvent::ToolCallStarted {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            call: ToolCall {
                extra_content: None,
                id: id.into(),
                name: "shell".into(),
                arguments_json: "{}".into(),
            },
        };
        row("toolCallStarted", &event, seq)
    }

    fn answered(seq: i64, id: &str) -> EventRow {
        let event = ProtocolEvent::ToolResultAdded {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            result: TranscriptMessage::Tool {
                id: format!("tool-{seq}"),
                created_at: at(seq),
                tool_call_id: id.into(),
                summary: format!("result of {id}"),
                output: None,
                trust: None,
                is_error: false,
                pinned: false,
                process_id: None,
            },
        };
        row("toolResultAdded", &event, seq)
    }

    fn reply(seq: i64, text: &str) -> EventRow {
        let event = ProtocolEvent::AssistantMessageCompleted {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            message: TranscriptMessage::Assistant {
                id: format!("assistant-{seq}"),
                created_at: at(seq),
                content: text.into(),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
                origin: None,
            },
            phase: AssistantMessagePhase::Final,
        };
        row("assistantMessageCompleted", &event, seq)
    }

    fn turn_end(seq: i64) -> EventRow {
        let event = ProtocolEvent::SessionTurnFinished {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            turn_id: format!("turn-{seq}"),
            status: "completed".into(),
        };
        row("sessionTurnFinished", &event, seq)
    }

    fn log() -> Vec<EventRow> {
        vec![
            user(1, "first task"),
            started(2, "a"),
            started(3, "b"),
            answered(4, "b"),
            answered(5, "a"),
            reply(6, "done"),
            turn_end(7),
            user(8, "second task"),
            started(9, "c"),
            answered(10, "c"),
            started(11, "d"),
        ]
    }

    fn scan(rows: &[EventRow], point: Option<&ResumePoint>) -> ResumeScan {
        let mut scan = match point {
            Some(point) => ResumeScan::after("s", point),
            None => ResumeScan::new("s"),
        };
        for row in rows {
            scan.note(row);
        }
        scan
    }

    fn workspace() -> &'static std::path::Path {
        std::path::Path::new("/ws")
    }

    /// The checkpoint of `rows`, taken where the scan says one may be.
    fn checkpoint(rows: &[EventRow], visible_limit: usize) -> ResumePoint {
        let scanned = scan(rows, None);
        let (through_seq, totals) = scanned.checkpoint_at().expect("a settled turn end");
        let mut fold = ResumeFold::new(scanned.into_answered_call_ids(), "s", workspace(), None);
        for row in rows.iter().filter(|row| row.seq <= through_seq) {
            fold.push(row.clone());
        }
        let json = fold
            .state_json_with(totals, visible_limit)
            .expect("json")
            .expect("no open call");
        ResumePoint {
            through_seq,
            state: serde_json::from_str(&json).expect("state"),
        }
    }

    fn json(messages: &[TranscriptMessage]) -> String {
        serde_json::to_string(messages).expect("messages json")
    }

    #[test]
    fn a_checkpoint_and_the_tail_rebuild_what_the_whole_log_does() {
        // The open call `d` is settled, as a resume settles it before it folds.
        let mut rows = log();
        rows.push(answered(12, "d"));
        let full_scan = scan(&rows, None);
        let full_totals = full_scan.totals();
        let mut full = ResumeFold::new(full_scan.into_answered_call_ids(), "s", workspace(), None);
        for row in &rows {
            full.push(row.clone());
        }

        let point = checkpoint(&log(), usize::MAX);
        assert_eq!(point.through_seq, 7);
        let tail = &rows[7..];
        let tail_scan = scan(tail, Some(&point));
        assert_eq!(tail_scan.totals(), full_totals);
        let answered = tail_scan.into_answered_call_ids();
        let mut bounded = ResumeFold::after(answered, "s", workspace(), None, point);
        for row in tail {
            bounded.push(row.clone());
        }
        assert_eq!(bounded.last_seq, full.last_seq);
        let (full_visible, full_context, ..) = full.finish();
        let (visible, context, ..) = bounded.finish();
        assert_eq!(json(&visible), json(&full_visible));
        assert_eq!(json(&context), json(&full_context));
    }

    fn step(seq: i64, content: &str, calls: &[&str]) -> EventRow {
        let event = ProtocolEvent::AssistantStepRecorded {
            session_id: "s".into(),
            seq,
            created_at: at(seq),
            message: TranscriptMessage::Assistant {
                id: format!("assistant-{seq}"),
                created_at: at(seq),
                content: content.into(),
                reasoning_content: Some(format!("why {content}")),
                tool_calls: calls
                    .iter()
                    .map(|id| ToolCall {
                        extra_content: None,
                        id: (*id).into(),
                        name: "shell".into(),
                        arguments_json: "{}".into(),
                    })
                    .collect(),
                pinned: false,
                origin: None,
            },
            native_reasoning: Some(serde_json::json!({
                "store": "signed-thinking",
                "blocks": [{"type": "thinking", "thinking": format!("why {content}"), "signature": "S"}],
            })),
        };
        row("assistantStepRecorded", &event, seq)
    }

    #[test]
    fn a_recorded_reply_is_resumed_as_it_was_sent() {
        let rows = vec![
            user(1, "task"),
            step(2, "looking", &["a", "b"]),
            started(3, "a"),
            started(4, "b"),
            answered(5, "b"),
            answered(6, "a"),
            step(7, "done", &[]),
            reply(8, "done"),
            turn_end(9),
        ];
        let mut whole = ResumeFold::new(
            scan(&rows, None).into_answered_call_ids(),
            "s",
            workspace(),
            None,
        );
        for row in &rows {
            whole.push(row.clone());
        }
        let (visible, context, ..) = whole.finish();
        let sent: Vec<_> = context
            .iter()
            .filter_map(|message| match message {
                TranscriptMessage::Assistant {
                    content,
                    reasoning_content,
                    tool_calls,
                    ..
                } => Some((
                    content.as_str(),
                    reasoning_content.as_deref(),
                    tool_calls.iter().map(|call| call.id.as_str()).collect(),
                )),
                _ => None,
            })
            .collect();
        let expected: Vec<(&str, Option<&str>, Vec<&str>)> = vec![
            ("looking", Some("why looking"), vec!["a", "b"]),
            ("done", Some("why done"), vec![]),
        ];
        assert_eq!(sent, expected);
        assert_eq!(context.len(), 5);
        // The person still sees the answer once.
        let answers = |messages: &[TranscriptMessage]| {
            messages
                .iter()
                .filter(|message| {
                    matches!(message, TranscriptMessage::Assistant { content, .. } if content == "done")
                })
                .count()
        };
        assert_eq!(answers(&visible), 1);

        let point = checkpoint(&rows, usize::MAX);
        assert_eq!(point.state.native_reasoning.len(), 2);
        let resumed = ResumeFold::after(Default::default(), "s", workspace(), None, point);
        assert_eq!(json(&resumed.finish().1), json(&context));
    }

    #[test]
    fn a_call_of_unknown_outcome_is_never_behind_the_checkpoint() {
        let rows = vec![
            user(1, "task"),
            started(2, "a"),
            turn_end(3),
            user(4, "next"),
            turn_end(5),
        ];
        assert!(scan(&rows, None).checkpoint_at().is_none());
        // With a settled turn before it, the checkpoint stays there and the tail still has the call.
        let point = checkpoint(&log(), usize::MAX);
        let tail = scan(&log()[7..], Some(&point));
        assert!(!tail.interrupted_effects.nothing_open());
        assert!(tail.checkpoint_at().is_none());
    }

    #[test]
    fn a_row_this_build_cannot_read_keeps_the_checkpoint_before_it() {
        let mut rows = log();
        rows[7].payload_json = r#"{"$kind":"fromTheFuture"}"#.into();
        rows.truncate(8);
        rows.push(turn_end(9));
        assert_eq!(
            scan(&rows, None).checkpoint_at().map(|(seq, _)| seq),
            Some(7)
        );
    }

    #[test]
    fn a_visible_limit_drops_only_the_oldest_visible_messages() {
        let point = checkpoint(&log(), 1);
        assert_eq!(point.state.visible.len(), 1);
        assert_eq!(
            point.state.visible[0].id(),
            rightkit_agent_engine_protocol::ids::assistant_message_id(6)
        );
        assert!(point.state.context.len() > 1);
    }
}

#[cfg(test)]
mod marked_message_tests {
    use super::*;

    fn user(at: &str) -> TranscriptMessage {
        TranscriptMessage::user_with_attachments("u", at, "text", None, false, Vec::new())
    }

    #[test]
    fn a_mark_a_second_later_than_its_message_still_finds_it() {
        let messages = [user("2026-01-01T00:00:00Z"), user("2026-01-01T00:01:59Z")];
        assert_eq!(marked_message(&messages, "2026-01-01T00:01:59Z"), Some(1));
        assert_eq!(marked_message(&messages, "2026-01-01T00:02:00Z"), Some(1));
        assert_eq!(marked_message(&messages, "2026-01-01T00:00:00Z"), Some(0));
        assert_eq!(marked_message(&messages, "2026-01-01T00:00:30Z"), None);
    }
}

#[cfg(test)]
mod resume_state_format_tests {
    use super::resume_state_format;

    #[test]
    fn another_server_version_does_not_use_this_ones_state() {
        assert_ne!(resume_state_format("0.7.1"), resume_state_format("0.7.2"));
    }
}
