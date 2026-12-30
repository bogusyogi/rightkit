//! File lifecycle tool and its optional test-change notes.

use crate::context::ToolContext;
use crate::file_service::{execute_batch, execute_one, FileOperation};
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_policy::CapabilityClass;
use serde_json::{json, Value};
use std::path::Path;

/// Policy-aware filesystem lifecycle operations. This extends the existing
/// session-owned receipt/lock service instead of creating a second filesystem
/// abstraction. All path arguments are resolved through the same canonical
/// workspace boundary used by `read_file` and `write_file`.
pub struct FileLifecycleTool;

#[async_trait::async_trait]
impl Tool for FileLifecycleTool {
    fn name(&self) -> &str {
        "file_service"
    }

    fn description(&self) -> &str {
        "Typed workspace filesystem lifecycle: stat, mkdir, copy, move, trash/delete, or conflict-checked batch. Canonical path, symlink, overwrite, receipt, and workspace-boundary checks apply."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": { "type": "string", "enum": ["stat", "mkdir", "copy", "move", "trash", "delete", "batch"] },
                "path": { "type": "string" },
                "destination": { "type": "string" },
                "overwrite": { "type": "boolean", "default": false },
                "recursive": { "type": "boolean", "default": false },
                "operations": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "type": "object" }
                }
            }
        })
    }

    fn capability_class_for(&self, args: &Value) -> Option<CapabilityClass> {
        if args
            .get("operation")
            .or_else(|| args.get("action"))
            .and_then(Value::as_str)
            == Some("stat")
        {
            Some(CapabilityClass::ReadFile)
        } else if matches!(
            args.get("operation")
                .or_else(|| args.get("action"))
                .and_then(Value::as_str),
            Some("trash" | "delete")
        ) {
            Some(CapabilityClass::Destructive)
        } else {
            Some(CapabilityClass::WriteFile)
        }
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        args.get("path")
            .and_then(Value::as_str)
            .and_then(|path| crate::durable_write::repository_policy_kind(Path::new(path)))
            .or_else(|| {
                args.get("destination")
                    .and_then(Value::as_str)
                    .and_then(|path| crate::durable_write::repository_policy_kind(Path::new(path)))
            })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match FileOperation::parse(&args) {
            Ok(operation) => operation,
            Err(error) => return ToolResult::error(error),
        };
        if operation.operation == "batch" {
            return execute_batch(&args, ctx);
        }
        match execute_one(&operation, ctx, removal_notes) {
            Ok((content, mutations)) => ToolResult::ok(content).with_mutations(mutations),
            Err(error) => ToolResult::error(error),
        }
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

fn removal_notes(path: &Path) -> impl FnOnce(&mut String, &Path) {
    let before = crate::test_change_flag::content_before_removal(path);
    move |message, path| crate::test_change_flag::annotate(message, path, before.as_deref(), None)
}

#[cfg(test)]
mod tests;
