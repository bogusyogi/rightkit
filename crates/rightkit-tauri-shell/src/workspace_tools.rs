//! Workspace commands for the webview: list and switch git branches, and search a workspace for
//! file and symbol mentions.

use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, Manager, Wry};

use crate::broker::PathBroker;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInfo {
    current: String,
    branches: Vec<String>,
    /// Why the branch list is empty when git could not be asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSwitchResult {
    switched: bool,
    dirty: bool,
    current: String,
    branches: Vec<String>,
    message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMention {
    kind: String,
    label: String,
    detail: String,
    insert_text: String,
    path: String,
    line: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceMentionKind {
    File,
    Symbol,
    All,
}

/// The walk runs off the main thread: a large tree must not stall the window.
#[tauri::command]
pub async fn search_workspace_mentions(
    app: AppHandle<Wry>,
    workspace_root: String,
    query: String,
    kind: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceMention>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        search_mentions(&app, &workspace_root, &query, kind.as_deref(), limit)
    })
    .await
    .map_err(|e| format!("search stopped: {e}"))?
}

fn search_mentions(
    app: &AppHandle<Wry>,
    workspace_root: &str,
    query: &str,
    kind: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceMention>, String> {
    let workspace_root = workspace_folder(app, workspace_root)?;
    let root =
        std::fs::canonicalize(workspace_root).map_err(|e| format!("workspace not found: {e}"))?;
    if !root.is_dir() {
        return Err("workspace root is not a directory".to_string());
    }

    let kind = parse_workspace_mention_kind(kind);
    let query = normalize_mention_query(query);
    let limit = limit.unwrap_or(24).clamp(1, 80);
    let mut mentions = Vec::new();
    let mut visited = 0;
    collect_workspace_mentions(
        &root,
        &root,
        &query,
        kind,
        limit,
        &mut visited,
        &mut mentions,
    );
    mentions.sort_by(|a, b| {
        mention_score(a, &query)
            .cmp(&mention_score(b, &query))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    mentions.truncate(limit);
    Ok(mentions)
}

#[tauri::command]
pub fn get_git_branches(app: AppHandle<Wry>, workspace_root: String) -> GitInfo {
    match workspace_folder(&app, &workspace_root) {
        Ok(root) => git_info(&root),
        Err(error) => GitInfo {
            current: String::new(),
            branches: Vec::new(),
            error: Some(error),
        },
    }
}

/// The folder a page names, trimmed, unless it lies on another computer and the user opened no
/// workspace there: git and the search would contact that computer as soon as they look.
fn workspace_folder(app: &AppHandle<Wry>, root: &str) -> Result<String, String> {
    match app.try_state::<crate::ShellState>() {
        Some(state) => opened_by_user(&state.broker, root),
        None => opened_by_user(&PathBroker::default(), root),
    }
}

fn opened_by_user(broker: &PathBroker, root: &str) -> Result<String, String> {
    let root = root.trim();
    // Below an opened network folder only the links are left to judge.
    if !(broker.below_granted_network_folder(root) && broker.links_opened(root)) {
        broker
            .refuse_unopened_network(root)
            .map_err(|error| error.to_string())?;
    }
    Ok(root.to_string())
}

const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

const GIT_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// A read that can start no program the workspace's config names.
fn run_git_raw(
    workspace_root: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> std::io::Result<rightkit_child_process::RunOutput> {
    let options = rightkit_child_process::CaptureOptions::new()
        .stdout_cap(usize::MAX)
        .stderr_cap(usize::MAX)
        .timeout(timeout);
    rightkit_child_process::run_git_read(Path::new(workspace_root), args, &options)
}

fn run_git(workspace_root: &str, args: &[&str]) -> String {
    run_git_raw(workspace_root, args, GIT_TIMEOUT)
        .map(|output| String::from_utf8_lossy(&output.stdout.bytes).into_owned())
        .unwrap_or_default()
}

fn run_git_checked(
    workspace_root: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    let output = run_git_raw(workspace_root, args, timeout)
        .map_err(|e| format!("git failed to run: {e}"))?;
    if output.timed_out {
        return Err(format!("git timed out after {}s", timeout.as_secs()));
    }
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout.bytes).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr.bytes)
            .trim()
            .to_string();
        Err(if stderr.is_empty() {
            format!("git exited with status {}", output.status)
        } else {
            stderr
        })
    }
}

fn git_info(workspace_root: &str) -> GitInfo {
    let listed = run_git_checked(
        workspace_root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        GIT_TIMEOUT,
    );
    let branches = match listed {
        Ok(text) => text
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect::<Vec<_>>(),
        Err(error) => {
            return GitInfo {
                current: String::new(),
                branches: Vec::new(),
                error: Some(error),
            }
        }
    };

    // Prints nothing when HEAD is detached.
    let current = run_git(
        workspace_root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .trim()
    .to_string();

    GitInfo {
        current,
        branches,
        error: None,
    }
}

/// Switching runs the filters the config names, so it runs in the sandbox.
fn switch_to(workspace_root: &str, target: &str) -> Result<(), String> {
    let output = rightkit_sandbox::run_git_write(
        Path::new(workspace_root),
        &["switch", "--", target],
        None,
        GIT_WRITE_TIMEOUT,
    )
    .map_err(|e| format!("git failed to run: {e}"))?;
    if output.timed_out {
        return Err(format!(
            "git timed out after {}s",
            GIT_WRITE_TIMEOUT.as_secs()
        ));
    }
    if output.status.is_some_and(|status| status.success()) {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        "git switch failed".to_string()
    } else {
        stderr
    })
}

fn git_worktree_dirty(workspace_root: &str) -> Result<bool, String> {
    Ok(
        !run_git_checked(workspace_root, &["status", "--porcelain"], GIT_TIMEOUT)?
            .trim()
            .is_empty(),
    )
}

/// Git and the sandboxed switch can take minutes: they run off the main thread.
#[tauri::command]
pub async fn switch_git_branch(
    app: AppHandle<Wry>,
    workspace_root: String,
    branch: String,
    allow_dirty: bool,
) -> Result<GitSwitchResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        switch_branch(&app, &workspace_root, &branch, allow_dirty)
    })
    .await
    .map_err(|e| format!("branch switch stopped: {e}"))?
}

fn switch_branch(
    app: &AppHandle<Wry>,
    workspace_root: &str,
    branch: &str,
    allow_dirty: bool,
) -> Result<GitSwitchResult, String> {
    let workspace_root = workspace_folder(app, workspace_root)?;
    let target = branch.trim();
    if target.is_empty() {
        return Err("branch cannot be empty".to_string());
    }

    let before = git_info(&workspace_root);
    if !before.branches.iter().any(|candidate| candidate == target) {
        return Err(format!("branch not found: {target}"));
    }

    let dirty = git_worktree_dirty(&workspace_root)?;
    if dirty && !allow_dirty {
        return Ok(GitSwitchResult {
            switched: false,
            dirty,
            current: before.current,
            branches: before.branches,
            message: "worktree has uncommitted changes".to_string(),
        });
    }

    switch_to(&workspace_root, target)?;
    let after = git_info(&workspace_root);
    Ok(GitSwitchResult {
        switched: true,
        dirty,
        current: after.current,
        branches: after.branches,
        message: format!("switched to {target}"),
    })
}

fn parse_workspace_mention_kind(kind: Option<&str>) -> WorkspaceMentionKind {
    match kind
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("all")
        .to_ascii_lowercase()
        .as_str()
    {
        "file" | "files" => WorkspaceMentionKind::File,
        "symbol" | "symbols" => WorkspaceMentionKind::Symbol,
        _ => WorkspaceMentionKind::All,
    }
}

fn normalize_mention_query(query: &str) -> String {
    let mut value = query.trim();
    for prefix in [
        "@file:", "@file", "file:", "file", "@symbol:", "@symbol", "symbol:", "symbol",
    ] {
        if let Some(rest) = value.strip_prefix(prefix) {
            value = rest;
            break;
        }
    }
    value
        .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
        .to_ascii_lowercase()
}

/// Entries a mention search visits before it stops, so a huge tree cannot keep it walking.
const MENTION_WALK_ENTRY_LIMIT: usize = 50_000;

fn collect_workspace_mentions(
    root: &Path,
    dir: &Path,
    query: &str,
    kind: WorkspaceMentionKind,
    limit: usize,
    visited: &mut usize,
    mentions: &mut Vec<WorkspaceMention>,
) {
    if mentions.len() >= limit.saturating_mul(4) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        *visited += 1;
        if *visited > MENTION_WALK_ENTRY_LIMIT {
            return;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if should_skip_workspace_dir(&path) {
                continue;
            }
            collect_workspace_mentions(root, &path, query, kind, limit, visited, mentions);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Some(relative) = relative_workspace_path(root, &path) else {
            continue;
        };
        let relative_lower = relative.to_ascii_lowercase();
        if matches!(kind, WorkspaceMentionKind::File | WorkspaceMentionKind::All)
            && mention_matches(&relative_lower, query)
        {
            let label = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&relative)
                .to_string();
            mentions.push(WorkspaceMention {
                kind: "file".to_string(),
                label,
                detail: relative.clone(),
                insert_text: format!("@file:{relative}"),
                path: relative.clone(),
                line: None,
            });
        }
        if matches!(
            kind,
            WorkspaceMentionKind::Symbol | WorkspaceMentionKind::All
        ) && is_symbol_candidate_file(&path)
        {
            collect_symbol_mentions(&path, &relative, query, mentions);
        }
        if mentions.len() >= limit.saturating_mul(4) {
            return;
        }
    }
}

fn relative_workspace_path(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

fn should_skip_workspace_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    matches!(
        name,
        ".git"
            | ".hg"
            | ".svn"
            | ".cache"
            | ".next"
            | ".nuxt"
            | ".tauri"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | "coverage"
            | "vendor"
    )
}

fn mention_matches(candidate: &str, query: &str) -> bool {
    query.is_empty() || candidate.contains(query)
}

fn mention_score(mention: &WorkspaceMention, query: &str) -> usize {
    if query.is_empty() {
        return mention.path.matches('/').count();
    }
    let label = mention.label.to_ascii_lowercase();
    let path = mention.path.to_ascii_lowercase();
    if label == query {
        0
    } else if label.starts_with(query) {
        1
    } else if path.starts_with(query) {
        2
    } else if label.contains(query) {
        3
    } else {
        4 + path.matches('/').count()
    }
}

fn is_symbol_candidate_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "go"
                | "java"
                | "kt"
                | "swift"
        )
    )
}

fn collect_symbol_mentions(
    path: &Path,
    relative: &str,
    query: &str,
    mentions: &mut Vec<WorkspaceMention>,
) {
    const MAX_SYMBOL_FILE_BYTES: u64 = 512 * 1024;
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    if metadata.len() > MAX_SYMBOL_FILE_BYTES {
        return;
    }
    let Ok(content) = std::fs::read_to_string(path) else {
        return;
    };
    for (index, line) in content.lines().enumerate() {
        let Some(symbol) = extract_symbol_name(line) else {
            continue;
        };
        if !mention_matches(&symbol.to_ascii_lowercase(), query)
            && !mention_matches(&relative.to_ascii_lowercase(), query)
        {
            continue;
        }
        let line_number = index + 1;
        mentions.push(WorkspaceMention {
            kind: "symbol".to_string(),
            label: symbol.clone(),
            detail: format!("{relative}:{line_number}"),
            insert_text: format!("@symbol:{symbol}({relative}:{line_number})"),
            path: relative.to_string(),
            line: Some(line_number),
        });
    }
}

fn extract_symbol_name(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') {
        return None;
    }
    for prefix in [
        "pub async fn ",
        "pub fn ",
        "async fn ",
        "fn ",
        "pub struct ",
        "struct ",
        "pub enum ",
        "enum ",
        "pub trait ",
        "trait ",
        "export async function ",
        "export function ",
        "async function ",
        "function ",
        "export class ",
        "class ",
        "export interface ",
        "interface ",
        "export type ",
        "type ",
        "def ",
        "async def ",
        "func ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return first_identifier(rest);
        }
    }
    for prefix in ["export const ", "const ", "let ", "var "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if rest.contains("=>") || rest.contains("function") {
                return first_identifier(rest);
            }
        }
    }
    None
}

fn first_identifier(input: &str) -> Option<String> {
    let ident = input
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
        .collect::<String>();
    if ident.is_empty() {
        None
    } else {
        Some(ident)
    }
}

/// The account name from `USERNAME`, else `USER`, else `fallback`. `var` is the host's one reader
/// of the environment.
pub fn user_name(var: impl Fn(&str) -> Option<String>, fallback: &str) -> String {
    var("USERNAME")
        .or_else(|| var("USER"))
        .unwrap_or_else(|| fallback.to_string())
}

/// [`user_name`] of this process, `User` when its environment names none.
#[tauri::command]
pub fn get_username() -> String {
    user_name(|name| std::env::var(name).ok(), "User")
}

#[cfg(test)]
mod git_info_tests {
    use super::git_info;

    #[test]
    fn a_folder_git_cannot_run_in_reports_an_error_not_an_empty_list() {
        let info = git_info("/nonexistent/rightkit-git-info-test");
        assert!(info.branches.is_empty());
        assert!(info.error.is_some());
    }
}

#[cfg(test)]
mod user_name_tests {
    use super::user_name;

    #[test]
    fn the_windows_name_is_read_before_the_unix_one_then_the_fallback() {
        assert_eq!(user_name(|name| Some(name.to_string()), "User"), "USERNAME");
        assert_eq!(
            user_name(|name| (name == "USER").then(|| "unix".to_string()), "User"),
            "unix"
        );
        assert_eq!(user_name(|_| None, "User"), "User");
    }
}

#[cfg(test)]
mod network_folder_tests {
    use super::opened_by_user;
    use crate::broker::PathBroker;

    #[test]
    fn a_page_reaches_a_network_folder_only_at_or_below_one_the_user_opened() {
        let broker = PathBroker::default();
        for root in [
            r"\\server\share\work",
            "//server/share/work",
            r"\/server/share/work",
            r"\\?\UNC\server\share\work",
            r"\??\UNC\server\share\work",
        ] {
            assert!(opened_by_user(&broker, root).is_err(), "{root}");
        }
        assert!(opened_by_user(&broker, "/Users/ann/work").is_ok());
        assert!(opened_by_user(&broker, r"C:\work").is_ok());

        // An empty grant or a file system root opens no other computer.
        for grant in ["", "/", r"\\"] {
            broker.grant_normalized(grant.into()).expect("grant");
        }
        assert!(opened_by_user(&broker, r"\\server\share\work").is_err());

        broker
            .grant_normalized(r"\\server\share\work".into())
            .expect("the picker's grant");
        assert!(opened_by_user(&broker, r"\\server\share\work").is_ok());
        assert!(opened_by_user(&broker, "//server/share/work/docs").is_ok());
        assert!(opened_by_user(&broker, r"\\server\share\workshop").is_err());
        for climb in ["..", ".. ", "...", ".", ".. ."] {
            let path = format!(r"\\server\share\work\{climb}\other");
            assert!(opened_by_user(&broker, &path).is_err(), "{path}");
        }
    }
}

#[cfg(all(test, unix))]
mod git_tests {
    use super::{git_info, git_worktree_dirty};

    #[test]
    fn listing_branches_starts_no_program_the_repository_names() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let marker = outside.path().join("ran");
        let git = |args: &[&str]| {
            let done = rightkit_child_process::command_std("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(done.status.success(), "git {args:?}");
        };
        git(&["init", "--quiet"]);
        git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(repo.path().join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "a"]);
        let planted = format!("touch '{}'; false", marker.display());
        git(&["config", "core.fsmonitor", &planted]);

        let root = repo.path().to_str().unwrap();
        assert!(!git_worktree_dirty(root).unwrap());
        let info = git_info(root);
        assert_eq!(info.current, "main");
        assert_eq!(info.branches, ["main"]);
        assert!(!marker.exists(), "the planted program ran");
    }
}
