//! Command-line access to a vault, for a program that the vault app ships.
//!
//! This crate is a library. The app's own command-line program calls it, and it never
//! decides on its own whether a secret may be used. Every use of a secret goes through an
//! owner request to the engine, and the owner approves it in the app window.
//!
//! The flow:
//!
//! 1. [`envfile::parse`] reads a `.env`-style profile. A value that is a secret reference
//!    becomes a [`envfile::Setting::Secret`]; other values stay plain.
//! 2. [`template::plan`] lists the distinct references a template needs.
//! 3. [`owner::ask`] sends one request to the engine and polls until the owner approves,
//!    denies, or the request expires. It returns the values in the order of the references.
//! 4. [`run::run`] starts a program with the approved values in the child's environment,
//!    never its arguments, and returns the exit code.
//! 5. [`inject::inject`] reads a template, asks once for its references, and returns the
//!    filled text or writes it owner-only with [`write_private`].
//! 6. [`completions::completions`] returns a shell completion script.
//!
//! Secret values are held in `Zeroizing` strings. Errors and debug output never print them.
//! Standard `Command` environment copies made before spawn are not zeroed.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

#[cfg(feature = "client")]
pub mod client;
pub mod completions;
pub mod envfile;
#[cfg(feature = "client")]
pub mod grammar;
pub mod inject;
pub mod owner;
pub mod reference;
pub mod run;
#[cfg(feature = "client")]
pub mod runner;
pub mod template;

#[cfg(feature = "client")]
pub use client::{inject_failure, owner_failure, run_failure, Failure};
pub use completions::{completions, Command, Shell};
pub use envfile::{Entry, EnvError, Profile, Setting};
#[cfg(feature = "client")]
pub use grammar::{parse, Invocation};
pub use inject::{inject, InjectError, Output};
pub use owner::{
    ask, pause, read_one, Action, Engine, EngineError, OwnerError, Request, POLL_INTERVAL,
};
pub use reference::{Reference, ReferenceError};
pub use run::{run, run_profile, RunError};
#[cfg(feature = "client")]
pub use runner::{run_cli, Cli};
pub use template::{plan, render, TemplateError};

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

/// The largest file [`read_text`] reads: a template or a profile.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Reads the UTF-8 text file at `path`, at most 1 MiB. A larger file is an error, not a truncated read.
pub fn read_text(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)?;
    if u64::try_from(text.len()).map_or(true, |length| length > MAX_FILE_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is larger than the limit",
        ));
    }
    Ok(text)
}

/// Writes `bytes` to `path` for an inject. The file is owner-only (mode 0600) on unix.
///
/// Without `overwrite`, an existing path is an error. With `overwrite`, a new file takes
/// the place of a regular file: a symbolic link is never followed, and it, a directory or
/// anything else that is not a regular file is an error.
///
/// On Windows no mode is set: the file takes the directory's access rules. Put inject
/// output in a directory that only the owner can read.
pub fn write_private(path: &Path, bytes: &[u8], overwrite: bool) -> io::Result<()> {
    if !overwrite {
        return fill(create_private(path)?, bytes);
    }
    match std::fs::symlink_metadata(path) {
        Ok(found) if !found.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let nanos = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |since| since.as_nanos());
    let next = path.with_file_name(format!(".inject-{}-{nanos}.tmp", std::process::id()));
    let file = create_private(&next)?;
    // A rename replaces the name itself, so a link put there meanwhile is not written through.
    let done = fill(file, bytes).and_then(|()| std::fs::rename(&next, path));
    if done.is_err() {
        // Best effort: the write's own error is the one to report.
        let _left = std::fs::remove_file(&next);
    }
    done
}

/// A new file at `path`, owner-only on unix; anything already there is an error.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn fill(mut file: File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn scratch_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rightkit-vault-cli-test-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn read_text_takes_the_limit_and_refuses_one_byte_more() -> TestResult {
        let path = scratch_path("limit");
        let limit = usize::try_from(MAX_FILE_BYTES)?;
        std::fs::write(&path, "a".repeat(limit))?;
        let at_limit = read_text(&path);
        std::fs::write(&path, "a".repeat(limit + 1))?;
        let over = read_text(&path);
        std::fs::remove_file(&path)?;
        assert_eq!(at_limit?.len(), limit);
        assert_eq!(
            over.err().map(|error| error.kind()),
            Some(io::ErrorKind::InvalidData)
        );
        Ok(())
    }

    #[test]
    fn write_private_creates_and_refuses_overwrite() -> TestResult {
        let path = scratch_path("create");
        let _ = std::fs::remove_file(&path);
        write_private(&path, b"synthetic-bytes", false)?;
        assert_eq!(std::fs::read(&path)?, b"synthetic-bytes");
        assert!(write_private(&path, b"other", false).is_err());
        write_private(&path, b"replaced", true)?;
        assert_eq!(std::fs::read(&path)?, b"replaced");
        std::fs::remove_file(&path)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn write_private_is_owner_only_on_unix() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let path = scratch_path("mode");
        let _ = std::fs::remove_file(&path);
        write_private(&path, b"synthetic-bytes", false)?;
        let mode = std::fs::metadata(&path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::remove_file(&path)?;
        Ok(())
    }
}

// Check branch only: selects this crate for a hosted run; never merged.
