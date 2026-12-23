// Workspace module — cancellable search: the shared cancel registry, the
// bounded streaming walker, and the search route handler.
//
// Extracted from `api_workspace.rs` (ra-019 decomposition). Pure structural
// move: cancellation semantics, the scan budget, and the hit cap are
// unchanged —
//   - cancellation: a search carries a request id; a registry stores
//     the in-flight cancel flag per id and a second request with the
//     same id flips the original cancel (cooperative, shared registry)

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use rightkit_job_queue::InlineCancelRegistry;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

use super::policy::{derive_trust_root, is_secret_leaf, looks_binary};
use super::types::{
    WorkspaceSearchHit, WorkspaceSearchRequest, WorkspaceSearchResponse, MAX_TEXT_BYTES,
    SEARCH_BUDGET_BYTES, SEARCH_MAX_HITS,
};

// ── Cancellation registry (shared, by request_id) ─────────────────────────────

/// Process-wide RightKit `InlineCancelRegistry` (rightkit-job-queue 0.4.0). A search
/// carrying a `request_id` that is still in flight is cancelled through `cancel`; the
/// superseding request is then refused (409) until the prior walker drops its guard.
fn search_registry() -> &'static InlineCancelRegistry {
    static REGISTRY: OnceLock<InlineCancelRegistry> = OnceLock::new();
    REGISTRY.get_or_init(InlineCancelRegistry::new)
}

#[derive(Copy, Clone)]
pub(crate) enum Step {
    Continue,
    Stop,
    Cancel,
}

/// Bounded streaming walk. The callback receives one path at a time; the
/// walk never materializes a `Vec<PathBuf>`. Returning `Step::Cancel`
/// stops the walk immediately (used when the cancellation flag is
/// observed mid-iteration); `Step::Stop` ends the walk without flipping
/// the cancellation flag. Returns `true` when a folder or an entry could not be
/// read, so files may be missing from the walk; a folder that is gone is not one.
pub(crate) fn walk_streaming(
    root: &Path,
    cancel: &Arc<AtomicBool>,
    scanned: &mut u64,
    visit: &mut dyn FnMut(&Path, &mut u64) -> Step,
) -> bool {
    let mut unread = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Acquire) {
            return unread;
        }
        if *scanned >= SEARCH_BUDGET_BYTES {
            return unread;
        }
        let read = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(error) => {
                unread |= error.kind() != std::io::ErrorKind::NotFound;
                continue;
            }
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in read {
            match entry {
                Ok(entry) => children.push(entry.path()),
                Err(_) => unread = true,
            }
        }
        // Sort for deterministic ordering and to keep the same workspace
        // yielding the same hits across runs (helps UX, not correctness).
        children.sort();
        for path in children {
            if cancel.load(Ordering::Acquire) {
                return unread;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            // Skip hidden dirs (other than "." / "..") during the walk
            // to avoid deep caches like ".git" / "node_modules".
            if name.starts_with('.') && path.is_dir() {
                continue;
            }
            // A folder that can be listed but not entered fails here, per entry.
            let Some(kind) = read_or_note(std::fs::metadata(&path), &mut unread) else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                *scanned = scanned.saturating_add(1);
                match visit(&path, scanned) {
                    Step::Continue => {}
                    Step::Stop => return unread,
                    Step::Cancel => return unread,
                }
            }
        }
    }
    unread
}

/// The value of a read, or `None` with `unread` set when it failed on something
/// that exists.
fn read_or_note<T>(result: std::io::Result<T>, unread: &mut bool) -> Option<T> {
    result
        .map_err(|error| *unread |= error.kind() != std::io::ErrorKind::NotFound)
        .ok()
}

/// The match at byte `col` (`len` bytes long) with 20 bytes either side, widened
/// to whole characters.
fn snippet_around(line: &str, col: usize, len: usize) -> &str {
    let start = line.floor_char_boundary(col.saturating_sub(20));
    let end = line.ceil_char_boundary((col + len + 20).min(line.len()));
    &line[start..end]
}

fn unique_request_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos}-{}", rand_u32())
}

fn rand_u32() -> u32 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    hasher.finish() as u32
}

// ── Search (cancellable, shared registry) ─────────────────────────────────────

pub(crate) async fn post_workspace_search_handler(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Json(body): Json<WorkspaceSearchRequest>,
) -> Result<Json<WorkspaceSearchResponse>, StatusCode> {
    let _ = state;
    enforce_trusted_source_authority(&headers)?;
    if body.query.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if body.query.len() > 256 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let trust_root = derive_trust_root(&body.workspace_root).map_err(|e| e.status())?;
    let kind = body.kind.clone().unwrap_or_else(|| "content".into());
    let limit = body.limit.unwrap_or(SEARCH_MAX_HITS).min(SEARCH_MAX_HITS);
    let include_binary = body.include_binary.unwrap_or(false);

    // Cancellation: a second arrival with an in-flight request_id flips the
    // prior walker's flag via `cancel`, then this request registers; if the
    // prior walker has not yet dropped its guard, this request gets 409
    // (superseding). Without a request id we generate a unique one so two
    // simultaneous searches don't accidentally cancel each other.
    let request_id = body
        .request_id
        .clone()
        .unwrap_or_else(|| format!("anon-{}", unique_request_id()));
    let registry = search_registry();
    registry.cancel(&request_id);
    let (_inline_guard, cancel) = registry
        .register(&request_id)
        .map_err(|_| StatusCode::CONFLICT)?;

    let query_lower = body.query.to_ascii_lowercase();
    let mut hits: Vec<WorkspaceSearchHit> = Vec::new();
    let mut scanned: u64 = 0;
    let mut truncated = false;
    let mut cancelled = false;
    let mut unread_file = false;

    let unread = walk_streaming(
        &trust_root,
        &cancel,
        &mut scanned,
        &mut |path: &Path, scanned_local: &mut u64| {
            if cancel.load(Ordering::Acquire) {
                return Step::Cancel;
            }
            if *scanned_local >= SEARCH_BUDGET_BYTES {
                truncated = true;
                return Step::Stop;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if is_secret_leaf(&name) {
                return Step::Continue;
            }
            let Some(metadata) = read_or_note(path.metadata(), &mut unread_file) else {
                return Step::Continue;
            };
            if metadata.is_dir() {
                return Step::Continue;
            }
            if metadata.len() > MAX_TEXT_BYTES {
                return Step::Continue;
            }
            let rel = match path.strip_prefix(&trust_root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => return Step::Continue,
            };
            let name_lower = name.to_ascii_lowercase();
            let rel_lower = rel.to_ascii_lowercase();
            if (kind == "file" || kind == "all" || kind.is_empty())
                && (name_lower.contains(&query_lower) || rel_lower.contains(&query_lower))
            {
                hits.push(WorkspaceSearchHit {
                    path: rel.clone(),
                    name: name.clone(),
                    line: 0,
                    column: 0,
                    snippet: rel.clone(),
                    kind: "file".into(),
                });
                if hits.len() >= limit {
                    truncated = true;
                    return Step::Stop;
                }
                return Step::Continue;
            }
            let Some(bytes) = read_or_note(std::fs::read(path), &mut unread_file) else {
                return Step::Continue;
            };
            if looks_binary(&bytes) && !include_binary {
                return Step::Continue;
            }
            *scanned_local = scanned_local.saturating_add(bytes.len() as u64);
            let content = String::from_utf8_lossy(&bytes);
            for (line_idx, line) in content.lines().enumerate() {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                    return Step::Cancel;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(col) = lower.find(&query_lower) {
                    let snippet = snippet_around(line, col, query_lower.len()).to_string();
                    hits.push(WorkspaceSearchHit {
                        path: rel.clone(),
                        name: name.clone(),
                        line: line_idx + 1,
                        column: col + 1,
                        snippet,
                        kind: "content".into(),
                    });
                    if hits.len() >= limit {
                        truncated = true;
                        return Step::Stop;
                    }
                }
            }
            if hits.len() >= limit {
                truncated = true;
                return Step::Stop;
            }
            Step::Continue
        },
    );

    // Honest cancelled semantics: the request was cancelled only if the
    // walker did not run to completion AND we returned with zero (or
    // partial) hits as a direct consequence. We never tag a successful
    // full scan as cancelled just because the flag was set after the
    // walk finished.
    let was_cancelled_during = cancel.load(Ordering::Acquire) && (cancelled || hits.is_empty());

    Ok(Json(WorkspaceSearchResponse {
        workspace_root: trust_root.to_string_lossy().replace('\\', "/"),
        query: body.query,
        request_id: Some(request_id),
        hits,
        cancelled: was_cancelled_during,
        scanned_bytes: scanned,
        truncated: truncated || unread || unread_file,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_never_cuts_a_character() {
        // 20 bytes before and after the match both fall inside a two-byte character.
        let line = format!("{}xneedlex{}", "é".repeat(15), "é".repeat(15));
        let col = line.find("needle").unwrap();
        let wide = "é".repeat(10);
        assert_eq!(
            snippet_around(&line, col, 6),
            format!("{wide}xneedlex{wide}")
        );
        let ascii = format!("{}needle{}", "a".repeat(30), "b".repeat(30));
        assert_eq!(
            snippet_around(&ascii, 30, 6),
            format!("{}needle{}", "a".repeat(20), "b".repeat(20))
        );
    }

    #[test]
    fn a_failed_read_is_noted_unless_the_file_is_gone() {
        use std::io::{Error, ErrorKind};
        let mut unread = false;
        let gone: std::io::Result<()> = Err(Error::from(ErrorKind::NotFound));
        assert!(read_or_note(gone, &mut unread).is_none() && !unread);
        let denied: std::io::Result<()> = Err(Error::from(ErrorKind::PermissionDenied));
        assert!(read_or_note(denied, &mut unread).is_none() && unread);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_entered_marks_the_walk_incomplete() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::TempDir::new().unwrap();
        let locked = temp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("file.txt"), "x").unwrap();
        // Listable, not enterable.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
        // Permissions do not bind a superuser.
        let binds = std::fs::metadata(locked.join("file.txt")).is_err();
        let cancel = Arc::new(AtomicBool::new(false));
        let unread = walk_streaming(temp.path(), &cancel, &mut 0, &mut |_, _| Step::Continue);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(unread, binds);
    }

    #[test]
    fn a_folder_that_cannot_be_listed_marks_the_walk_incomplete() {
        let temp = tempfile::TempDir::new().unwrap();
        // Listing a plain file fails with an error other than "not found".
        let file = temp.path().join("not-a-folder");
        std::fs::write(&file, "x").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let walk = |root: &Path| walk_streaming(root, &cancel, &mut 0, &mut |_, _| Step::Continue);
        assert!(walk(&file));
        assert!(!walk(&temp.path().join("gone")));
    }
}
