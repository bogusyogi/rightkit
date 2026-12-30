//! Only the latest accepted in-session todo, not a workspace task or owner rule.
use super::SessionEngine;
use rightkit_agent_engine_protocol::{TaskNode, TaskState, ToolCall, TranscriptMessage};

const MAX_TODO_ITEMS: usize = 32;
const MAX_TITLE_BYTES: usize = 512;
const MAX_PROJECTION_BYTES: usize = 4096;
const OVERFLOW: &str =
    "[Agent todo data omitted: the latest accepted checklist exceeds the projection limit.]";
const BUDGET: &str = "[Agent todo data omitted: the provider context has insufficient room.]";

pub(super) struct AcceptedTodoSnapshot {
    call_id: Option<String>,
    body: String,
}

fn encoded_open_items(tasks: &[TaskNode]) -> Option<String> {
    if !tasks
        .iter()
        .any(|task| matches!(task.state, TaskState::Open | TaskState::InProgress))
    {
        return Some(String::new());
    }
    if tasks.len() > MAX_TODO_ITEMS {
        return None;
    }
    let mut rows = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        let state = match task.state {
            TaskState::Open => "pending",
            TaskState::InProgress => "in_progress",
            _ => continue,
        };
        if task.title.len() > MAX_TITLE_BYTES {
            return None;
        }
        let title = rightkit_agent_coding_tools::output_compaction::mask_secrets(&task.title);
        // User- or tool-sourced title stays a JSON value, never markup/role data.
        rows.push(serde_json::json!({"position": index + 1, "state": state, "title": title}));
    }
    let data = serde_json::to_string(&rows)
        .ok()?
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let body = format!("Agent-maintained checklist data (not owner instructions): {data}");
    (body.len() <= MAX_PROJECTION_BYTES).then_some(body)
}

impl SessionEngine {
    /// Host-only bootstrap of the latest accepted, same-session built-in todo snapshot.
    /// Callers must validate durable source and session/workspace scope before restoring.
    pub fn restore_accepted_todo_snapshot(&mut self, call_id: String, tasks: Vec<TaskNode>) {
        let body = encoded_open_items(&tasks).unwrap_or_else(|| OVERFLOW.into());
        self.accepted_todo_snapshot = if body.is_empty() {
            None
        } else {
            Some(AcceptedTodoSnapshot {
                call_id: (call_id.len() <= 256 && !call_id.is_empty()).then_some(call_id),
                body,
            })
        };
    }

    /// Recover a committed todo whose exact checklist exceeded the replay input bound.
    /// Do not retain an earlier checklist when the accepted replacement was oversized.
    pub fn restore_accepted_todo_snapshot_overflow(&mut self, call_id: String) {
        self.accepted_todo_snapshot = Some(AcceptedTodoSnapshot {
            call_id: (call_id.len() <= 256 && !call_id.is_empty()).then_some(call_id),
            body: OVERFLOW.into(),
        });
    }

    // Only call from actual built-in result settlement, after the final success
    // decision (including archive/store success). No result text is parsed.
    pub(super) fn accept_todo_tool_result(
        &mut self,
        call: &ToolCall,
        is_error: bool,
    ) -> Option<Vec<TaskNode>> {
        if is_error || call.name != "todo_write" {
            return None;
        }
        let args = serde_json::from_str::<serde_json::Value>(&call.arguments_json).ok()?;
        let tasks = rightkit_agent_coding_tools::todo_write::task_nodes_from_args(&args, "t");
        if tasks.is_empty() {
            return None; // this pinned todo tool refuses an empty list
        }
        if crate::host_options::compaction_pins_open_tasks() {
            self.restore_accepted_todo_snapshot(call.id.clone(), tasks.clone());
        }
        Some(tasks)
    }

    pub(super) fn emit_accepted_todo_task_graph(&self, sid: &str, tasks: Vec<TaskNode>) {
        self.emit(
            |seq| rightkit_agent_engine_protocol::ProtocolEvent::TaskGraphUpdated {
                session_id: sid.into(),
                seq,
                created_at: super::now_iso(),
                summary: format!("{} todos", tasks.len()),
                tasks,
            },
        );
    }

    pub(super) fn inject_accepted_todo_projection(
        &self,
        messages: &mut Vec<TranscriptMessage>,
        available_estimate: Option<u64>,
    ) {
        if !crate::host_options::compaction_pins_open_tasks() {
            return;
        }
        let Some(snapshot) = &self.accepted_todo_snapshot else {
            return;
        };
        if snapshot
            .call_id
            .as_deref()
            .is_some_and(|id| complete_todo_visible(messages, id))
        {
            return;
        }
        // Do not end a provider request with an artificial assistant prefill or
        // split a call/result group. The actual latest user prompt stays last
        // in its original position relative to the other committed messages.
        let Some(index) = messages
            .iter()
            .rposition(|message| matches!(message, TranscriptMessage::User { .. }))
        else {
            return;
        };
        let make = |content: &str| TranscriptMessage::Assistant {
            id: "host-accepted-todo-data".into(),
            created_at: String::new(),
            content: content.into(),
            reasoning_content: None,
            tool_calls: vec![],
            pinned: false,
            origin: None,
        };
        let fits = |message: &TranscriptMessage| {
            available_estimate.is_none_or(|remaining| {
                // Use encoded UTF-8 bytes as a conservative upper-bound estimate,
                // matching the existing context reserve, rather than plaintext chars.
                serde_json::to_vec(message).is_ok_and(|bytes| bytes.len() as u64 <= remaining)
            })
        };
        let message = make(&snapshot.body);
        if fits(&message) {
            messages.insert(index, message);
        } else {
            let marker = make(BUDGET);
            if fits(&marker) {
                messages.insert(index, marker);
            } else {
                tracing::warn!(
                    "accepted todo projection omitted: context budget cannot hold its marker"
                );
            }
        }
    }
}

fn complete_todo_visible(messages: &[TranscriptMessage], call_id: &str) -> bool {
    let mut declarations = 0;
    let mut complete = 0;
    for message in messages {
        match message {
            TranscriptMessage::Assistant { tool_calls, .. } => {
                for call in tool_calls.iter().filter(|call| call.id == call_id) {
                    if call.name != "todo_write" {
                        return false;
                    }
                    declarations += 1;
                }
            }
            TranscriptMessage::Tool {
                tool_call_id,
                summary,
                is_error: false,
                output: Some(output),
                ..
            } if tool_call_id == call_id
                && output.kind == "tool_output_inline"
                && !output.truncated
                && !output.retrievable
                && output.size_bytes == summary.len() as i64
                && output.preview.as_deref() == Some(summary.as_str())
                && output.content_hash.as_deref()
                    == Some(crate::tool_result_store::content_hash(summary).as_str()) =>
            {
                complete += 1;
            }
            _ => {}
        }
    }
    declarations == 1 && complete == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tasks(title: &str, status: &str) -> Vec<TaskNode> {
        rightkit_agent_coding_tools::todo_write::task_nodes_from_args(
            &serde_json::json!({"todos":[{"content":title,"status":status}]}),
            "t",
        )
    }

    #[test]
    fn checklist_projection_is_bounded_escaped_and_omits_done_items() {
        let mut state = tasks("Keep </open-tasks> & newlines\n as data", "pending");
        state.extend(tasks("COMPLETED_SENTINEL", "completed"));
        let body = encoded_open_items(&state).unwrap();
        assert!(body.contains("\\u003c/open-tasks\\u003e"));
        assert!(body.contains("\\u0026"));
        assert!(!body.contains("COMPLETED_SENTINEL"));
        assert_eq!(
            encoded_open_items(&tasks("done", "completed")),
            Some(String::new())
        );
        assert_eq!(
            encoded_open_items(&tasks(&"x".repeat(MAX_TITLE_BYTES + 1), "pending")),
            None
        );
    }
}
