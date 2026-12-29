//! ENG-53: conflict/merge/rebase recovery. Every merge/rebase operation
//! surfaces conflicts explicitly (file + stage) rather than auto-resolving —
//! resolution is always a caller-directed `resolve_ours`/`resolve_theirs`/
//! `resolve_manual` step against an already-listed conflict path, or an
//! explicit `continue`/`abort`. Implemented through libgit2, never shell.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use git2::{MergeOptions, Repository};
use rightkit_agent_policy::{
    CapabilityClass, PermissionDecision, PermissionEngine, PermissionMode,
};
use serde_json::{json, Value};
use std::path::Path;

pub struct GitMergeTool;

#[async_trait::async_trait]
impl Tool for GitMergeTool {
    fn name(&self) -> &str {
        "git_merge"
    }

    fn description(&self) -> &str {
        "Guarded Git merge/rebase with explicit conflict surfacing — conflicts are always listed \
         by path and stage, never auto-resolved. Supports ours/theirs/manual resolution per file, \
         continue, and abort."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": {
                    "type": "string",
                    "enum": [
                        "merge_start", "merge_conflicts", "merge_continue", "merge_abort",
                        "rebase_start", "rebase_conflicts", "rebase_continue", "rebase_abort",
                        "resolve_ours", "resolve_theirs", "resolve_manual"
                    ]
                },
                "repo_path": { "type": "string" },
                "source": { "type": "string", "description": "Exact ref/commit to merge or rebase onto for *_start" },
                "path": { "type": "string", "description": "Exact repo-relative conflicted path for resolve_*" },
                "content": { "type": "string", "description": "Exact replacement content for resolve_manual" },
                "message": { "type": "string", "description": "Optional exact commit message for merge_continue" },
                "preview": { "type": "boolean", "description": "When true, *_start returns the would-be conflict set without applying it" }
            }
        })
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::GitWrite)
    }

    /// A resolve step rewrites the conflicted file; the engine snapshots it before the call so a rewind
    /// restores the conflicted version.
    fn write_targets(&self, args: &Value, ctx: &ToolContext) -> Vec<std::path::PathBuf> {
        if !matches!(
            args["operation"].as_str(),
            Some("resolve_ours" | "resolve_theirs" | "resolve_manual")
        ) {
            return Vec::new();
        }
        let Some(path) = args["path"].as_str().map(str::trim) else {
            return Vec::new();
        };
        crate::git_read::open_workspace_repository(args["repo_path"].as_str(), ctx)
            .ok()
            .and_then(|repo| repo.workdir().map(|workdir| workdir.join(path)))
            .into_iter()
            .collect()
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match args["operation"].as_str() {
            Some(
                operation @ ("merge_start" | "merge_conflicts" | "merge_continue" | "merge_abort"
                | "rebase_start" | "rebase_conflicts" | "rebase_continue"
                | "rebase_abort" | "resolve_ours" | "resolve_theirs"
                | "resolve_manual"),
            ) => operation,
            Some(other) => {
                return ToolResult::error(format!("Unknown git_merge operation '{other}'."))
            }
            None => return ToolResult::error("Missing required argument: operation"),
        };
        let read_only = matches!(operation, "merge_conflicts" | "rebase_conflicts");
        if !read_only {
            if ctx.permission_mode != PermissionMode::Bypass && !ctx.durable_write_approved {
                return ToolResult::error(format!(
                    "git_merge {operation} requires approval bound to this exact tool call."
                ));
            }
            let verdict = PermissionEngine::new().evaluate(
                CapabilityClass::GitWrite,
                ctx.permission_mode,
                ctx.workspace_trust,
                None,
                false,
            );
            if verdict.decision == PermissionDecision::Deny {
                return ToolResult::error(format!(
                    "Permission denied: {} (policy: {})",
                    verdict.reason, verdict.policy_source
                ));
            }
            if verdict.decision == PermissionDecision::Ask && !ctx.durable_write_approved {
                return ToolResult::error(format!(
                    "Git operation requires approval: {} (policy: {})",
                    verdict.reason, verdict.policy_source
                ));
            }
        }

        let repo = match crate::git_read::open_workspace_repository(args["repo_path"].as_str(), ctx)
        {
            Ok(repo) => repo,
            Err(error) => return ToolResult::error(error),
        };
        let mut mutations = Vec::new();
        let result = match operation {
            "merge_start" => merge_start(&repo, &args),
            "merge_conflicts" => list_conflicts(&repo),
            "merge_continue" => merge_continue(&repo, &args),
            "merge_abort" => merge_abort(&repo),
            "rebase_start" => rebase_start(&repo, &args),
            "rebase_conflicts" => list_conflicts(&repo),
            "rebase_continue" => rebase_continue(&repo),
            "rebase_abort" => rebase_abort(&repo),
            "resolve_ours" => resolve_side(&repo, &args, true, ctx, &mut mutations),
            "resolve_theirs" => resolve_side(&repo, &args, false, ctx, &mut mutations),
            "resolve_manual" => resolve_manual(&repo, &args, ctx, &mut mutations),
            _ => unreachable!(),
        };
        match result {
            Ok(effect) => {
                ToolResult::ok(json!({ "operation": operation, "effect": effect }).to_string())
                    .with_mutations(mutations)
            }
            Err(error) => ToolResult::error(error).with_mutations(mutations),
        }
    }
}

/// Every conflicted path in the index, with the stages present for it
/// (`ours`/`theirs`/`ancestor`). Never resolved implicitly — this is the
/// explicit surface a caller must read before choosing a resolution.
fn list_conflicts(repo: &Repository) -> Result<Value, String> {
    let index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    if !index.has_conflicts() {
        return Ok(json!({"conflicts": [], "hasConflicts": false}));
    }
    let mut conflicts = Vec::new();
    for conflict in index
        .conflicts()
        .map_err(|error| format!("Read conflicts: {error}"))?
    {
        let conflict = conflict.map_err(|error| format!("Read conflict entry: {error}"))?;
        let path = conflict
            .our
            .as_ref()
            .or(conflict.their.as_ref())
            .or(conflict.ancestor.as_ref())
            .map(|entry| String::from_utf8_lossy(&entry.path).to_string())
            .unwrap_or_default();
        conflicts.push(json!({
            "path": path,
            "stages": {
                "ancestor": conflict.ancestor.is_some(),
                "ours": conflict.our.is_some(),
                "theirs": conflict.their.is_some(),
            }
        }));
    }
    Ok(json!({"conflicts": conflicts, "hasConflicts": !conflicts.is_empty()}))
}

fn exact_source<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    args[field]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("git_merge requires exact '{field}'."))
}

/// ENG-53: start a merge. Never fast-forwards silently past a caller's
/// expectation and never auto-resolves — on conflict it writes the
/// conflicted index and stops, leaving `merge_conflicts` to enumerate it.
fn merge_start(repo: &Repository, args: &Value) -> Result<Value, String> {
    let source = exact_source(args, "source")?;
    let preview = args["preview"].as_bool().unwrap_or(false);
    let annotated = repo
        .find_annotated_commit(
            repo.revparse_single(source)
                .map_err(|error| format!("Unknown merge source '{source}': {error}"))?
                .id(),
        )
        .map_err(|error| format!("Resolve merge source '{source}': {error}"))?;
    let (analysis, _preference) = repo
        .merge_analysis(&[&annotated])
        .map_err(|error| format!("Merge analysis: {error}"))?;
    if analysis.is_up_to_date() {
        return Ok(json!({"status": "up_to_date", "conflicts": []}));
    }
    if preview {
        return Ok(json!({"status": "preview", "fastForward": analysis.is_fast_forward()}));
    }
    let mut options = MergeOptions::new();
    repo.merge(&[&annotated], Some(&mut options), None)
        .map_err(|error| format!("Merge '{source}': {error}"))?;
    let conflicts = list_conflicts(repo)?;
    let has_conflicts = conflicts["hasConflicts"].as_bool().unwrap_or(false);
    Ok(json!({
        "status": if has_conflicts { "conflicts" } else { "merged" },
        "conflicts": conflicts["conflicts"],
    }))
}

fn merge_continue(repo: &Repository, args: &Value) -> Result<Value, String> {
    let conflicts = list_conflicts(repo)?;
    if conflicts["hasConflicts"].as_bool().unwrap_or(false) {
        return Err(
            "Refusing merge_continue: unresolved conflicts remain. Resolve every path first."
                .to_string(),
        );
    }
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    let tree_id = index
        .write_tree()
        .map_err(|error| format!("Write merge tree: {error}"))?;
    let tree = repo
        .find_tree(tree_id)
        .map_err(|error| format!("Read merge tree: {error}"))?;
    let signature = repo
        .signature()
        .map_err(|error| format!("Git author identity is not configured: {error}"))?;
    let head_commit = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| format!("Read HEAD commit: {error}"))?;
    let merge_head = repo
        .find_reference("MERGE_HEAD")
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|error| format!("Read MERGE_HEAD: {error}"))?;
    let message = args["message"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Merge");
    let oid = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &[&head_commit, &merge_head],
        )
        .map_err(|error| format!("Create merge commit: {error}"))?;
    repo.cleanup_state()
        .map_err(|error| format!("Clear merge state: {error}"))?;
    Ok(json!({"commit": oid.to_string()}))
}

/// Aborts a merge in progress by resetting the working tree/index to HEAD
/// and clearing repository merge state. Never touches history.
/// `git merge --abort`: what the merge changed goes back to HEAD; other work in the tree stays.
fn merge_abort(repo: &Repository) -> Result<Value, String> {
    if repo.state() != git2::RepositoryState::Merge {
        return Err("There is no merge to abort.".to_string());
    }
    let workdir = repo
        .workdir()
        .ok_or_else(|| "The repository has no working tree.".to_string())?;
    let head_commit = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| format!("Read HEAD commit: {error}"))?;
    let head_tree = head_commit
        .tree()
        .map_err(|error| format!("Read HEAD tree: {error}"))?;
    let mut index = repo
        .index()
        .map_err(|error| format!("Read index: {error}"))?;

    // The merge starts from an index equal to HEAD, so what differs now is what it touched.
    let mut touched = std::collections::BTreeSet::new();
    let staged = repo
        .diff_tree_to_index(Some(&head_tree), Some(&index), None)
        .map_err(|error| format!("Read the merge's changes: {error}"))?;
    for delta in staged.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                touched.insert(path.to_path_buf());
            }
        }
    }

    // A merged file edited since, without `git add`, would lose that edit.
    let mut edited = Vec::new();
    for path in &touched {
        let Ok(status) = repo.status_file(path) else {
            continue;
        };
        let unstaged = git2::Status::WT_MODIFIED | git2::Status::WT_TYPECHANGE;
        if status.intersects(unstaged) && !status.is_conflicted() {
            edited.push(path.display().to_string());
        }
    }
    if !edited.is_empty() {
        return Err(format!(
            "Not aborted: {} changed after the merge and would be lost.",
            edited.join(", ")
        ));
    }

    index
        .read_tree(&head_tree)
        .and_then(|()| index.write())
        .map_err(|error| format!("Restore the index: {error}"))?;
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force().disable_pathspec_match(true);
    let mut restore = false;
    for path in &touched {
        if head_tree.get_path(path).is_ok() {
            checkout
                .path(path.as_path())
                .map_err(|error| format!("Restore '{}': {error}", path.display()))?;
            restore = true;
        } else if let Err(error) = std::fs::remove_file(workdir.join(path)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("Remove '{}': {error}", path.display()));
            }
        }
    }
    // With no path given, a checkout would take every file.
    if restore {
        repo.checkout_head(Some(&mut checkout))
            .map_err(|error| format!("Restore the merged files: {error}"))?;
    }
    repo.cleanup_state()
        .map_err(|error| format!("Clear merge state: {error}"))?;
    Ok(json!({"aborted": true, "head": head_commit.id().to_string()}))
}

/// ENG-53: rebase using libgit2's native rebase machinery, one step at a
/// time, so a conflict at any step surfaces before the next step runs.
fn rebase_start(repo: &Repository, args: &Value) -> Result<Value, String> {
    let source = exact_source(args, "source")?;
    let preview = args["preview"].as_bool().unwrap_or(false);
    if preview {
        return Ok(json!({"status": "preview", "onto": source}));
    }
    let branch_annotated = repo
        .reference_to_annotated_commit(&repo.head().map_err(|error| format!("Read HEAD: {error}"))?)
        .map_err(|error| format!("Resolve HEAD annotated commit: {error}"))?;
    let onto_annotated = repo
        .find_annotated_commit(
            repo.revparse_single(source)
                .map_err(|error| format!("Unknown rebase target '{source}': {error}"))?
                .id(),
        )
        .map_err(|error| format!("Resolve rebase target '{source}': {error}"))?;
    let mut rebase = repo
        // `upstream` bounds the replayed set (commits in HEAD that are not in
        // `source`); with `upstream = None` libgit2 would replay every
        // reachable commit, re-applying already-shared history.
        .rebase(Some(&branch_annotated), Some(&onto_annotated), None, None)
        .map_err(|error| format!("Start rebase onto '{source}': {error}"))?;
    advance_rebase(repo, &mut rebase)
}

/// Advances an in-progress rebase step-by-step until it finishes or a step
/// produces conflicts, which stop the rebase in place (never skipped, never
/// auto-resolved) so `rebase_conflicts` can enumerate them.
fn advance_rebase(repo: &Repository, rebase: &mut git2::Rebase<'_>) -> Result<Value, String> {
    let signature = repo
        .signature()
        .map_err(|error| format!("Git author identity is not configured: {error}"))?;
    loop {
        match rebase.next() {
            None => {
                rebase
                    .finish(Some(&signature))
                    .map_err(|error| format!("Finish rebase: {error}"))?;
                return Ok(json!({"status": "completed"}));
            }
            Some(Err(error)) => return Err(format!("Rebase step: {error}")),
            Some(Ok(_operation)) => {
                let conflicts = list_conflicts(repo)?;
                if conflicts["hasConflicts"].as_bool().unwrap_or(false) {
                    return Ok(json!({
                        "status": "conflicts",
                        "conflicts": conflicts["conflicts"],
                    }));
                }
                rebase
                    .commit(None, &signature, None)
                    .map_err(|error| format!("Commit rebase step: {error}"))?;
            }
        }
    }
}

fn rebase_continue(repo: &Repository) -> Result<Value, String> {
    let conflicts = list_conflicts(repo)?;
    if conflicts["hasConflicts"].as_bool().unwrap_or(false) {
        return Err(
            "Refusing rebase_continue: unresolved conflicts remain. Resolve every path first."
                .to_string(),
        );
    }
    let mut rebase = repo
        .open_rebase(None)
        .map_err(|error| format!("Open in-progress rebase: {error}"))?;
    let signature = repo
        .signature()
        .map_err(|error| format!("Git author identity is not configured: {error}"))?;
    rebase
        .commit(None, &signature, None)
        .map_err(|error| format!("Commit rebase step: {error}"))?;
    advance_rebase(repo, &mut rebase)
}

fn rebase_abort(repo: &Repository) -> Result<Value, String> {
    let mut rebase = repo
        .open_rebase(None)
        .map_err(|error| format!("Open in-progress rebase: {error}"))?;
    rebase
        .abort()
        .map_err(|error| format!("Abort rebase: {error}"))?;
    Ok(json!({"aborted": true}))
}

/// Write a resolved conflict file. The path is checked against the write deny list first. With
/// host option `edit_read_discipline` on it goes through the FileService (atomic, locked, bound to
/// the file's revision), the way CodeRight writes it; with the option off it replaces the file
/// whole. Either way a link at the path is replaced, never written through. The caller named this
/// exact conflicted path, so the write is anchored to the file as it is now.
fn write_resolved(
    repo: &Repository,
    path: &str,
    bytes: &[u8],
    ctx: &ToolContext,
    mutations: &mut Vec<crate::tool_trait::WorkspaceMutation>,
) -> Result<(), String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "Cannot resolve conflicts in a bare repository.".to_string())?;
    let target = workdir.join(path);
    crate::read_file::enforce_path_deny(ctx, &target, crate::read_file::PathAccess::Write)?;
    let existed = target.exists();
    let previous = std::fs::read_to_string(&target).ok();
    if crate::tool_options::edit_read_discipline() {
        let kind = if existed {
            crate::file_service::MutationIntentKind::Update
        } else {
            crate::file_service::MutationIntentKind::Create
        };
        let observed = ctx.file_service.observe_when_unread(&target);
        ctx.file_service
            .write_with_receipt_intent_from(kind, &target, bytes, true, observed.as_ref())
            .map_err(|error| format!("Write resolved '{path}': {error}"))?;
    } else {
        rightkit_fs::atomic_write(&target, bytes)
            .map_err(|error| format!("Write resolved '{path}': {error}"))?;
    }
    mutations.push(crate::tool_trait::WorkspaceMutation {
        path: target,
        kind: if existed {
            crate::tool_trait::WorkspaceMutationKind::Modified
        } else {
            crate::tool_trait::WorkspaceMutationKind::Created
        },
        previous_content: previous,
    });
    Ok(())
}

/// ENG-53: resolve one conflicted path by taking the `ours` or `theirs`
/// side wholesale. Requires the exact path to already be a listed conflict —
/// never a pathspec, never "resolve everything".
fn resolve_side(
    repo: &Repository,
    args: &Value,
    ours: bool,
    ctx: &ToolContext,
    mutations: &mut Vec<crate::tool_trait::WorkspaceMutation>,
) -> Result<Value, String> {
    let path = exact_source(args, "path")?;
    crate::git_read::validate_repo_relative_path(path)?;
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    let conflict = index
        .conflict_get(Path::new(path))
        .map_err(|error| format!("Read conflict '{path}': {error}"))?;
    let (chosen, entry) = if ours {
        ("ours", conflict.our)
    } else {
        ("theirs", conflict.their)
    };
    let entry = entry.ok_or_else(|| {
        format!("Conflict '{path}' has no '{chosen}' side to resolve to (likely add/add or delete/modify).")
    })?;
    let blob = repo
        .find_blob(entry.id)
        .map_err(|error| format!("Read '{chosen}' blob for '{path}': {error}"))?;
    write_resolved(repo, path, blob.content(), ctx, mutations)?;
    index
        .remove_path(std::path::Path::new(path))
        .map_err(|error| format!("Clear conflict stages for '{path}': {error}"))?;
    index
        .add_path(std::path::Path::new(path))
        .map_err(|error| format!("Stage resolved '{path}': {error}"))?;
    index
        .write()
        .map_err(|error| format!("Write index: {error}"))?;
    Ok(json!({"path": path, "resolvedWith": chosen}))
}

/// ENG-53: resolve one conflicted path with caller-supplied exact content —
/// the manual-resolution path, still one named file at a time.
fn resolve_manual(
    repo: &Repository,
    args: &Value,
    ctx: &ToolContext,
    mutations: &mut Vec<crate::tool_trait::WorkspaceMutation>,
) -> Result<Value, String> {
    let path = exact_source(args, "path")?;
    crate::git_read::validate_repo_relative_path(path)?;
    let content = args["content"]
        .as_str()
        .ok_or_else(|| "git_merge resolve_manual requires exact 'content'.".to_string())?;
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    if index.conflict_get(Path::new(path)).is_err() {
        return Err(format!("'{path}' is not a listed conflict."));
    }
    write_resolved(repo, path, content.as_bytes(), ctx, mutations)?;
    index
        .remove_path(std::path::Path::new(path))
        .map_err(|error| format!("Clear conflict stages for '{path}': {error}"))?;
    index
        .add_path(std::path::Path::new(path))
        .map_err(|error| format!("Stage resolved '{path}': {error}"))?;
    index
        .write()
        .map_err(|error| format!("Write index: {error}"))?;
    Ok(json!({"path": path, "resolvedWith": "manual"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

    fn ctx(root: &std::path::Path, mode: PermissionMode) -> ToolContext {
        ToolContext::new("git-merge-test", root, mode, WorkspaceTrust::Trusted)
    }

    fn commit_file(repo: &Repository, path: &str, content: &str, message: &str) -> git2::Oid {
        std::fs::write(repo.workdir().unwrap().join(path), content).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new(path)).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature = repo.signature().unwrap();
        let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .unwrap()
    }

    fn init_repo() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        // Pin the initial branch rather than inheriting it. libgit2 defaults to
        // `master` unless the host sets `init.defaultBranch`, so a test that
        // merges "main" otherwise passes or fails according to the developer's
        // global git config.
        let mut init_opts = git2::RepositoryInitOptions::new();
        init_opts.initial_head("main").unwrap();
        let repo = Repository::init_opts(dir.path(), &init_opts).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Agent Test").unwrap();
        config
            .set_str("user.email", "rightkit-agent@example.invalid")
            .unwrap();
        drop(config);
        (dir, repo)
    }

    #[tokio::test]
    async fn merge_abort_keeps_a_change_the_merge_did_not_touch() {
        let (dir, repo) = init_repo();
        commit_file(&repo, "a.txt", "a\n", "a");
        commit_file(&repo, "b.txt", "base\n", "b");
        let base = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("feature", &base, false).unwrap();
        commit_file(&repo, "b.txt", "main change\n", "main change");
        repo.set_head("refs/heads/feature").unwrap();
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        repo.checkout_head(Some(&mut checkout)).unwrap();
        commit_file(&repo, "b.txt", "feature change\n", "feature change");
        std::fs::write(dir.path().join("a.txt"), "own work\n").unwrap();

        let run = |operation: &'static str| {
            let ctx = ctx(dir.path(), PermissionMode::Bypass);
            async move {
                let args = json!({"operation": operation, "source": "main"});
                GitMergeTool.execute(args, &ctx).await
            }
        };
        let started = run("merge_start").await;
        assert!(started.content.contains("conflicts"), "{}", started.content);
        let aborted = run("merge_abort").await;
        assert!(!aborted.is_error, "{}", aborted.content);

        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read("a.txt"), "own work\n");
        assert_eq!(read("b.txt").replace("\r\n", "\n"), "feature change\n");
        assert_eq!(repo.state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn merge_conflicts_never_auto_resolved_and_requires_explicit_resolution() {
        let (dir, repo) = init_repo();
        commit_file(&repo, "a.txt", "base\n", "base");
        repo.branch(
            "feature",
            &repo.head().unwrap().peel_to_commit().unwrap(),
            false,
        )
        .unwrap();
        commit_file(&repo, "a.txt", "main change\n", "main change");
        repo.set_head("refs/heads/feature").unwrap();
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        repo.checkout_head(Some(&mut checkout)).unwrap();
        commit_file(&repo, "a.txt", "feature change\n", "feature change");

        let tool = GitMergeTool;
        let started = tool
            .execute(
                json!({"operation": "merge_start", "source": "main"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!started.is_error, "{}", started.content);
        assert!(started.content.contains("conflicts"));

        let conflicts = tool
            .execute(
                json!({"operation": "merge_conflicts"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!conflicts.is_error, "{}", conflicts.content);
        assert!(conflicts.content.contains("a.txt"));

        let continued = tool
            .execute(
                json!({"operation": "merge_continue"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(
            continued.is_error,
            "merge_continue must refuse with unresolved conflicts"
        );

        let resolved = tool
            .execute(
                json!({"operation": "resolve_ours", "path": "a.txt"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!resolved.is_error, "{}", resolved.content);

        let continued = tool
            .execute(
                json!({"operation": "merge_continue"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!continued.is_error, "{}", continued.content);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_resolution_replaces_a_link_and_writes_nothing_where_it_leads() {
        let (dir, repo) = init_repo();
        commit_file(&repo, "a.txt", "base\n", "base");
        repo.branch(
            "feature",
            &repo.head().unwrap().peel_to_commit().unwrap(),
            false,
        )
        .unwrap();
        commit_file(&repo, "a.txt", "main change\n", "main change");
        repo.set_head("refs/heads/feature").unwrap();
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        repo.checkout_head(Some(&mut checkout)).unwrap();
        commit_file(&repo, "a.txt", "feature change\n", "feature change");
        let ctx = ctx(dir.path(), PermissionMode::Bypass);
        let started = GitMergeTool
            .execute(json!({"operation": "merge_start", "source": "main"}), &ctx)
            .await;
        assert!(!started.is_error, "{}", started.content);

        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("new");
        let conflicted = dir.path().join("a.txt");
        std::fs::remove_file(&conflicted).unwrap();
        std::os::unix::fs::symlink(&target, &conflicted).unwrap();
        let resolved = GitMergeTool
            .execute(
                json!({"operation": "resolve_manual", "path": "a.txt", "content": "kept\n"}),
                &ctx,
            )
            .await;
        assert!(!resolved.is_error, "{}", resolved.content);
        assert!(!target.exists(), "written through the link");
        assert!(std::fs::symlink_metadata(&conflicted).unwrap().is_file());
        assert_eq!(std::fs::read_to_string(&conflicted).unwrap(), "kept\n");
    }

    #[tokio::test]
    async fn git_merge_requires_bound_approval_outside_bypass() {
        let (dir, _repo) = init_repo();
        let result = GitMergeTool
            .execute(
                json!({"operation": "merge_start", "source": "HEAD"}),
                &ctx(dir.path(), PermissionMode::AutoSafe),
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("requires approval"));
    }

    #[tokio::test]
    async fn merge_conflicts_is_read_only_without_approval() {
        let (dir, repo) = init_repo();
        commit_file(&repo, "a.txt", "base\n", "base");
        let result = GitMergeTool
            .execute(
                json!({"operation": "merge_conflicts"}),
                &ctx(dir.path(), PermissionMode::AutoSafe),
            )
            .await;
        assert!(!result.is_error, "{}", result.content);
    }
}
