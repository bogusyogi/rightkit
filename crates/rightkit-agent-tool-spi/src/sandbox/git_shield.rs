//! A repository's hooks and config made read-only for one confined command (`git_refuse`,
//! Linux), without root.
//!
//! Landlock grants are a union along the path, so no rule can take a folder out of a writable one,
//! and granting the entries of `.git` one by one cannot work either: git writes `index.lock`,
//! `HEAD.lock` and `packed-refs.lock` into `.git` itself and renames them, and the right to create
//! and write files there reaches `.git/hooks` too. A mount can do it: the child gets a user and a
//! mount namespace of its own, in which
//!
//! * `.git` is mounted on itself, writable. A mount point cannot be renamed or removed, so the
//!   folder cannot be moved aside for another one;
//! * `.git/hooks` and `.git/config` are mounted on themselves, read-only.
//!
//! A write there fails with "Read-only file system" and replacing either with "Device or resource
//! busy", for the command and everything it starts. The user's own files are not changed, and
//! nobody outside the namespace sees the mounts.
//!
//! The command cannot undo it. Unmounting needs a capability in that namespace; it is lost at `exec`
//! for an ordinary user, and Landlock, applied after this, refuses every mount call of the confined
//! process whoever runs it. The user and group ids map to themselves, so files keep their owners.
//!
//! What it does not cover: `.git/commondir` and `.git/config.worktree`, which normally do not exist
//! and so cannot be mounted on; hooks or config that are links; repositories below the workspace's
//! own. `shell::git_protect` still checks the first after the command.

use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;

struct Mount {
    path: CString,
    /// `Some`: read-only, with these flags of the file system it is on, which a remount must keep.
    read_only: Option<libc::c_ulong>,
}

/// The mounts for one command, prepared in the parent.
#[doc(hidden)]
pub struct GitShield {
    folder: CString,
    mounts: Vec<Mount>,
    user_map: Vec<u8>,
    group_map: Vec<u8>,
}

impl GitShield {
    /// `None` when `workspace` holds no repository of its own (a linked worktree's `.git` file names
    /// a place the sandbox does not let it write) or this system allows no such namespace.
    pub fn for_workspace(workspace: &Path) -> Option<Self> {
        let workspace = workspace.canonicalize().ok()?;
        let dot_git = workspace.join(".git");
        let is_folder =
            |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
        if !is_folder(&dot_git) || !namespaces_work() {
            return None;
        }
        let hooks = dot_git.join("hooks");
        // What does not exist cannot be mounted on; `git init` makes this folder too.
        if std::fs::symlink_metadata(&hooks).is_err() {
            let _ = std::fs::create_dir(&hooks);
        }
        let config = dot_git.join("config");
        let mut mounts = vec![Mount {
            path: c_path(&dot_git)?,
            read_only: None,
        }];
        if is_folder(&hooks) {
            mounts.push(read_only(&hooks)?);
        }
        if std::fs::symlink_metadata(&config).is_ok_and(|meta| meta.is_file()) {
            mounts.push(read_only(&config)?);
        }
        (mounts.len() > 1).then(|| Self::new(c_path(&workspace), mounts))?
    }

    fn new(folder: Option<CString>, mounts: Vec<Mount>) -> Option<Self> {
        // SAFETY: both only read this process's ids and cannot fail.
        let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
        Some(Self {
            folder: folder?,
            mounts,
            user_map: format!("{user} {user} 1\n").into_bytes(),
            group_map: format!("{group} {group} 1\n").into_bytes(),
        })
    }

    /// Set the mounts up in the child of `command`, before it is confined: call it before
    /// `SandboxConfig::confine`. A failure there fails the launch. Branch tracking is written to the
    /// config, so it is turned off for the command: `git switch -c x origin/x` makes the branch
    /// without it instead of failing.
    pub fn install(self, command: &mut std::process::Command) {
        let own = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.map(|value| value.to_os_string()))
                .unwrap_or_else(|| std::env::var_os(name))
        };
        let settings = match own("GIT_CONFIG_COUNT") {
            None => Some(0u32),
            Some(count) => count.to_str().and_then(|count| count.trim().parse().ok()),
        };
        if let Some(settings) = settings {
            command
                .env("GIT_CONFIG_COUNT", (settings + 1).to_string())
                .env(
                    format!("GIT_CONFIG_KEY_{settings}"),
                    "branch.autoSetupMerge",
                )
                .env(format!("GIT_CONFIG_VALUE_{settings}"), "false");
        }
        // SAFETY: `enter` makes system calls on memory prepared here; it does not allocate.
        unsafe {
            command.pre_exec(move || self.enter());
        }
    }

    /// Runs in the child between fork and exec: system calls only.
    fn enter(&self) -> io::Result<()> {
        // SAFETY: flags only. The child of a fork has one thread, which this needs.
        check(unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) })?;
        // Without "deny" an ordinary user may not map a group.
        write_file(c"/proc/self/setgroups", b"deny")?;
        write_file(c"/proc/self/uid_map", &self.user_map)?;
        write_file(c"/proc/self/gid_map", &self.group_map)?;
        // Nothing mounted here may reach another namespace.
        mount(None, c"/", libc::MS_REC | libc::MS_SLAVE)?;
        for each in &self.mounts {
            mount(Some(&each.path), &each.path, libc::MS_BIND | libc::MS_REC)?;
            if let Some(kept) = each.read_only {
                mount(
                    None,
                    &each.path,
                    libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY | kept,
                )?;
            }
        }
        // The working folder was entered before; enter it again, now with the mounts below it.
        // SAFETY: a NUL-terminated path.
        check(unsafe { libc::chdir(self.folder.as_ptr()) })
    }
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

fn read_only(path: &Path) -> Option<Mount> {
    let path = c_path(path)?;
    // SAFETY: a zeroed statvfs is a valid value and `path` is NUL-terminated.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above; `stat` outlives the call.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    // On Linux these three have the same value in `f_flag` as in `mount`.
    let kept = stat.f_flag & (libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC);
    Some(Mount {
        path,
        read_only: Some(kept),
    })
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn mount(source: Option<&CStr>, target: &CStr, flags: libc::c_ulong) -> io::Result<()> {
    let source = source.map_or(std::ptr::null(), CStr::as_ptr);
    // SAFETY: NUL-terminated paths, and no type or data, which these flags do not read.
    check(unsafe {
        libc::mount(
            source,
            target.as_ptr(),
            std::ptr::null(),
            flags,
            std::ptr::null(),
        )
    })
}

/// `std::fs` would allocate.
fn write_file(path: &CStr, text: &[u8]) -> io::Result<()> {
    // SAFETY: a NUL-terminated path; the descriptor is closed below.
    let file = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    check(file)?;
    // SAFETY: a live descriptor and a buffer of that length.
    let written = unsafe { libc::write(file, text.as_ptr().cast(), text.len()) };
    let result = if written == text.len() as isize {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    };
    // SAFETY: opened above, closed once.
    unsafe { libc::close(file) };
    result
}

/// Whether an ordinary process may make such a namespace here. Some distributions and most
/// containers refuse it. Tried once with a real child and a real read-only mount.
fn namespaces_work() -> bool {
    static WORKS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WORKS.get_or_init(|| {
        let Some(shield) = read_only(Path::new("/usr"))
            .and_then(|probe| GitShield::new(Some(c"/".to_owned()), vec![probe]))
        else {
            return false;
        };
        let mut command = rightkit_child_process::command_std("/bin/sh");
        command
            .args(["-c", ":"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        shield.install(&mut command);
        let works = command.status().is_ok_and(|status| status.success());
        if !works {
            tracing::info!(
                "no unprivileged mount namespace: git hooks and config are restored after a command instead of being read-only during it"
            );
        }
        works
    })
}

/// What the model is told next to the error of a refused write.
#[doc(hidden)]
pub fn refusal_note(output: &str) -> Option<&'static str> {
    let refused =
        output.contains("Read-only file system") || output.contains("Device or resource busy");
    (refused && output.contains(".git")).then_some(
        "\n[.git/hooks and .git/config are read-only for shell commands: they decide what later git commands run. Ask the user to make the change.]",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository laid out by hand; the script runs in it with the shield on. `None` where the
    /// system allows no namespace.
    fn run(script: &str) -> Option<(tempfile::TempDir, std::process::Output)> {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
        std::fs::write(root.path().join(".git/config"), "[core]\n").unwrap();
        let shield = GitShield::for_workspace(root.path())?;
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]).current_dir(root.path());
        shield.install(&mut command);
        let output = command.output().unwrap();
        Some((root, output))
    }

    #[test]
    fn hooks_and_config_cannot_be_written_moved_or_replaced() {
        for script in [
            "echo x > .git/hooks/pre-commit",
            "echo x >> .git/config",
            "echo x > .git/c && mv .git/c .git/config",
            "mv .git/hooks .git/old",
            "mv .git old",
            "rm .git/config",
        ] {
            let Some((root, output)) = run(script) else {
                return;
            };
            assert!(!output.status.success(), "{script}");
            let config = std::fs::read_to_string(root.path().join(".git/config")).unwrap();
            assert_eq!(config, "[core]\n", "{script}");
            assert!(!root.path().join(".git/hooks/pre-commit").exists());
        }
    }

    #[test]
    fn the_rest_of_the_repository_and_new_files_stay_writable() {
        let Some((root, output)) = run(
            "echo a > .git/index.lock && mv .git/index.lock .git/index && mkdir .git/refs && echo b > new",
        ) else {
            return;
        };
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            std::fs::read(root.path().join(".git/index")).unwrap(),
            b"a\n"
        );
        assert_eq!(std::fs::read(root.path().join("new")).unwrap(), b"b\n");
    }

    #[test]
    fn a_workspace_without_its_own_repository_has_no_shield() {
        let root = tempfile::tempdir().unwrap();
        assert!(GitShield::for_workspace(root.path()).is_none());
        std::fs::write(root.path().join(".git"), "gitdir: /elsewhere\n").unwrap();
        assert!(GitShield::for_workspace(root.path()).is_none());
    }

    #[test]
    fn the_note_needs_a_refused_write_in_git() {
        assert!(refusal_note("sh: .git/hooks/x: Read-only file system").is_some());
        assert!(refusal_note("sh: /usr/x: Read-only file system").is_none());
        assert!(refusal_note(".git/hooks listed").is_none());
    }
}
