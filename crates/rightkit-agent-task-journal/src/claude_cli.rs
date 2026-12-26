//! Helpers for running the person's own Claude Code command-line tool as a bounded, tools-off
//! (or tool-restricted) agent run. Pure `std`: where the executable may be, whether a launch
//! preset's arguments still turn every tool off, the `PATH` a script install needs, and
//! the stale-scratch sweep.
//!
//! The process itself is `rightkit-llm`'s `CliProvider`; this module only decides things that do
//! not need it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Whether the last `--disallowedTools` in `all` is followed by `*`.
pub fn has_disallow_all<S: AsRef<str>>(all: &[S]) -> bool {
    all.iter()
        .rposition(|a| a.as_ref() == "--disallowedTools")
        .is_some_and(|i| all.get(i + 1).is_some_and(|next| next.as_ref() == "*"))
}

/// Whether launch arguments still turn every built-in tool off and skip every MCP server. The last
/// `--tools` must be followed by an empty argument, the last `--disallowedTools` by `*`, and
/// `--strict-mcp-config` must be present; nothing may add tools, an MCP config, a directory or a
/// permission bypass. Fails closed: a preset change that drops one of them is `false`.
pub fn tools_are_off_args(all: &[&str]) -> bool {
    let tools_empty = all
        .iter()
        .rposition(|a| *a == "--tools")
        .is_some_and(|i| all.get(i + 1).is_some_and(|next| next.is_empty()));
    let forbidden = [
        "--mcp-config",
        "--allowedTools",
        "--allowed-tools",
        "--dangerously-skip-permissions",
        "--permission-mode",
        "--add-dir",
    ];
    tools_empty
        && has_disallow_all(all)
        && all.contains(&"--strict-mcp-config")
        && !all.iter().any(|a| forbidden.contains(a))
}

/// Takes the `--disallowedTools *` pairs out of `args`, for a run that names its allowed tools.
pub fn strip_disallow_all(args: &mut Vec<String>) {
    let mut at = 0;
    while at + 1 < args.len() {
        if args[at] == "--disallowedTools" && args[at + 1] == "*" {
            args.drain(at..at + 2);
        } else {
            at += 1;
        }
    }
}

/// Whether launch arguments give a run exactly the tools of one MCP server: built-in tools off,
/// MCP strict, the one `--mcp-config` is `config`, the one allow list names only tools of `server`
/// without wildcards, and nothing adds a directory or a permission bypass. Fails closed.
pub fn only_server_tools_args(all: &[&str], config: &Path, server: &str) -> bool {
    let tools_empty = all
        .iter()
        .rposition(|a| *a == "--tools")
        .is_some_and(|i| all.get(i + 1).is_some_and(|next| next.is_empty()));
    let forbidden = [
        "--dangerously-skip-permissions",
        "--permission-mode",
        "--add-dir",
        "--allow-dangerously-skip-permissions",
    ];
    let prefix = format!("mcp__{server}__");
    let config_flags = all.iter().filter(|a| **a == "--mcp-config").count();
    let config_ok = config_flags == 1
        && all
            .iter()
            .position(|a| *a == "--mcp-config")
            .and_then(|i| all.get(i + 1))
            .is_some_and(|p| Path::new(p) == config);
    let allowed_flags = all
        .iter()
        .filter(|a| matches!(**a, "--allowedTools" | "--allowed-tools"))
        .count();
    let allowed_ok = allowed_flags == 1
        && all
            .iter()
            .position(|a| matches!(*a, "--allowedTools" | "--allowed-tools"))
            .and_then(|i| all.get(i + 1))
            .is_some_and(|list| {
                !list.is_empty()
                    && list
                        .split(',')
                        .all(|t| t.starts_with(&prefix) && !t.contains('*'))
            });
    tools_empty
        && all.contains(&"--strict-mcp-config")
        && config_ok
        && allowed_ok
        && !all.contains(&"--disallowedTools")
        && !all.iter().any(|a| forbidden.contains(a))
}

/// The places the Claude Code executable is usually installed, in lookup order, and the file names
/// to look for on `PATH`. `appdata` is the `APPDATA` folder (used on Windows only).
pub fn claude_candidates(
    home: &Path,
    appdata: Option<&OsStr>,
) -> (Vec<PathBuf>, &'static [&'static str]) {
    #[cfg(not(windows))]
    {
        let _ = appdata;
        (
            vec![
                home.join(".local/bin/claude"),
                home.join(".claude/local/claude"),
                PathBuf::from("/opt/homebrew/bin/claude"),
                PathBuf::from("/usr/local/bin/claude"),
                home.join(".npm-global/bin/claude"),
                home.join(".bun/bin/claude"),
            ],
            &["claude"],
        )
    }
    #[cfg(windows)]
    {
        let mut list = vec![home.join(r".local\bin\claude.exe")];
        if let Some(appdata) = appdata {
            let npm = PathBuf::from(appdata).join("npm");
            list.push(npm.join("claude.exe"));
            list.push(npm.join("claude.cmd"));
        }
        (list, &["claude.exe", "claude.cmd"])
    }
}

/// The places the Codex command-line executable is usually installed, in lookup order, and the file
/// name to look for on `PATH`. `appdata` is the `APPDATA` folder (used on Windows only).
pub fn codex_candidates(home: &Path, appdata: Option<&OsStr>) -> (Vec<PathBuf>, &'static str) {
    #[cfg(not(windows))]
    {
        let _ = appdata;
        (
            vec![
                home.join(".local/bin/codex"),
                PathBuf::from("/opt/homebrew/bin/codex"),
                PathBuf::from("/usr/local/bin/codex"),
                home.join(".npm-global/bin/codex"),
                home.join(".bun/bin/codex"),
            ],
            "codex",
        )
    }
    #[cfg(windows)]
    {
        let mut list = vec![home.join(r"AppData\Local\Programs\OpenAI\Codex\bin\codex.exe")];
        if let Some(appdata) = appdata {
            list.push(PathBuf::from(appdata).join(r"npm\codex.cmd"));
        }
        (list, "codex.exe")
    }
}

/// Whether `path` is a regular file (and, on Unix, has an execute bit).
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The first of `candidates` that is an executable file.
pub fn first_executable(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|p| is_executable_file(p))
}

/// The program's folder, the inherited `PATH`, then the usual tool folders, for a script install
/// that starts `node` through `env` (a launchd or Task Scheduler `PATH` is minimal). `None` off
/// Unix or when a folder cannot be joined.
pub fn widened_path(program: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(parent) = program.parent() {
            dirs.push(parent.to_path_buf());
        }
        if let Some(inherited) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&inherited));
        }
        for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            dirs.push(PathBuf::from(fixed));
        }
        std::env::join_paths(dirs)
            .ok()
            .map(|joined| joined.to_string_lossy().into_owned())
    }
    #[cfg(not(unix))]
    {
        let _ = program;
        None
    }
}

/// The file a live run keeps locked in its folder; a folder whose lock is free belongs to a dead run.
pub const LIVE_MARK: &str = ".live";

/// Opens the run's live mark and holds its lock for as long as the returned file lives.
pub fn hold_live_mark(dir: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(LIVE_MARK))?;
    file.lock()?;
    Ok(file)
}

fn run_is_live(dir: &Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join(LIVE_MARK))
    else {
        return false;
    };
    file.try_lock().is_err()
}

/// Removes `run-*` folders in `root` older than an hour whose run no longer holds its live mark.
/// Never touches a fresh one.
pub fn sweep_stale_runs(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 3600);
        if old
            && entry.file_name().to_string_lossy().starts_with("run-")
            && !run_is_live(&entry.path())
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
