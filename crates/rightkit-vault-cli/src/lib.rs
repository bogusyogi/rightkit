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
//!    never its arguments, and returns the exit code. [`template::render`] fills a template
//!    for an inject, and [`write_private`] writes the result.
//! 5. [`completions::completions`] returns a shell completion script.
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

pub mod completions;
pub mod envfile;
pub mod owner;
pub mod reference;
pub mod run;
pub mod template;

pub use completions::{completions, Command, Shell};
pub use envfile::{Entry, EnvError, Profile, Setting};
pub use owner::{ask, Action, Engine, EngineError, OwnerError, Request, POLL_INTERVAL};
pub use reference::{Reference, ReferenceError};
pub use run::run;
pub use template::{plan, render, TemplateError};

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

/// Writes `bytes` to `path` for an inject. The file is owner-only (mode 0600) on unix.
///
/// Without `overwrite`, an existing path is an error. With `overwrite`, the file is
/// truncated, and on unix it follows an existing symbolic link.
///
/// On Windows no mode is set: the file takes the directory's access rules. Put inject
/// output in a directory that only the owner can read.
pub fn write_private(path: &Path, bytes: &[u8], overwrite: bool) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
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
