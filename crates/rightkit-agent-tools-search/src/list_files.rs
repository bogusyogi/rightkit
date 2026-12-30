//! `list_files` — list files in the workspace (Claude-Code `Glob`/`LS` parity).
//!
//! Read-only file *discovery*, distinct from `search` (content grep). Walks the
//! workspace (or a subdirectory), respects `.gitignore`, optionally filters by a
//! filename glob (`*.rs`), and returns paths relative to the workspace root. An
//! agent uses this to see the project structure before reading or editing.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use globset::{Glob, GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use serde_json::{json, Value};

pub struct ListFilesTool;

const DEFAULT_MAX: usize = 500;
/// Hard ceiling on `max` so a caller cannot request an unbounded listing.
const HARD_MAX: usize = 5000;

/// Build a glob matcher. A pattern containing `/` or `**` is matched against the
/// workspace-relative path (`src/**/*.rs`); a bare pattern (`*.rs`) is matched
/// against the file name only. Returns the matcher and whether it's path-scoped.
pub fn build_matcher(pattern: &str) -> Result<(GlobMatcher, bool), String> {
    build_matcher_with(pattern, false)
}

/// [`build_matcher`], with `literal_separator` `*` and `?` stop at `/`, so `src/*.rs` lists the
/// files of `src` and not those nested below it (`**` still crosses it).
fn build_matcher_with(
    pattern: &str,
    literal_separator: bool,
) -> Result<(GlobMatcher, bool), String> {
    let path_scoped = pattern.contains('/') || pattern.contains("**");
    let glob = if literal_separator {
        GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|e| format!("Invalid glob '{pattern}': {e}"))?
    } else {
        Glob::new(pattern).map_err(|e| format!("Invalid glob '{pattern}': {e}"))?
    };
    Ok((glob.compile_matcher(), path_scoped))
}

/// The canonical workspace file listing — one gitignore-aware,
/// noise-filtered walk shared by `list_files` and every host file picker
/// (e.g. the TUI's `@` completion), so they all read the identical source
/// instead of growing a second scanner. Read-only.
///
/// `root` is the directory walked; it must already resolve inside
/// `workspace_root` (the tool path resolves user input through
/// `read_file::resolve_in_workspace` first; host pickers pass the
/// workspace root itself). Returned paths are relative to
/// `workspace_root`, sorted, and capped at `max`. `glob` applies the same
/// matcher the tool uses (bare pattern → filename, `**`/`/` pattern →
/// workspace-relative path). Returns `(paths, truncated)` — `truncated`
/// means the walk stopped at `max`, not that the tree was exhausted.
pub fn discover_workspace_files(
    workspace_root: &std::path::Path,
    root: &std::path::Path,
    glob: Option<&str>,
    max: usize,
) -> Result<(Vec<String>, bool), String> {
    discover_workspace_files_bounded(workspace_root, root, glob, max, None)
}

/// Same discovery source with an optional work deadline for interactive callers.
pub fn discover_workspace_files_bounded(
    workspace_root: &std::path::Path,
    root: &std::path::Path,
    glob: Option<&str>,
    max: usize,
    budget: Option<std::time::Duration>,
) -> Result<(Vec<String>, bool), String> {
    discover_workspace_files_filtered(workspace_root, root, glob, max, budget, &|_| false)
}

/// Discovery with a caller-supplied `skip` predicate evaluated on every file
/// before it is counted or returned (used to enforce read-deny globs, so a
/// denied path never appears in a listing nor consumes the `max` budget).
pub fn discover_workspace_files_filtered(
    workspace_root: &std::path::Path,
    root: &std::path::Path,
    glob: Option<&str>,
    max: usize,
    budget: Option<std::time::Duration>,
    skip: &dyn Fn(&std::path::Path) -> bool,
) -> Result<(Vec<String>, bool), String> {
    let canonical_workspace = workspace_root
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    if !crate::read_file::path_is_within(&canonical_root, &canonical_workspace) {
        return Err("discovery root escapes selected workspace".into());
    }
    if max == 0 {
        return Ok((Vec::new(), false));
    }
    let deadline = budget.map(|duration| std::time::Instant::now() + duration);
    let newer = crate::tool_options::list_files_newer();
    let matcher = match glob {
        Some(g) => Some(build_matcher_with(g, newer)?),
        None => None,
    };
    let mut out: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false)
        .git_ignore(true)
        .git_global(true)
        .require_git(crate::search::in_git(root))
        .filter_entry(crate::search::not_noise_dir);
    if newer {
        // Walk in path order so a listing cut at `max` is the same first `max` files every time.
        walk.sort_by_file_path(|a, b| a.cmp(b));
    }
    for entry in walk.build().flatten() {
        if deadline.is_some_and(|limit| std::time::Instant::now() >= limit) {
            truncated = true;
            break;
        }
        let path = entry.path();
        if !path.is_file() || skip(path) {
            continue;
        }
        let rel = path
            .strip_prefix(workspace_root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if let Some((m, path_scoped)) = &matcher {
            let hay = if *path_scoped {
                rel.as_str()
            } else {
                path.file_name().and_then(|n| n.to_str()).unwrap_or("")
            };
            if !m.is_match(hay) {
                continue;
            }
        }
        out.push(rel);
        if out.len() >= max {
            truncated = true;
            break;
        }
    }
    if newer {
        out.sort_by(|a, b| std::path::Path::new(a).cmp(std::path::Path::new(b)));
    } else {
        out.sort();
    }
    Ok((out, truncated))
}

#[async_trait::async_trait]
impl Tool for ListFilesTool {
    fn name(&self) -> &str {
        "list_files"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "List workspace files (gitignore-aware, default 500, hard max 5000). Bare glob '*.rs' matches filename; path glob 'src/**/*.rs' matches full path. Fail: path escapes workspace root."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Subdirectory to list (relative to workspace; default the whole workspace)" },
                "glob": { "type": "string", "description": "Filename glob filter, e.g. '*.rs'" },
                "max": { "type": "integer", "description": "Max paths to return (default 500)" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let root = match args["path"].as_str() {
            Some(p) => match crate::read_file::resolve_in_workspace(p, &ctx.workspace_root) {
                Ok(r) => r,
                Err(e) => return ToolResult::error(e),
            },
            None => ctx.workspace_root.clone(),
        };
        if !root.is_dir() {
            return ToolResult::error(format!(
                "not_a_directory: '{}' is not a directory",
                args["path"].as_str().unwrap_or(".")
            ));
        }
        let max = match args.get("max") {
            None | Some(Value::Null) => DEFAULT_MAX,
            Some(v) => match v.as_u64() {
                Some(0) | None => {
                    return ToolResult::error(
                        "invalid_max: 'max' must be a positive integer".to_string(),
                    )
                }
                Some(n) => usize::try_from(n).unwrap_or(HARD_MAX).min(HARD_MAX),
            },
        };
        if let Some(g) = args["glob"].as_str() {
            if let Err(e) = build_matcher_with(g, crate::tool_options::list_files_newer()) {
                return ToolResult::error(format!("invalid_glob: {e}"));
            }
        }

        if let Err(error) =
            crate::read_file::enforce_path_deny(ctx, &root, crate::read_file::PathAccess::Read)
        {
            return ToolResult::error(error);
        }
        let (out, truncated) = match discover_workspace_files_filtered(
            &ctx.workspace_root,
            &root,
            args["glob"].as_str(),
            max,
            // A glob that matches little must not walk the whole tree without a limit.
            Some(std::time::Duration::from_secs(5)),
            &|candidate| {
                crate::read_file::enforce_path_deny(
                    ctx,
                    candidate,
                    crate::read_file::PathAccess::Read,
                )
                .is_err()
            },
        ) {
            Ok(result) => result,
            Err(e) => return ToolResult::error(e),
        };

        if out.is_empty() {
            return ToolResult::ok(if truncated {
                "No files found before the search time limit; narrow `path`.".to_string()
            } else {
                "No files found.".to_string()
            });
        }
        let mut body = crate::output_compaction::mask_secrets(&out.join("\n"));
        if truncated && out.len() < max {
            body.push_str("\n[truncated: search time limit reached]");
        } else if truncated {
            // 7b: states the cap explicitly. The true original count isn't
            // tracked (the walk stops as soon as `max` is hit, so counting
            // the rest would mean walking the whole tree anyway) — the cap
            // itself is the actionable number here: raise `max` or narrow
            // `glob`.
            body.push_str(&format!("\n[truncated at {max} files]"));
            if crate::tool_options::list_files_newer() {
                body.push_str("\nNarrow with `glob` or `path`, or raise `max`.");
            }
        }
        ToolResult::ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    #[tokio::test]
    async fn path_glob_matches_nested() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/inner")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "x").unwrap();
        std::fs::write(dir.path().join("src/inner/b.rs"), "y").unwrap();
        std::fs::write(dir.path().join("top.rs"), "z").unwrap();
        let r = ListFilesTool
            .execute(json!({"glob": "src/**/*.rs"}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("a.rs"));
        assert!(r.content.contains("b.rs"));
        assert!(!r.content.contains("top.rs"));
    }

    #[tokio::test]
    async fn respects_gitignore() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.txt\nignored-dir/\n").unwrap();
        std::fs::write(dir.path().join("kept.txt"), "x").unwrap();
        std::fs::write(dir.path().join("ignored.txt"), "y").unwrap();
        std::fs::create_dir_all(dir.path().join("ignored-dir")).unwrap();
        std::fs::write(dir.path().join("ignored-dir/hidden.txt"), "z").unwrap();
        let r = ListFilesTool.execute(json!({}), &ctx(dir.path())).await;
        assert!(r.content.contains("kept.txt"));
        assert!(!r.content.contains("ignored.txt"));
        assert!(!r.content.contains("hidden.txt"));
    }

    /// The shared discovery entry point — the walk the TUI `@` picker and
    /// `list_files` both consume — returns the same sorted, bounded,
    /// workspace-relative listing the tool renders.
    #[test]
    fn discover_workspace_files_matches_tool_semantics() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "x").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/b.rs"), "y").unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(dir.path().join("ignored.txt"), "z").unwrap();

        let (all, truncated) = discover_workspace_files(dir.path(), dir.path(), None, 500).unwrap();
        assert!(!truncated);
        assert!(all.iter().any(|p| p == "a.rs"));
        assert!(all.iter().any(|p| p == "src/b.rs" || p == "src\\b.rs"));
        assert!(all.iter().any(|p| p == ".gitignore"));
        assert!(!all.iter().any(|p| p == "ignored.txt"));
        let mut sorted = all.clone();
        sorted.sort();
        assert_eq!(all, sorted, "discovery returns sorted output");

        let (globbed, _) =
            discover_workspace_files(dir.path(), dir.path(), Some("*.rs"), 500).unwrap();
        assert!(globbed.iter().all(|p| p.ends_with(".rs")));
        assert_eq!(globbed.len(), 2);

        let (_capped, truncated) =
            discover_workspace_files(dir.path(), dir.path(), None, 1).unwrap();
        assert!(truncated, "hitting the cap reports truncation");
    }

    #[tokio::test]
    async fn rejects_escape() {
        let dir = tempdir().unwrap();
        let r = ListFilesTool
            .execute(json!({"path": "../"}), &ctx(dir.path()))
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("escapes the workspace"));
    }

    #[tokio::test]
    async fn typed_errors_for_bad_glob_max_and_file_path() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "x").unwrap();
        let c = ctx(dir.path());
        let r = ListFilesTool.execute(json!({"glob": "[bad"}), &c).await;
        assert!(
            r.is_error && r.content.starts_with("invalid_glob:"),
            "{}",
            r.content
        );
        let r = ListFilesTool.execute(json!({"max": 0}), &c).await;
        assert!(
            r.is_error && r.content.starts_with("invalid_max:"),
            "{}",
            r.content
        );
        let r = ListFilesTool.execute(json!({"max": "ten"}), &c).await;
        assert!(r.is_error && r.content.starts_with("invalid_max:"));
        let r = ListFilesTool.execute(json!({"path": "a.rs"}), &c).await;
        assert!(
            r.is_error && r.content.starts_with("not_a_directory:"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn output_is_bounded_and_marks_truncation() {
        let dir = tempdir().unwrap();
        for i in 0..10 {
            std::fs::write(dir.path().join(format!("f{i}.txt")), "x").unwrap();
        }
        let r = ListFilesTool
            .execute(json!({"max": 3}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error);
        assert_eq!(r.content.lines().filter(|l| l.ends_with(".txt")).count(), 3);
        assert!(r.content.contains("[truncated at 3 files]"));
    }
}
