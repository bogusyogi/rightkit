//! `git` in the folder of a session, whose config the session's agent may have written: a read starts no
//! other program, a write runs in the sandbox.

use std::path::Path;
use std::time::Duration;

const READ_LIMIT: Duration = Duration::from_secs(60);
/// A large checkout with filters takes minutes.
const WRITE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// What a reading command prints; git's own words, or why it did not run, as the error.
pub(crate) fn read(folder: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let options = rightkit_child_process::CaptureOptions::new()
        .stdout_cap(usize::MAX)
        .timeout(READ_LIMIT);
    let output = rightkit_child_process::run_git_read(folder, args, &options)
        .map_err(|error| error.to_string())?;
    if output.timed_out {
        return Err(took_too_long(args, READ_LIMIT));
    }
    if !output.status.success() {
        return Err(words(&output.stderr.bytes));
    }
    Ok(output.stdout.bytes)
}

/// [`read`] as text, without the line feed at its end.
pub(crate) fn read_text(folder: &Path, args: &[&str]) -> Result<String, String> {
    let text = read(folder, args)?;
    Ok(String::from_utf8_lossy(&text).trim_end().to_owned())
}

/// Whether `folder` is in a repository with a commit. When git cannot say, a folder with a `.git`
/// counts as one, so that a repository git fails on is not taken for a plain folder.
pub(crate) fn has_commit(folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return false;
    };
    match read(&folder, &["rev-list", "--max-count=1", "--all"]) {
        Ok(listed) => !listed.is_empty(),
        Err(_) => folder
            .ancestors()
            .any(|above| above.join(".git").symlink_metadata().is_ok()),
    }
}

/// Runs a command that changes the repository around `folder`, with `input` on its standard input.
pub(crate) fn write(folder: &Path, args: &[&str], input: Option<&[u8]>) -> Result<(), String> {
    let output = rightkit_sandbox::run_git_write(folder, args, input, WRITE_LIMIT)
        .map_err(|error| error.to_string())?;
    if output.timed_out {
        return Err(took_too_long(args, WRITE_LIMIT));
    }
    if output.status.is_some_and(|status| status.success()) {
        Ok(())
    } else {
        Err(words(&output.stderr))
    }
}

fn took_too_long(args: &[&str], limit: Duration) -> String {
    let name = args.first().copied().unwrap_or_default();
    format!("git {name} did not finish in {} s", limit.as_secs())
}

fn words(said: &[u8]) -> String {
    String::from_utf8_lossy(said).trim().to_owned()
}
