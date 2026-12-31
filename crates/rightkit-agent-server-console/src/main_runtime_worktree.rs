use super::*;

/// The name a `--worktree` flag asks for: the given word, or a generated one
/// when the flag had no value. A word with spaces is a prompt in the wrong
/// place, so it is refused with the way out.
pub(super) fn run_worktree_name(given: &str, now_secs: u64) -> Result<String, String> {
    let given = given.trim();
    if given.is_empty() {
        return Ok(format!("run-{now_secs}"));
    }
    let valid = given.len() <= 64
        && !given.starts_with(['.', '-'])
        && !given.ends_with('.')
        && !given.contains("..")
        && given
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err(format!(
            "`--worktree` takes a short name (letters, digits, `-`, `_`, `.`), not {given:?}; \
             put the prompt first or write `--worktree=` for a generated name"
        ));
    }
    Ok(given.to_string())
}

/// Where the worktrees of `run --worktree` live: `<repo>/<state dir>/worktrees`
/// (the folder the engine already keeps out of `git status`).
pub(super) fn run_worktrees_root(repo_top: &std::path::Path) -> std::path::PathBuf {
    repo_top
        .join(rightkit_agent_config::state_dir_name())
        .join("worktrees")
}

/// The top folder of the repository of `workspace`: the one whose `.git` is nearest above it. A
/// config that names another (`core.worktree`) is refused, so nothing is done there.
pub(super) fn repository_top(workspace: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let workspace = workspace
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let said = crate::git_workspace::read_text(&workspace, &["rev-parse", "--show-toplevel"])?;
    let top = std::path::PathBuf::from(said)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let nearest = workspace
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok());
    if nearest != Some(top.as_path()) {
        return Err(format!(
            "git names {} as the repository of this folder, which is not where its .git is",
            top.display()
        ));
    }
    Ok(top)
}

/// `run --worktree [NAME]`: add a git worktree on a new branch `{app}/NAME`
/// from HEAD and return the directory the run should use as its workspace (the
/// same sub-folder of the worktree when `workspace` is below the repository
/// root). The caller has already refused an untrusted workspace.
pub(super) fn prepare_run_worktree(
    workspace: &str,
    name: &str,
) -> Result<std::path::PathBuf, String> {
    let workspace_path = std::path::Path::new(workspace)
        .canonicalize()
        .map_err(|error| format!("workspace {workspace}: {error}"))?;
    let top = repository_top(&workspace_path)
        .map_err(|error| format!("`--worktree` needs a git repository: {error}"))?;
    crate::git_workspace::read_text(&top, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .map_err(|_| "`--worktree` needs a repository with at least one commit".to_string())?;
    let target = run_worktrees_root(&top).join(name);
    if target.exists() {
        return Err(format!(
            "worktree {name} already exists at {}; pick another name, or remove it with `git worktree remove`",
            target.display()
        ));
    }
    let branch = format!("{}/{name}", crate::host_identity::app());
    let target_text = target
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    crate::git_workspace::write(
        &top,
        &["worktree", "add", "-b", &branch, &target_text, "HEAD"],
        None,
    )
    .map_err(|error| format!("git worktree add failed: {error}"))?;
    // Keep the engine's worktrees out of the user's `git status` (a no-op after the first time).
    // After the write, which has checked whose data the repository uses: this one is not sandboxed.
    let _ = rightkit_agent_coding_tools::git_read::ignore_runtime_worktrees(&top);
    let relative = workspace_path
        .strip_prefix(&top)
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    eprintln!(
        "[worktree] {} on branch {branch}; `{} apply {name}` brings the result back",
        target.display(),
        crate::host_identity::app()
    );
    Ok(target.join(relative))
}

/// The worktree `apply` means: the named one, or the newest under the root.
pub(super) fn pick_run_worktree(
    root: &std::path::Path,
    name: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        if name.contains(['/', '\\']) || name.starts_with('.') {
            return Err(format!("`{name}` is not a worktree name"));
        }
        let dir = root.join(name);
        return if dir.is_dir() {
            Ok(dir)
        } else {
            Err(format!(
                "no worktree named {name} under {} (`run --worktree {name}` makes one)",
                root.display()
            ))
        };
    }
    let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let dir = entry.path();
            let Ok(meta) = std::fs::metadata(dir.join(".git")) else {
                continue;
            };
            let when = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            if newest.as_ref().is_none_or(|(best, _)| when > *best) {
                newest = Some((when, dir));
            }
        }
    }
    newest
        .map(|(_, dir)| dir)
        .ok_or_else(|| format!("no `run --worktree` worktree under {}", root.display()))
}

/// `{app} apply [NAME]`: `git apply` the worktree's diff (tracked edits and
/// new files; the state folder's bookkeeping left out) to this checkout. The
/// checkout is checked first and changed only when the whole diff applies;
/// nothing is committed or staged.
pub fn cli_apply_worktree(name: Option<&str>, workspace: Option<&str>) -> i32 {
    let workspace = workspace
        .map(str::to_string)
        .unwrap_or_else(default_cli_workspace);
    let top = match repository_top(std::path::Path::new(&workspace)) {
        Ok(top) => top,
        Err(error) => {
            eprintln!(
                "`{} apply` needs a git repository: {error}",
                crate::host_identity::app()
            );
            return 1;
        }
    };
    let worktree = match pick_run_worktree(&run_worktrees_root(&top), name) {
        Ok(dir) => dir,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    // Stage the worktree's own index (it is scratch) so new files are in the diff.
    let exclude_state_dir = format!(":(exclude){}", rightkit_agent_config::state_dir_name());
    if let Err(error) = crate::git_workspace::write(
        &worktree,
        &["add", "-A", "--", ".", exclude_state_dir.as_str()],
        None,
    ) {
        eprintln!("cannot read the worktree's changes: {error}");
        return 1;
    }
    let diff = match crate::git_workspace::read(
        &worktree,
        &["diff", "--cached", "--binary", "--no-color", "HEAD"],
    ) {
        Ok(diff) => diff,
        Err(error) => {
            eprintln!("cannot read the worktree's diff: {error}");
            return 1;
        }
    };
    if diff.iter().all(u8::is_ascii_whitespace) {
        println!("No changes in worktree {} to apply.", worktree.display());
        return 0;
    }
    let files =
        crate::git_workspace::read_text(&worktree, &["diff", "--cached", "--name-only", "HEAD"])
            .unwrap_or_default();
    for args in [
        ["apply", "--binary", "--check", "-"].as_slice(),
        &["apply", "--binary", "-"],
    ] {
        if let Err(error) = crate::git_workspace::write(&top, args, Some(&diff)) {
            eprintln!(
                "the checkout cannot take the worktree's changes; nothing was changed: {error}"
            );
            return 1;
        }
    }
    let count = files.lines().filter(|line| !line.trim().is_empty()).count();
    println!(
        "Applied {count} file(s) from worktree {} to {} (not committed):",
        worktree.display(),
        top.display()
    );
    for file in files.lines() {
        println!("  {file}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_folder_that_claims_the_repository_above_gets_nothing_written_there() {
        let scratch = tempfile::tempdir().expect("scratch");
        let parent = scratch.path().join("parent");
        let project = parent.join("project");
        std::fs::create_dir_all(&project).expect("folders");
        let git = |folder: &std::path::Path, args: &[&str]| {
            let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
            let done = rightkit_child_process::command_std("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", nowhere)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(folder)
                .status()
                .expect("git runs");
            assert!(done.success(), "git {args:?}");
        };
        git(&parent, &["init", "--quiet"]);
        git(
            &parent,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        git(&project, &["init", "--quiet", "--bare", "store"]);
        git(
            &project,
            &["--git-dir=store", "config", "core.bare", "false"],
        );
        git(
            &project,
            &[
                "--git-dir=store",
                "config",
                "extensions.worktreeConfig",
                "true",
            ],
        );
        // Worktree data of the folder's own that names the repository above as its worktree.
        let data = project.join("store").join("worktrees").join("x");
        std::fs::create_dir_all(&data).expect("data");
        let parent_text = parent.to_string_lossy().replace('\\', "/");
        for (file, text) in [
            (
                project.join(".git"),
                "gitdir: store/worktrees/x\n".to_owned(),
            ),
            (data.join("HEAD"), "ref: refs/heads/main\n".to_owned()),
            (data.join("commondir"), "../..\n".to_owned()),
            (data.join("gitdir"), format!("{parent_text}/.git\n")),
            (
                data.join("config.worktree"),
                format!("[core]\n\tworktree = \"{parent_text}\"\n"),
            ),
        ] {
            std::fs::write(file, text).expect("planted");
        }
        assert!(prepare_run_worktree(&project.to_string_lossy(), "x").is_err());
        assert!(!parent
            .join(rightkit_agent_config::state_dir_name())
            .exists());
    }

    #[test]
    fn worktree_names_are_words_and_prompts_are_refused() {
        assert_eq!(run_worktree_name("fix-1", 7).unwrap(), "fix-1");
        assert_eq!(run_worktree_name("", 7).unwrap(), "run-7");
        assert!(run_worktree_name("fix the bug", 7).is_err());
        assert!(run_worktree_name("../x", 7).is_err());
        assert!(run_worktree_name("-rf", 7).is_err());
        assert!(run_worktree_name(".hidden", 7).is_err());
    }
}
