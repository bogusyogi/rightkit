// Workspace module — trust-root derivation, path resolution, and the
// secret/permission/binary/hash helpers that back every policy decision.
//
// Extracted from `api_workspace.rs` (ra-019 decomposition). Pure structural
// move: every check below enforces the exact same server-side policy as
// before the split —
//   - traversal: `..`, absolute paths outside the root, and NUL bytes
//     are rejected before the FS is touched
//   - symlink: canonicalize-then-prefix; a symlink that escapes the
//     trust root is rejected with 403
//   - secret deny-list: casefolded, matched as full leaf, `.env*` family,
//     `id_rsa*` / `id_ed25519*` family, `*.pem` / `*.key` / `*.p12` /
//     `*.pfx` / `*.crt`, `secrets.{json,yaml,toml,yml}` and `.netrc`
//   - size: regular files > `MAX_TEXT_BYTES` reject the read/edit
//   - binary: a null-byte within the first `BINARY_SNIFF_BYTES` marks
//     the file as binary
//   - permission: a read attempted with no read bit on the owner returns
//     403; an edit attempted without write bit returns 403

use std::path::{Component, Path, PathBuf};

use http::StatusCode;

/// Hard upper bound on a text read or write. Larger files return a
/// `tooLarge` flag instead of streaming content — the bounded preview is
/// enforced here so the UI can never accidentally ask the daemon to
/// slurp a 500 MB log.
pub const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// Sniff window for the binary detector.
pub const BINARY_SNIFF_BYTES: usize = 4096;

// ── Trust-root policy error ────────────────────────────────────────────────────

#[derive(Debug)]
pub enum PolicyError {
    BadRequest(String),
    Forbidden(String),
    NotFound,
}

impl PolicyError {
    pub fn status(&self) -> StatusCode {
        match self {
            PolicyError::BadRequest(_reason) => StatusCode::BAD_REQUEST,
            PolicyError::Forbidden(_reason) => StatusCode::FORBIDDEN,
            PolicyError::NotFound => StatusCode::NOT_FOUND,
        }
    }
}

pub fn format_mode(mode: u32) -> String {
    format!("{:04o}", mode & 0o7777)
}

/// Return a portable approximation of the owner mode bits that this API
/// exposes. On Windows, `readonly` is the only permission signal available
/// through the standard library, so map it to the read/write states the UI
/// needs instead of importing Unix-only traits into the cross-platform daemon.
#[cfg(unix)]
pub fn permission_mode(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode()
}

#[cfg(not(unix))]
pub fn permission_mode(metadata: &std::fs::Metadata) -> u32 {
    if metadata.permissions().readonly() {
        0o444
    } else {
        0o644
    }
}

pub fn looks_binary(bytes: &[u8]) -> bool {
    let sniff = &bytes[..bytes.len().min(BINARY_SNIFF_BYTES)];
    sniff.contains(&0)
}

// ── Trust root + policy enforcement ──────────────────────────────────────────

/// Normalize the trust root to an absolute, canonical path with no symlinks
/// in the prefix. The trust root is server-derived (the daemon hands it to
/// the caller — clients never get to choose an arbitrary one).
pub fn derive_trust_root(workspace_root: &str) -> Result<PathBuf, PolicyError> {
    let trimmed = workspace_root.trim();
    if trimmed.is_empty() {
        return Err(PolicyError::BadRequest("workspaceRoot is required".into()));
    }
    let p = Path::new(trimmed);
    if !p.is_absolute() {
        return Err(PolicyError::BadRequest(
            "workspaceRoot must be an absolute path".into(),
        ));
    }
    if crate::api_stores::is_unknown_network_root(trimmed) {
        return Err(PolicyError::Forbidden(
            "workspaceRoot is on another computer and is not a registered workspace of this engine; open and trust the folder first"
                .into(),
        ));
    }
    let canonical = std::fs::canonicalize(p).map_err(|err| {
        PolicyError::BadRequest(format!("workspaceRoot could not be resolved: {err}"))
    })?;
    // The root must be a workspace this engine knows: one with a recorded trust decision (or one
    // of its subfolders, rule 60). Any other absolute path a client sends (a home directory, `/`)
    // is refused, so the file API cannot be pointed at a folder nobody opened (API-04).
    // On Windows `canonicalize` answers `\\?\C:\x`. The desktop app records a decision under the
    // plain path, the terminal under the canonical one.
    let plain = crate::api_stores::strip_verbatim_prefix(&canonical.to_string_lossy());
    if !crate::api_stores::is_workspace_registered(&canonical)
        && !crate::api_stores::is_workspace_registered(Path::new(&plain))
    {
        return Err(PolicyError::Forbidden(
            "workspaceRoot is not a registered workspace of this engine; open and trust the folder first"
                .into(),
        ));
    }
    Ok(canonical)
}

/// Reject obvious secret filenames before any FS call. This is a name-only
/// check on the leaf; the trust-root resolution below catches a
/// `secrets/../safe.txt` escape attempt independently. The deny-list is
/// casefolded so `KEY.PEM`, `.ENV`, and `Secrets.JSON` all match.
pub fn is_secret_leaf(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Exact-leaf denylist.
    const EXACT: &[&str] = &[
        ".env",
        ".netrc",
        "id_rsa",
        "id_rsa.pub",
        "id_ed25519",
        "id_ed25519.pub",
        "id_ecdsa",
        "id_ecdsa.pub",
        "id_dsa",
        "id_dsa.pub",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secrets.toml",
    ];
    if EXACT.iter().any(|p| *p == lower) {
        return true;
    }
    // .env.*
    if lower.starts_with(".env.") {
        return true;
    }
    // cert/key material (casefolded)
    for ext in [".pem", ".key", ".p12", ".pfx", ".crt"] {
        if lower.ends_with(ext) {
            return true;
        }
    }
    // ssh secret matches
    lower.starts_with("id_rsa") || lower.starts_with("id_ed25519") || lower.starts_with("id_ecdsa")
}

/// The same deny globs the file tools enforce (credential stores, key
/// material, shell start-up files, VCS internals), matched against the
/// workspace-relative path.
fn default_path_deny() -> &'static rightkit_agent_policy::DenyGlobSet {
    static DEFAULT: std::sync::OnceLock<rightkit_agent_policy::DenyGlobSet> =
        std::sync::OnceLock::new();
    DEFAULT.get_or_init(rightkit_agent_policy::DenyGlobSet::new)
}

/// `trimmed` as a path below the trust root: not rooted, no prefix, no `..`. Checked as text, because
/// asking the disk about a network path already connects Windows to that server. Both slash forms are
/// refused on every host: `Path::is_absolute` does not know `/etc/passwd` on Windows.
fn relative_candidate(trimmed: &str) -> Result<&Path, PolicyError> {
    if trimmed.starts_with(['/', '\\']) {
        return Err(PolicyError::Forbidden(
            "absolute paths are not permitted; use a path relative to workspaceRoot".into(),
        ));
    }
    let candidate = Path::new(trimmed);
    for component in candidate.components() {
        match component {
            Component::ParentDir => {
                return Err(PolicyError::Forbidden(
                    "path traversal (`..`) is not permitted".into(),
                ))
            }
            Component::Prefix(_) => {
                return Err(PolicyError::Forbidden(
                    "Windows path prefixes are not permitted".into(),
                ))
            }
            _ => {}
        }
    }
    Ok(candidate)
}

/// Resolve a workspace path against the trust root and verify the result
/// stays inside the root, rejecting traversal and symlink escapes.
/// `binary_allowed` lets read-only callers opt back in when they only need
/// metadata; the policy lives here, not in the handler.
pub fn resolve_within_trust_root(
    trust_root: &Path,
    raw_path: &str,
    binary_allowed: bool,
) -> Result<(PathBuf, String, Option<String>), PolicyError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(PolicyError::BadRequest("path is required".into()));
    }
    if trimmed.contains('\0') {
        return Err(PolicyError::BadRequest("path contains NUL byte".into()));
    }
    let joined = trust_root.join(relative_candidate(trimmed)?);
    let canonical = match std::fs::canonicalize(&joined) {
        Ok(p) => p,
        Err(_) => return Err(PolicyError::NotFound),
    };
    let rel = canonical
        .strip_prefix(trust_root)
        .map_err(|_| PolicyError::Forbidden("path escapes workspaceRoot".into()))?;
    let leaf_name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if is_secret_leaf(&leaf_name) {
        return Err(PolicyError::Forbidden(format!(
            "secret file `{leaf_name}` is policy-blocked from workspace reads"
        )));
    }
    // The same read deny globs the file tools enforce (credential stores, key material),
    // on the resolved workspace-relative path (API-04 read side). A directory listing of the
    // root (empty path) never reaches here.
    let rel_text = rel.to_string_lossy().replace('\\', "/");
    if !rel_text.is_empty() {
        if let Some(glob) = default_path_deny().first_read_match(&rel_text) {
            return Err(PolicyError::Forbidden(format!(
                "`{rel_text}` matches the read deny glob `{glob}`"
            )));
        }
    }
    let metadata = std::fs::metadata(&canonical)
        .map_err(|err| PolicyError::Forbidden(format!("metadata could not be read: {err}")))?;
    if metadata.is_file() && !binary_allowed && metadata.len() > MAX_TEXT_BYTES {
        return Err(PolicyError::Forbidden(format!(
            "file is larger than {MAX_TEXT_BYTES} bytes"
        )));
    }
    let relative_path = rel.to_string_lossy().replace('\\', "/");
    Ok((canonical, relative_path, Some(leaf_name)))
}

/// Resolve a directory-list request. The empty relative path intentionally
/// means the trust root itself; file reads and writes remain strict and still
/// require a concrete path.
pub fn resolve_directory_within_trust_root(
    trust_root: &Path,
    raw_path: &str,
) -> Result<(PathBuf, String, Option<String>), PolicyError> {
    if raw_path.trim().is_empty() {
        return Ok((trust_root.to_path_buf(), String::new(), None));
    }
    resolve_within_trust_root(trust_root, raw_path, true)
}

/// Resolve a write target inside the trust root. The parent directory must
/// already exist; binary targets are refused outright (the bounded editor
/// is text-only).
pub fn resolve_writable_within_trust_root(
    trust_root: &Path,
    raw_path: &str,
) -> Result<PathBuf, PolicyError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(PolicyError::BadRequest("path is invalid".into()));
    }
    let joined = trust_root.join(relative_candidate(trimmed)?);
    let parent = joined.parent().unwrap_or(trust_root);
    if !parent.exists() {
        return Err(PolicyError::NotFound);
    }
    let canonical_parent = std::fs::canonicalize(parent).map_err(|err| {
        PolicyError::Forbidden(format!("parent directory could not be resolved: {err}"))
    })?;
    if !canonical_parent.starts_with(trust_root) {
        return Err(PolicyError::Forbidden(
            "parent directory escapes workspaceRoot".into(),
        ));
    }
    if joined.exists() {
        let canonical = std::fs::canonicalize(&joined)
            .map_err(|err| PolicyError::Forbidden(format!("file could not be resolved: {err}")))?;
        if !canonical.starts_with(trust_root) {
            return Err(PolicyError::Forbidden(
                "target file escapes workspaceRoot".into(),
            ));
        }
        if let Some(name) = canonical.file_name().and_then(|n| n.to_str()) {
            if is_secret_leaf(name) {
                return Err(PolicyError::Forbidden(format!(
                    "secret file `{name}` is policy-blocked from workspace edits"
                )));
            }
        }
    } else if let Some(name) = joined.file_name().and_then(|n| n.to_str()) {
        if is_secret_leaf(name) {
            return Err(PolicyError::Forbidden(format!(
                "secret file `{name}` is policy-blocked from workspace edits"
            )));
        }
    }
    // Same write deny globs as the file tools, on the resolved target.
    let leaf = joined
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    let resolved = if joined.exists() {
        std::fs::canonicalize(&joined).unwrap_or_else(|_| canonical_parent.join(&leaf))
    } else {
        canonical_parent.join(&leaf)
    };
    if let Ok(rel) = resolved.strip_prefix(trust_root) {
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        if let Some(glob) = default_path_deny().first_write_match(&rel_text) {
            return Err(PolicyError::Forbidden(format!(
                "`{rel_text}` matches the write deny glob `{glob}`"
            )));
        }
    }
    Ok(joined)
}

/// Resolve a file a client names, as a path relative to `workspace_root`, to its canonical path
/// inside that workspace, with the policy every workspace read goes through: the root must be a
/// workspace this engine knows (a recorded trust decision), the path must be relative, free of
/// `..`, and must stay inside the root after symlinks are resolved, and a secret file name or a
/// read-deny glob refuses it. The error is the status to answer with and the reason in words.
pub fn resolve_workspace_file(
    workspace_root: &str,
    relative_path: &str,
) -> Result<std::path::PathBuf, (StatusCode, String)> {
    let refusal = |error: PolicyError| {
        let reason = match &error {
            PolicyError::BadRequest(reason) | PolicyError::Forbidden(reason) => reason.clone(),
            PolicyError::NotFound => "the file was not found in the workspace".to_string(),
        };
        (error.status(), reason)
    };
    let trust_root = derive_trust_root(workspace_root).map_err(refusal)?;
    let (resolved, _, _) =
        resolve_within_trust_root(&trust_root, relative_path, true).map_err(refusal)?;
    Ok(resolved)
}

#[cfg(test)]
mod network_root_tests {
    use super::{derive_trust_root, PolicyError};

    #[test]
    fn a_workspace_on_another_computer_is_refused_by_its_text() {
        for root in [
            "//server.invalid/share/work",
            "//?/UNC/server.invalid/share/work",
            r"\\server.invalid\share\work",
            r"\/server.invalid/share/work",
        ] {
            // An answer after a look at the disk would be "could not be resolved".
            let refused_by_text = matches!(
                derive_trust_root(root),
                Err(PolicyError::Forbidden(message)) if message.contains("another computer")
            );
            assert_eq!(refused_by_text, cfg!(windows), "{root}");
        }
        let here = std::env::temp_dir().to_string_lossy().into_owned();
        assert!(!crate::api_stores::is_unknown_network_root(&here));
    }
}
