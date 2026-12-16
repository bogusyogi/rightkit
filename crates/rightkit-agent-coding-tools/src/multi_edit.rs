//! `multi_edit` — apply several `edit_file`-style edits to one file atomically
//! (Claude-Code `MultiEdit` parity).
//!
//! Edits are applied in order to an in-memory copy; each `old_string` must match
//! the *current* (post-previous-edits) content, be unique unless `replace_all`,
//! and the whole batch is written back only if every edit succeeds. Either the
//! file ends up with all edits applied, or it is left untouched with an error —
//! never a partial write.

use crate::context::ToolContext;
use crate::edit_helpers::{apply_single_edit, apply_single_edit_counted};
use crate::tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_engine_history::unified_diff;
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use serde_json::{json, Value};

pub struct MultiEditTool;

#[async_trait::async_trait]
impl Tool for MultiEditTool {
    fn name(&self) -> &str {
        "multi_edit"
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }
    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        crate::durable_write::path_arg_kind(args)
    }

    fn description(&self) -> &str {
        if crate::tool_options::edit_file_newer() && crate::tool_options::edit_read_discipline() {
            return "Apply multiple edits atomically to one file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. With no exact match for an old_string, a whitespace- or punctuation-tolerant match is used. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim. All succeed or none written.";
        }
        if crate::tool_options::edit_file_newer() {
            return "Apply multiple edits atomically to one file. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. With no exact match for an old_string, a whitespace- or punctuation-tolerant match is used. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim. All succeed or none written.";
        }
        if crate::tool_options::edit_read_discipline() {
            return "Apply multiple edits atomically to one file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. All succeed or none written.";
        }
        "Apply multiple edits atomically to one file. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. All succeed or none written."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path", "edits"],
            "properties": {
                "path": { "type": "string", "description": "File to edit (relative to workspace or absolute)" },
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "required": ["old_string", "new_string"],
                        "properties": {
                            "old_string": { "type": "string" },
                            "new_string": { "type": "string" },
                            "replace_all": { "type": "boolean", "description": "Replace every occurrence (default false)" }
                        }
                    }
                }
            }
        })
    }

    fn write_targets(&self, args: &Value, ctx: &ToolContext) -> Vec<std::path::PathBuf> {
        args["path"]
            .as_str()
            .and_then(|path| crate::read_file::resolve_in_workspace(path, &ctx.workspace_root).ok())
            .into_iter()
            .collect()
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match args["path"].as_str() {
            Some(p) => p,
            None => return ToolResult::error("Missing required argument: path"),
        };
        let edits = match args["edits"].as_array() {
            Some(e) if !e.is_empty() => e,
            _ => return ToolResult::error("`edits` must be a non-empty array."),
        };

        let path = match crate::read_file::resolve_in_workspace(path_str, &ctx.workspace_root) {
            Ok(p) => p,
            Err(e) => return ToolResult::error(e),
        };
        if let Err(error) = crate::durable_write::require_path_authorization(&path, ctx) {
            return ToolResult::error(error);
        }
        if let Err(error) =
            crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Write)
        {
            return ToolResult::error(error);
        }
        if let Err(error) =
            crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read)
        {
            return ToolResult::error(error);
        }

        // Evaluate the canonical workspace-relative target, as write_file does, so a symlink alias
        // or a `..` spelling cannot hide a protected file from the policy rules.
        let policy_path = crate::read_file::policy_target_path(&path, &ctx.workspace_root);
        let engine = PermissionEngine::new();
        let verdict = engine.evaluate(
            CapabilityClass::WriteFile,
            ctx.permission_mode,
            ctx.workspace_trust,
            Some(&policy_path),
            false,
        );
        if verdict.decision == PermissionDecision::Deny {
            return ToolResult::error(format!(
                "Permission denied: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }
        // Test-file protection guards existing test text; with host option
        // `edit_test_file_additions` insert-only edits keep all of it.
        let test_addition = crate::tool_options::edit_test_file_additions()
            && verdict.policy_source == "test-file:protected"
            && crate::edit_helpers::edits_only_insert(edits);
        if verdict.decision == PermissionDecision::Ask && !test_addition {
            return ToolResult::error(format!(
                "Tool requires approval before proceeding: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }
        let newer = crate::tool_options::edit_file_newer();
        let discipline = crate::tool_options::edit_read_discipline();
        if let Some(refusal) = crate::edit_helpers::oversize_refusal(&path) {
            return ToolResult::error(refusal);
        }

        // With no read receipt, the revision is taken BEFORE the content is read, so the write is
        // refused if the file changed in between.
        let observed = if discipline {
            ctx.file_service.observe_when_unread(&path)
        } else {
            None
        };
        let original = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                return ToolResult::error(format!(
                    "Cannot read '{}': {} (use write_file to create a new file)",
                    path.display(),
                    e
                ))
            }
        };

        let mut content = original.clone();
        let mut hashline_validated = false;
        // Anchored: every edit was located in the current text by a HashLine anchor or by an exact
        // old_string match (never a tolerant one). `exact_text`: every edit matched exact text.
        let mut all_anchored = true;
        let mut exact_text = true;
        for (i, edit) in edits.iter().enumerate() {
            let (old_string, new_string) = if newer {
                // A missing or non-string field is an error, never "": an absent new_string must
                // not turn into a silent deletion of the matched text.
                let Some(old_string) = edit["old_string"].as_str() else {
                    return ToolResult::error(format!(
                        "edits[{i}]: missing required field old_string"
                    ));
                };
                let Some(new_string) = edit["new_string"].as_str() else {
                    return ToolResult::error(format!(
                        "edits[{i}]: missing required field new_string"
                    ));
                };
                (old_string, new_string)
            } else {
                (
                    edit["old_string"].as_str().unwrap_or(""),
                    edit["new_string"].as_str().unwrap_or(""),
                )
            };
            let replace_all = edit["replace_all"].as_bool().unwrap_or(false);

            if old_string.is_empty() {
                return ToolResult::error(format!("edits[{i}].old_string is empty."));
            }
            if old_string == new_string {
                return ToolResult::error(format!(
                    "edits[{i}].old_string and new_string are identical."
                ));
            }
            content = match crate::read_file::resolve_hashline_block(old_string, &content) {
                Ok(Some(anchor)) => {
                    hashline_validated = true;
                    exact_text = false;
                    crate::read_file::replace_hashline_block(&content, &anchor, new_string)
                }
                Ok(None) => match apply_single_edit_counted(
                    &content,
                    old_string,
                    new_string,
                    replace_all,
                    &format!("edits[{i}] (after applying {i} earlier edit(s)); no changes written"),
                ) {
                    Ok((c, _, rung)) => {
                        all_anchored &= rung.is_none();
                        exact_text &= rung.is_none();
                        c
                    }
                    Err(e) => return ToolResult::error(e),
                },
                Err(e) => return ToolResult::error(format!("edits[{i}]: {e}")),
            };
        }

        // Insert-only edits of a test file keep the existing text only when every match was exact.
        if verdict.decision == PermissionDecision::Ask && !exact_text {
            return ToolResult::error(format!(
                "Tool requires approval before proceeding: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }

        // The restore point was written by the engine before this call ran
        // (`write_targets`, sessions rule 41).

        // EFX-2: the receipt is stored before the file is touched. If it cannot be stored the
        // effect is not attempted, because a crash could not then be told from a finished write.
        let receipt_id = match crate::effect_receipt_store::begin_effect(
            &ctx.session_id,
            vec![path.clone()],
            "multi_edit begun",
        )
        .await
        {
            Ok(id) => id,
            Err(error) => {
                return ToolResult::error(format!(
                    "'{}' was not changed: its effect receipt could not be stored first ({error}).",
                    path.display()
                ))
            }
        };
        match ctx.file_service.write_with_receipt_intent_from(
            crate::file_service::MutationIntentKind::Update,
            &path,
            content.as_bytes(),
            if discipline {
                all_anchored
            } else {
                hashline_validated
            },
            observed.as_ref(),
        ) {
            Ok(_) => {
                let diff = unified_diff(&original, &content, path_str);
                let mut msg = format!(
                    "Edited '{}': applied {} edit(s) ({} → {} bytes).",
                    path.display(),
                    edits.len(),
                    original.len(),
                    content.len()
                );
                // The id `undo_edit` takes as `target_receipt_id` to refuse unwinding past a later change.
                msg.push_str(&format!(" Effect receipt {receipt_id}."));
                if !diff.is_empty() {
                    msg.push_str(&format!("\n```diff\n{diff}```"));
                }
                let mutation = WorkspaceMutation {
                    path: path.clone(),
                    kind: WorkspaceMutationKind::Modified,
                    previous_content: Some(original),
                };
                crate::effect_receipt_store::finish_effect(
                    &ctx.session_id,
                    receipt_id,
                    diff,
                    crate::effect_receipt_store::EffectResult::Success,
                )
                .await;
                crate::lsp_notify::document_mutated(&ctx.workspace_root, &path).await;
                ToolResult::ok(msg).with_mutations(vec![mutation])
            }
            Err(e) => {
                crate::effect_receipt_store::finish_effect(
                    &ctx.session_id,
                    receipt_id,
                    format!("multi_edit failed: {e}"),
                    crate::effect_receipt_store::EffectResult::Error(e.to_string()),
                )
                .await;
                ToolResult::error(format!("Failed to write '{}': {}", path.display(), e))
            }
        }
    }

    async fn preview(&self, args: &Value, ctx: &ToolContext) -> Option<String> {
        let path_str = args["path"].as_str()?;
        let edits = args["edits"].as_array().filter(|e| !e.is_empty())?;
        let path = crate::read_file::resolve_in_workspace(path_str, &ctx.workspace_root).ok()?;
        let original = std::fs::read_to_string(&path).ok()?;
        let mut content = original.clone();
        for edit in edits {
            let old_string = edit["old_string"].as_str().unwrap_or("");
            let new_string = edit["new_string"].as_str().unwrap_or("");
            let replace_all = edit["replace_all"].as_bool().unwrap_or(false);
            content = match crate::read_file::resolve_hashline_block(old_string, &content).ok()? {
                Some(anchor) => {
                    crate::read_file::replace_hashline_block(&content, &anchor, new_string)
                }
                None => apply_single_edit(&content, old_string, new_string, replace_all, "preview")
                    .ok()?,
            };
        }
        let diff = unified_diff(&original, &content, path_str);
        (!diff.is_empty()).then_some(diff)
    }
}
