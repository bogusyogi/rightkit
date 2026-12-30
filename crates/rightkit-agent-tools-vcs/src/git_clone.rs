//! ENG-44: on-device clone of a selected HTTPS repository into the app-owned
//! workspace, with progress, cancellation, auth, & cleanup after failure.
//! Uses the same guarded pattern as `git_write`: typed error strings, no
//! shell interpolation, workspace containment, non-force defaults.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use git2::{build::RepoBuilder, FetchOptions, RemoteCallbacks};
use rightkit_agent_policy::{
    CapabilityClass, PermissionDecision, PermissionEngine, PermissionMode,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct GitCloneTool;

#[async_trait::async_trait]
impl Tool for GitCloneTool {
    fn name(&self) -> &str {
        "git_clone"
    }

    fn description(&self) -> &str {
        "Clone an exact HTTPS repository URL into an empty app-owned workspace directory, with progress, cancellation, and cleanup of the partial clone on failure. Force and non-HTTPS remotes are refused."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["remote_url"],
            "properties": {
                "remote_url": { "type": "string", "description": "Exact HTTPS clone URL" },
                "repo_path": { "type": "string", "description": "Destination directory inside the workspace (defaults to workspace root)" },
                "branch": { "type": "string", "description": "Optional exact branch to check out after clone" }
            }
        })
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        Some(CapabilityClass::GitWrite)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        if ctx.permission_mode != PermissionMode::Bypass && !ctx.durable_write_approved {
            return ToolResult::error(
                "git_clone requires approval bound to this exact tool call.".to_string(),
            );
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
                "Git clone requires approval: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Some(mut rx) = ctx.cancel_rx.clone() {
            let flag = cancel_flag.clone();
            tokio::spawn(async move {
                if rx.changed().await.is_ok() && *rx.borrow() {
                    flag.store(true, Ordering::SeqCst);
                }
            });
        }
        let worker_args = args.clone();
        let workspace_root = ctx.workspace_root.clone();
        let github_token = ctx.github_token.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            clone(
                &worker_args,
                &workspace_root,
                github_token.as_deref(),
                cancel_flag,
            )
        })
        .await;
        match outcome.unwrap_or_else(|error| Err(format!("Clone task failed: {error}"))) {
            Ok(effect) => ToolResult::ok(
                json!({
                    "operation": "clone",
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

/// Minimal, dependency-free HTTPS-URL validation: the `tools` crate does not
/// depend on the `url` crate, so this checks exactly the invariants ENG-44
/// needs (scheme, no embedded credentials, non-empty host) without pulling in
/// a full parser. Query and fragment are stripped so a caller cannot smuggle
/// tokens through them.
fn validate_https_url(raw: &str) -> Result<String, String> {
    let rest = raw
        .strip_prefix("https://")
        .ok_or_else(|| "git_clone accepts HTTPS remotes only.".to_string())?;
    let authority_and_path = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, _) = authority_and_path
        .split_once('/')
        .unwrap_or((authority_and_path, ""));
    if authority.contains('@') {
        return Err("Remote URL must not contain credentials.".to_string());
    }
    if authority.is_empty() {
        return Err("Remote URL must name a host.".to_string());
    }
    Ok(format!("https://{authority_and_path}"))
}

/// Whether `url` is an HTTPS GitHub address, the only place the GitHub token may be sent.
fn is_github_url(url: &str) -> bool {
    url.starts_with("https://github.com/") || url.starts_with("https://api.github.com/")
}

fn callbacks(
    remote_url: &str,
    github_token: Option<&str>,
    cancel_flag: Arc<AtomicBool>,
) -> RemoteCallbacks<'static> {
    let github_token = github_token
        .filter(|_| is_github_url(remote_url))
        .map(str::to_owned);
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |url, _username, allowed| {
        if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) && is_github_url(url) {
            if let Some(token) = github_token.as_deref() {
                return git2::Cred::userpass_plaintext("x-access-token", token);
            }
        }
        git2::Cred::default()
    });
    callbacks.transfer_progress(move |_progress| !cancel_flag.load(Ordering::SeqCst));
    callbacks
}

/// Removes a failed clone: the directory itself when this call created it, else only what the
/// clone wrote into a directory that was empty before.
fn discard_partial_clone(destination: &Path, created: bool) {
    if created {
        let _ = std::fs::remove_dir_all(destination);
        return;
    }
    if let Ok(entries) = std::fs::read_dir(destination) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = match entry.file_type() {
                Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
                _ => std::fs::remove_file(&path),
            };
        }
    }
}

fn clone(
    args: &Value,
    workspace_root: &Path,
    github_token: Option<&str>,
    cancel_flag: Arc<AtomicBool>,
) -> Result<Value, String> {
    let raw_url = args["remote_url"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "git_clone requires exact 'remote_url'.".to_string())?;
    let remote_url = validate_https_url(raw_url)?;
    let requested = args["repo_path"].as_str().unwrap_or(".");
    let destination = crate::read_file::resolve_in_workspace(requested, workspace_root)?;
    let canonical_root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());

    let created_destination = !destination.exists();
    if destination.exists() {
        let has_entries = destination
            .read_dir()
            .map_err(|error| format!("Read clone destination: {error}"))?
            .next()
            .is_some();
        if has_entries {
            return Err(format!(
                "Clone destination '{}' is not empty.",
                destination.display()
            ));
        }
    } else {
        std::fs::create_dir_all(&destination)
            .map_err(|error| format!("Create clone destination: {error}"))?;
    }
    let canonical_destination = destination
        .canonicalize()
        .map_err(|error| format!("Resolve clone destination: {error}"))?;
    if !canonical_destination.starts_with(&canonical_root) {
        return Err(format!(
            "Clone destination '{}' escapes workspace root '{}'.",
            canonical_destination.display(),
            canonical_root.display()
        ));
    }

    let mut fetch = FetchOptions::new();
    fetch.remote_callbacks(callbacks(&remote_url, github_token, cancel_flag));
    let mut builder = RepoBuilder::new();
    builder.fetch_options(fetch);
    if let Some(branch) = args["branch"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Err(error) = builder.branch(branch) {
            discard_partial_clone(&destination, created_destination);
            return Err(format!("Clone failed: {error}"));
        }
    }
    let repo = match builder.clone(&remote_url, &destination) {
        Ok(repo) => repo,
        Err(error) => {
            // Cleanup after failure: never leave a half-populated directory
            // behind for the caller to mistake for a usable clone.
            discard_partial_clone(&destination, created_destination);
            return Err(format!("Clone failed: {error}"));
        }
    };
    Ok(json!({
        "repository": crate::git_read::repository_identity_path(&repo),
        "remoteUrl": crate::output_compaction::mask_secrets(&remote_url),
        "headBranch": repo.head().ok().and_then(|head| head.shorthand().ok().map(str::to_string))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::WorkspaceTrust;

    fn ctx(root: &std::path::Path, mode: PermissionMode) -> ToolContext {
        ToolContext::new("git-clone-test", root, mode, WorkspaceTrust::Trusted)
    }

    #[tokio::test]
    async fn clone_refuses_non_https_remote() {
        let workspace = tempfile::tempdir().unwrap();
        let result = GitCloneTool
            .execute(
                json!({"remote_url": "file:///nonexistent/source.git", "repo_path": "clone"}),
                &ctx(workspace.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("HTTPS"));
    }

    #[tokio::test]
    async fn clone_rejects_non_empty_destination() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("existing.txt"), "x").unwrap();
        let result = GitCloneTool
            .execute(
                json!({"remote_url": "https://github.com/example/example.git"}),
                &ctx(workspace.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("not empty"));
    }

    #[test]
    fn only_github_https_addresses_get_the_token() {
        assert!(is_github_url("https://github.com/example/example.git"));
        assert!(is_github_url(
            "https://api.github.com/repos/example/example"
        ));
        assert!(!is_github_url(
            "https://github.com.example.test/example.git"
        ));
        assert!(!is_github_url("https://evil.example.test/github.com/x.git"));
        assert!(!is_github_url("http://github.com/example/example.git"));
    }

    #[tokio::test]
    async fn a_failed_clone_into_the_workspace_root_keeps_the_root() {
        let workspace = tempfile::tempdir().unwrap();
        let result = GitCloneTool
            .execute(
                json!({"remote_url": "https://127.0.0.1:9/none.git"}),
                &ctx(workspace.path(), PermissionMode::Bypass),
            )
            .await;
        assert!(result.is_error);
        assert!(workspace.path().is_dir());
    }

    #[tokio::test]
    async fn clone_requires_approval_outside_bypass() {
        let workspace = tempfile::tempdir().unwrap();
        let result = GitCloneTool
            .execute(
                json!({"remote_url": "https://github.com/example/example.git"}),
                &ctx(workspace.path(), PermissionMode::AutoSafe),
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("requires approval"));
    }
}
