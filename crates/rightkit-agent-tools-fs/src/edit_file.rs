//! `edit_file` — semantic find-and-replace edit (Claude-Code `FileEdit` parity).
//!
//! Replaces an exact `old_string` with `new_string` in a file. Unlike a blind
//! overwrite (`write_file`) or a positional patch (`apply_patch`), this is the
//! reliable agent edit primitive: the match must be **unique** (or `replace_all`
//! must be set), so an edit can never silently land in the wrong place, and the
//! tool fails loudly with an actionable message when the target is missing or
//! ambiguous. Line endings and surrounding bytes are preserved verbatim.

use crate::context::ToolContext;
use crate::edit_helpers::{apply_single_edit, apply_single_edit_counted};
use crate::tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_engine_history::unified_diff;
use rightkit_agent_policy::{
    CapabilityClass, PermissionDecision, PermissionEngine, PermissionVerdict,
};
use serde_json::{json, Value};

pub struct EditFileTool;

const PLAIN_READ_DESCRIPTION: &str = "Replace exact substring in a file. Copy old_string as file text, without the line numbers read_file prints. An exact match needs no prior read; an inexact (tolerant) match needs the whole file read with read_file first. old_string must be unique unless replace_all=true. With no exact match, a whitespace- or punctuation-tolerant match is used and the result says so. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim.";
const LINE_FORM_DESCRIPTION: &str = "Change a file, by line or by text. By line: tag (from the latest read_file, symbol search or edit of the file), start_line, end_line and new_string replace those lines; new_string '' deletes them; end_line = start_line - 1 inserts before start_line. The lines must have been read in this session, and a stale tag is refused with the current lines. By text: old_string is replaced by new_string; copy it as file text, without the line prefixes read_file prints; it must be unique unless replace_all=true and needs no prior read when it matches exactly. The result gives the file's new tag. Line endings are kept.";

/// Everything an edit of `path_str` must pass before the file is read: the workspace boundary, the
/// durable-write rule, the write and read deny globs and the permission policy. The caller handles
/// an `Ask` verdict.
pub(crate) fn authorize_edit(
    path_str: &str,
    ctx: &ToolContext,
) -> Result<(std::path::PathBuf, PermissionVerdict), Box<ToolResult>> {
    let path = crate::read_file::resolve_for(path_str, ctx, crate::read_file::PathAccess::Write)
        .map_err(refused)?;
    crate::durable_write::require_path_authorization(&path, ctx).map_err(refused)?;
    crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Write)
        .map_err(refused)?;
    crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read)
        .map_err(refused)?;

    // Permission check (same as write_file: this mutates the workspace). Evaluate the
    // resolved, canonical workspace-relative target, not the raw caller string, so a symlink
    // alias or a `..` spelling cannot hide a protected (e.g. test) file from the policy rules.
    let policy_path = crate::read_file::policy_target_path(&path, &ctx.workspace_root);
    let verdict = PermissionEngine::new().evaluate(
        CapabilityClass::WriteFile,
        ctx.permission_mode,
        ctx.workspace_trust,
        Some(&policy_path),
        false,
    );
    if verdict.decision == PermissionDecision::Deny {
        return Err(refused(format!(
            "Permission denied: {} (policy: {})",
            verdict.reason, verdict.policy_source
        )));
    }
    Ok((path, verdict))
}

/// Boxed: a `ToolResult` is large.
fn refused(message: String) -> Box<ToolResult> {
    Box::new(ToolResult::error(message))
}

#[async_trait::async_trait]
impl Tool for EditFileTool {
    fn name(&self) -> &str {
        "edit_file"
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }
    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        crate::durable_write::path_arg_kind(args)
    }

    fn description(&self) -> &str {
        if crate::harness_options::line_edit() {
            return LINE_FORM_DESCRIPTION;
        }
        if crate::harness_options::read_plain() {
            return PLAIN_READ_DESCRIPTION;
        }
        if crate::tool_options::edit_file_newer() && crate::tool_options::edit_read_discipline() {
            return "Replace exact substring in a file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true. With no exact match, a whitespace- or punctuation-tolerant match is used and the result says so. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim.";
        }
        if crate::tool_options::edit_file_newer() {
            return "Replace exact substring in a file. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true. With no exact match, a whitespace- or punctuation-tolerant match is used and the result says so. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim.";
        }
        if crate::tool_options::edit_read_discipline() {
            return "Replace exact substring in a file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true.";
        }
        "Replace exact substring in a file. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true."
    }

    fn input_schema(&self) -> Value {
        if crate::harness_options::line_edit() {
            return json!({
                "type": "object",
                "required": ["path", "new_string"],
                "properties": {
                    "path": { "type": "string", "description": "File to edit (relative to workspace or absolute)" },
                    "tag": { "type": "string", "description": "By line: the file's version tag" },
                    "start_line": { "type": "integer", "description": "By line: first line to replace (1-based)" },
                    "end_line": { "type": "integer", "description": "By line: last line to replace (default start_line)" },
                    "old_string": { "type": "string", "description": "By text: exact text to replace (unique unless replace_all)" },
                    "new_string": { "type": "string", "description": "Replacement text" },
                    "replace_all": { "type": "boolean", "description": "By text: replace every occurrence (default false)" }
                }
            });
        }
        json!({
            "type": "object",
            "required": ["path", "old_string", "new_string"],
            "properties": {
                "path": { "type": "string", "description": "File to edit (relative to workspace or absolute)" },
                "old_string": { "type": "string", "description": "Exact text to replace (unique unless replace_all)" },
                "new_string": { "type": "string", "description": "Replacement text" },
                "replace_all": { "type": "boolean", "description": "Replace every occurrence (default false)" }
            }
        })
    }

    fn write_targets(&self, args: &Value, ctx: &ToolContext) -> Vec<std::path::PathBuf> {
        args["path"]
            .as_str()
            .and_then(|path| {
                crate::read_file::resolve_for(path, ctx, crate::read_file::PathAccess::Write).ok()
            })
            .into_iter()
            .collect()
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if crate::harness_options::line_edit() && crate::line_edit::is_line_form(&args) {
            return crate::line_edit::execute(&args, ctx).await;
        }
        let path_str = match args["path"].as_str() {
            Some(p) => p,
            None => return ToolResult::error("Missing required argument: path"),
        };
        let old_string = match args["old_string"].as_str() {
            Some(s) => s,
            None => return ToolResult::error("Missing required argument: old_string"),
        };
        let new_string = match args["new_string"].as_str() {
            Some(s) => s,
            None => return ToolResult::error("Missing required argument: new_string"),
        };
        let replace_all = args["replace_all"].as_bool().unwrap_or(false);

        if old_string.is_empty() {
            return ToolResult::error(
                "old_string is empty. To create a new file use write_file; edit_file changes existing text.",
            );
        }
        if old_string == new_string {
            return ToolResult::error(
                "old_string and new_string are identical — nothing to change.",
            );
        }

        let (path, verdict) = match authorize_edit(path_str, ctx) {
            Ok(authorized) => authorized,
            Err(refusal) => return *refusal,
        };
        // Test-file protection guards existing test text; with host option
        // `edit_test_file_additions` an insert-only edit keeps all of it.
        let test_addition = crate::tool_options::edit_test_file_additions()
            && verdict.policy_source == "test-file:protected"
            && crate::edit_helpers::edit_only_inserts(old_string, new_string, replace_all);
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
        let content = match ctx.file_service.read_approved_text(&path) {
            Ok(c) => c,
            Err(e) if newer => {
                let hint = match e.kind() {
                    std::io::ErrorKind::NotFound => " (use write_file to create a new file)",
                    std::io::ErrorKind::InvalidData => {
                        " (the file is not UTF-8 text, which edit_file cannot edit; to replace it whole, read_file it, then write_file; read_file shows such a file lossily, so rewriting it from what was read replaces the original bytes)"
                    }
                    _ => "",
                };
                return ToolResult::error(format!("Cannot read '{}': {e}{hint}", path.display()));
            }
            Err(e) => {
                return ToolResult::error(format!(
                    "Cannot read '{}': {} (use write_file to create a new file)",
                    path.display(),
                    e
                ))
            }
        };

        // `anchored`: the edit was located in the current text by a HashLine anchor or, with host
        // option `edit_read_discipline`, by an exact old_string match. `exact_text`: the plain text
        // path matched exactly (not a HashLine block and not a tolerant match).
        let (updated, matches, tolerant_rung, anchored, exact_text) =
            match crate::read_file::resolve_hashline_block(old_string, &content) {
                Ok(Some(anchor)) => (
                    crate::read_file::replace_hashline_block(&content, &anchor, new_string),
                    1,
                    None,
                    true,
                    false,
                ),
                Ok(None) => {
                    let (updated, replaced, rung) = match apply_single_edit_counted(
                        &content,
                        old_string,
                        new_string,
                        replace_all,
                        &format!("'{}'", path.display()),
                    ) {
                        Ok(applied) => applied,
                        Err(e) => return ToolResult::error(e),
                    };
                    // The older message counts the exact matches of the text, 0 for a tolerant one.
                    let matches = if newer {
                        replaced
                    } else {
                        content.matches(old_string).count()
                    };
                    (
                        updated,
                        matches,
                        rung,
                        discipline && rung.is_none(),
                        rung.is_none(),
                    )
                }
                Err(e) => return ToolResult::error(e),
            };

        // An insert-only edit of a test file keeps the existing text only when the match was exact;
        // a tolerant or HashLine-anchored one rewrites the matched span.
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
            "edit_file begun",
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
            updated.as_bytes(),
            anchored,
            observed.as_ref(),
        ) {
            Ok(_) => {
                let diff = unified_diff(&content, &updated, path_str);
                let mut msg = format!(
                    "Edited '{}': replaced {} occurrence{} ({} → {} bytes).",
                    path.display(),
                    if newer || replace_all { matches } else { 1 },
                    if (newer || replace_all) && matches != 1 {
                        "s"
                    } else {
                        ""
                    },
                    content.len(),
                    updated.len()
                );
                if let Some(rung) = tolerant_rung.filter(|_| newer) {
                    msg.push_str(&format!(
                        " No exact match for old_string: a {rung} match was replaced; check the diff."
                    ));
                }
                // The id `undo_edit` takes as `target_receipt_id` to refuse unwinding past a later change.
                msg.push_str(&format!(" Effect receipt {receipt_id}."));
                if crate::harness_options::line_edit() {
                    let digest = rightkit_crypto::sha256(updated.as_bytes());
                    msg.push_str(&format!(
                        " New tag {}.",
                        crate::read_file::version_tag(&digest)
                    ));
                }
                if !diff.is_empty() {
                    msg.push_str(&format!("\n```diff\n{diff}```"));
                }
                crate::test_change_flag::annotate(&mut msg, &path, Some(&content), Some(&updated));
                let mutation = WorkspaceMutation {
                    path: path.clone(),
                    kind: WorkspaceMutationKind::Modified,
                    previous_content: Some(content),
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
                    format!("edit_file failed: {e}"),
                    crate::effect_receipt_store::EffectResult::Error(e.to_string()),
                )
                .await;
                if crate::harness_options::line_edit()
                    && matches!(e, crate::file_service::MutationError::Conflict(_))
                {
                    if let Some(now) = crate::line_edit::changed_since_read(ctx, &path, old_string)
                    {
                        return ToolResult::error(now);
                    }
                }
                // Refused for want of a read, though the text was nearly there: show it.
                let shown = tolerant_rung
                    .filter(|_| matches!(e, crate::file_service::MutationError::InvalidIntent(_)))
                    .and_then(|_| {
                        crate::edit_helpers::lines_matched_inexactly(&content, old_string)
                    });
                match shown {
                    Some(lines) => ToolResult::error(format!(
                        "Failed to write '{}': {e}\n{lines}",
                        path.display()
                    )),
                    None => {
                        ToolResult::error(format!("Failed to write '{}': {}", path.display(), e))
                    }
                }
            }
        }
    }

    async fn preview(&self, args: &Value, ctx: &ToolContext) -> Option<String> {
        if crate::harness_options::line_edit() && crate::line_edit::is_line_form(args) {
            return crate::line_edit::preview(args, ctx);
        }
        let path_str = args["path"].as_str()?;
        let old_string_raw = args["old_string"].as_str()?;
        let new_string = args["new_string"].as_str()?;
        let replace_all = args["replace_all"].as_bool().unwrap_or(false);
        if old_string_raw.is_empty() || old_string_raw == new_string {
            return None;
        }
        let path =
            crate::read_file::resolve_for(path_str, ctx, crate::read_file::PathAccess::Write)
                .ok()?;
        // The preview shows the file, so the read rules apply to it.
        crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read).ok()?;
        let content = std::fs::read_to_string(&path).ok()?;

        let updated = match crate::read_file::resolve_hashline_block(old_string_raw, &content)
            .ok()?
        {
            Some(anchor) => crate::read_file::replace_hashline_block(&content, &anchor, new_string),
            None => apply_single_edit(&content, old_string_raw, new_string, replace_all, path_str)
                .ok()?,
        };
        let diff = unified_diff(&content, &updated, path_str);
        (!diff.is_empty()).then_some(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_file::ReadFileTool;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    fn ctx_with_read(root: &std::path::Path, file: &std::path::Path) -> ToolContext {
        let ctx = ctx(root);
        ctx.file_service.record_read(file, true).unwrap();
        ctx
    }

    #[tokio::test]
    async fn the_preview_shows_nothing_of_a_file_that_may_not_be_read() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=secret-value\n").unwrap();
        let args = json!({"path": ".env", "old_string": "secret", "new_string": "other"});
        assert_eq!(EditFileTool.preview(&args, &ctx(dir.path())).await, None);
    }

    async fn read_hashline(ctx: &ToolContext, file: &std::path::Path, line: usize) -> String {
        let result = ReadFileTool
            .execute(json!({"path": file.to_str().unwrap()}), ctx)
            .await;
        assert!(!result.is_error, "{}", result.content);
        result
            .content
            .lines()
            .nth(line - 1)
            .expect("hashline exists")
            .to_string()
    }

    #[tokio::test]
    async fn edits_a_unique_match() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.rs");
        std::fs::write(&f, "fn main() {\n    let x = 1;\n}\n").unwrap();
        let ctx = ctx_with_read(dir.path(), &f);
        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": "let x = 1;", "new_string": "let x = 42;"}),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "fn main() {\n    let x = 42;\n}\n"
        );
    }

    /// The tolerant matching ladder is part of the live tool contract, not
    /// merely a helper contract: punctuation drift must still produce the
    /// same audited workspace mutation through `EditFileTool::execute`.
    #[tokio::test]
    async fn live_edit_tool_applies_unique_punctuation_drift() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "status: \u{201c}ready\u{201d}\n").unwrap();
        let ctx = ctx_with_read(dir.path(), &f);
        let r = EditFileTool
            .execute(
                json!({
                    "path": f.to_str().unwrap(),
                    "old_string": "status: \"ready\"",
                    "new_string": "status: \"done\""
                }),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "status: \"done\"\n");
    }

    #[tokio::test]
    async fn ambiguous_match_is_rejected() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "x\nx\n").unwrap();
        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": "x", "new_string": "y"}),
                &ctx(dir.path()),
            )
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("not unique"));
        // File untouched.
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "x\nx\n");
    }

    #[tokio::test]
    async fn replace_all_replaces_every_occurrence() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "x\nx\nx\n").unwrap();
        let ctx = ctx_with_read(dir.path(), &f);
        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": "x", "new_string": "y", "replace_all": true}),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "y\ny\ny\n");
    }

    #[tokio::test]
    async fn hashline_anchor_edits_matching_duplicate_line() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("dupes.txt");
        std::fs::write(&f, "same\nsame\n").unwrap();
        let ctx = ctx(dir.path());
        let second_line_anchor = read_hashline(&ctx, &f, 2).await;

        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": second_line_anchor, "new_string": "target"}),
                &ctx,
            )
            .await;

        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "same\ntarget\n");
    }

    #[tokio::test]
    async fn hashline_anchor_stale_errors_with_fresh_anchors_without_relocating() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("stale.txt");
        std::fs::write(&f, "alpha\nbeta\ngamma\n").unwrap();
        let ctx = ctx(dir.path());
        let stale_anchor = read_hashline(&ctx, &f, 2).await;
        std::fs::write(&f, "alpha\nchanged\ngamma\nbeta\n").unwrap();

        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": stale_anchor, "new_string": "BETA"}),
                &ctx,
            )
            .await;

        assert!(r.is_error);
        assert!(r.content.contains("Stale hashline anchor"), "{}", r.content);
        assert!(r.content.contains("Fresh anchors"), "{}", r.content);
        assert!(
            r.content
                .contains("Nearest-content suggestion: lines 4-4 (similarity "),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "alpha\nchanged\ngamma\nbeta\n"
        );
    }

    #[tokio::test]
    async fn missing_string_errors_clearly() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "hello\n").unwrap();
        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": "nope", "new_string": "x"}),
                &ctx(dir.path()),
            )
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("not found"));
    }

    #[tokio::test]
    async fn rejects_workspace_escape() {
        let dir = tempdir().unwrap();
        let mut asking = ctx(dir.path());
        asking.permission_mode = PermissionMode::Ask;
        let r = EditFileTool
            .execute(
                json!({"path": "../x.txt", "old_string": "a", "new_string": "b"}),
                &asking,
            )
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("escapes the workspace"));
    }

    /// A successful semantic edit must emit one `Modified` mutation. The
    /// pre-existing file existed before the call, so `Created` is wrong even
    /// though that is what `write_file` reports for new files. This is the
    /// canonical case the post-edit guard depends on.
    #[tokio::test]
    async fn successful_edit_records_a_modified_mutation() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "alpha\nbeta\n").unwrap();
        let ctx = ctx_with_read(dir.path(), &f);
        let r = EditFileTool
            .execute(
                json!({"path": f.to_str().unwrap(), "old_string": "beta", "new_string": "BETA"}),
                &ctx,
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(r.mutations.len(), 1, "{:?}", r.mutations);
        assert_eq!(r.mutations[0].path, f);
        assert_eq!(r.mutations[0].kind, WorkspaceMutationKind::Modified);
    }

    /// A rejected edit (ambiguous match, missing string, …) never lands, so it
    /// must not emit a mutation. Symmetric with the `write_file` rule; the
    /// post-edit guard skips failed paths because they aren't real edits.
    #[tokio::test]
    async fn failed_edit_does_not_record_a_mutation() {
        let dir = tempdir().unwrap();
        let r = EditFileTool
            .execute(
                json!({"path": "ghost.txt", "old_string": "a", "new_string": "b"}),
                &ctx(dir.path()),
            )
            .await;
        assert!(r.is_error);
        assert!(r.mutations.is_empty(), "{:?}", r.mutations);
    }
}
