//! An approval of a file change covers the files as they were when the person was asked.
//!
//! When a card for a file-changing call is raised, the daemon records what each file the call names
//! holds. When the answer is "yes", the files are read again. If one of them changed, appeared or
//! disappeared, or if the call's arguments differ, the call does not run: the person approved a
//! change to something else.

use rightkit_agent_coding_tools::{ToolContext, ToolRegistry};
use rightkit_agent_engine_protocol::PendingApprovalContext;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Files up to this size are compared by content; a larger one by its length and change time.
const MAX_HASHED_BYTES: u64 = 64 * 1024 * 1024;

/// How long an answer waits for the record of its own card, which is made as the card is shown.
const RECORD_WAIT: Duration = Duration::from_secs(2);

/// The code of a refusal, in the HTTP answer, the stored event and the waiting call's context.
pub(crate) const FILE_CHANGED: &str = "approval_file_changed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Content {
    Missing,
    Bytes(String),
    /// A folder, a special file, an unreadable or a very large file: what its metadata says.
    Other(String),
}

/// What a path led to: the file it resolves to (a link may be pointed elsewhere) and its content.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    resolved: Option<PathBuf>,
    content: Content,
}

struct Asked {
    arguments: String,
    files: Vec<(PathBuf, Seen)>,
}

type AskedKey = (String, String);

fn asked() -> MutexGuard<'static, HashMap<AskedKey, Asked>> {
    static ASKED: std::sync::OnceLock<Mutex<HashMap<AskedKey, Asked>>> = std::sync::OnceLock::new();
    ASKED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn key(session_id: &str, call_id: &str) -> AskedKey {
    (session_id.to_string(), call_id.to_string())
}

fn look(path: &Path) -> Seen {
    let resolved = std::fs::canonicalize(path).ok();
    let content = match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Content::Missing,
        Err(error) => Content::Other(format!("unreadable: {:?}", error.kind())),
        Ok(meta) if meta.is_file() && meta.len() <= MAX_HASHED_BYTES => match std::fs::read(path) {
            Ok(bytes) => Content::Bytes(rightkit_fs::digest::sha256_bytes(&bytes)),
            Err(error) => Content::Other(format!("unreadable: {:?}", error.kind())),
        },
        // A folder's own change time moves whenever something in it does, so only that it is one.
        Ok(meta) if meta.is_dir() => Content::Other("folder".to_string()),
        Ok(meta) => Content::Other(format!("{} bytes, {:?}", meta.len(), meta.modified().ok())),
    };
    Seen { resolved, content }
}

fn look_at_all(paths: Vec<PathBuf>) -> Vec<(PathBuf, Seen)> {
    paths
        .into_iter()
        .map(|path| {
            let seen = look(&path);
            (path, seen)
        })
        .collect()
}

/// The files `tool` would change with `arguments`, or `None` when it is not a tool that changes the
/// files its arguments name (a shell command, for one, names none that can be relied on).
fn changed_files(tool: &str, arguments: &str, workspace: &Path) -> Option<Vec<PathBuf>> {
    let args: serde_json::Value = serde_json::from_str(arguments).unwrap_or_default();
    let mut named: Vec<String> = Vec::new();
    let mut take = |value: Option<&serde_json::Value>| {
        if let Some(path) = value.and_then(serde_json::Value::as_str) {
            named.push(path.trim().to_string());
        }
    };
    match tool {
        "write_file" | "edit_file" | "multi_edit" | "undo_edit" => take(args.get("path")),
        "file_service" => {
            take(args.get("path"));
            take(args.get("destination"));
            for operation in args
                .get("operations")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                take(operation.get("path"));
                take(operation.get("destination"));
            }
        }
        "apply_patch" => {
            let patch = args.get("patch").and_then(serde_json::Value::as_str);
            named.extend(patch.into_iter().flat_map(patched_files));
        }
        _ => return None,
    }
    let mut files: Vec<PathBuf> = named
        .into_iter()
        .filter(|path| !path.is_empty())
        .map(|path| workspace.join(path))
        .collect();
    files.sort();
    files.dedup();
    Some(files)
}

/// The files a patch's `*** ` headers name, in both formats `apply_patch` reads.
fn patched_files(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|line| line.strip_prefix("*** "))
        .map(str::trim)
        .filter(|header| {
            !["Begin Patch", "End Patch", "End of File"]
                .iter()
                .any(|marker| header.eq_ignore_ascii_case(marker))
        })
        .map(|header| {
            ["Update File:", "Add File:", "Delete File:", "Move to:"]
                .iter()
                .find_map(|prefix| header.strip_prefix(prefix))
                .unwrap_or(header)
                .trim()
                .to_string()
        })
        .collect()
}

/// The files the call would change: the ones its arguments name and the ones its tool says it writes.
/// `None` for a call that names none.
fn bound_files(
    session_id: &str,
    workspace: &str,
    context: &PendingApprovalContext,
    tools: Option<&ToolRegistry>,
) -> Option<Vec<PathBuf>> {
    let arguments = context.arguments_json.as_deref().unwrap_or_default();
    let named = changed_files(&context.tool_name, arguments, Path::new(workspace));
    let written = tools
        .and_then(|tools| tools.get(&context.tool_name))
        .map(|tool| {
            let args = serde_json::from_str(arguments).unwrap_or_default();
            // Only paths are asked for; nothing is run in this context.
            let paths_only = ToolContext::new(
                session_id,
                workspace,
                rightkit_agent_policy::PermissionMode::Ask,
                rightkit_agent_policy::WorkspaceTrust::Untrusted,
            );
            tool.write_targets(&args, &paths_only)
        })
        .unwrap_or_default();
    if named.is_none() && written.is_empty() {
        return None;
    }
    let mut files = named.unwrap_or_default();
    files.extend(written);
    files.sort();
    files.dedup();
    Some(files)
}

/// Record what the files of a card's call hold, as the card is shown. Does nothing for a call that
/// names no files.
pub(crate) async fn record(
    session_id: &str,
    call_id: &str,
    workspace: &str,
    context: &PendingApprovalContext,
    tools: Option<&ToolRegistry>,
) {
    let arguments = context.arguments_json.clone().unwrap_or_default();
    let Some(files) = bound_files(session_id, workspace, context, tools) else {
        return;
    };
    let Ok(files) = tokio::task::spawn_blocking(move || look_at_all(files)).await else {
        return;
    };
    asked().insert(key(session_id, call_id), Asked { arguments, files });
}

/// The call was answered, or its wait ended.
pub(crate) fn forget(session_id: &str, call_id: &str) {
    asked().remove(&key(session_id, call_id));
}

pub(crate) fn forget_session(session_id: &str) {
    asked().retain(|(session, _), _| session != session_id);
}

/// Whether an approval given now still covers what the person was asked about. `Err` is the reason
/// it does not, written for the person and for the model.
pub(crate) async fn still_covers(
    session_id: &str,
    call_id: &str,
    workspace: &str,
    context: &PendingApprovalContext,
    tools: Option<&ToolRegistry>,
) -> Result<(), String> {
    let arguments = context.arguments_json.clone().unwrap_or_default();
    if bound_files(session_id, workspace, context, tools).is_none() {
        return Ok(());
    }
    let wanted = key(session_id, call_id);
    let waiting_since = tokio::time::Instant::now();
    let recorded = loop {
        let found = asked()
            .get(&wanted)
            .map(|asked| (asked.arguments.clone(), asked.files.clone()));
        if found.is_some() || waiting_since.elapsed() >= RECORD_WAIT {
            break found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let not_run = format!("The approved `{}` call was not run", context.tool_name);
    let Some((asked_arguments, files)) = recorded else {
        return Err(format!(
            "{not_run}: the daemon has no record of what its files held when the approval was asked for."
        ));
    };
    if asked_arguments != arguments {
        return Err(format!(
            "{not_run}: its arguments are not the ones the approval was asked for."
        ));
    }
    let workspace = PathBuf::from(workspace);
    let changed = tokio::task::spawn_blocking(move || changes_since(&files, &workspace))
        .await
        .unwrap_or_else(|_| vec!["its files could not be read again".to_string()]);
    if changed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{not_run}, because what it would change is no longer what the approval was asked for: {}. Nothing was written. Read the current content and, if the change is still right, ask again.",
        changed.join("; ")
    ))
}

fn changes_since(files: &[(PathBuf, Seen)], workspace: &Path) -> Vec<String> {
    files
        .iter()
        .filter_map(|(path, before)| {
            let now = look(path);
            if now == *before {
                return None;
            }
            let name = path.strip_prefix(workspace).unwrap_or(path).display();
            Some(match (&before.content, &now.content) {
                (Content::Missing, _) => format!("{name} was created in the meantime"),
                (_, Content::Missing) => format!("{name} was deleted in the meantime"),
                _ => format!("{name} changed in the meantime"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(tool: &str, arguments: serde_json::Value) -> PendingApprovalContext {
        PendingApprovalContext {
            request_id: None,
            tool_name: tool.to_string(),
            binding: Default::default(),
            command: None,
            network: None,
            payload_digest: None,
            effects: None,
            arguments_json: Some(arguments.to_string()),
            requested_at: None,
            reason: None,
            policy_source: None,
            proposed_change: None,
        }
    }

    async fn asked_then(
        session: &str,
        tool: &str,
        arguments: serde_json::Value,
        workspace: &Path,
        meanwhile: impl FnOnce(),
    ) -> Result<(), String> {
        let context = context(tool, arguments);
        let root = workspace.to_string_lossy().to_string();
        record(session, "call", &root, &context, None).await;
        meanwhile();
        let answer = still_covers(session, "call", &root, &context, None).await;
        forget_session(session);
        answer
    }

    #[tokio::test]
    async fn an_unchanged_file_is_covered() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one").unwrap();
        let args = serde_json::json!({"path": "a.txt", "old_string": "one", "new_string": "two"});
        let answer = asked_then("bind-same", "edit_file", args, dir.path(), || {
            // Written again with the same bytes: the content is what was approved.
            std::fs::write(dir.path().join("a.txt"), "one").unwrap();
        });
        assert_eq!(answer.await, Ok(()));
    }

    #[tokio::test]
    async fn a_file_changed_created_or_deleted_meanwhile_is_not_covered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let args = serde_json::json!({"path": "a.txt", "content": "new"});

        std::fs::write(&file, "one").unwrap();
        let changed = asked_then(
            "bind-changed",
            "write_file",
            args.clone(),
            dir.path(),
            || {
                std::fs::write(&file, "other").unwrap();
            },
        );
        assert!(changed.await.unwrap_err().contains("a.txt changed"));

        let deleted = asked_then(
            "bind-deleted",
            "write_file",
            args.clone(),
            dir.path(),
            || {
                std::fs::remove_file(&file).unwrap();
            },
        );
        assert!(deleted.await.unwrap_err().contains("a.txt was deleted"));

        let created = asked_then("bind-created", "write_file", args, dir.path(), || {
            std::fs::write(&file, "someone else's").unwrap();
        });
        assert!(created.await.unwrap_err().contains("a.txt was created"));
    }

    #[tokio::test]
    async fn other_arguments_are_not_covered() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let shown = context(
            "write_file",
            serde_json::json!({"path": "a", "content": "x"}),
        );
        let sent = context(
            "write_file",
            serde_json::json!({"path": "a", "content": "y"}),
        );
        record("bind-args", "call", &root, &shown, None).await;
        let answer = still_covers("bind-args", "call", &root, &sent, None).await;
        forget_session("bind-args");
        assert!(answer.unwrap_err().contains("arguments"));
    }

    #[tokio::test]
    async fn a_call_that_names_no_files_is_not_held_up() {
        let shell = context("shell", serde_json::json!({"command": "ls"}));
        assert_eq!(
            still_covers("bind-shell", "call", "/nowhere", &shell, None).await,
            Ok(())
        );
    }

    #[test]
    fn every_file_a_patch_or_a_batch_names_is_watched() {
        let root = Path::new("/w");
        let codex = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: b.rs\n+z\n*** End Patch";
        let args = serde_json::json!({ "patch": codex }).to_string();
        assert_eq!(
            changed_files("apply_patch", &args, root).unwrap(),
            [PathBuf::from("/w/b.rs"), PathBuf::from("/w/src/a.rs")]
        );
        let own = serde_json::json!({"patch": "*** src/a.rs\n--- x\n+++ y"}).to_string();
        assert_eq!(
            changed_files("apply_patch", &own, root).unwrap(),
            [PathBuf::from("/w/src/a.rs")]
        );
        let batch = serde_json::json!({"operation": "batch", "operations": [
            {"operation": "move", "path": "a", "destination": "b"},
            {"operation": "delete", "path": "/abs/c"},
        ]})
        .to_string();
        assert_eq!(
            changed_files("file_service", &batch, root).unwrap(),
            [
                PathBuf::from("/abs/c"),
                PathBuf::from("/w/a"),
                PathBuf::from("/w/b")
            ]
        );
        assert!(changed_files("shell", "{}", root).is_none());
    }
}
