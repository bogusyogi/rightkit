//! Workspace path containment and the path-deny rules.

// `read_file` — read a file from the workspace, with optional line offset/limit.

use crate::context::ToolContext;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};

/// Lexically normalize a path, resolving `.` and `..` components without
/// touching the filesystem. A leading `..` that climbs above the base is
/// preserved so the workspace boundary check below can reject it.
pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether `root` is in a git checkout. There a walk requires git, so that the ignore files above
/// the checkout do not count: a sub-agent's checkout is in a folder that is ignored as a whole.
#[doc(hidden)]
pub fn in_git(root: &Path) -> bool {
    root.ancestors().any(|folder| folder.join(".git").exists())
}

/// Compare filesystem scopes component-wise, treating Windows canonical
/// drive/UNC prefixes as the same paths as their ordinary spellings.
/// Physical symlink/junction containment is checked separately below.
pub fn path_is_within(path: &Path, root: &Path) -> bool {
    fn comparison_path(path: &Path) -> PathBuf {
        #[cfg(windows)]
        {
            use std::path::Prefix;
            let mut components = path.components();
            if let Some(Component::Prefix(prefix)) = components.next() {
                let ordinary = match prefix.kind() {
                    Prefix::VerbatimDisk(drive) => {
                        Some(PathBuf::from(format!("{}:", char::from(drive))))
                    }
                    Prefix::VerbatimUNC(server, share) => {
                        let mut prefix = std::ffi::OsString::from(r"\\");
                        prefix.push(server);
                        prefix.push(r"\");
                        prefix.push(share);
                        Some(PathBuf::from(prefix))
                    }
                    _ => None,
                };
                if let Some(mut ordinary) = ordinary {
                    ordinary.extend(components);
                    return normalize_lexical(&ordinary);
                }
            }
        }
        normalize_lexical(path)
    }
    // Windows paths are case-insensitive: compare components case-folded.
    fn folded(path: PathBuf) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(path.to_string_lossy().to_lowercase())
        }
        #[cfg(not(windows))]
        {
            path
        }
    }
    !root.as_os_str().is_empty()
        && folded(comparison_path(path)).starts_with(folded(comparison_path(root)))
}

/// Resolve `path_str` and return a path normalized but *not* boundary-checked.
/// Used by read-only helpers (search, git diff). Prefer `resolve_in_workspace`
/// for anything that reads or writes file contents directly.
pub fn resolve_path(path_str: &str, workspace_root: &Path) -> PathBuf {
    let raw = Path::new(path_str);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workspace_root.join(raw)
    };
    normalize_lexical(&joined)
}

/// Canonicalize `path` for the purpose of a workspace-boundary check. If the
/// path itself doesn't exist yet (a not-yet-created file), canonicalize the
/// deepest existing ancestor directory and re-join the remaining components —
/// this keeps "create a new file at foo/bar.txt" working while still
/// resolving through any symlink/junction ancestor so the check below sees
/// where the path *actually* lands on disk, not just its lexical spelling.
pub fn canonicalize_for_boundary_check(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if existing.as_os_str().is_empty() {
            return normalize_lexical(path);
        }
        if let Ok(canon) = existing.canonicalize() {
            let mut result = canon;
            for component in tail.iter().rev() {
                result.push(component);
            }
            return result;
        }
        match existing.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                existing = match existing.parent() {
                    Some(p) => p.to_path_buf(),
                    None => return normalize_lexical(path),
                };
            }
            None => return normalize_lexical(path),
        }
    }
}

/// Resolve `path_str` against the workspace root and guarantee the result stays
/// inside the workspace. Absolute paths outside the root and relative `..`
/// traversal that escapes the root are rejected. Symlinks and junctions that
/// resolve outside the workspace are also rejected — without canonicalizing
/// the *final* resolved path (not just the lexical join), a directory
/// junction or file symlink placed inside the workspace can point anywhere on
/// disk and this check would never see it (audit A-4, 2026-07-04). This is
/// the security boundary for the file-content tools — without it an agent
/// could read or write anywhere the daemon user has access (e.g.
/// `/etc/passwd`, `../../.ssh/id_rsa`, or a symlinked/junctioned escape).
pub fn resolve_in_workspace(path_str: &str, workspace_root: &Path) -> Result<PathBuf, String> {
    // Fail closed on an empty workspace root. Otherwise a relative path resolves
    // against the daemon's process cwd, and the escape check below is defeated
    // (an empty lexical root is a prefix of every path), letting an agent read
    // or write into whatever directory the daemon was launched from.
    if workspace_root.as_os_str().is_empty() {
        return Err(format!(
            "Cannot resolve '{path_str}': this session has no workspace root. \
             Open a folder for the session before reading or writing files."
        ));
    }
    let resolved = resolve_path(path_str, workspace_root);
    // Canonicalize the root if it exists; fall back to a lexical normalization
    // so a not-yet-created workspace still resolves predictably.
    let canonical_root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| normalize_lexical(workspace_root));
    let lexical_root = normalize_lexical(workspace_root);
    let lexical_ok =
        path_is_within(&resolved, &canonical_root) || path_is_within(&resolved, &lexical_root);
    if !lexical_ok {
        return Err(format!(
            "Path '{path_str}' escapes the workspace root '{}'",
            workspace_root.display()
        ));
    }
    // Lexically inside the workspace is not enough: re-check where the path
    // *actually* resolves on disk once symlinks/junctions are followed.
    let canonical_resolved = canonicalize_for_boundary_check(&resolved);
    if path_is_within(&canonical_resolved, &canonical_root) {
        Ok(resolved)
    } else {
        Err(format!(
            "Path '{path_str}' escapes the workspace root '{}' via a symlink or junction",
            workspace_root.display()
        ))
    }
}

/// Where a file tool may go: the workspace, and as far as the session's own shell goes. In
/// `Bypass` nothing holds the shell to the workspace. In `AutoSafe` it writes to the temporary
/// directory, so what it left there may be read. The deny globs apply on top.
#[doc(hidden)]
pub fn resolve_for(
    path_str: &str,
    ctx: &crate::ToolContext,
    access: PathAccess,
) -> Result<PathBuf, String> {
    use rightkit_agent_policy::PermissionMode;
    resolve_in_workspace(path_str, &ctx.workspace_root).or_else(|refused| {
        let target = canonicalize_for_boundary_check(&resolve_path(path_str, &ctx.workspace_root));
        let reachable = match ctx.permission_mode {
            PermissionMode::Bypass => true,
            PermissionMode::AutoSafe => {
                access == PathAccess::Read
                    && std::env::temp_dir()
                        .canonicalize()
                        .is_ok_and(|temporary| path_is_within(&target, &temporary))
            }
            _ => false,
        };
        if reachable && !ctx.workspace_root.as_os_str().is_empty() {
            Ok(target)
        } else {
            Err(refused)
        }
    })
}

pub fn policy_target_path(path: &Path, workspace_root: &Path) -> String {
    let canonical_root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| normalize_lexical(workspace_root));
    let candidate = path
        .canonicalize()
        .unwrap_or_else(|_| normalize_lexical(path));

    candidate
        .strip_prefix(&canonical_root)
        .or_else(|_| candidate.strip_prefix(normalize_lexical(workspace_root)))
        .unwrap_or(&candidate)
        .to_string_lossy()
        .replace('\\', "/")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathAccess {
    Read,
    Write,
}

pub fn default_path_deny() -> &'static rightkit_agent_policy::DenyGlobSet {
    static DEFAULT: std::sync::OnceLock<rightkit_agent_policy::DenyGlobSet> =
        std::sync::OnceLock::new();
    DEFAULT.get_or_init(rightkit_agent_policy::DenyGlobSet::new)
}

/// Enforce the configured `deny-read-globs` / `deny-write-globs` (plus the
/// always-on defaults) on `path` before any IO. The path is tested in every
/// spelling an attacker could steer between: the lexical workspace-relative
/// form and the fully canonical form (symlinks/junctions followed, including
/// through the deepest existing ancestor of a not-yet-created target). A match
/// on ANY form denies; no form can lift a deny. Paths that land outside the
/// workspace are tested by their absolute canonical spelling.
pub fn enforce_path_deny(ctx: &ToolContext, path: &Path, access: PathAccess) -> Result<(), String> {
    let deny = ctx
        .path_deny
        .as_deref()
        .unwrap_or_else(|| default_path_deny());
    let root = &ctx.workspace_root;
    let canonical_root = root
        .canonicalize()
        .unwrap_or_else(|_| normalize_lexical(root));
    let lexical = if path.is_absolute() {
        normalize_lexical(path)
    } else {
        normalize_lexical(&root.join(path))
    };
    let canonical = canonicalize_for_boundary_check(&lexical);
    let mut spellings: Vec<String> = Vec::new();
    for candidate in [&lexical, &canonical] {
        let rel = candidate
            .strip_prefix(&canonical_root)
            .or_else(|_| candidate.strip_prefix(normalize_lexical(root)))
            .ok();
        match rel {
            Some(rel) => spellings.push(rel.to_string_lossy().replace('\\', "/")),
            None => spellings.push(candidate.to_string_lossy().replace('\\', "/")),
        }
    }
    for spelling in spellings {
        let hit = match access {
            PathAccess::Read => deny.first_read_match(&spelling).map(|g| ("read", g)),
            PathAccess::Write => deny.first_write_match(&spelling).map(|g| ("write", g)),
        };
        if let Some((kind, glob)) = hit {
            return Err(format!(
                "Permission denied: '{spelling}' matches {kind} deny-glob '{glob}' (policy: deny-glob:{kind})"
            ));
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
pub mod symlink_escape_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn windows_scope_equivalence_preserves_boundaries() {
        let workspace = tempdir().unwrap();
        let canonical = workspace.path().canonicalize().unwrap();
        let ordinary = canonical
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        let target = Path::new(&ordinary).join("new-file.txt");
        assert!(path_is_within(&target, &canonical));
        assert!(path_is_within(
            &canonical.join("new-file.txt"),
            Path::new(&ordinary)
        ));
        assert!(resolve_in_workspace(target.to_str().unwrap(), &canonical).is_ok());
        assert!(!path_is_within(
            &canonical.join(r"..\outside.txt"),
            &canonical
        ));
        assert!(!path_is_within(
            Path::new(&format!("{ordinary}-other/file")),
            &canonical
        ));
        assert!(path_is_within(
            Path::new(r"\\server\share\repo\file"),
            Path::new(r"\\?\UNC\server\share\repo")
        ));
        assert!(!path_is_within(
            Path::new(r"\\server\other\repo\file"),
            Path::new(r"\\?\UNC\server\share\repo")
        ));
    }
}

pub const MAX_TEXT_LINE_BYTES: usize = MAX_TEXT_LINE_SCALARS * 4;

/// The 1-based number of the first line of `path` that `read_file` cannot show whole.
pub fn first_cut_line(path: &Path) -> Option<usize> {
    let mut reader = BufReader::new(std::fs::File::open(path).ok()?);
    let mut number = 0;
    while let Some((_, cut)) = read_text_line(&mut reader).ok()? {
        number += 1;
        if cut {
            return Some(number);
        }
    }
    None
}

/// Consume one line without allowing an unterminated multi-gigabyte line to
/// allocate proportionally. The reader retains at most enough UTF-8 bytes for
/// 2,000 Unicode scalars, discarding the rest until its delimiter.
pub fn read_text_line(reader: &mut impl BufRead) -> std::io::Result<Option<(String, bool)>> {
    let mut kept = Vec::with_capacity(MAX_TEXT_LINE_BYTES);
    let mut saw_bytes = false;
    let mut truncated = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            if !saw_bytes {
                return Ok(None);
            }
            break;
        }
        saw_bytes = true;
        let take = buffer
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| index + 1)
            .unwrap_or(buffer.len());
        let available = MAX_TEXT_LINE_BYTES.saturating_sub(kept.len());
        let copy = take.min(available);
        kept.extend_from_slice(&buffer[..copy]);
        truncated |= copy < take;
        let completed = buffer[take - 1] == b'\n';
        reader.consume(take);
        if completed {
            break;
        }
    }
    if kept.ends_with(b"\n") {
        kept.pop();
    }
    if kept.ends_with(b"\r") {
        kept.pop();
    }
    let text = String::from_utf8_lossy(&kept);
    let scalar_count = text.chars().count();
    let content = text.chars().take(MAX_TEXT_LINE_SCALARS).collect::<String>();
    Ok(Some((
        content,
        truncated || scalar_count > MAX_TEXT_LINE_SCALARS,
    )))
}

pub const MAX_TEXT_LINE_SCALARS: usize = 2_000;

#[cfg(test)]
pub mod empty_root_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn resolve_in_workspace_rejects_empty_root() {
        // An empty workspace root must fail closed — otherwise a relative path
        // resolves against the daemon's cwd and the escape check is bypassed.
        let err = resolve_in_workspace("sample.rs", Path::new(""))
            .expect_err("empty workspace root must be rejected");
        assert!(err.contains("no workspace root"), "{err}");

        // A real root still resolves a relative path inside it.
        let dir = tempdir().unwrap();
        let ok = resolve_in_workspace("sample.rs", dir.path()).expect("real root resolves");
        assert!(ok.starts_with(dir.path()));
    }
}

/// The short version tag of a file's content. A line edit resolves it to the full digest of the
/// revision this session read, so its length is not what an edit's safety rests on.
pub fn version_tag(content_digest: &[u8; 32]) -> String {
    rightkit_crypto::hex_encode(&content_digest[..3])
}

/// A refusal's advice without the per-line anchors that plain reads do not carry.
pub fn read_advice(text: String) -> String {
    if !crate::harness_options::read_plain() {
        return text;
    }
    text.replace(
        ", or use fresh HashLine anchors or an exact old_string",
        ", or edit with an exact old_string",
    )
    .replace(", or use fresh HashLine anchors", "")
    .replace(
        " or use fresh HashLine anchors",
        " or edit with an exact old_string",
    )
}
