//! Guarded Git mutations implemented through libgit2, never shell command
//! interpolation. Every operation is scoped to an exact repository and emits
//! a machine-readable approval/effect receipt.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use git2::{PushOptions, RemoteCallbacks, Repository};
use rightkit_agent_policy::{
    CapabilityClass, PermissionDecision, PermissionEngine, PermissionMode,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub struct GitWriteTool;

#[async_trait::async_trait]
impl Tool for GitWriteTool {
    fn name(&self) -> &str {
        "git_write"
    }

    fn description(&self) -> &str {
        if crate::tool_options::git_write_full_description() {
            "Guarded Git mutations (stage, unstage, discard, commit, push, init, set_remote, branch_create, branch_switch, branch_delete) with exact repository/path/ref/remote inputs and machine-readable approval/effect receipts. discard overwrites the working-tree files at the given paths with their staged content; it first stores a restore point for every file it overwrites, so undo_edit on that path (or a session rewind) puts the uncommitted content back, and it is refused when no restore point can be stored. Destructive: branch_delete with force deletes an unmerged branch. Force and wildcard pushes are refused."
        } else {
            "Guarded Git stage, commit, and push with exact repository/path/ref/remote inputs and machine-readable approval/effect receipts. Force and wildcard pushes are refused."
        }
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": { "type": "string", "enum": ["stage", "unstage", "discard", "commit", "push", "init", "set_remote", "branch_create", "branch_switch", "branch_delete"] },
                "repo_path": { "type": "string" },
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "message": { "type": "string" },
                "remote": { "type": "string" },
                "remote_url": { "type": "string", "description": "Exact URL for set_remote" },
                "refspec": { "type": "string", "description": "Exact non-force source:destination refspec" },
                "expected_remote_url": { "type": "string", "description": "Optional exact remote URL guard" },
                "branch": { "type": "string", "description": "Exact local branch name for branch_create/branch_switch/branch_delete" },
                "start_point": { "type": "string", "description": "Optional exact ref/commit branch_create starts from (default HEAD)" },
                "force": { "type": "boolean", "description": "branch_delete only: allow deleting an unmerged branch" },
                "preview": { "type": "boolean", "description": "When true, stage/unstage/discard return the effect without applying it" }
            }
        })
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::GitWrite)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match args["operation"].as_str() {
            Some(
                operation @ ("stage" | "unstage" | "discard" | "commit" | "push" | "init"
                | "set_remote" | "branch_create" | "branch_switch" | "branch_delete"),
            ) => operation,
            Some(other) => {
                return ToolResult::error(format!("Unknown git_write operation '{other}'."))
            }
            None => return ToolResult::error("Missing required argument: operation"),
        };
        if ctx.permission_mode != PermissionMode::Bypass && !ctx.durable_write_approved {
            return ToolResult::error(format!(
                "git_write {operation} requires approval bound to this exact tool call."
            ));
        }
        let verdict = PermissionEngine::new().evaluate(
            CapabilityClass::GitWrite,
            ctx.permission_mode,
            ctx.workspace_trust,
            None,
            operation == "push",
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

        if operation == "init" {
            return match init_repository(args["repo_path"].as_str(), ctx) {
                Ok((repo, effect)) => ToolResult::ok(
                    json!({
                        "operation": operation,
                        "repository": repository_identity(&repo),
                        "approval": {
                            "permissionMode": format!("{:?}", ctx.permission_mode),
                            "explicit": ctx.durable_write_approved,
                            "policySource": verdict.policy_source
                        },
                        "effect": effect
                    })
                    .to_string(),
                ),
                Err(error) => ToolResult::error(error),
            };
        }

        if operation == "discard" {
            // Its own path: it awaits the effect receipt, and no repository handle is held
            // across an await.
            return match discard(&args, ctx).await {
                Ok((repository, effect)) => ToolResult::ok(
                    json!({
                        "operation": operation,
                        "repository": repository,
                        "approval": {
                            "permissionMode": format!("{:?}", ctx.permission_mode),
                            "explicit": ctx.durable_write_approved,
                            "policySource": verdict.policy_source
                        },
                        "effect": effect
                    })
                    .to_string(),
                ),
                Err(error) => ToolResult::error(error),
            };
        }

        let repo = match crate::git_read::open_workspace_repository(args["repo_path"].as_str(), ctx)
        {
            Ok(repo) => repo,
            Err(error) => return ToolResult::error(error),
        };
        let (result, repo) = if operation == "push" {
            // The push runs off the executor; the repository comes back with its result.
            let deadline = Instant::now() + PUSH_DEADLINE;
            let github_token = ctx.github_token.clone();
            let args = args.clone();
            let task = tokio::task::spawn_blocking(move || {
                let result = push(&repo, &args, github_token.as_deref(), deadline);
                (result, repo)
            });
            match tokio::time::timeout(PUSH_DEADLINE + PUSH_GRACE, task).await {
                Ok(Ok(pair)) => pair,
                Ok(Err(error)) => return ToolResult::error(format!("Push task failed: {error}")),
                Err(_) => {
                    return ToolResult::error(
                        "Push timed out; the remote may still have taken the push.".to_string(),
                    )
                }
            }
        } else {
            let result = match operation {
                "stage" => stage(&repo, &args),
                "unstage" => unstage(&repo, &args),
                "commit" => commit(&repo, &args),
                "set_remote" => set_remote(&repo, &args),
                "branch_create" => branch_create(&repo, &args),
                "branch_switch" => branch_switch(&repo, &args),
                "branch_delete" => branch_delete(&repo, &args),
                _ => unreachable!(),
            };
            (result, repo)
        };
        match result {
            Ok(effect) => ToolResult::ok(
                json!({
                    "operation": operation,
                    "repository": repository_identity(&repo),
                    "approval": {
                        "permissionMode": format!("{:?}", ctx.permission_mode),
                        "explicit": ctx.durable_write_approved,
                        "policySource": verdict.policy_source
                    },
                    "effect": effect
                })
                .to_string(),
            ),
            Err(error) => ToolResult::error(error),
        }
    }
}

fn paths(args: &Value) -> Result<Vec<String>, String> {
    let values = args["paths"]
        .as_array()
        .ok_or_else(|| "git_write stage requires a non-empty 'paths' array.".to_string())?;
    if values.is_empty() {
        return Err("git_write stage requires a non-empty 'paths' array.".to_string());
    }
    let mut paths = Vec::with_capacity(values.len());
    for value in values {
        let path = value
            .as_str()
            .ok_or_else(|| "Every git_write path must be a string.".to_string())?;
        crate::git_read::validate_repo_relative_path(path)?;
        paths.push(path.to_string());
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn stage(repo: &Repository, args: &Value) -> Result<Value, String> {
    let paths = paths(args)?;
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    for path in &paths {
        let workdir = repo
            .workdir()
            .ok_or_else(|| "Cannot stage paths in a bare repository.".to_string())?;
        let candidate = workdir.join(path);
        if candidate.exists() {
            index
                // `add_path` is intentionally exact. `add_all` interprets its
                // input as a pathspec, so a model-supplied `*.rs` could stage
                // siblings that were never named in the approval receipt.
                .add_path(std::path::Path::new(path))
                .map_err(|error| format!("Stage '{path}': {error}"))?;
        } else {
            index
                .remove_path(std::path::Path::new(path))
                .map_err(|error| format!("Stage deletion '{path}': {error}"))?;
        }
    }
    index
        .write()
        .map_err(|error| format!("Write index: {error}"))?;
    let diff = staged_diff(repo, &paths)?;
    Ok(json!({"paths": paths, "diff": diff}))
}

fn staged_diff(repo: &Repository, paths: &[String]) -> Result<String, String> {
    let head_tree = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
    let mut options = git2::DiffOptions::new();
    options.update_index(false);
    for path in paths {
        options
            .pathspec(path)
            .map_err(|error| format!("Path '{path}': {error}"))?;
    }
    let diff = repo
        .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut options))
        .map_err(|error| format!("Read staged diff: {error}"))?;
    let mut output = Vec::new();
    diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
        // Returning false makes libgit2 report an error, after the index is already written: stop
        // collecting and let it go on.
        if output.len() <= 256 * 1024 {
            if matches!(line.origin(), '+' | '-' | ' ') {
                output.push(line.origin() as u8);
            }
            output.extend_from_slice(line.content());
        }
        true
    })
    .map_err(|error| format!("Format staged diff: {error}"))?;
    if output.len() > 256 * 1024 {
        output.truncate(256 * 1024);
        output.extend_from_slice(b"\n[staged diff truncated at 262144 bytes]");
    }
    Ok(crate::output_compaction::mask_secrets(
        &String::from_utf8_lossy(&output),
    ))
}

fn commit(repo: &Repository, args: &Value) -> Result<Value, String> {
    let message = args["message"]
        .as_str()
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .ok_or_else(|| "git_write commit requires a non-empty 'message'.".to_string())?;
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    if index.is_empty() {
        return Err("Refusing empty commit: the index has no entries.".to_string());
    }
    let tree_id = index
        .write_tree()
        .map_err(|error| format!("Write commit tree: {error}"))?;
    let tree = repo
        .find_tree(tree_id)
        .map_err(|error| format!("Read commit tree: {error}"))?;
    let signature = repo
        .signature()
        .map_err(|error| format!("Git author identity is not configured: {error}"))?;
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    if parent.as_ref().map(|parent| parent.tree_id()) == Some(tree_id) {
        return Err("Refusing empty commit: index matches HEAD.".to_string());
    }
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    let oid = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .map_err(|error| format!("Create commit: {error}"))?;
    Ok(json!({
        "commit": oid.to_string(),
        "ref": repo.head().ok().and_then(|head| head.name().ok().map(str::to_string)),
        "message": message
    }))
}

/// Total time a push may run before its callbacks refuse to continue.
const PUSH_DEADLINE: Duration = Duration::from_secs(600);
/// Extra time the caller waits for the blocking push to notice the deadline.
const PUSH_GRACE: Duration = Duration::from_secs(60);

fn push(
    repo: &Repository,
    args: &Value,
    github_token: Option<&str>,
    deadline: Instant,
) -> Result<Value, String> {
    let remote_name = args["remote"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "git_write push requires exact 'remote'.".to_string())?;
    let refspec = args["refspec"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "git_write push requires exact 'refspec'.".to_string())?;
    if refspec.starts_with('+') || refspec.starts_with(':') || refspec.contains('*') {
        return Err("Force, deletion, and wildcard push refspecs are refused.".to_string());
    }
    let (source, destination) = refspec
        .split_once(':')
        .ok_or_else(|| "Push refspec must name exact source:destination refs.".to_string())?;
    if !source.starts_with("refs/") || !destination.starts_with("refs/") {
        return Err(
            "Push refspec source and destination must both start with 'refs/'.".to_string(),
        );
    }
    let object = repo
        .revparse_single(source)
        .map_err(|error| format!("Unknown push source ref '{source}': {error}"))?;
    let mut remote = repo
        .find_remote(remote_name)
        .map_err(|error| format!("Unknown remote '{remote_name}': {error}"))?;
    let remote_url = remote
        .url()
        .map_err(|error| format!("Read remote '{remote_name}' URL: {error}"))?
        .to_string();
    if let Some(expected) = args["expected_remote_url"].as_str() {
        if expected != remote_url {
            return Err(format!(
                "Remote URL changed: expected '{expected}', current '{}'.",
                crate::output_compaction::mask_secrets(&remote_url)
            ));
        }
    }
    // A GitHub token is scoped to GitHub. Never offer it to an arbitrary URL
    // supplied by repository configuration (credential exfiltration sink).
    let github_token = github_token.filter(|_| {
        remote_url.starts_with("https://github.com/")
            || remote_url.starts_with("https://api.github.com/")
    });
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |_url, username, allowed| {
        if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            if let Some(token) = github_token {
                return git2::Cred::userpass_plaintext("x-access-token", token);
            }
        }
        if allowed.contains(git2::CredentialType::SSH_KEY) {
            return username
                .map(git2::Cred::ssh_key_from_agent)
                .unwrap_or_else(|| {
                    Err(git2::Error::from_str("remote did not provide SSH username"))
                });
        }
        git2::Cred::default()
    });
    // git2 gives push_transfer_progress no return value, so the deadline is enforced by the
    // sideband messages and the negotiation step, which can both abort the push.
    callbacks.sideband_progress(move |_message: &[u8]| Instant::now() < deadline);
    callbacks.push_negotiation(move |_updates| {
        if Instant::now() < deadline {
            Ok(())
        } else {
            Err(git2::Error::from_str("push deadline passed"))
        }
    });
    let mut options = PushOptions::new();
    options.remote_callbacks(callbacks);
    remote
        .push(&[refspec], Some(&mut options))
        .map_err(|error| {
            if Instant::now() >= deadline {
                format!(
                    "Push to '{remote_name}' timed out after 10 minutes; the remote may still have taken the push: {error}"
                )
            } else {
                format!("Push to '{remote_name}' failed: {error}")
            }
        })?;
    Ok(json!({
        "remote": remote_name,
        "remoteUrl": crate::output_compaction::mask_secrets(&remote_url),
        "refspec": refspec,
        "sourceCommit": object.id().to_string()
    }))
}

/// The nearest existing ancestor of `path` (or `path` itself), canonicalised. A dangling link
/// counts as existing and fails to canonicalise.
fn canonical_existing_ancestor(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let existing = path
        .ancestors()
        .find(|candidate| candidate.symlink_metadata().is_ok())?;
    existing.canonicalize().ok()
}

/// ENG-45: `git init` a new repository inside the app-owned workspace root.
/// Refuses to escape the workspace the same way every other operation does,
/// by resolving through `resolve_in_workspace` before calling `git2::init`.
fn init_repository(
    requested: Option<&str>,
    ctx: &ToolContext,
) -> Result<(Repository, Value), String> {
    let target =
        crate::read_file::resolve_in_workspace(requested.unwrap_or("."), &ctx.workspace_root)?;
    let canonical_root = ctx
        .workspace_root
        .canonicalize()
        .unwrap_or_else(|_| ctx.workspace_root.clone());
    // Containment is checked before any directory is created, so a link out of the workspace
    // creates nothing outside it.
    let canonical_ancestor = canonical_existing_ancestor(&target)
        .ok_or_else(|| format!("Resolve '{}'", target.display()))?;
    if !canonical_ancestor.starts_with(&canonical_root) {
        return Err(format!(
            "Init target '{}' escapes workspace root '{}'.",
            target.display(),
            canonical_root.display()
        ));
    }
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("Create '{}': {error}", target.display()))?;
    let repo = Repository::init(&target).map_err(|error| format!("git init: {error}"))?;
    let identity = crate::git_read::repository_identity_path(&repo);
    Ok((repo, json!({ "path": identity })))
}

/// ENG-45: set (or replace) a remote's URL explicitly. Never force, never
/// implicit — the caller must name both the remote and the exact URL.
fn set_remote(repo: &Repository, args: &Value) -> Result<Value, String> {
    let name = args["remote"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "git_write set_remote requires exact 'remote'.".to_string())?;
    let url = args["remote_url"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "git_write set_remote requires exact 'remote_url'.".to_string())?;
    if repo.find_remote(name).is_ok() {
        repo.remote_set_url(name, url)
            .map_err(|error| format!("Set remote '{name}' URL: {error}"))?;
    } else {
        repo.remote(name, url)
            .map_err(|error| format!("Create remote '{name}': {error}"))?;
    }
    Ok(json!({"remote": name, "url": crate::output_compaction::mask_secrets(url)}))
}

/// ENG-50: unstage exact paths — restores the index entry to match HEAD (or
/// removes it entirely for a path that was newly added), never a blanket reset.
fn unstage(repo: &Repository, args: &Value) -> Result<Value, String> {
    let requested = paths(args)?;
    let preview = args["preview"].as_bool().unwrap_or(false);
    let head_tree = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
    if preview {
        return Ok(json!({"paths": requested, "preview": true, "applied": false}));
    }
    let mut index = repo
        .index()
        .map_err(|error| format!("Open index: {error}"))?;
    for path in &requested {
        let path_ref = std::path::Path::new(path);
        match head_tree
            .as_ref()
            .and_then(|tree| tree.get_path(path_ref).ok())
        {
            Some(entry) => {
                index
                    .add(&git2::IndexEntry {
                        ctime: git2::IndexTime::new(0, 0),
                        mtime: git2::IndexTime::new(0, 0),
                        dev: 0,
                        ino: 0,
                        mode: entry.filemode() as u32,
                        uid: 0,
                        gid: 0,
                        file_size: 0,
                        id: entry.id(),
                        flags: 0,
                        flags_extended: 0,
                        path: path.as_bytes().to_vec(),
                    })
                    .map_err(|error| format!("Unstage '{path}': {error}"))?;
            }
            None => {
                index
                    .remove_path(path_ref)
                    .map_err(|error| format!("Unstage '{path}': {error}"))?;
            }
        }
    }
    index
        .write()
        .map_err(|error| format!("Write index: {error}"))?;
    Ok(json!({"paths": requested, "applied": true}))
}

/// One working-tree file a discard overwrites.
struct DiscardFile {
    /// Relative to the repository root, as libgit2 names it.
    repo_path: String,
    /// The same file as the file tools name it (below the session's workspace root), so its
    /// restore point and receipts are the ones `undo_edit` looks up.
    path: std::path::PathBuf,
    /// What the file held before the discard; `Missing` when it was deleted in the working tree.
    before: crate::file_service::ExpectedPreimage,
}

/// What a discard of the requested paths will do, worked out before anything is touched.
struct DiscardPlan {
    repository: String,
    requested: Vec<String>,
    files: Vec<DiscardFile>,
}

/// The tracked working-tree files under `requested` that differ from the index (edited, deleted
/// or changed type): exactly what a forced checkout of those paths overwrites. Untracked files
/// are not touched by the checkout and are not listed.
fn discard_files(repo: &Repository, requested: &[String]) -> Result<Vec<String>, String> {
    let mut options = git2::StatusOptions::new();
    options.update_index(false);
    options
        .show(git2::StatusShow::Workdir)
        .include_untracked(false)
        .include_ignored(false);
    for path in requested {
        options
            .pathspec(path.as_str())
            .map_err(|error| format!("Path '{path}': {error}"))?;
    }
    let statuses = repo
        .statuses(Some(&mut options))
        .map_err(|error| format!("Read status: {error}"))?;
    let overwritten = git2::Status::WT_MODIFIED
        | git2::Status::WT_DELETED
        | git2::Status::WT_TYPECHANGE
        | git2::Status::WT_RENAMED;
    let mut files = Vec::new();
    for entry in statuses.iter() {
        if !entry.status().intersects(overwritten) {
            continue;
        }
        let path = entry.path().map_err(|_| {
            "Discard: a changed path is not valid UTF-8, so no restore point could name it; nothing was discarded.".to_string()
        })?;
        files.push(path.to_string());
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn discard_plan(args: &Value, ctx: &ToolContext) -> Result<DiscardPlan, String> {
    let repo = crate::git_read::open_workspace_repository(args["repo_path"].as_str(), ctx)?;
    let requested = paths(args)?;
    let repository = repository_identity(&repo);
    if args["preview"].as_bool().unwrap_or(false) {
        return Ok(DiscardPlan {
            repository,
            requested,
            files: Vec::new(),
        });
    }
    let workdir = repo
        .workdir()
        .ok_or_else(|| "Discard: the repository has no working tree.".to_string())?
        .to_path_buf();
    // Where the repository sits below the session's workspace root, so each file is named as the
    // file tools name it: `<workspace root>/<relative path>`, whatever form libgit2 reports.
    let canonical_root = ctx
        .workspace_root
        .canonicalize()
        .unwrap_or_else(|_| ctx.workspace_root.clone());
    let below_root = workdir
        .canonicalize()
        .map_err(|error| format!("Resolve repository '{}': {error}", workdir.display()))?
        .strip_prefix(&canonical_root)
        .map_err(|_| "Discard: the repository is outside the workspace root.".to_string())?
        .to_path_buf();
    let mut files = Vec::new();
    for repo_path in discard_files(&repo, &requested)? {
        let on_disk = workdir.join(&repo_path);
        // A restore point holds a regular file's bytes. Anything else (a symlink, a folder where
        // a file was) is refused rather than overwritten with nothing to restore it from.
        match std::fs::symlink_metadata(&on_disk) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => {
                return Err(format!(
                    "Discard refused: '{repo_path}' is not a regular file, so no restore point can be stored for it; nothing was discarded."
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // The file is gone. Where one of its folders is now something else (a file
                // sits where the folder was), bringing the file back would remove that thing,
                // and it has no restore point. Unix reports this case as an error above;
                // Windows reports the file as missing, so it is checked here.
                let mut folder = on_disk.parent();
                while let Some(current) = folder {
                    if current == workdir.as_path() || !current.starts_with(&workdir) {
                        break;
                    }
                    let replaced = std::fs::symlink_metadata(current)
                        .is_ok_and(|metadata| !metadata.is_dir());
                    if replaced {
                        return Err(format!(
                            "Discard refused: a folder of '{repo_path}' is no longer a folder, so no restore point can be stored for what is there; nothing was discarded."
                        ));
                    }
                    folder = current.parent();
                }
            }
            Err(error) => {
                return Err(format!(
                    "Discard refused: '{repo_path}' could not be inspected ({error}); nothing was discarded."
                ))
            }
        }
        let path = crate::read_file::resolve_in_workspace(
            &below_root.join(&repo_path).to_string_lossy(),
            &ctx.workspace_root,
        )?;
        let before = ctx
            .file_service
            .observe_preimage(&path)
            .map_err(|error| format!("Discard refused: {error}; nothing was discarded."))?;
        files.push(DiscardFile {
            repo_path,
            path,
            before,
        });
    }
    Ok(DiscardPlan {
        repository,
        requested,
        files,
    })
}

/// The forced checkout itself, limited to the exact files the plan stored restore points for.
fn discard_checkout(args: &Value, ctx: &ToolContext, files: &[DiscardFile]) -> Result<(), String> {
    let repo = crate::git_read::open_workspace_repository(args["repo_path"].as_str(), ctx)?;
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force().disable_pathspec_match(true);
    for file in files {
        checkout
            .path(file.repo_path.as_str())
            .map_err(|error| format!("Discard: {error}"))?;
    }
    repo.checkout_index(None, Some(&mut checkout))
        .map_err(|error| format!("Discard: {error}"))
}

/// ENG-50: discard exact working-tree paths back to the index (staged) content.
/// A path with no index entry is simply left alone rather than guessed at.
///
/// EFF-013: the discard overwrites uncommitted work, so it stores a restore point for every file
/// it overwrites before the forced checkout, in the session's history store, where file writes
/// keep theirs. `undo_edit` on such a path, or a session rewind, puts the uncommitted bytes back.
/// The tool stores the restore point itself (it does not rely on `Tool::write_targets`): the files
/// are known only once the repository's status is read, and a caller that is not the engine's
/// write path must not be able to discard without one. With no restore point nothing is discarded.
async fn discard(args: &Value, ctx: &ToolContext) -> Result<(String, Value), String> {
    let plan = discard_plan(args, ctx)?;
    if args["preview"].as_bool().unwrap_or(false) {
        return Ok((
            plan.repository,
            json!({"paths": plan.requested, "preview": true, "applied": false}),
        ));
    }
    if plan.files.is_empty() {
        // Nothing under these paths differs from the index: there is nothing to overwrite.
        return Ok((
            plan.repository,
            json!({"paths": plan.requested, "applied": true, "discarded": []}),
        ));
    }
    let targets: Vec<std::path::PathBuf> =
        plan.files.iter().map(|file| file.path.clone()).collect();
    let store = rightkit_agent_engine_history::HistoryStore::new(
        &ctx.workspace_root,
        rightkit_agent_config::state_dir_name(),
        &ctx.session_id,
    );
    if let Err(error) = store.snapshot_targets(&targets) {
        // Entries written for earlier files of this call hold what is still on disk; recording
        // the unchanged state drops them.
        let _ = store.record_after_targets(&targets);
        return Err(error);
    }
    // EFX-2: the receipt is stored before a file is touched. If it cannot be stored the effect is
    // not attempted, because a crash could not then be told from a finished discard.
    let receipt_id = match crate::effect_receipt_store::begin_effect(
        &ctx.session_id,
        targets.clone(),
        "git_write discard begun",
    )
    .await
    {
        Ok(id) => id,
        Err(error) => {
            let _ = store.record_after_targets(&targets);
            return Err(format!(
                "Nothing was discarded: the effect receipt could not be stored first ({error})."
            ));
        }
    };
    let outcome = discard_checkout(args, ctx, &plan.files);
    // Whatever the checkout did, record the state it left: a rewind checks it, and an entry
    // for a file the checkout did not change is dropped.
    for path in store.record_after_targets(&targets) {
        tracing::warn!(
            session_id = %ctx.session_id,
            path = %path.display(),
            "history: the state after a discard was not recorded; a rewind will not verify this file"
        );
    }
    // The file service's own ledger, so undo_edit can tell that a file still holds what this
    // discard left before it writes the restore point back.
    let mut unrecorded = Vec::new();
    for file in &plan.files {
        let changed = ctx
            .file_service
            .observe_preimage(&file.path)
            .map(|now| now != file.before)
            .unwrap_or(true);
        if !changed {
            continue;
        }
        let before = match &file.before {
            crate::file_service::ExpectedPreimage::Revision(revision) => Some(revision.clone()),
            crate::file_service::ExpectedPreimage::Missing => None,
        };
        if ctx
            .file_service
            .record_external_mutation(
                crate::file_service::MutationIntentKind::Restore,
                &file.path,
                before,
            )
            .is_err()
        {
            unrecorded.push(file.repo_path.clone());
        }
    }
    let discarded: Vec<&str> = plan
        .files
        .iter()
        .map(|file| file.repo_path.as_str())
        .collect();
    match outcome {
        Ok(()) => {
            crate::effect_receipt_store::finish_effect(
                &ctx.session_id,
                receipt_id,
                format!("git_write discard: {}", discarded.join(", ")),
                crate::effect_receipt_store::EffectResult::Success,
            )
            .await;
            for file in &plan.files {
                crate::lsp_notify::document_mutated(&ctx.workspace_root, &file.path).await;
            }
            let mut effect = json!({
                "paths": plan.requested,
                "applied": true,
                "discarded": discarded,
                "restorePoints": plan.files.len(),
                "undo": "undo_edit on a discarded path restores its uncommitted content (a file the discard brought back is removed again by a session rewind)."
            });
            if !unrecorded.is_empty() {
                effect["undoUnavailable"] = json!(unrecorded);
            }
            Ok((plan.repository, effect))
        }
        Err(error) => {
            crate::effect_receipt_store::finish_effect(
                &ctx.session_id,
                receipt_id,
                format!("git_write discard failed: {error}"),
                crate::effect_receipt_store::EffectResult::Error(error.clone()),
            )
            .await;
            Err(format!(
                "{error}. A restore point was stored for each file first; undo_edit restores any file the discard did overwrite."
            ))
        }
    }
}

fn is_dirty(repo: &Repository) -> Result<bool, String> {
    let mut options = git2::StatusOptions::new();
    options.update_index(false);
    options.include_untracked(true).recurse_untracked_dirs(true);
    Ok(!repo
        .statuses(Some(&mut options))
        .map_err(|error| format!("Read status: {error}"))?
        .is_empty())
}

fn exact_branch_name(args: &Value) -> Result<&str, String> {
    let branch = args["branch"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "git_write branch operations require exact 'branch'.".to_string())?;
    if !git2::Reference::is_valid_name(&format!("refs/heads/{branch}")) {
        return Err(format!("Invalid branch name '{branch}'."));
    }
    Ok(branch)
}

/// ENG-48: create a local branch at HEAD (or an explicit `start_point`)
/// without switching to it and without touching the working tree.
fn branch_create(repo: &Repository, args: &Value) -> Result<Value, String> {
    let branch = exact_branch_name(args)?;
    let start_point = args["start_point"].as_str().unwrap_or("HEAD");
    let target = repo
        .revparse_single(start_point)
        .map_err(|error| format!("Unknown start point '{start_point}': {error}"))?
        .peel_to_commit()
        .map_err(|error| format!("Start point '{start_point}' is not a commit: {error}"))?;
    repo.branch(branch, &target, false)
        .map_err(|error| format!("Create branch '{branch}': {error}"))?;
    Ok(json!({"branch": branch, "target": target.id().to_string()}))
}

/// ENG-48: switch HEAD to an existing local branch. Refuses on a dirty
/// working tree so an in-progress edit is never silently overwritten by a
/// safe checkout, and refuses when the checkout itself would hit a conflict.
fn branch_switch(repo: &Repository, args: &Value) -> Result<Value, String> {
    let branch = exact_branch_name(args)?;
    if is_dirty(repo)? {
        return Err("Refusing branch switch: working tree is dirty.".to_string());
    }
    let refname = format!("refs/heads/{branch}");
    let target = repo
        .find_branch(branch, git2::BranchType::Local)
        .map_err(|error| format!("Unknown local branch '{branch}': {error}"))?;
    let tree = target
        .get()
        .peel_to_tree()
        .map_err(|error| format!("Read the tree of '{branch}': {error}"))?;
    // The tree is checked out before HEAD moves, so a refused checkout leaves HEAD where it was.
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.safe();
    repo.checkout_tree(tree.as_object(), Some(&mut checkout))
        .map_err(|error| format!("Checkout '{branch}' failed (likely conflict): {error}"))?;
    repo.set_head(&refname)
        .map_err(|error| format!("Set HEAD to '{branch}': {error}"))?;
    Ok(json!({"branch": branch}))
}

/// ENG-48: delete a local branch. Refuses an unmerged branch relative to HEAD
/// unless `force` is explicitly set, and refuses deleting the current branch.
fn branch_delete(repo: &Repository, args: &Value) -> Result<Value, String> {
    let branch = exact_branch_name(args)?;
    let force = args["force"].as_bool().unwrap_or(false);
    let mut target = repo
        .find_branch(branch, git2::BranchType::Local)
        .map_err(|error| format!("Unknown local branch '{branch}': {error}"))?;
    if target.is_head() {
        return Err(format!("Refusing to delete the current branch '{branch}'."));
    }
    if !force {
        if let (Some(branch_oid), Ok(head)) = (target.get().target(), repo.head()) {
            if let Some(head_oid) = head.target() {
                let merged = repo
                    .graph_descendant_of(head_oid, branch_oid)
                    .unwrap_or(false)
                    || head_oid == branch_oid;
                if !merged {
                    return Err(format!(
                        "Refusing to delete unmerged branch '{branch}' without force."
                    ));
                }
            }
        }
    }
    target
        .delete()
        .map_err(|error| format!("Delete branch '{branch}': {error}"))?;
    Ok(json!({"branch": branch, "deleted": true}))
}

fn repository_identity(repo: &Repository) -> String {
    repo.workdir()
        .unwrap_or_else(|| repo.path())
        .canonicalize()
        .unwrap_or_else(|_| repo.path().to_path_buf())
        .display()
        .to_string()
}

#[cfg(test)]
mod discard_restore_point_tests {
    //! EFF-013: the agent's git discard overwrites uncommitted work. It must leave a restore point
    //! first, as file writes do, so an undo puts the work back exactly.
    use super::*;
    use rightkit_agent_engine_history::HistoryStore;
    use rightkit_agent_policy::WorkspaceTrust;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    const COMMITTED: &[u8] = b"committed\n";
    /// Not valid UTF-8, so the restore is shown to be byte-exact.
    const UNCOMMITTED: &[u8] = b"uncommitted work \xff\xfe\n";

    fn session(label: &str) -> String {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("eff013-{label}-{}-{ns}", std::process::id())
    }

    fn now_ns() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    }

    /// A repository with `a.txt` and `b.txt` committed, then `a.txt` edited and `b.txt` deleted in
    /// the working tree, neither staged.
    fn repo_with_uncommitted_work() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        // Canonical, as the engine's workspace root is: macOS answers /private/var for /var.
        let root = dir.path().canonicalize().expect("canonical root");
        let repo = Repository::init(&root).expect("init");
        // A machine-wide core.autocrlf (Git for Windows sets it) would rewrite line endings on
        // checkout and change the bytes these tests compare.
        repo.config()
            .expect("config")
            .set_bool("core.autocrlf", false)
            .expect("autocrlf off");
        std::fs::write(root.join("a.txt"), COMMITTED).expect("write a");
        std::fs::write(root.join("b.txt"), COMMITTED).expect("write b");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new("a.txt")).expect("add a");
        index.add_path(Path::new("b.txt")).expect("add b");
        index.write().expect("write index");
        let tree = repo
            .find_tree(index.write_tree().expect("write tree"))
            .expect("tree");
        let who = git2::Signature::now("Test", "test@example.invalid").expect("signature");
        repo.commit(Some("HEAD"), &who, &who, "first", &tree, &[])
            .expect("commit");
        std::fs::write(root.join("a.txt"), UNCOMMITTED).expect("edit a");
        std::fs::remove_file(root.join("b.txt")).expect("delete b");
        (dir, root)
    }

    fn ctx(root: &Path, label: &str) -> ToolContext {
        ToolContext::new(
            session(label),
            root,
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
    }

    fn history(root: &Path, ctx: &ToolContext) -> HistoryStore {
        HistoryStore::new(
            root,
            rightkit_agent_config::state_dir_name(),
            &ctx.session_id,
        )
    }

    #[tokio::test]
    async fn undo_edit_restores_what_a_discard_overwrote() {
        let (_dir, root) = repo_with_uncommitted_work();
        let ctx = ctx(&root, "undo");

        let discarded = GitWriteTool
            .execute(json!({"operation": "discard", "paths": ["a.txt"]}), &ctx)
            .await;
        assert!(!discarded.is_error, "{}", discarded.content);
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            COMMITTED
        );

        let undone = crate::undo_edit::UndoEditTool
            .execute(json!({"path": "a.txt"}), &ctx)
            .await;
        assert!(!undone.is_error, "{}", undone.content);
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            UNCOMMITTED,
            "the undo must put back the uncommitted bytes exactly"
        );
    }

    #[tokio::test]
    async fn a_rewind_restores_what_a_discard_overwrote_and_removes_what_it_brought_back() {
        let (_dir, root) = repo_with_uncommitted_work();
        let ctx = ctx(&root, "direct");
        let cutoff = now_ns();

        let discarded = GitWriteTool
            .execute(
                json!({"operation": "discard", "paths": ["a.txt", "b.txt"]}),
                &ctx,
            )
            .await;
        assert!(!discarded.is_error, "{}", discarded.content);
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            COMMITTED
        );
        assert_eq!(
            std::fs::read(root.join("b.txt")).expect("read b"),
            COMMITTED
        );

        let report = history(&root, &ctx).restore_since(&root, cutoff);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            UNCOMMITTED
        );
        assert!(
            !root.join("b.txt").exists(),
            "the file the discard brought back is deleted again by the rewind"
        );
    }

    #[tokio::test]
    async fn a_discard_stores_one_restore_point_per_file_and_only_for_changed_files() {
        let (_dir, root) = repo_with_uncommitted_work();
        std::fs::write(root.join("untracked.txt"), b"mine\n").expect("untracked");
        let ctx = ctx(&root, "single");
        let store = history(&root, &ctx);

        // a.txt (edited) and b.txt (deleted) are overwritten; the untracked file is not.
        let discarded = GitWriteTool
            .execute(
                json!({"operation": "discard", "paths": ["a.txt", "b.txt", "untracked.txt"]}),
                &ctx,
            )
            .await;
        assert!(!discarded.is_error, "{}", discarded.content);
        let body: Value = serde_json::from_str(&discarded.content).expect("json");
        assert_eq!(body["effect"]["discarded"], json!(["a.txt", "b.txt"]));
        assert_eq!(
            std::fs::read(root.join("untracked.txt")).expect("read untracked"),
            b"mine\n",
            "an untracked file is not the discard's to touch"
        );

        let snapshot = store
            .peek_latest_bytes(&root.join("a.txt"))
            .expect("history")
            .expect("a restore point");
        assert_eq!(snapshot.content, UNCOMMITTED);
        store.consume_snapshot_bytes(&snapshot).expect("consume");
        assert!(
            store
                .peek_latest_bytes(&root.join("a.txt"))
                .expect("history")
                .is_none(),
            "one restore point per discarded file"
        );

        // A second discard finds nothing that differs and stores nothing.
        let again = GitWriteTool
            .execute(json!({"operation": "discard", "paths": ["a.txt"]}), &ctx)
            .await;
        assert!(!again.is_error, "{}", again.content);
        let body: Value = serde_json::from_str(&again.content).expect("json");
        assert_eq!(body["effect"]["discarded"], json!([]));
        assert!(store
            .peek_latest_bytes(&root.join("a.txt"))
            .expect("history")
            .is_none());
    }

    #[tokio::test]
    async fn a_preview_changes_nothing_and_stores_nothing() {
        let (_dir, root) = repo_with_uncommitted_work();
        let ctx = ctx(&root, "preview");
        let args = json!({"operation": "discard", "paths": ["a.txt"], "preview": true});
        let result = GitWriteTool.execute(args, &ctx).await;
        assert!(!result.is_error, "{}", result.content);
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            UNCOMMITTED
        );
        assert!(history(&root, &ctx)
            .peek_latest_bytes(&root.join("a.txt"))
            .expect("history")
            .is_none());
    }

    #[tokio::test]
    async fn a_discard_is_refused_when_no_restore_point_can_be_stored() {
        let (_dir, root) = repo_with_uncommitted_work();
        let ctx = ctx(&root, "refused");
        // The history folder cannot be created: a file sits where it would go.
        let state = root.join(rightkit_agent_config::state_dir_name());
        std::fs::create_dir_all(&state).expect("state dir");
        std::fs::write(state.join("history"), b"not a folder").expect("block history");

        let result = GitWriteTool
            .execute(json!({"operation": "discard", "paths": ["a.txt"]}), &ctx)
            .await;
        assert!(result.is_error, "{}", result.content);
        assert!(
            result
                .content
                .contains(rightkit_agent_engine_history::HISTORY_UNAVAILABLE),
            "{}",
            result.content
        );
        assert_eq!(
            std::fs::read(root.join("a.txt")).expect("read a"),
            UNCOMMITTED,
            "with no restore point the uncommitted work must be left as it is"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

    fn init_repo() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Agent Test").unwrap();
        config
            .set_str("user.email", "rightkit-agent@example.invalid")
            .unwrap();
        drop(config);
        (dir, repo)
    }

    fn ctx(root: &std::path::Path, mode: PermissionMode) -> ToolContext {
        ToolContext::new("git-write-test", root, mode, WorkspaceTrust::Trusted)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn init_through_a_link_out_of_the_workspace_creates_nothing_outside() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), workspace.path().join("link")).unwrap();
        let result = GitWriteTool
            .execute(
                json!({"operation": "init", "repo_path": "link/new"}),
                &ctx(workspace.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(result.is_error);
        assert!(!outside.path().join("new").exists());
    }

    #[tokio::test]
    async fn staging_a_large_file_succeeds_with_a_shortened_preview() {
        let (dir, _repo) = init_repo();
        let large = "a line of text\n".repeat(20 * 1024);
        std::fs::write(dir.path().join("large.txt"), large).unwrap();
        let args = json!({"operation":"stage", "paths":["large.txt"]});
        let context = ctx(dir.path(), PermissionMode::Bypass);
        let staged = GitWriteTool.execute(args, &context).await;
        assert!(!staged.is_error, "{}", staged.content);
        assert!(staged.content.contains("staged diff truncated"));
    }

    #[tokio::test]
    async fn stage_and_commit_emit_exact_receipts() {
        let (dir, _repo) = init_repo();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let tool = GitWriteTool;
        let staged = tool
            .execute(
                json!({"operation":"stage", "paths":["a.txt"]}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!staged.is_error, "{}", staged.content);
        assert!(staged.content.contains("a.txt"));
        let committed = tool
            .execute(
                json!({"operation":"commit", "message":"test commit"}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!committed.is_error, "{}", committed.content);
        assert!(committed.content.contains("test commit"));
    }

    #[tokio::test]
    async fn git_write_requires_bound_approval_outside_bypass() {
        let (dir, _repo) = init_repo();
        let result = GitWriteTool
            .execute(
                json!({"operation":"stage", "paths":["a.txt"]}),
                &ctx(dir.path(), PermissionMode::AutoSafe),
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("requires approval"));
    }

    #[tokio::test]
    async fn push_rejects_force_and_wildcard_refspecs() {
        let (dir, _repo) = init_repo();
        for refspec in [
            "+refs/heads/main:refs/heads/main",
            "refs/heads/*:refs/heads/*",
        ] {
            let result = GitWriteTool
                .execute(
                    json!({"operation":"push", "remote":"origin", "refspec":refspec}),
                    &ctx(dir.path(), PermissionMode::Bypass),
                )
                .await;
            assert!(result.is_error);
            assert!(result.content.contains("refused"));
        }
    }

    #[tokio::test]
    async fn stage_treats_wildcard_as_literal_and_never_stages_siblings() {
        let (dir, repo) = init_repo();
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();

        let wildcard = GitWriteTool
            .execute(
                json!({"operation":"stage", "paths":["*.txt"]}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(
            wildcard.is_error,
            "a nonexistent literal wildcard must fail"
        );
        assert_eq!(
            repo.index().unwrap().len(),
            0,
            "siblings must stay unstaged"
        );

        let exact = GitWriteTool
            .execute(
                json!({"operation":"stage", "paths":["a.txt"]}),
                &ctx(dir.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(!exact.is_error, "{}", exact.content);
        let reopened = Repository::open(dir.path()).unwrap();
        let index = reopened.index().unwrap();
        assert!(index.get_path(std::path::Path::new("a.txt"), 0).is_some());
        assert!(index.get_path(std::path::Path::new("b.txt"), 0).is_none());
    }

    #[test]
    fn a_push_past_its_deadline_says_the_remote_may_have_taken_it() {
        let remote_dir = tempfile::tempdir().unwrap();
        Repository::init_bare(remote_dir.path()).unwrap();
        let (dir, repo) = init_repo();
        let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature =
            git2::Signature::now("Agent Test", "rightkit-agent@example.invalid").unwrap();
        repo.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "init",
            &tree,
            &[],
        )
        .unwrap();
        repo.remote("origin", remote_dir.path().to_str().unwrap())
            .unwrap();
        let args = json!({"remote":"origin", "refspec":"refs/heads/main:refs/heads/main"});
        let error = push(&repo, &args, None, Instant::now()).unwrap_err();
        assert!(error.contains("may still have taken the push"), "{error}");
        drop(dir);
    }
}
