//! Ctrl+G: edit text in the user's `$VISUAL` / `$EDITOR`.
//!
//! The caller owns pausing the input reader. This module owns the terminal
//! hand-off (leave raw mode, run the editor on the real tty, re-enter the TUI
//! modes) and the temp file.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Editor command line: `$VISUAL`, then `$EDITOR`, then a platform fallback.
pub fn editor_command() -> String {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| (if cfg!(windows) { "notepad" } else { "vi" }).to_string())
}

/// Open `initial` in the editor and return the edited text. Trailing newlines
/// the editor appends are trimmed. The TUI terminal modes are released while
/// the editor runs and restored before returning, on success and failure.
pub fn edit_text(initial: &str) -> io::Result<String> {
    let draft = Draft::create(&std::env::temp_dir(), initial)?;
    let path = draft.path();
    match run_editor(&path).and_then(|()| std::fs::read_to_string(&path)) {
        Ok(text) => Ok(text.trim_end_matches(['\n', '\r']).to_string()),
        Err(error) => Err(draft.remove_after_failure(error)),
    }
}

/// The text while the editor has it: a file in a new folder that only this user can open, because
/// the temporary folder can be shared by every user of the computer. The folder also covers the
/// swap and backup files an editor writes beside the text. Dropping it removes the folder, except
/// for the recovery files of an editor that failed.
struct Draft {
    folder: PathBuf,
}

impl Draft {
    fn create(parent: &Path, text: &str) -> io::Result<Self> {
        let random = rightkit_crypto::random_bytes(16).map_err(io::Error::other)?;
        let folder = parent.join(format!(
            "{}-prompt-{}",
            super::notify::app_slug(),
            rightkit_crypto::hex_encode(&random)
        ));
        // Fails when the name exists, so another user cannot prepare the folder.
        create_private_folder(&folder)?;
        let draft = Self { folder };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(draft.path())?.write_all(text.as_bytes())?;
        Ok(draft)
    }

    fn path(&self) -> PathBuf {
        self.folder.join("prompt.md")
    }

    /// Removes the text. Files the failed editor left beside it, such as a swap file, may hold the
    /// only copy of the user's edits: they stay, and the error says where.
    fn remove_after_failure(mut self, error: io::Error) -> io::Error {
        let _ = std::fs::remove_file(self.path());
        if std::fs::remove_dir(&self.folder).is_ok() {
            return error;
        }
        let folder = std::mem::take(&mut self.folder);
        io::Error::new(
            error.kind(),
            format!("{error}; the editor left files in {}", folder.display()),
        )
    }
}

#[cfg(unix)]
fn create_private_folder(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// The temporary folder is normally the user's own here, and a new folder takes over its access.
#[cfg(not(unix))]
fn create_private_folder(path: &Path) -> io::Result<()> {
    std::fs::create_dir(path)
}

impl Drop for Draft {
    fn drop(&mut self) {
        if !self.folder.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

fn run_editor(path: &Path) -> io::Result<()> {
    super::session::restore()?;
    let status = rightkit_child_process::status_inherited_terminal(&mut editor_process(
        &editor_command(),
        path,
    ));
    // Re-enter the TUI modes even when the editor failed to start.
    let reenter = super::session::set_modes();
    let status = status?;
    reenter?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("editor exited with {status}")))
    }
}

/// Run through the platform shell so `code --wait`, `.cmd` shims and quoted
/// paths in `$EDITOR` behave as they do in the user's shell.
fn editor_process(editor: &str, path: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // windowless: deliberately NOT CREATE_NO_WINDOW: an interactive editor must inherit the
        // TUI's console, so no new window is created.
        #[allow(clippy::disallowed_methods)]
        let mut command = Command::new("cmd");
        command.raw_arg(format!("/C \"{editor} \"{}\"\"", path.display()));
        command
    }
    #[cfg(not(windows))]
    {
        #[allow(clippy::disallowed_methods)]
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg(format!("{}-editor", super::notify::app_slug()))
            .arg(path);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_private_and_leaves_nothing_behind() {
        let parent = tempfile::tempdir().unwrap();
        let draft = Draft::create(parent.path(), "my prompt").unwrap();
        assert_eq!(std::fs::read_to_string(draft.path()).unwrap(), "my prompt");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&draft.folder), 0o700);
            assert_eq!(mode(&draft.path()), 0o600);
        }
        // What an editor leaves beside the text goes too.
        std::fs::write(draft.folder.join(".prompt.md.swp"), "my prompt").unwrap();
        drop(draft);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }
    #[test]
    fn a_failed_editor_leaves_only_its_recovery_files() {
        let parent = tempfile::tempdir().unwrap();
        let entries = || std::fs::read_dir(parent.path()).unwrap().count();

        let draft = Draft::create(parent.path(), "my prompt").unwrap();
        let error = draft.remove_after_failure(io::Error::other("editor exited with 1"));
        assert_eq!(error.to_string(), "editor exited with 1");
        assert_eq!(entries(), 0);

        let draft = Draft::create(parent.path(), "my prompt").unwrap();
        let (text, folder) = (draft.path(), draft.folder.clone());
        let recovery = folder.join(".prompt.md.swp");
        std::fs::write(&recovery, "my edits").unwrap();
        let error = draft.remove_after_failure(io::Error::other("editor exited with 1"));
        assert!(error.to_string().contains(&folder.display().to_string()));
        assert!(!text.exists());
        assert_eq!(std::fs::read_to_string(&recovery).unwrap(), "my edits");
    }
}
