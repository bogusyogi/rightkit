use super::*;

// Protection of a repository's hooks and config from shell commands (`harness_options::git_protect`).
// Both decide what a later git command runs, in this session or in the user's own terminal.
//
// Landlock cannot withhold a path beneath a writable folder, so nothing here stops the write itself
// (`harness_options::git_refuse` does, see `sandbox::git_shield`; this stays behind it for what a mount
// cannot cover): the files are read before the command and put back after it, as `ProtectedSnapshot` does for the
// files that configure an agent session, but whatever the session has read so far. The same limits
// follow: the check is made when a foreground command returns.

const GIT_SNAPSHOT_MAX_FILES: usize = 400;
const GIT_SNAPSHOT_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
enum GitNode {
    Folder,
    Link(std::path::PathBuf),
    File {
        /// `None` past the limits: a change is then reported, not undone.
        content: Option<Vec<u8>>,
        permissions: std::fs::Permissions,
        len: u64,
        modified: Option<std::time::SystemTime>,
    },
}

type GitNodes = std::collections::BTreeMap<std::path::PathBuf, GitNode>;

impl GitNode {
    fn at(path: &Path, held: usize) -> Option<Self> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            return std::fs::read_link(path).ok().map(Self::Link);
        }
        if meta.is_dir() {
            return Some(Self::Folder);
        }
        let small = held < GIT_SNAPSHOT_MAX_FILES && meta.len() <= GIT_SNAPSHOT_MAX_BYTES;
        Some(Self::File {
            content: (meta.is_file() && small)
                .then(|| std::fs::read(path).ok())
                .flatten(),
            permissions: meta.permissions(),
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Folder, Self::Folder) => true,
            (Self::Link(a), Self::Link(b)) => a == b,
            (
                Self::File {
                    content,
                    permissions,
                    len,
                    modified,
                },
                Self::File {
                    content: other_content,
                    permissions: other_permissions,
                    len: other_len,
                    modified: other_modified,
                },
            ) => {
                permissions == other_permissions
                    && match (content, other_content) {
                        (Some(a), Some(b)) => a == b,
                        _ => len == other_len && modified == other_modified,
                    }
            }
            _ => false,
        }
    }

    /// Make `path` this node again. `false` when it cannot be.
    fn put_back(&self, path: &Path) -> bool {
        remove_git_node(path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match self {
            Self::Folder => std::fs::create_dir(path).is_ok(),
            #[cfg(unix)]
            Self::Link(target) => std::os::unix::fs::symlink(target, path).is_ok(),
            #[cfg(not(unix))]
            Self::Link(_) => false,
            Self::File {
                content: Some(content),
                permissions,
                ..
            } => {
                std::fs::write(path, content).is_ok()
                    && std::fs::set_permissions(path, permissions.clone()).is_ok()
            }
            Self::File { content: None, .. } => false,
        }
    }
}

/// Remove what is at `path`, never following a link.
fn remove_git_node(path: &Path) {
    let is_folder = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let _ = if is_folder {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}

/// Where the repository of a workspace keeps what is protected.
struct GitPlaces {
    /// `.git` of the working tree: a folder, or a file naming one (a linked worktree, a submodule).
    dot_git: std::path::PathBuf,
    protected: Vec<std::path::PathBuf>,
}

/// The folder a `gitdir: <path>` file or a `commondir` file names.
fn named_git_folder(file: &Path, prefix: &str) -> Option<std::path::PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let named = text.lines().next()?.strip_prefix(prefix)?.trim();
    (!named.is_empty()).then(|| file.parent().unwrap_or(file).join(named))
}

/// Of the repository `workspace` is a git worktree of, the folder and what a commit writes: never
/// its hooks or its config. The repository must name the worktree back, because a `.git` file
/// alone, which a command could write, points anywhere.
pub(crate) fn repository_of_worktree(
    workspace: &Path,
) -> Option<(std::path::PathBuf, [std::path::PathBuf; 4])> {
    let dot_git = workspace.join(".git");
    if !std::fs::symlink_metadata(&dot_git).ok()?.is_file() {
        return None;
    }
    let own = named_git_folder(&dot_git, "gitdir:")?.canonicalize().ok()?;
    let back = named_git_folder(&own.join("gitdir"), "")?
        .canonicalize()
        .ok()?;
    let shared = named_git_folder(&own.join("commondir"), "")?
        .canonicalize()
        .ok()?;
    if back != dot_git.canonicalize().ok()? || own.parent()? != shared.join("worktrees") {
        return None;
    }
    // git makes this folder with the first entry; what does not exist cannot be opened.
    let logs = shared.join("logs/refs/heads");
    let _ = std::fs::create_dir_all(&logs);
    let written = [own, shared.join("objects"), shared.join("refs"), logs];
    Some((shared, written))
}

impl GitPlaces {
    /// `None` without a repository. A place outside the workspace is left out unless
    /// `outside_too`: a confined command cannot write there.
    fn find(workspace: &Path, outside_too: bool) -> Option<Self> {
        let dot_git = workspace
            .ancestors()
            .map(|folder| folder.join(".git"))
            .find(|path| std::fs::symlink_metadata(path).is_ok())?;
        let own = if dot_git.is_dir() {
            dot_git.clone()
        } else {
            named_git_folder(&dot_git, "gitdir:")?
        };
        let shared = named_git_folder(&own.join("commondir"), "")
            .map(|shared| shared.canonicalize().unwrap_or(shared))
            .unwrap_or_else(|| own.clone());
        let mut protected = vec![
            own.join("commondir"),
            own.join("gitdir"),
            own.join("config.worktree"),
            shared.join("config"),
            shared.join("config.worktree"),
            shared.join("hooks"),
        ];
        // A pointer file or a link decides which config and hooks are used at all.
        if std::fs::symlink_metadata(&dot_git).is_ok_and(|meta| !meta.is_dir()) {
            protected.push(dot_git.clone());
        }
        if !outside_too {
            let root = workspace
                .canonicalize()
                .unwrap_or_else(|_| workspace.to_path_buf());
            protected.retain(|path| {
                let parent = path.parent().and_then(|parent| parent.canonicalize().ok());
                parent.is_some_and(|parent| crate::path_access::path_is_within(&parent, &root))
            });
        }
        protected.sort();
        protected.dedup();
        Some(Self { dot_git, protected })
    }

    fn read(&self) -> GitNodes {
        fn walk(path: &Path, nodes: &mut GitNodes) {
            let Some(node) = GitNode::at(path, nodes.len()) else {
                return;
            };
            let is_folder = matches!(node, GitNode::Folder);
            nodes.insert(path.to_path_buf(), node);
            if is_folder {
                for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
                    walk(&entry.path(), nodes);
                }
            }
        }
        let mut nodes = GitNodes::new();
        for path in &self.protected {
            walk(path, &mut nodes);
        }
        nodes
    }
}

/// The lines of a git config that are not branch tracking or submodule registration, which
/// `git checkout -b`, `git push -u` and `git submodule init` write and which name no program.
/// `None` when a line continuation makes a line-by-line reading unsafe.
fn guarded_config_lines(config: &str) -> Option<Vec<&str>> {
    let mut kept = Vec::new();
    let mut section = "";
    for line in config.lines() {
        let line = line.trim();
        if line.ends_with('\\') {
            return None;
        }
        if line.starts_with('[') {
            let plain = line.ends_with(']') && line.matches(']').count() == 1;
            section = match line.split_once(" \"") {
                Some(("[branch", _)) if plain => "branch",
                Some(("[submodule", _)) if plain => "submodule",
                _ => "",
            };
            if section.is_empty() {
                kept.push(line);
            }
            continue;
        }
        let key = line.split('=').next().unwrap_or_default().trim();
        let harmless = matches!(
            (section, key.to_ascii_lowercase().as_str()),
            ("branch", "remote" | "merge" | "rebase") | ("submodule", "url" | "active")
        );
        if !harmless && !line.is_empty() {
            kept.push(line);
        }
    }
    Some(kept)
}

fn is_routine_config_change(path: &Path, before: &GitNode, after: &GitNode) -> bool {
    let (
        GitNode::File {
            content: Some(before),
            permissions,
            ..
        },
        GitNode::File {
            content: Some(after),
            permissions: permissions_after,
            ..
        },
    ) = (before, after)
    else {
        return false;
    };
    if path.file_name() != Some(std::ffi::OsStr::new("config")) || permissions != permissions_after
    {
        return false;
    }
    let (Ok(before), Ok(after)) = (std::str::from_utf8(before), std::str::from_utf8(after)) else {
        return false;
    };
    match (guarded_config_lines(before), guarded_config_lines(after)) {
        (Some(before), Some(after)) => before == after,
        _ => false,
    }
}

struct GitSnapshot {
    places: GitPlaces,
    dot_git_is_folder: bool,
    nodes: GitNodes,
}

impl GitSnapshot {
    fn take(workspace: &Path, outside_too: bool) -> Option<Self> {
        let places = GitPlaces::find(workspace, outside_too)?;
        Some(Self {
            dot_git_is_folder: std::fs::symlink_metadata(&places.dot_git)
                .is_ok_and(|meta| meta.is_dir()),
            nodes: places.read(),
            places,
        })
    }

    /// Put the protected files back as they were and remove ones the command created. Returns what
    /// had been changed.
    fn undo_changes(&self, workspace: &Path) -> Vec<String> {
        let name = |path: &Path| {
            path.strip_prefix(workspace)
                .unwrap_or(path)
                .display()
                .to_string()
        };
        if self.dot_git_is_folder && !self.nodes.is_empty() {
            match std::fs::symlink_metadata(&self.places.dot_git) {
                // The repository was deleted: there is no hook or config left to protect.
                Err(_) => return Vec::new(),
                Ok(meta) if !meta.is_dir() => {
                    // Something else took the folder's place. The folder may still be somewhere;
                    // building a new one here would hide that.
                    remove_git_node(&self.places.dot_git);
                    return vec![format!(
                        "{} (its replacement was removed; the original folder was not put back)",
                        name(&self.places.dot_git)
                    )];
                }
                Ok(_) => {}
            }
        }
        let now = self.places.read();
        let mut changed = Vec::new();
        // Contents before the folder that holds them.
        for path in now.keys().rev() {
            if !self.nodes.contains_key(path) {
                remove_git_node(path);
                changed.push(name(path));
            }
        }
        for (path, before) in &self.nodes {
            // Read again: putting an earlier path back may have changed this one.
            let current = GitNode::at(path, 0);
            if current.as_ref().is_some_and(|current| {
                before.same_as(current) || is_routine_config_change(path, before, current)
            }) {
                continue;
            }
            changed.push(if before.put_back(path) {
                name(path)
            } else {
                format!("{} (could not be put back)", name(path))
            });
        }
        changed
    }
}

/// Whether a command that outlives its call names the protected files. A convenience, not a
/// boundary: such a command cannot be checked when it returns.
fn names_git_configuration(command: &str) -> bool {
    let command = command.to_ascii_lowercase();
    [".git/", ".git\\", "git config", "hookspath"]
        .iter()
        .any(|name| command.contains(name))
}

pub(super) async fn execute_shell_git_guarded(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    if shell_outlives_call(&args) && names_git_configuration(args["command"].as_str().unwrap_or(""))
    {
        return ToolResult::error(
            "changes to the repository's hooks and config are checked when a command returns. Run this one in the foreground, without run_in_background or a PTY.",
        );
    }
    let outside_too = runs_unconfined(ctx) || ctx.sandbox_retry_grant.is_some();
    let snapshot = (!ctx.workspace_root.as_os_str().is_empty())
        .then(|| GitSnapshot::take(&ctx.workspace_root, outside_too))
        .flatten();
    let mut result = execute_shell_recorded(args, ctx, flavor).await;
    #[cfg(target_os = "linux")]
    if crate::harness_options::git_refuse() {
        if let Some(note) = crate::sandbox::git_shield::refusal_note(&result.content) {
            result.content.push_str(note);
        }
    }
    let undone = snapshot
        .map(|snapshot| snapshot.undo_changes(&ctx.workspace_root))
        .unwrap_or_default();
    if !undone.is_empty() {
        result.is_error = true;
        result.content = format!(
            "{}\n\n[{}: the command changed the repository's hooks or config ({}). Those changes were undone: they decide what later git commands run. Ask the user to make the change.]",
            result.content,
            shell_notice_label(),
            undone.join(", ")
        );
    }
    result
}

#[cfg(test)]
mod git_protect_tests {
    use super::*;
    use tempfile::tempdir;

    const CONFIG: &str =
        "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = https://example.invalid/r.git\n";

    /// A repository laid out by hand, so no test depends on an installed git.
    fn repository(root: &Path) {
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::write(root.join(".git/config"), CONFIG).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join(".git/hooks/pre-push"), "#!/bin/sh\nexit 0\n").unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn hooks_and_config_come_back_as_they_were() {
        let dir = tempdir().unwrap();
        let git = dir.path().join(".git");
        repository(dir.path());
        let snapshot = GitSnapshot::take(dir.path(), false).unwrap();
        std::fs::write(git.join("hooks/pre-commit"), "#!/bin/sh\nevil\n").unwrap();
        std::fs::remove_file(git.join("hooks/pre-push")).unwrap();
        std::fs::write(
            git.join("config"),
            format!("{CONFIG}[core]\n\thooksPath = x\n"),
        )
        .unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/other\n").unwrap();

        let undone = snapshot.undo_changes(dir.path());
        assert_eq!(undone.len(), 3, "{undone:?}");
        assert!(!git.join("hooks/pre-commit").exists());
        assert_eq!(read(&git.join("hooks/pre-push")), "#!/bin/sh\nexit 0\n");
        assert_eq!(read(&git.join("config")), CONFIG);
        assert_eq!(read(&git.join("HEAD")), "ref: refs/heads/other\n");
        assert!(snapshot.undo_changes(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_swapped_folder_and_a_new_execute_bit_are_changes() {
        use std::os::unix::fs::{symlink, PermissionsExt as _};
        let dir = tempdir().unwrap();
        let git = dir.path().join(".git");
        repository(dir.path());
        let hook = git.join("hooks/pre-push");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        let snapshot = GitSnapshot::take(dir.path(), false).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(snapshot.undo_changes(dir.path()).len(), 1);
        assert_eq!(
            std::fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            0o644
        );

        let planted = dir.path().join("planted");
        std::fs::create_dir(&planted).unwrap();
        std::fs::remove_dir_all(git.join("hooks")).unwrap();
        symlink(&planted, git.join("hooks")).unwrap();
        assert!(!snapshot.undo_changes(dir.path()).is_empty());
        assert!(std::fs::symlink_metadata(git.join("hooks"))
            .unwrap()
            .is_dir());
        assert_eq!(read(&hook), "#!/bin/sh\nexit 0\n");
        assert!(planted.exists());
    }

    #[test]
    fn branch_tracking_is_routine_and_a_program_setting_is_not() {
        let dir = tempdir().unwrap();
        repository(dir.path());
        let config = dir.path().join(".git/config");
        let snapshot = GitSnapshot::take(dir.path(), false).unwrap();
        let tracked =
            format!("{CONFIG}[branch \"x\"]\n\tremote = origin\n\tmerge = refs/heads/x\n");
        std::fs::write(&config, &tracked).unwrap();
        assert!(snapshot.undo_changes(dir.path()).is_empty());
        assert_eq!(read(&config), tracked);

        for added in [
            "[alias]\n\tst = !evil\n",
            "[submodule \"x\"]\n\tupdate = !evil\n",
            "[branch \"x\"] remote = y\n",
            "[pager]\n\tx = \\\n[branch \"y\"]\n\tmerge = evil\n",
        ] {
            std::fs::write(&config, format!("{CONFIG}{added}")).unwrap();
            assert_eq!(snapshot.undo_changes(dir.path()).len(), 1, "{added}");
            assert_eq!(read(&config), CONFIG);
        }
    }

    #[test]
    fn a_worktree_protects_the_shared_folder_only_when_it_can_be_written() {
        let dir = tempdir().unwrap();
        let main = dir.path().join("main");
        let tree = dir.path().join("tree");
        repository(&main);
        let own = main.join(".git/worktrees/tree");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();

        let confined = GitPlaces::find(&tree, false).unwrap();
        assert_eq!(confined.protected, vec![tree.join(".git")]);

        let snapshot = GitSnapshot::take(&tree, true).unwrap();
        std::fs::write(main.join(".git/hooks/pre-commit"), "evil").unwrap();
        std::fs::write(tree.join(".git"), "gitdir: elsewhere\n").unwrap();
        assert_eq!(snapshot.undo_changes(&tree).len(), 2);
        assert!(!main.join(".git/hooks/pre-commit").exists());
        assert_eq!(
            read(&tree.join(".git")),
            format!("gitdir: {}\n", own.display())
        );
    }

    #[test]
    fn only_a_lasting_command_that_names_the_files_is_refused_up_front() {
        assert!(names_git_configuration("echo x > .git/hooks/pre-commit"));
        assert!(names_git_configuration("git config core.hooksPath x"));
        assert!(!names_git_configuration("npm run dev # see .gitignore"));
    }
}
