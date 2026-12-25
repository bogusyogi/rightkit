//! memory_save — the model-facing WRITE path into sealed memory backend.
//! The read side is wired through scoped, receipt-bearing injection at every message
//! path plus the turn-0 <workspace_memory> block. Without this tool the store only grows
//! through record_run — the model has no way to persist a fact on purpose.

use crate::backend::{
    normalize_scope, path_to_scope, MemoryBackend, MemoryTier, SaveOutcome, SavedMemory,
};
use rightkit_agent_coding_tools::context::ToolContext;
use rightkit_agent_coding_tools::{Tool, ToolResult};
use serde_json::Value;
use std::sync::Arc;

pub const MAX_MEMORY_NAME_BYTES: usize = 128;
pub const MAX_MEMORY_CONTENT_BYTES: usize = 8192;

pub struct MemorySaveTool {
    memory: Arc<dyn MemoryBackend>,
    /// `None` for a host that keeps no provenance table.
    provenance: Option<crate::memory_provenance::MemoryProvenanceStore>,
    workspace_scope: String,
}

impl MemorySaveTool {
    pub fn new(
        memory: Arc<dyn MemoryBackend>,
        provenance: crate::memory_provenance::MemoryProvenanceStore,
        workspace_root: &str,
    ) -> Self {
        Self {
            provenance: Some(provenance),
            ..Self::without_provenance(memory, workspace_root)
        }
    }

    /// For a host that keeps no provenance table (contract rules 16 and 45): the same checks, and
    /// nothing is recorded about where a saved memory came from.
    pub fn without_provenance(memory: Arc<dyn MemoryBackend>, workspace_root: &str) -> Self {
        Self {
            memory,
            provenance: None,
            workspace_scope: path_to_scope(workspace_root),
        }
    }
}

#[async_trait::async_trait]
impl Tool for MemorySaveTool {
    fn name(&self) -> &str {
        "memory_save"
    }

    fn description(&self) -> &str {
        "Save a durable memory to the cross-session memory store. Use for facts worth \
         recalling in future sessions: decisions, conventions, gotchas, environment quirks. \
         Saved memories are retrieved automatically when relevant."
    }

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_MEMORY_NAME_BYTES,
                    "description": "Short kebab-case identifier for the memory"
                },
                "content": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_MEMORY_CONTENT_BYTES,
                    "description": "The fact to remember, written to stand alone"
                },
                "scope": {
                    "type": "string",
                    "enum": ["workspace", "global"],
                    "description": "workspace (default): recalled in this workspace only; global: recalled everywhere"
                }
            },
            "required": ["name", "content"]
        })
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        // Mutates durable state; WriteFile is the closest mutation class so gating
        // never depends on name inference.
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }

    fn durable_write_kind(
        &self,
        _args: &serde_json::Value,
    ) -> Option<rightkit_agent_policy::DurableWriteKind> {
        Some(rightkit_agent_policy::DurableWriteKind::Memory)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if !rightkit_agent_policy::memory_write_is_authorized(
            &ctx.content_provenance,
            ctx.durable_write_approved,
        ) {
            let origin = ctx.content_provenance.origin.label();
            let source = &ctx.content_provenance.source;
            return ToolResult::error(if self.provenance.is_some() {
                format!("memory_save requires operator approval because this write is influenced by {origin} content from '{source}'")
            } else {
                format!("memory_save refuses this write: it is influenced by {origin} content from '{source}', and Membrane stores no memory provenance yet; it needs the operator's approval of this call")
            });
        }
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if name.is_empty() || content.is_empty() {
            return ToolResult::error("memory_save requires non-empty 'name' and 'content'");
        }
        if name.len() > MAX_MEMORY_NAME_BYTES {
            return ToolResult::error(format!(
                "memory_save 'name' exceeds {MAX_MEMORY_NAME_BYTES} bytes"
            ));
        }
        if content.len() > MAX_MEMORY_CONTENT_BYTES {
            return ToolResult::error(format!(
                "memory_save 'content' exceeds {MAX_MEMORY_CONTENT_BYTES} bytes"
            ));
        }
        let scope = match args.get("scope").and_then(Value::as_str) {
            Some("global") => "global",
            None | Some("workspace") => self.workspace_scope.as_str(),
            Some(_) => {
                return ToolResult::error(
                    "memory_save 'scope' must be 'workspace' (default) or explicit 'global'",
                )
            }
        };
        let request_context = crate::api_memright::current_memory_call_context();
        let cancellation = request_context.cancellation().child_token();
        let cancel_watcher = ctx.cancel_rx.clone().map(|mut cancel_rx| {
            let cancellation = cancellation.clone();
            tokio::spawn(async move {
                loop {
                    match cancel_rx.changed().await {
                        Ok(()) if *cancel_rx.borrow() => {
                            cancellation.cancel();
                            break;
                        }
                        Ok(()) => {}
                        Err(_) => break,
                    }
                }
            })
        });
        let context = request_context.with_cancellation(cancellation);
        let result = match &self.provenance {
            Some(store) => {
                let id = format!("{}/{}", normalize_scope(scope), name);
                let provenance =
                    crate::memory_provenance::MemoryCausalProvenance::from_tool_context(
                        &ctx.content_provenance,
                        &ctx.session_id,
                        ctx.durable_write_approved,
                    );
                let write = store.write_with_backend(context, &id, &provenance, |context| {
                    let context = context.clone();
                    async move {
                        self.memory
                            .save(&context, name, content, scope, MemoryTier::Semantic)
                            .await
                    }
                });
                write.await
            }
            None => self
                .memory
                .save(&context, name, content, scope, MemoryTier::Semantic)
                .await
                .map_err(|error| error.to_string()),
        };
        if let Some(task) = cancel_watcher {
            task.abort();
        }
        if ctx.cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            return ToolResult::error("memory_save cancelled");
        }
        match result {
            Ok(saved) => match outcome_message(&saved, name) {
                Ok(message) => ToolResult::ok(message),
                Err(message) => ToolResult::error(message),
            },
            Err(error) => ToolResult::error(format!("memory_save failed: {error}")),
        }
    }
}

/// `Err` when the new text was not stored.
pub fn outcome_message(saved: &SavedMemory, name: &str) -> Result<String, String> {
    let id = &saved.id;
    match saved.outcome {
        SaveOutcome::Stored => Ok(saved_message(id, name)),
        SaveOutcome::AlreadySubmitted => Ok(format!(
            "this exact text was already submitted as memory {id}; nothing was written, so any \
             later change to that memory still stands"
        )),
        SaveOutcome::OlderKept => Err(format!(
            "not saved: an older near-identical memory exists, {id}, and was kept unchanged; \
             delete it first to store this text"
        )),
    }
}

/// A backend that places the memory answers `<scope>/<name>` or Membrane's
/// `<scope>/agent_push_<hash>`; report that scope and tier. An id of any other shape is reported
/// alone.
fn saved_message(id: &str, name: &str) -> String {
    let named = id
        .strip_suffix(name)
        .and_then(|rest| rest.strip_suffix('/'));
    match named.or_else(|| id.split_once("/agent_push_").map(|(scope, _)| scope)) {
        Some(scope) => format!("saved memory {id} (scope {scope}, tier semantic)"),
        None => format!("saved memory {id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{outcome_message, saved_message, SaveOutcome, SavedMemory};

    #[test]
    fn a_repeat_or_older_memory_is_reported_plainly() {
        let saved = |outcome| SavedMemory {
            id: "D--work/agent_push_0f3a".into(),
            outcome,
        };
        assert_eq!(
            outcome_message(&saved(SaveOutcome::Stored), "deploy").unwrap(),
            "saved memory D--work/agent_push_0f3a (scope D--work, tier semantic)"
        );
        assert!(
            outcome_message(&saved(SaveOutcome::AlreadySubmitted), "deploy")
                .unwrap()
                .contains("nothing was written")
        );
        assert!(outcome_message(&saved(SaveOutcome::OlderKept), "deploy")
            .unwrap_err()
            .contains("older near-identical memory exists"));
    }

    #[test]
    fn the_saved_message_names_the_stored_scope_and_tier() {
        assert_eq!(
            saved_message("D--work/deploy", "deploy"),
            "saved memory D--work/deploy (scope D--work, tier semantic)"
        );
        assert_eq!(saved_message("42", "deploy"), "saved memory 42");
    }
}
