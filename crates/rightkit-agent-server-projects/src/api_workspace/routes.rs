// Workspace module — route registration plus the tree/file/artifact/recent
// handlers.
//
// Extracted from `api_workspace.rs` (ra-019 decomposition). Pure structural
// move: route paths, methods, and every handler's status/JSON contract are
// unchanged. Search lives in `search.rs`, the watch SSE route in
// `watcher.rs`; both are merged into the router built here so the exported
// `workspace_routes()` facade is byte-identical to the pre-split router.

use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
    Json, Router,
};
use rightkit_agent_engine_protocol::now_iso;
use std::path::Path;

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

use super::entries::{
    post_workspace_entry_handler, post_workspace_entry_rename_handler,
    post_workspace_trash_handler, post_workspace_trash_restore_handler,
};
use super::policy::{
    derive_trust_root, format_mode, looks_binary, permission_mode,
    resolve_directory_within_trust_root, resolve_within_trust_root,
    resolve_writable_within_trust_root,
};
use super::search::post_workspace_search_handler;
use super::types::{
    modified_iso, pretty_path, PolicyError, WorkspaceArtifact, WorkspaceArtifactsResponse,
    WorkspaceEntry, WorkspaceEntryKind, WorkspaceFileKind, WorkspaceFileQuery,
    WorkspaceFileResponse, WorkspaceFileSaveRequest, WorkspaceFileSaveResponse,
    WorkspaceRecentEntry, WorkspaceRecentResponse, WorkspaceTreeQuery, WorkspaceTreeResponse,
    MAX_CHILDREN_PER_LIST, MAX_TEXT_BYTES,
};
use super::watcher::get_workspace_watch_handler;

// ── Routes ────────────────────────────────────────────────────────────────────

pub fn workspace_routes() -> Router<DaemonState> {
    Router::new()
        .route("/workspace/tree", get(get_workspace_tree_handler))
        .route(
            "/workspace/tree/expand",
            post(post_workspace_tree_expand_handler),
        )
        .route("/workspace/file", get(get_workspace_file_handler))
        .route("/workspace/file", put(put_workspace_file_handler))
        .route("/workspace/entries", post(post_workspace_entry_handler))
        .route(
            "/workspace/entries/rename",
            post(post_workspace_entry_rename_handler),
        )
        .route("/workspace/trash", post(post_workspace_trash_handler))
        .route(
            "/workspace/trash/restore",
            post(post_workspace_trash_restore_handler),
        )
        .route("/workspace/search", post(post_workspace_search_handler))
        .route("/workspace/artifacts", get(get_workspace_artifacts_handler))
        .route("/workspace/recent", get(get_workspace_recent_handler))
        .route("/workspace/watch", get(get_workspace_watch_handler))
}

// ── Tree listing ──────────────────────────────────────────────────────────────

async fn get_workspace_tree_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Query(query): Query<WorkspaceTreeQuery>,
) -> Result<Json<WorkspaceTreeResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&query.workspace_root).map_err(|e| e.status())?;
    let rel = query.path.unwrap_or_default();
    let (canonical, pretty, _leaf) =
        resolve_directory_within_trust_root(&trust_root, &rel).map_err(|e| e.status())?;
    let metadata = std::fs::metadata(&canonical).map_err(|_| StatusCode::NOT_FOUND)?;
    if !metadata.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let entries = list_children(&canonical, &trust_root).map_err(|e| e.status())?;
    Ok(Json(WorkspaceTreeResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        path: pretty,
        truncated: entries.len() >= MAX_CHILDREN_PER_LIST,
        entries,
        last_known: false,
    }))
}

async fn post_workspace_tree_expand_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Json(body): Json<WorkspaceTreeQuery>,
) -> Result<Json<WorkspaceTreeResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&body.workspace_root).map_err(|e| e.status())?;
    let (canonical, pretty, _leaf) =
        resolve_directory_within_trust_root(&trust_root, &body.path.unwrap_or_default())
            .map_err(|e| e.status())?;
    let metadata = std::fs::metadata(&canonical).map_err(|_| StatusCode::NOT_FOUND)?;
    if !metadata.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let entries = list_children(&canonical, &trust_root).map_err(|e| e.status())?;
    Ok(Json(WorkspaceTreeResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        path: pretty,
        truncated: entries.len() >= MAX_CHILDREN_PER_LIST,
        entries,
        last_known: false,
    }))
}

pub(super) fn is_workspace_tree_noise(name: &str) -> bool {
    matches!(
        name,
        ".DS_Store"
            | ".git"
            | ".pnpm-store"
            | ".fastembed_cache"
            | ".audit"
            | ".tether"
            | "node_modules"
            | "target"
            | "coverage"
    )
}

fn list_children(dir: &Path, trust_root: &Path) -> Result<Vec<WorkspaceEntry>, PolicyError> {
    let read = std::fs::read_dir(dir)
        .map_err(|err| PolicyError::Forbidden(format!("read_dir failed: {err}")))?;
    let mut entries = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for child in read.flatten() {
        if entries.len() >= MAX_CHILDREN_PER_LIST {
            break;
        }
        let name = child.file_name().to_string_lossy().to_string();
        if name.is_empty() || is_workspace_tree_noise(&name) {
            continue;
        }
        let path = child.path();
        let rel = match path.strip_prefix(trust_root) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if !seen.insert(rel.clone()) {
            continue;
        }
        let metadata = match child.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let kind = if metadata.is_dir() {
            WorkspaceEntryKind::Directory
        } else {
            WorkspaceEntryKind::File
        };
        let suffix = if kind == WorkspaceEntryKind::File {
            Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{e}"))
        } else {
            None
        };
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| super::types::epoch_seconds_to_iso(d.as_secs()));
        entries.push(WorkspaceEntry {
            name,
            path: rel,
            kind,
            suffix,
            size_bytes: if kind == WorkspaceEntryKind::File {
                Some(metadata.len())
            } else {
                None
            },
            modified_at,
            git_status: None,
            child_count: if kind == WorkspaceEntryKind::Directory {
                Some(0)
            } else {
                None
            },
            truncated: None,
            last_known: None,
        });
    }
    // Direct-child only — order, dedupe, no recursion. Recursion is the
    // tree panel's job (it expands per-directory on user gesture).
    Ok(entries)
}

// ── File read ─────────────────────────────────────────────────────────────────

const NOT_UTF8: &str = "not UTF-8 text; editing it here would damage it";

async fn get_workspace_file_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Query(query): Query<WorkspaceFileQuery>,
) -> Result<Json<WorkspaceFileResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&query.workspace_root).map_err(|e| e.status())?;
    let (canonical, pretty, leaf) = match resolve_within_trust_root(&trust_root, &query.path, true)
    {
        Ok(v) => v,
        Err(PolicyError::NotFound) => {
            return Ok(Json(WorkspaceFileResponse {
                workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
                path: pretty_path(&query.path),
                kind: WorkspaceFileKind::Missing,
                size_bytes: 0,
                modified_at: None,
                fingerprint: None,
                content: None,
                permission: "0000".into(),
                truncated: false,
                reason: Some("path does not exist".into()),
            }));
        }
        Err(e) => return Err(e.status()),
    };
    let _ = leaf;
    let metadata = std::fs::metadata(&canonical).map_err(|_| StatusCode::NOT_FOUND)?;
    if metadata.is_dir() {
        return Ok(Json(WorkspaceFileResponse {
            workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
            path: pretty,
            kind: WorkspaceFileKind::Directory,
            size_bytes: 0,
            modified_at: None,
            fingerprint: None,
            content: None,
            permission: format_mode(permission_mode(&metadata)),
            truncated: false,
            reason: Some("path is a directory".into()),
        }));
    }
    let mode = permission_mode(&metadata);
    if mode & 0o400 == 0 {
        return Ok(Json(WorkspaceFileResponse {
            workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
            path: pretty,
            kind: WorkspaceFileKind::Missing,
            size_bytes: metadata.len(),
            modified_at: modified_iso(metadata.modified().ok()),
            fingerprint: None,
            content: None,
            permission: format_mode(mode),
            truncated: false,
            reason: Some("owner has no read permission".into()),
        }));
    }
    let size = metadata.len();
    if size > MAX_TEXT_BYTES {
        return Ok(Json(WorkspaceFileResponse {
            workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
            path: pretty,
            kind: WorkspaceFileKind::TooLarge,
            size_bytes: size,
            modified_at: modified_iso(metadata.modified().ok()),
            fingerprint: None,
            content: None,
            permission: format_mode(mode),
            truncated: false,
            reason: Some(format!("file is {size} bytes; limit is {MAX_TEXT_BYTES}")),
        }));
    }
    let bytes = match std::fs::read(&canonical) {
        Ok(b) => b,
        Err(err) => {
            return Ok(Json(WorkspaceFileResponse {
                workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
                path: pretty,
                kind: WorkspaceFileKind::Missing,
                size_bytes: size,
                modified_at: modified_iso(metadata.modified().ok()),
                fingerprint: None,
                content: None,
                permission: format_mode(mode),
                truncated: false,
                reason: Some(format!("read failed: {err}")),
            }));
        }
    };
    let fp = rightkit_fs::digest::sha256_bytes(&bytes);
    // Only text that a save can write back byte for byte is given out for editing.
    let text = if looks_binary(&bytes) {
        Err("binary file; preview disabled")
    } else {
        String::from_utf8(bytes).map_err(|_| NOT_UTF8)
    };
    let content = match text {
        Ok(content) => content,
        Err(reason) => {
            return Ok(Json(WorkspaceFileResponse {
                workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
                path: pretty,
                kind: WorkspaceFileKind::Binary,
                size_bytes: size,
                modified_at: modified_iso(metadata.modified().ok()),
                fingerprint: Some(fp),
                content: None,
                permission: format_mode(mode),
                truncated: false,
                reason: Some(reason.into()),
            }))
        }
    };
    Ok(Json(WorkspaceFileResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        path: pretty,
        kind: WorkspaceFileKind::File,
        size_bytes: size,
        modified_at: modified_iso(metadata.modified().ok()),
        fingerprint: Some(fp),
        content: Some(content),
        permission: format_mode(mode),
        truncated: false,
        reason: None,
    }))
}

// ── File save (fingerprint-guarded, atomic temp+rename) ──────────────────────

async fn put_workspace_file_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Json(body): Json<WorkspaceFileSaveRequest>,
) -> Result<Json<WorkspaceFileSaveResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&body.workspace_root).map_err(|e| e.status())?;
    let target =
        resolve_writable_within_trust_root(&trust_root, &body.path).map_err(|e| e.status())?;

    if let Some(base_revision) = body.base_revision.as_deref() {
        if base_revision.len() > 128 || base_revision.chars().any(char::is_control) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }

    // Enforce write-side size + binary policy BEFORE touching disk.
    if body.content.len() as u64 > MAX_TEXT_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    if looks_binary(body.content.as_bytes()) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    let metadata = std::fs::metadata(&target).map_err(|_| StatusCode::NOT_FOUND)?;
    if metadata.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mode = permission_mode(&metadata);
    if mode & 0o200 == 0 {
        return Err(StatusCode::FORBIDDEN);
    }
    let current = std::fs::read(&target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let current_fp = rightkit_fs::digest::sha256_bytes(&current);
    if !current_fp.eq_ignore_ascii_case(body.expected_fingerprint.trim()) {
        return Err(StatusCode::CONFLICT);
    }
    // A client that read the file before it was refused for editing holds a damaged copy of it.
    if looks_binary(&current) || std::str::from_utf8(&current).is_err() {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    // Atomic replace via rightkit-fs (same-directory temp, durable publish;
    // an existing file's mode is carried over on Unix).
    rightkit_fs::atomic_write(&target, body.content.as_bytes()).map_err(|err| {
        match err.kind() {
            Some(std::io::ErrorKind::PermissionDenied) => StatusCode::FORBIDDEN,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    })?;

    let new_metadata = std::fs::metadata(&target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let new_bytes = std::fs::read(&target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let new_fp = rightkit_fs::digest::sha256_bytes(&new_bytes);
    let modified_at = modified_iso(new_metadata.modified().ok()).unwrap_or_else(now_iso);
    Ok(Json(WorkspaceFileSaveResponse {
        ok: true,
        path: body.path,
        fingerprint: new_fp,
        size_bytes: new_metadata.len(),
        modified_at,
    }))
}

// ── Artifacts ─────────────────────────────────────────────────────────────────

async fn get_workspace_artifacts_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Query(query): Query<WorkspaceTreeQuery>,
) -> Result<Json<WorkspaceArtifactsResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&query.workspace_root).map_err(|e| e.status())?;
    let mut artifacts = Vec::new();
    let candidates = [
        ("generated-document", "AGENTS.md"),
        ("report", "REPORT.md"),
        ("changelog", "CHANGELOG.md"),
        ("readme", "README.md"),
    ];
    for (kind, leaf) in candidates {
        let candidate = trust_root.join(leaf);
        if !candidate.exists() {
            continue;
        }
        let metadata = match candidate.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let bytes = match std::fs::read(&candidate) {
            Ok(b) => b,
            Err(_) => continue,
        };
        artifacts.push(WorkspaceArtifact {
            id: format!("{kind}:{leaf}"),
            kind: kind.into(),
            path: leaf.into(),
            title: Some(leaf.into()),
            provenance: Some("workspace-root".into()),
            verdict: None,
            fingerprint: rightkit_fs::digest::sha256_bytes(&bytes),
            size_bytes: Some(metadata.len()),
            created_at: modified_iso(metadata.modified().ok()),
        });
    }
    Ok(Json(WorkspaceArtifactsResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        artifacts,
    }))
}

// ── Recent ────────────────────────────────────────────────────────────────────

async fn get_workspace_recent_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Query(query): Query<WorkspaceTreeQuery>,
) -> Result<Json<WorkspaceRecentResponse>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let trust_root = derive_trust_root(&query.workspace_root).map_err(|e| e.status())?;
    let rows = match state.storage.as_ref() {
        Some(storage) => storage
            .lock()
            .await
            .list_sessions()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        None => Vec::new(),
    };
    // A folder that is gone, or that nobody ever decided to trust or not, is not offered.
    let recents = recent_projects(rows, |root| {
        let root = Path::new(root);
        root.is_dir() && crate::api_stores::is_workspace_registered(root)
    });
    Ok(Json(WorkspaceRecentResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        recents,
    }))
}

/// Most projects one answer lists.
const MAX_RECENT_PROJECTS: usize = 50;

/// One entry per workspace folder of the stored root sessions, newest activity first. `keep`
/// says whether a folder is offered.
fn recent_projects(
    rows: Vec<rightkit_agent_engine_storage::SessionRow>,
    keep: impl Fn(&str) -> bool,
) -> Vec<WorkspaceRecentEntry> {
    let mut latest = std::collections::HashMap::<String, String>::new();
    for row in rows {
        if row.parent_session_id.is_some() || row.workspace_root.trim().is_empty() {
            continue;
        }
        let at = if row.updated_at.is_empty() {
            row.created_at
        } else {
            row.updated_at
        };
        let root = row.workspace_root.replace('\\', "/");
        let slot = latest.entry(root).or_default();
        if at > *slot {
            *slot = at;
        }
    }
    let mut ordered: Vec<(String, String)> = latest.into_iter().collect();
    ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ordered
        .into_iter()
        .filter(|(path, _)| keep(path))
        .take(MAX_RECENT_PROJECTS)
        .map(|(path, opened_at)| WorkspaceRecentEntry {
            name: Path::new(&path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone()),
            path,
            opened_at,
        })
        .collect()
}

#[cfg(test)]
mod recent_tests {
    use super::recent_projects;

    fn row(
        root: &str,
        updated: &str,
        parent: Option<&str>,
    ) -> rightkit_agent_engine_storage::SessionRow {
        serde_json::from_value(serde_json::json!({
            "id": format!("{root}-{updated}"),
            "title": "t",
            "workspace_root": root,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": updated,
            "parent_session_id": parent,
            "config_json": "{}",
        }))
        .expect("session row")
    }

    #[test]
    fn recents_are_one_per_root_session_folder_newest_first() {
        let rows = vec![
            row("/w/a", "2026-02-01T00:00:00Z", None),
            row("/w/b", "2026-03-01T00:00:00Z", None),
            row("/w/a", "2026-04-01T00:00:00Z", None),
            row("/w/child", "2026-05-01T00:00:00Z", Some("p")),
            row("/w/hidden", "2026-06-01T00:00:00Z", None),
        ];
        let listed: Vec<(String, String)> = recent_projects(rows, |root| root != "/w/hidden")
            .into_iter()
            .map(|entry| (entry.name, entry.opened_at))
            .collect();
        assert_eq!(
            listed,
            [
                ("a".to_string(), "2026-04-01T00:00:00Z".to_string()),
                ("b".to_string(), "2026-03-01T00:00:00Z".to_string()),
            ]
        );
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    async fn read(state: &DaemonState, root: &str, path: &str) -> WorkspaceFileResponse {
        let query = WorkspaceFileQuery {
            workspace_root: root.into(),
            path: path.into(),
        };
        get_workspace_file_handler(HeaderMap::new(), State(state.clone()), Query(query))
            .await
            .unwrap()
            .0
    }

    async fn save(
        state: &DaemonState,
        root: &str,
        path: &str,
        content: &str,
        fingerprint: Option<String>,
    ) -> Result<(), StatusCode> {
        let body = WorkspaceFileSaveRequest {
            workspace_root: root.into(),
            path: path.into(),
            content: content.into(),
            expected_fingerprint: fingerprint.unwrap(),
            base_revision: None,
        };
        put_workspace_file_handler(HeaderMap::new(), State(state.clone()), Json(body))
            .await
            .map(|_| ())
    }

    #[tokio::test]
    async fn text_that_is_not_utf8_is_neither_given_out_for_editing_nor_saved_over() {
        let state = crate::scratch_state::scratch_daemon();
        let folder = tempfile::tempdir().unwrap();
        let root = rightkit_fs::canonicalize_plain(folder.path()).unwrap();
        let root_text = root.to_string_lossy().into_owned();
        crate::inline_host_init::trust_workspace(&root_text).unwrap();

        // Windows-1252: "café" with one byte for the accented letter.
        let windows_text = b"caf\xe9 = 1\n";
        std::fs::write(root.join("old.ini"), windows_text).unwrap();
        let old = read(&state, &root_text, "old.ini").await;
        assert_eq!(old.kind, WorkspaceFileKind::Binary);
        assert_eq!(old.content, None);
        assert_eq!(old.reason.as_deref(), Some(NOT_UTF8));
        // What a client that still holds the damaged text would send.
        assert_eq!(
            save(
                &state,
                &root_text,
                "old.ini",
                "caf\u{fffd} = 2\n",
                old.fingerprint
            )
            .await,
            Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
        assert_eq!(std::fs::read(root.join("old.ini")).unwrap(), windows_text);

        std::fs::write(root.join("new.ini"), "café = 1\n").unwrap();
        let new = read(&state, &root_text, "new.ini").await;
        assert_eq!(new.content.as_deref(), Some("café = 1\n"));
        save(&state, &root_text, "new.ini", "café = 2\n", new.fingerprint)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("new.ini")).unwrap(),
            "café = 2\n"
        );
    }

    #[tokio::test]
    async fn a_folder_trusted_from_the_terminal_is_open_to_the_file_routes() {
        let state = crate::scratch_state::scratch_daemon();
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.txt"), "a\n").unwrap();
        // The terminal records the canonical path, on Windows with its `\\?\` prefix.
        let canonical = std::fs::canonicalize(folder.path()).unwrap();
        crate::inline_host_init::trust_workspace(&canonical.to_string_lossy().replace('\\', "/"))
            .unwrap();
        let file = read(&state, &folder.path().to_string_lossy(), "a.txt").await;
        assert_eq!(file.content.as_deref(), Some("a\n"));
    }
}
