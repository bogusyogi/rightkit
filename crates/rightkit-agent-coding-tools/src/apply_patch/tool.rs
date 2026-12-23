/// The worked example both descriptions end with (bogusyogi/coderight#554): it changes one line
/// of `src/greet.py`, keeping the line above it as context.
macro_rules! apply_patch_example {
    () => {
        "Example:\n*** src/greet.py\ndef greet():\n---     return \"hi\"\n+++     return \"hello\"\nEvery file is checked before any is changed: if a context or removed line does not match, the whole patch is refused and nothing is written. Read the file and retry."
    };
}
/// The description `apply_patch` carries by default, shared with the capability table.
pub(crate) const APPLY_PATCH_DESCRIPTION: &str = concat!(
    "Apply a custom patch to files. Format: lines starting with '*** ' set the target file, '--- ' remove a line, '+++ ' add a line, and bare lines are context that must match.\n",
    apply_patch_example!()
);

#[async_trait::async_trait]
impl Tool for ApplyPatchTool {
    fn name(&self) -> &str {
        "apply_patch"
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }
    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        crate::durable_write::patch_arg_kind(args)
    }

    fn description(&self) -> &str {
        if crate::tool_options::apply_patch_newer() {
            return concat!(
                "Apply a custom patch to files. Format: lines starting with '*** ' set the target file, '--- ' remove a line, '+++ ' add a line, and bare lines are context that must match. A Codex patch (`*** Begin Patch` with `*** Update File: path` / `*** Add File: path` headers, `@@` markers, and ` `/`-`/`+` prefixed lines) is also accepted.\n",
                apply_patch_example!()
            );
        }
        APPLY_PATCH_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["patch"],
            "properties": {
                "patch": {
                    "type": "string",
                    "description": "The patch to apply in the custom format"
                }
            }
        })
    }

    fn write_targets(&self, args: &Value, ctx: &ToolContext) -> Vec<PathBuf> {
        let Some(patch) = args["patch"].as_str() else {
            return Vec::new();
        };
        let mut targets: Vec<PathBuf> = Vec::new();
        // A Codex envelope names its files differently; read the targets from its translation.
        let translated = if crate::tool_options::apply_patch_newer() {
            match translate_codex_envelope(patch) {
                Some(Ok(translated)) => Some(translated),
                // The call is refused, so no file is written and none needs a restore point.
                Some(Err(_)) => return Vec::new(),
                None => None,
            }
        } else {
            None
        };
        for line in parse_patch(translated.as_ref().map_or(patch, |t| t.native.as_str())) {
            if let PatchLine::FilePath(path) = line {
                if let Ok(resolved) =
                    crate::read_file::resolve_in_workspace(&path, &ctx.workspace_root)
                {
                    if !targets.contains(&resolved) {
                        targets.push(resolved);
                    }
                }
            }
        }
        targets
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let patch_str = match args["patch"].as_str() {
            Some(p) => p,
            None => return ToolResult::error("Missing required argument: patch"),
        };

        let newer = crate::tool_options::apply_patch_newer();
        let discipline = crate::tool_options::edit_read_discipline();
        // A Codex `*** Begin Patch` envelope is translated to the native format first.
        let translated = if newer {
            match translate_codex_envelope(patch_str) {
                Some(Ok(native)) => Some(native),
                Some(Err(error)) => return ToolResult::error(error),
                None => None,
            }
        } else {
            None
        };
        let added_files: &[String] = translated.as_ref().map_or(&[], |t| &t.added_files);
        let patch_str = translated.as_ref().map_or(patch_str, |t| t.native.as_str());

        let patch_lines = parse_patch(patch_str);

        // Split into per-file hunks. With host option `apply_patch_newer`, fail closed on anything
        // that used to be dropped silently: body lines before the first header, a header with no
        // body, and Codex envelope markers such as `*** Begin Patch`, which would otherwise become
        // a bogus target path.
        let mut hunks: Vec<(PathBuf, Vec<PatchLine>, bool)> = Vec::new();
        let mut current_file: Option<(String, PathBuf)> = None;
        let mut current_lines: Vec<PatchLine> = Vec::new();

        for (index, line) in patch_lines.iter().enumerate() {
            match line {
                PatchLine::FilePath(path_str) => {
                    if newer {
                        let marker = path_str.trim();
                        if matches!(marker, "Begin Patch" | "End Patch" | "End of File")
                            || ["Update File:", "Add File:", "Delete File:", "Move to:"]
                                .iter()
                                .any(|prefix| marker.starts_with(prefix))
                        {
                            return ToolResult::error(format!(
                                "Patch line {}: '*** {marker}' is a Codex patch envelope marker, not a file path. This tool's format: '*** path' sets the file, '--- ' removes a line, '+++ ' adds a line, and bare lines are context.",
                                index + 1
                            ));
                        }
                    }
                    if let Some((name, file)) = current_file.take() {
                        if current_lines.is_empty() {
                            if newer {
                                return ToolResult::error(format!(
                                    "No patch lines for '{name}'. Give each '*** path' header at least one '--- ', '+++ ' or context line (use write_file to create an empty file)."
                                ));
                            }
                        } else {
                            let is_added = added_files.contains(&name);
                            hunks.push((file, std::mem::take(&mut current_lines), is_added));
                        }
                    }
                    current_file =
                        match crate::read_file::resolve_in_workspace(path_str, &ctx.workspace_root)
                        {
                            Ok(path) => Some((path_str.clone(), path)),
                            Err(error) => return ToolResult::error(error),
                        };
                }
                other => {
                    if current_file.is_some() {
                        current_lines.push(other.clone());
                    } else if newer
                        && !matches!(other, PatchLine::Context(text) if text.trim().is_empty())
                    {
                        return ToolResult::error(format!(
                            "Patch line {} appears before the first '*** path' header: {:?}. Start the patch with '*** path/to/file'.",
                            index + 1,
                            patch_str.lines().nth(index).unwrap_or_default()
                        ));
                    }
                }
            }
        }
        if let Some((name, file)) = current_file.take() {
            if current_lines.is_empty() {
                if newer {
                    return ToolResult::error(format!(
                        "No patch lines for '{name}'. Give each '*** path' header at least one '--- ', '+++ ' or context line (use write_file to create an empty file)."
                    ));
                }
            } else {
                let is_added = added_files.contains(&name);
                hunks.push((file, current_lines, is_added));
            }
        }

        if hunks.is_empty() {
            return ToolResult::error(
                "No file paths found in patch (lines must start with '*** ')",
            );
        }

        // Preflight every target before writing any hunk so a later sensitive
        // target cannot leave an earlier non-sensitive hunk partially applied.
        for (path, _, is_added) in &hunks {
            if *is_added && path.exists() {
                return ToolResult::error(format!(
                    "'{}' already exists; an '*** Add File:' section creates a new file. Use '*** Update File:' to change it, or write_file to replace it.",
                    path.display()
                ));
            }
            if newer {
                // The patch holds the whole file and edits copies of it in memory.
                if let Some(refusal) = crate::edit_helpers::oversize_file_refusal(path) {
                    return ToolResult::error(refusal);
                }
            }
            if let Err(error) = crate::durable_write::require_path_authorization(path, ctx) {
                return ToolResult::error(error);
            }
            for access in [
                crate::read_file::PathAccess::Write,
                crate::read_file::PathAccess::Read,
            ] {
                if let Err(error) = crate::read_file::enforce_path_deny(ctx, path, access) {
                    return ToolResult::error(error);
                }
            }
        }

        let engine = PermissionEngine::new();

        struct PreparedPatch {
            path: PathBuf,
            existed: bool,
            original: String,
            modified: String,
            intent: crate::file_service::MutationIntent,
            /// A line of the patch only fit through the whitespace/punctuation tolerance.
            inexact: bool,
        }

        // Prepare every file completely before the FileService batch is
        // journaled or any ordinary workspace byte is mutated. Repeated hunks
        // for the same file stage against the prior staged result.
        let mut prepared: Vec<PreparedPatch> = Vec::new();
        for (path, lines, _) in &hunks {
            // Evaluate the canonical workspace-relative target, like the other edit tools, so a
            // symlink alias cannot hide a protected (e.g. test) file from the policy rules.
            let policy_path = crate::read_file::policy_target_path(path, &ctx.workspace_root);
            let verdict = engine.evaluate(
                CapabilityClass::WriteFile,
                ctx.permission_mode,
                ctx.workspace_trust,
                Some(&policy_path),
                false,
            );
            if verdict.decision == PermissionDecision::Deny {
                return ToolResult::error(format!(
                    "Permission denied for '{}': {} (policy: {})",
                    path.display(),
                    verdict.reason,
                    verdict.policy_source
                ));
            }
            if verdict.decision == PermissionDecision::Ask {
                return ToolResult::error(format!(
                    "Tool requires approval for '{}': {}",
                    path.display(),
                    verdict.reason
                ));
            }

            if let Some(existing) = prepared.iter_mut().find(|item| item.path == *path) {
                if discipline {
                    existing.inexact |= !patch_old_lines_are_exact(&existing.modified, lines);
                }
                existing.modified = match apply_to_content(&existing.modified, lines) {
                    Ok(modified) => modified,
                    Err(error) => {
                        return ToolResult::error(format!(
                            "Failed to prepare patch for '{}': {error}",
                            path.display()
                        ));
                    }
                };
                continue;
            }

            let existed = path.exists();
            let intent = if existed && discipline {
                // The current revision is observed (before the content is read), not recorded as
                // a read the model never made.
                let revision = match ctx.file_service.observe_preimage(path) {
                    Ok(crate::file_service::ExpectedPreimage::Revision(revision)) => revision,
                    Ok(crate::file_service::ExpectedPreimage::Missing) => {
                        return ToolResult::error(format!(
                            "'{}' disappeared before the patch",
                            path.display()
                        ))
                    }
                    Err(error) => return ToolResult::error(error.to_string()),
                };
                crate::file_service::MutationIntent::update(path, revision)
            } else if existed {
                let receipt = match ctx.file_service.record_read(path, true) {
                    Ok(receipt) => receipt,
                    Err(error) => return ToolResult::error(error),
                };
                crate::file_service::MutationIntent::update(path, receipt.revision)
            } else {
                crate::file_service::MutationIntent::create(path)
            };
            let original = match std::fs::read_to_string(path) {
                Ok(content) => content,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !existed => {
                    String::new()
                }
                Err(error) => {
                    return ToolResult::error(format!(
                        "Failed to read '{}': {error}",
                        path.display()
                    ));
                }
            };
            let modified = match apply_to_content(&original, lines) {
                Ok(modified) => modified,
                Err(error) => {
                    return ToolResult::error(format!(
                        "Failed to prepare patch for '{}': {error}",
                        path.display()
                    ));
                }
            };
            let inexact = discipline && existed && !patch_old_lines_are_exact(&original, lines);
            prepared.push(PreparedPatch {
                path: path.clone(),
                existed,
                original,
                modified,
                intent,
                inexact,
            });
        }

        // A patch whose lines only matched through the tolerance needs the whole file read first,
        // as an inexact `edit_file` does; the read must still be current.
        for item in prepared
            .iter_mut()
            .filter(|item| item.inexact && item.existed)
        {
            match ctx.file_service.require_read_receipt(&item.path) {
                Ok(revision) => {
                    item.intent = crate::file_service::MutationIntent::update(&item.path, revision)
                }
                Err(error) => {
                    return ToolResult::error(format!(
                        "Patch for '{}' matched only through whitespace or punctuation tolerance, so the file must be read first: {error}",
                        item.path.display()
                    ))
                }
            }
        }

        let entries = prepared
            .iter()
            .map(|item| {
                crate::file_service::MutationBatchEntry::write(
                    item.intent.clone(),
                    item.modified.as_bytes().to_vec(),
                )
            })
            .collect::<Vec<_>>();

        let (batch_receipt, batch_error) = match ctx
            .file_service
            .write_batch_with_receipts(&ctx.workspace_root, entries)
        {
            Ok(receipt) => (receipt, None),
            Err(failure) => {
                let message = failure.to_string();
                (failure.receipt, Some(message))
            }
        };

        let mut applied = Vec::new();
        let mut mutations = Vec::new();
        for entry in &batch_receipt.entries {
            if entry.outcome != crate::file_service::BatchEntryOutcome::Committed {
                continue;
            }
            let item = &prepared[entry.index];
            crate::lsp_notify::document_mutated(&ctx.workspace_root, &item.path).await;
            applied.push(item.path.display().to_string());
            mutations.push(WorkspaceMutation {
                path: item.path.clone(),
                kind: if item.existed {
                    WorkspaceMutationKind::Modified
                } else {
                    WorkspaceMutationKind::Created
                },
                previous_content: item.existed.then(|| item.original.clone()),
            });
        }

        if let Some(error) = batch_error {
            let exact = serde_json::to_string(&batch_receipt)
                .unwrap_or_else(|_| "<receipt serialization failed>".to_string());
            return ToolResult::error(format!(
                "Patch batch did not complete: {error}. Exact mutation receipt: {exact}"
            ))
            .with_mutations(mutations);
        }

        ToolResult::ok(format!("Patch applied to: {}", applied.join(", ")))
            .with_mutations(mutations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_file::ReadFileTool;
    use crate::undo_edit::UndoEditTool;
    use rightkit_agent_policy::{ContentOrigin, ContentProvenance, PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new(
            "sess1",
            root,
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
    }

    async fn read_hashline(root: &std::path::Path, file: &std::path::Path, line: usize) -> String {
        let result = ReadFileTool
            .execute(json!({"path": file.to_str().unwrap()}), &ctx(root))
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
    async fn apply_patch_simple_replacement() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("test.txt");
        std::fs::write(&file, "hello world\nfoo bar\n").unwrap();

        let patch = format!("*** {}\n--- foo bar\n+++ baz qux", file.to_str().unwrap());

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("baz qux"));
        assert!(!content.contains("foo bar"));
    }

    #[tokio::test]
    async fn apply_patch_multiple_hunks() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("multi.txt");
        std::fs::write(&file, "alpha\nbeta\ngamma\ndelta\n").unwrap();

        let patch = format!(
            "*** {}\n--- alpha\n+++ ALPHA\n--- gamma\n+++ GAMMA",
            file.to_str().unwrap()
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("ALPHA"));
        assert!(content.contains("GAMMA"));
        assert!(!content.contains("alpha"));
        assert!(!content.contains("gamma"));
    }

    #[tokio::test]
    async fn apply_patch_hashline_anchor_edits_matching_duplicate_line() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("dupes.txt");
        std::fs::write(&file, "same\nsame\n").unwrap();
        let second_line_anchor = read_hashline(dir.path(), &file, 2).await;

        let patch = format!(
            "*** {}\n--- {}\n+++ target",
            file.to_str().unwrap(),
            second_line_anchor
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "same\ntarget\n");
    }

    #[tokio::test]
    async fn apply_patch_hashline_anchor_stale_errors_with_fresh_anchors_without_relocating() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("stale.txt");
        std::fs::write(&file, "alpha\nbeta\ngamma\n").unwrap();
        let stale_anchor = read_hashline(dir.path(), &file, 2).await;
        std::fs::write(&file, "alpha\nchanged\ngamma\nbeta\n").unwrap();

        let patch = format!(
            "*** {}\n--- {}\n+++ BETA",
            file.to_str().unwrap(),
            stale_anchor
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("Stale hashline anchor"),
            "{}",
            result.content
        );
        assert!(
            result.content.contains("Fresh anchors"),
            "{}",
            result.content
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "alpha\nchanged\ngamma\nbeta\n"
        );
    }

    #[tokio::test]
    async fn apply_patch_no_match_returns_error() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("nomatch.txt");
        std::fs::write(&file, "some content\n").unwrap();

        let patch = format!(
            "*** {}\n--- this line does not exist",
            file.to_str().unwrap()
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("not found") || result.content.contains("Failed"));
    }

    #[tokio::test]
    async fn apply_patch_snapshot_can_be_undone() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("undo.txt");
        std::fs::write(&file, "before\n").unwrap();

        let patch = "*** undo.txt\n--- before\n+++ after";
        // Undo authority requires the mutation receipt from the same
        // session-scoped FileService the writer used; production binds one
        // service per engine, so the two contexts share it here.
        let file_service = crate::file_service::FileService::new();
        let context = ctx(dir.path()).with_file_service(file_service.clone());
        // The engine stores the restore point of every write target before the tool runs.
        let targets = ApplyPatchTool.write_targets(&json!({"patch": patch}), &context);
        rightkit_agent_engine_history::HistoryStore::new(
            dir.path(),
            rightkit_agent_config::state_dir_name(),
            "sess1",
        )
        .snapshot_targets(&targets)
        .unwrap();
        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &context)
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after\n");

        let undone = UndoEditTool
            .execute(
                json!({"path": "undo.txt"}),
                &ctx(dir.path()).with_file_service(file_service),
            )
            .await;

        assert!(!undone.is_error, "error: {}", undone.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before\n");
    }

    #[tokio::test]
    async fn apply_patch_rejects_workspace_escape() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, "outside\n").unwrap();

        let patch = format!(
            "*** {}\n--- outside\n+++ changed",
            outside_file.to_string_lossy()
        );
        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("escapes the workspace"));
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "outside\n");
    }

    #[tokio::test]
    async fn policy_target_backstop_runs_before_any_patch_hunk_is_written() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("ordinary.txt"), "before\n").unwrap();
        std::fs::write(dir.path().join("CLAUDE.md"), "safe\n").unwrap();
        let ctx = ctx(dir.path()).with_content_provenance(ContentProvenance::new(
            ContentOrigin::WebDerived,
            "browser_fetch",
        ));

        let patch =
            "*** ordinary.txt\n--- before\n+++ after\n*** CLAUDE.md\n--- safe\n+++ injected";
        let result = ApplyPatchTool.execute(json!({"patch": patch}), &ctx).await;

        assert!(result.is_error, "{}", result.content);
        assert!(result.content.contains("requires explicit approval"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("ordinary.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "safe\n"
        );
    }

    /// Successful single-file patch records one `Modified` mutation. The patch
    /// pre-existed before the call, so `Created` is wrong.
    #[tokio::test]
    async fn apply_patch_records_a_modified_mutation_on_success() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("already.txt");
        std::fs::write(&f, "alpha\nbeta\n").unwrap();
        let patch = format!("*** {}\n--- alpha\n+++ ALPHA", f.to_string_lossy());
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(r.mutations.len(), 1, "{:?}", r.mutations);
        assert_eq!(r.mutations[0].path, f);
        assert_eq!(r.mutations[0].kind, WorkspaceMutationKind::Modified);
    }

    /// Successful create-from-empty patch records one `Created` mutation.
    #[tokio::test]
    async fn apply_patch_records_a_created_mutation_for_new_file() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("new.txt");
        let patch = format!("*** {}\n+++ hello\n+++ world", f.to_string_lossy());
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(r.mutations.len(), 1, "{:?}", r.mutations);
        assert_eq!(r.mutations[0].path, f);
        assert_eq!(r.mutations[0].kind, WorkspaceMutationKind::Created);
    }

    /// EFF-006: a later hunk that fails during prepare must prevent every
    /// file mutation. Multi-file patching does not begin commit until all
    /// staged content and expected preimages have validated.
    #[tokio::test]
    async fn apply_patch_prepare_failure_leaves_every_target_unchanged() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.json");
        std::fs::write(&a, "{}\n").unwrap();
        std::fs::write(&b, "{}\n").unwrap();
        let patch = format!(
            "*** {}\n+++ updated\n*** {}\n--- does_not_exist\n+++ whatever",
            a.to_string_lossy(),
            b.to_string_lossy()
        );
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(
            r.is_error,
            "patch should fail during prepare: {}",
            r.content
        );
        assert!(
            r.mutations.is_empty(),
            "prepare failure cannot land mutations"
        );
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "{}\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "{}\n");
    }

    /// A patch with NO successful hunks must report `is_error == true` AND
    /// `mutations.is_empty()`.
    #[tokio::test]
    async fn apply_patch_with_only_failing_hunks_has_no_mutations() {
        let dir = tempdir().unwrap();
        let patch = "*** /no/file/here\n+++ nothing";
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(r.is_error);
        assert!(
            r.mutations.is_empty(),
            "no mutations expected on fully-failing patch: {:?}",
            r.mutations
        );
    }

    /// Extract the found index from a `SeekOutcome`, panicking on
    /// `Ambiguous`/`NotFound` - helper for tests that only exercise the
    /// single-match path.
    fn found_index(outcome: SeekOutcome) -> Option<usize> {
        match outcome {
            SeekOutcome::Found(idx) => Some(idx),
            SeekOutcome::Ambiguous { .. } => panic!("expected a single match, got Ambiguous"),
            SeekOutcome::NotFound => None,
        }
    }

    #[test]
    fn seek_line_exact_rung_wins_over_lenient_ones() {
        let lines = vec!["foo", "foo  ", "  foo"];
        assert_eq!(found_index(seek_line(&lines, "foo", 0)), Some(0));
    }

    #[test]
    fn seek_line_trailing_whitespace_rung() {
        // No exact match: only the trailing spaces differ.
        let lines = vec!["bar", "hello world   "];
        assert_eq!(found_index(seek_line(&lines, "hello world", 0)), Some(1));
    }

    #[test]
    fn seek_line_trim_rung() {
        // Trailing rung cannot match: leading indentation differs too.
        let lines = vec!["bar", "    anchor"];
        assert_eq!(found_index(seek_line(&lines, "anchor", 0)), Some(1));
    }

    #[test]
    fn seek_line_punctuation_rung() {
        // Whitespace rungs cannot match: the drift is a smart quote.
        let lines = vec!["bar", "let s = \u{201c}x\u{201d};"];
        assert_eq!(found_index(seek_line(&lines, "let s = \"x\";", 0)), Some(1));
    }

    #[test]
    fn seek_line_absent_target_returns_none() {
        let lines = vec!["alpha", "beta"];
        assert_eq!(found_index(seek_line(&lines, "gamma", 0)), None);
    }

    #[test]
    fn seek_line_ambiguous_exact_rung_names_both_candidates() {
        // CR-37: two identical exact candidates must not silently pick the
        // first - the rung has to report ambiguity.
        let lines = vec!["dup", "other", "dup"];
        match seek_line(&lines, "dup", 0) {
            SeekOutcome::Ambiguous {
                rung_label,
                line_indices,
            } => {
                assert_eq!(rung_label, "exact");
                assert_eq!(line_indices, vec![0, 2]);
            }
            _ => panic!("expected Ambiguous, got a different outcome"),
        }
    }

    #[test]
    fn seek_line_ambiguous_normalized_rung_does_not_guess() {
        // CR-37: the exact rung finds zero candidates, so the ladder falls
        // through to the normalized rung, where two candidates tie. That
        // must be reported, never guessed by taking the first.
        let lines = vec!["let s = \u{2018}x\u{2019};", "let s = \u{201a}x\u{201b};"];
        match seek_line(&lines, "let s = 'x';", 0) {
            SeekOutcome::Ambiguous {
                rung_label,
                line_indices,
            } => {
                assert_eq!(rung_label, "Unicode-punctuation-normalized");
                assert_eq!(line_indices, vec![0, 1]);
            }
            _ => panic!("expected Ambiguous at the normalized rung"),
        }
    }

    #[test]
    fn whitespace_drift_removal_lands_on_trailing_rung() {
        let original = "hello world   \nfoo\n";
        let patch = vec![
            PatchLine::Remove("hello world".into()),
            PatchLine::Add("goodbye".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("trailing drift must land");
        assert_eq!(updated, "goodbye\nfoo\n");
    }

    #[test]
    fn indentation_drift_context_lands_on_trim_rung() {
        // Context line indented with 6 spaces in the file, 2 in the patch.
        let original = "start\n      anchor\nend\n";
        let patch = vec![
            PatchLine::Context("  anchor".into()),
            PatchLine::Remove("end".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("trim drift must land");
        assert_eq!(updated, "start\n      anchor\n");
    }

    #[test]
    fn unicode_punctuation_drift_lands_on_normalized_rung() {
        // Em-dash in the file, ASCII dash in the patch.
        let original = "range: 1 \u{2014} 10\n";
        let patch = vec![
            PatchLine::Remove("range: 1 - 10".into()),
            PatchLine::Add("range: 2 - 20".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("punctuation drift must land");
        assert_eq!(updated, "range: 2 - 20\n");
    }

    #[test]
    fn genuinely_absent_line_still_fails_with_delta_context() {
        let original = "hello world\n";
        let patch = vec![PatchLine::Remove("hello worlds".into())];
        let error = apply_to_content(original, &patch).expect_err("a near miss is still a miss");
        assert!(error.contains("not found"), "{error}");
        // Structured delta context: nearest candidate with distance.
        assert!(error.contains("Nearest match at line 1"), "{error}");
        assert!(error.contains("distance: 1"), "{error}");
    }

    #[test]
    fn ambiguous_exact_duplicate_block_fails_naming_both_ranges() {
        // The same line appears twice verbatim; the exact rung must refuse
        // to guess which one is meant instead of silently taking the first.
        let original = "same\nkeep\nsame\n";
        let patch = vec![PatchLine::Remove("same".into())];
        let error = apply_to_content(original, &patch)
            .expect_err("duplicate exact match must be reported, not guessed");
        assert!(error.contains("is ambiguous"), "{error}");
        assert!(error.contains("exact"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn exact_unique_match_wins_even_when_normalized_form_is_ambiguous() {
        // "target" appears exactly once, but its trimmed form also equals a
        // second, differently-indented line. The exact rung must resolve to
        // the single exact hit and never consult the looser rungs.
        let original = "target\nkeep\n  target\n";
        let patch = vec![
            PatchLine::Remove("target".into()),
            PatchLine::Add("replaced".into()),
        ];
        let updated = apply_to_content(original, &patch)
            .expect("exact rung must win outright despite looser-rung ambiguity");
        assert_eq!(updated, "replaced\nkeep\n  target\n");
    }

    #[test]
    fn zero_exact_matches_falls_through_to_ambiguous_normalized_rung() {
        // No exact match anywhere (both candidates carry a smart quote), so
        // the ladder must fall through to the normalized rung, where two
        // candidates tie. That must be reported as ambiguous, not guessed.
        let original = "let s = \u{2018}x\u{2019};\nkeep\nlet s = \u{201a}x\u{201b};\n";
        let patch = vec![PatchLine::Remove("let s = 'x';".into())];
        let error = apply_to_content(original, &patch)
            .expect_err("normalized-rung ambiguity must be reported, not guessed");
        assert!(error.contains("is ambiguous"), "{error}");
        assert!(error.contains("Unicode-punctuation-normalized"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[tokio::test]
    async fn apply_patch_tool_tolerates_trailing_whitespace_drift() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("drift.txt");
        std::fs::write(&file, "hello world   \nkeep\n").unwrap();

        let patch = format!(
            "*** {}\n--- hello world\n+++ goodbye",
            file.to_str().unwrap()
        );
        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "goodbye\nkeep\n");
    }

#[test]
fn apply_patch_declares_every_file_it_writes_once() {
    let dir = tempdir().unwrap();
    let args = json!({"patch": "*** a.txt\n--- x\n+++ y\n*** sub/b.txt\n+++ z\n*** a.txt\n+++ w"});
    let targets = ApplyPatchTool.write_targets(&args, &ctx(dir.path()));
    assert_eq!(targets.len(), 2, "{targets:?}");
    assert!(targets[0].ends_with("a.txt") && targets[1].ends_with("b.txt"));
    assert!(ApplyPatchTool
        .write_targets(&json!({}), &ctx(dir.path()))
        .is_empty());
}

/// Restore points are the engine's write path; the tool only edits.
#[tokio::test]
async fn apply_patch_never_writes_its_own_snapshot() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("f.txt"), "before\n").unwrap();
    let result = ApplyPatchTool
        .execute(
            json!({"patch": "*** f.txt\n--- before\n+++ after"}),
            &ctx(dir.path()),
        )
        .await;
    assert!(!result.is_error, "{}", result.content);
    assert!(!dir
        .path()
        .join(rightkit_agent_config::state_dir_name())
        .join("history")
        .exists());
}
}
