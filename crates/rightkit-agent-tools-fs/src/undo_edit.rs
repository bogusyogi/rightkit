//! `undo_edit` — restore a file to its state before the most recent edit.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_history::{unified_diff, HistoryStore};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use serde_json::{json, Value};

pub struct UndoEditTool;

#[async_trait::async_trait]
impl Tool for UndoEditTool {
    fn name(&self) -> &str {
        "undo_edit"
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        crate::durable_write::path_arg_kind(args)
    }

    fn description(&self) -> &str {
        "Restore file to its snapshot before the most recent edit (edit_file/write_file/multi_edit). Fail: no edit history for this file, or (when target_receipt_id is given) a later conflicting effect has already landed on this path."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "description": "File to revert (relative to workspace or absolute)." },
                "target_receipt_id": {
                    "type": "integer",
                    "description": "Optional effect-receipt id (from a prior write_file/edit_file/multi_edit result) this undo is meant to unwind. When given, undo is rejected if a later mutation has touched this path since that receipt (ENG-18 bounded undo)."
                }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match args["path"].as_str() {
            Some(p) => p,
            None => return ToolResult::error("Missing required argument: path"),
        };

        let path =
            match crate::read_file::resolve_for(path_str, ctx, crate::read_file::PathAccess::Write)
            {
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
        if verdict.decision == PermissionDecision::Ask {
            return ToolResult::error(format!(
                "Tool requires approval before proceeding: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }

        // EFX-2: refuse while another session or worker holds a lease on an overlapping folder.
        // Nothing has been read or written yet, so the files are untouched.
        if let Err(refusal) =
            crate::effect_receipt_store::check_rewind_allowed(&ctx.workspace_root, &ctx.session_id)
        {
            return ToolResult::error(refusal.message());
        }

        // ENG-18: bounded undo — when the caller names the specific receipt
        // it wants unwound, refuse if some later mutation has already
        // touched this path. Without a target id (the common "just undo my
        // last edit" call) we skip this check: restoring the single most
        // recent snapshot can never itself skip over a later effect.
        if let Some(target_receipt_id) = args["target_receipt_id"].as_u64() {
            if crate::effect_receipt_store::has_conflicting_effect_after(
                &ctx.session_id,
                &path,
                target_receipt_id,
            )
            .await
            {
                return ToolResult::error(format!(
                    "Refusing to undo '{}': a later mutation has already been applied to this \
                     path since receipt {target_receipt_id}. Re-read the file and use edit_file \
                     to make the change explicitly instead of undoing a stale receipt.",
                    path.display()
                ));
            }
        }

        let store = HistoryStore::new(
            &ctx.workspace_root,
            rightkit_agent_config::state_dir_name(),
            &ctx.session_id,
        );
        match store.peek_latest_bytes(&path) {
            Err(e) => ToolResult::error(format!(
                "Failed to access history for '{}': {}",
                path.display(),
                e
            )),
            Ok(None) => ToolResult::error(format!(
                "No edit history for '{}'. Nothing to undo.",
                path.display()
            )),
            Ok(Some(snapshot)) => {
                let post_effect = match ctx.file_service.mutation_receipts() {
                    Ok(receipts) => receipts
                        .into_iter()
                        .rev()
                        .find(|receipt| receipt.path == path && receipt.destination.is_none()),
                    Err(error) => return ToolResult::error(error),
                };
                let expected = match post_effect.and_then(|receipt| receipt.after) {
                    Some(revision) => revision,
                    None => {
                        return ToolResult::error(format!(
                            "Refusing to undo '{}': no agent post-effect revision/receipt is available.",
                            path.display()
                        ));
                    }
                };

                let current_revision = match ctx.file_service.observe_preimage(&path) {
                    Ok(crate::file_service::ExpectedPreimage::Revision(revision)) => revision,
                    Ok(crate::file_service::ExpectedPreimage::Missing) => {
                        return ToolResult::error(format!(
                            "Refusing to undo '{}': the agent post-effect file is missing or was externally recreated.",
                            path.display()
                        ));
                    }
                    Err(error) => return ToolResult::error(error.to_string()),
                };
                if current_revision != expected {
                    return ToolResult::error(format!(
                        "Refusing to undo '{}': file changed after the agent wrote it; newer bytes were preserved.",
                        path.display()
                    ));
                }

                // Bytes, not text: a file that is not valid UTF-8 still gets a
                // readable diff (lossy) while the restore itself is byte-exact.
                let current = ctx.file_service.read_approved(&path).unwrap_or_default();
                let current = String::from_utf8_lossy(&current);
                let intent = crate::file_service::MutationIntent::restore(&path, expected);
                // EFX-2: the receipt is stored before the file is touched. If it cannot be stored the
                // effect is not attempted, because a crash could not then be told from a finished write.
                let receipt_id = match crate::effect_receipt_store::begin_effect(
                    &ctx.session_id,
                    vec![path.clone()],
                    "undo_edit begun",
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
                match ctx
                    .file_service
                    .apply_byte_intent(intent, &snapshot.content)
                {
                    Err(e) => {
                        crate::effect_receipt_store::finish_effect(
                            &ctx.session_id,
                            receipt_id,
                            format!("undo_edit failed: {e}"),
                            crate::effect_receipt_store::EffectResult::Error(e.to_string()),
                        )
                        .await;
                        ToolResult::error(format!("Failed to restore '{}': {}", path.display(), e))
                    }
                    Ok(_) => {
                        if let Err(error) = store.consume_snapshot_bytes(&snapshot) {
                            return ToolResult::error(format!(
                                "Restored '{}' but could not consume its history snapshot: {}",
                                path.display(),
                                error
                            ));
                        }
                        // The restore above is byte-exact; the diff shown is of the text view.
                        let restored = String::from_utf8_lossy(&snapshot.content);
                        let diff = unified_diff(&current, &restored, path_str);
                        let mut msg = format!(
                            "Reverted '{}' to previous snapshot ({} bytes).",
                            path.display(),
                            snapshot.content.len()
                        );
                        if !diff.is_empty() {
                            msg.push_str(&format!("\n```diff\n{diff}```"));
                        }
                        crate::effect_receipt_store::finish_effect(
                            &ctx.session_id,
                            receipt_id,
                            diff,
                            crate::effect_receipt_store::EffectResult::Success,
                        )
                        .await;
                        crate::lsp_notify::document_mutated(&ctx.workspace_root, &path).await;
                        ToolResult::ok(msg)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_receipt_store::{record_effect, retire_session_effects, EffectResult};
    use crate::file_service::{ExpectedPreimage, MutationIntent, MutationIntentKind};
    use rightkit_agent_engine_history::HistoryStore;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path, session: &str) -> ToolContext {
        ToolContext::new(
            session,
            root,
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
    }

    fn store(root: &std::path::Path, session: &str) -> HistoryStore {
        HistoryStore::new(root, rightkit_agent_config::state_dir_name(), session)
    }

    fn agent_update(ctx: &ToolContext, path: &std::path::Path, content: &str) {
        ctx.file_service.record_read(path, true).unwrap();
        ctx.file_service
            .write_with_receipt_intent(MutationIntentKind::Update, path, content.as_bytes(), false)
            .unwrap();
    }

    #[tokio::test]
    async fn reverts_to_previous_content() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "original\n").unwrap();

        // Simulate snapshot taken by edit_file.
        let history = store(dir.path(), "undo-revert");
        history.snapshot(&f, "original\n").unwrap();

        // File is now in its "after edit" state.
        let context = ctx(dir.path(), "undo-revert");
        agent_update(&context, &f, "edited\n");

        let r = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;

        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("Reverted"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "original\n");
        assert!(history.peek_latest(&f).unwrap().is_none());
    }

    #[tokio::test]
    async fn no_history_returns_clear_error() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("b.txt");
        std::fs::write(&f, "content\n").unwrap();

        let r = UndoEditTool
            .execute(
                json!({"path": f.to_str().unwrap()}),
                &ctx(dir.path(), "undo-no-history"),
            )
            .await;

        assert!(r.is_error);
        assert!(r.content.contains("No edit history"));
    }

    #[tokio::test]
    async fn missing_agent_post_effect_receipt_fails_closed_and_keeps_snapshot() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("missing-receipt.txt");
        std::fs::write(&f, "original\n").unwrap();
        let history = store(dir.path(), "undo-missing-receipt");
        history.snapshot(&f, "original\n").unwrap();
        std::fs::write(&f, "edited without receipt\n").unwrap();

        let context = ctx(dir.path(), "undo-missing-receipt");
        let r = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;

        assert!(r.is_error);
        assert!(
            r.content.contains("post-effect revision/receipt"),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "edited without receipt\n"
        );
        assert!(history.peek_latest(&f).unwrap().is_some());
    }

    #[tokio::test]
    async fn external_newer_bytes_are_preserved_and_snapshot_is_retained() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("newer-bytes.txt");
        std::fs::write(&f, "original\n").unwrap();
        let history = store(dir.path(), "undo-newer-bytes");
        history.snapshot(&f, "original\n").unwrap();
        let context = ctx(dir.path(), "undo-newer-bytes");
        agent_update(&context, &f, "agent edit\n");
        std::fs::write(&f, "user edit after agent\n").unwrap();

        let r = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;

        assert!(r.is_error);
        assert!(
            r.content.contains("newer bytes were preserved"),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "user edit after agent\n"
        );
        assert!(history.peek_latest(&f).unwrap().is_some());
    }

    #[tokio::test]
    async fn externally_recreated_deleted_file_is_rejected_and_snapshot_is_retained() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("recreated.txt");
        std::fs::write(&f, "original\n").unwrap();
        let history = store(dir.path(), "undo-recreated");
        history.snapshot(&f, "original\n").unwrap();
        let context = ctx(dir.path(), "undo-recreated");
        context.file_service.record_read(&f, true).unwrap();
        let expected = match context.file_service.observe_preimage(&f).unwrap() {
            ExpectedPreimage::Revision(revision) => revision,
            ExpectedPreimage::Missing => {
                panic!("file must exist")
            }
        };
        context
            .file_service
            .delete_with_intent(MutationIntent::delete(&f, expected), false)
            .unwrap();
        std::fs::write(&f, "external recreation\n").unwrap();

        let r = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;

        assert!(r.is_error);
        assert!(
            r.content.contains("post-effect revision/receipt"),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "external recreation\n"
        );
        assert!(history.peek_latest(&f).unwrap().is_some());
    }

    #[tokio::test]
    async fn multiple_undos_walk_back_through_history() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("c.txt");
        std::fs::write(&f, "v1\n").unwrap();

        let history = store(dir.path(), "undo-walk-back");
        history.snapshot(&f, "v1\n").unwrap();
        let context = ctx(dir.path(), "undo-walk-back");
        agent_update(&context, &f, "v2\n");

        history.snapshot(&f, "v2\n").unwrap();
        agent_update(&context, &f, "v3\n");

        // First undo → v2.
        let r1 = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v2\n");

        // Second undo → v1.
        let r2 = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1\n");
    }

    /// ENG-18: naming a stale `target_receipt_id` refuses the undo once a
    /// later effect has landed on the same path, instead of silently
    /// discarding that later change.
    #[tokio::test]
    async fn rejects_undo_after_conflicting_later_effect() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("conflict.txt");
        std::fs::write(&f, "v1\n").unwrap();
        let session = "undo-conflict";
        let context = ctx(dir.path(), session);

        let history = store(dir.path(), session);
        history.snapshot(&f, "v1\n").unwrap();
        agent_update(&context, &f, "v2\n");
        let stale_receipt_id =
            record_effect(session, vec![f.clone()], "v1 -> v2", EffectResult::Success).await;

        // A later, unrelated effect lands on the same path.
        record_effect(
            session,
            vec![f.clone()],
            "v2 -> v3 (conflicting)",
            EffectResult::Success,
        )
        .await;

        let r = UndoEditTool
            .execute(
                json!({"path": f.to_str().unwrap(), "target_receipt_id": stale_receipt_id}),
                &context,
            )
            .await;

        assert!(r.is_error);
        assert!(r.content.contains("later mutation"), "{}", r.content);
        // File must be untouched by the refused undo.
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v2\n");
        retire_session_effects(session).await;
    }

    /// Without a `target_receipt_id`, undo keeps its existing single-step
    /// behavior even though other effects were recorded for the path.
    #[tokio::test]
    async fn undo_without_target_receipt_id_ignores_effect_ledger() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("no_target.txt");
        std::fs::write(&f, "v1\n").unwrap();
        let session = "undo-no-target";
        let context = ctx(dir.path(), session);

        let history = store(dir.path(), session);
        history.snapshot(&f, "v1\n").unwrap();
        agent_update(&context, &f, "v2\n");

        record_effect(session, vec![f.clone()], "v1 -> v2", EffectResult::Success).await;

        let r = UndoEditTool
            .execute(json!({"path": f.to_str().unwrap()}), &context)
            .await;

        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1\n");
        retire_session_effects(session).await;
    }

    #[tokio::test]
    async fn rejects_workspace_escape() {
        let dir = tempdir().unwrap();
        let mut asking = ctx(dir.path(), "undo-escape");
        asking.permission_mode = PermissionMode::Ask;
        let r = UndoEditTool
            .execute(json!({"path": "../escape.txt"}), &asking)
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("escapes the workspace"));
    }
}
