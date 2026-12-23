//! Asset-protocol scope grants, added once per path and never silent on failure.
//!
//! `allow_directory` / `allow_file` append a scope entry every call. The output and
//! downloads directories are granted at startup and again on every settings save, so
//! without a ledger the scope grows by one duplicate entry per save. A failed grant used
//! to be an `eprintln!` (or a bare `warn!`) that did not name the failing path.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Directory,
    File,
}

/// Paths already granted to the asset scope.
#[derive(Default)]
pub struct ScopeLedger {
    granted: Mutex<HashSet<(Kind, PathBuf)>>,
}

fn normalize(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl ScopeLedger {
    fn grant_once(
        &self,
        kind: Kind,
        path: &Path,
        grant: impl FnOnce(&Path) -> tauri::Result<()>,
    ) -> Result<bool, String> {
        let key = (kind, normalize(path));
        let mut granted = self
            .granted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if granted.contains(&key) {
            return Ok(false);
        }
        match grant(path) {
            Ok(()) => {
                granted.insert(key);
                Ok(true)
            }
            // Not recorded: a later save can retry a grant that failed.
            Err(error) => {
                let message = format!(
                    "asset protocol scope grant failed for {}: {error}",
                    path.display()
                );
                tracing::warn!(target: "rightkit_ingest_tauri::shell", path = %path.display(), error = %error,
                    "asset protocol scope grant failed");
                Err(message)
            }
        }
    }

    /// Grant a directory (recursive) once. `Ok(true)` when newly granted, `Ok(false)`
    /// when it was already in scope, `Err` (also logged with the path) when the grant
    /// failed.
    pub fn grant_directory_once(
        &self,
        dir: &Path,
        grant: impl FnOnce(&Path) -> tauri::Result<()>,
    ) -> Result<bool, String> {
        self.grant_once(Kind::Directory, dir, grant)
    }

    /// Grant a single file once, same contract as `grant_directory_once`.
    pub fn grant_file_once(
        &self,
        file: &Path,
        grant: impl FnOnce(&Path) -> tauri::Result<()>,
    ) -> Result<bool, String> {
        self.grant_once(Kind::File, file, grant)
    }
}

/// Process-wide ledger for the app's asset scope.
pub fn ledger() -> &'static ScopeLedger {
    static LEDGER: OnceLock<ScopeLedger> = OnceLock::new();
    LEDGER.get_or_init(ScopeLedger::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_directory_is_granted_once() {
        let ledger = ScopeLedger::default();
        let calls = Cell::new(0);
        let dir = Path::new(r"C:\ingest-test\out");
        for _ in 0..3 {
            ledger
                .grant_directory_once(dir, |_| {
                    calls.set(calls.get() + 1);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn first_grant_reports_true_then_false() {
        let ledger = ScopeLedger::default();
        let dir = Path::new(r"C:\ingest-test\out");
        assert_eq!(ledger.grant_directory_once(dir, |_| Ok(())), Ok(true));
        assert_eq!(ledger.grant_directory_once(dir, |_| Ok(())), Ok(false));
    }

    #[test]
    fn distinct_paths_and_kinds_are_tracked_separately() {
        let ledger = ScopeLedger::default();
        let a = Path::new(r"C:\ingest-test\a");
        let b = Path::new(r"C:\ingest-test\b");
        assert_eq!(ledger.grant_directory_once(a, |_| Ok(())), Ok(true));
        assert_eq!(ledger.grant_directory_once(b, |_| Ok(())), Ok(true));
        assert_eq!(ledger.grant_file_once(a, |_| Ok(())), Ok(true));
    }

    #[test]
    fn a_failed_grant_names_the_path_and_can_be_retried() {
        let ledger = ScopeLedger::default();
        let dir = Path::new(r"C:\ingest-test\denied");
        let error = ledger
            .grant_directory_once(dir, |_| {
                Err(tauri::Error::from(std::io::Error::other("boom")))
            })
            .unwrap_err();
        assert!(error.contains("ingest-test"), "{error}");
        assert!(error.contains("grant failed"), "{error}");
        // The failure was not recorded, so the next attempt runs and can succeed.
        assert_eq!(ledger.grant_directory_once(dir, |_| Ok(())), Ok(true));
    }
}
