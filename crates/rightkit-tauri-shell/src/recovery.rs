//! Setup recovery: a crash-safe session snapshot.
//!
//! Mechanism: host `setup_recovery.rs`. The app periodically saves a JSON snapshot of its open
//! work; after a crash it loads it back. The write is atomic (`.new` written and synced, previous
//! file kept as `.old` until the swap succeeds), validated (`version`, size cap) and
//! *authority-checked*: every file path the snapshot names must already be granted by the
//! [`PathBroker`], so a snapshot can never smuggle in a path the person did not open. Loading
//! re-grants the recovered paths. `untitled:` entries have no file and are skipped.
//!
//! The snapshot file is `<state>/recovery/<name>-v<version>.json` unless the spec pins an exact
//! path with [`RecoverySpec::at_path`]. An app that moved its snapshot can migrate the old file once
//! with [`RecoveryStore::migrate_legacy`].
//!
//! Cache-directory repair moved to [`crate::startup_cache`]; it is re-exported here so existing
//! paths keep working.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::broker::PathBroker;
use crate::error::ShellError;

pub use crate::startup_cache::{ensure_cache_dir, CacheDirOutcome};

/// Lists the file paths a parsed snapshot names.
pub type PathExtractor = Arc<dyn Fn(&Value) -> Vec<String> + Send + Sync>;

/// What a recovery store accepts and how it finds file paths inside a snapshot.
#[derive(Clone)]
pub struct RecoverySpec {
    /// File stem, e.g. `setup-recovery`; the default file is `<state>/recovery/<name>-v<version>.json`.
    pub name: String,
    pub version: u64,
    pub max_bytes: usize,
    /// File paths named by a parsed snapshot (anything starting `untitled:` is ignored).
    pub paths: PathExtractor,
    /// Exact snapshot file, used instead of the default location when set.
    pub exact_path: Option<PathBuf>,
}

impl RecoverySpec {
    /// host's snapshot shape: `{"version":1,"documents":[{"document":{"path":..}}]}`.
    pub fn documents() -> Self {
        Self {
            name: "setup-recovery".into(),
            version: 1,
            max_bytes: 256 * 1024 * 1024,
            paths: Arc::new(|v| {
                v["documents"]
                    .as_array()
                    .map(|docs| {
                        docs.iter()
                            .filter_map(|d| d["document"]["path"].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            }),
            exact_path: None,
        }
    }

    /// Store the snapshot at exactly `path` instead of the default location.
    pub fn at_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.exact_path = Some(path.into());
        self
    }
}

/// Result of [`RecoveryStore::migrate_legacy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationOutcome {
    /// No legacy snapshot exists; nothing to do.
    NoLegacy,
    /// The current snapshot already exists, so the legacy file was left untouched.
    AlreadyCurrent,
    /// The legacy snapshot was validated, written to the current path and removed.
    Migrated,
}

pub struct RecoveryStore {
    spec: RecoverySpec,
    path: PathBuf,
}

impl RecoveryStore {
    pub fn new(spec: RecoverySpec, state_dir: &Path) -> Self {
        let path = match &spec.exact_path {
            Some(exact) => exact.clone(),
            None => state_dir
                .join("recovery")
                .join(format!("{}-v{}.json", spec.name, spec.version)),
        };
        Self { spec, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn validate(&self, snapshot: &str) -> Result<Value, ShellError> {
        if snapshot.len() > self.spec.max_bytes {
            return Err(ShellError::DocumentTooLarge(
                "setup recovery is too large".into(),
            ));
        }
        let parsed: Value = serde_json::from_str(snapshot)
            .map_err(|e| ShellError::Invalid(format!("invalid setup recovery: {e}")))?;
        if parsed["version"].as_u64() != Some(self.spec.version) {
            return Err(ShellError::Invalid(
                "unsupported setup recovery version".into(),
            ));
        }
        Ok(parsed)
    }

    fn file_paths(&self, parsed: &Value) -> Vec<String> {
        (self.spec.paths)(parsed)
            .into_iter()
            .filter(|p| !p.starts_with("untitled:"))
            .collect()
    }

    pub fn save(&self, snapshot: &str, broker: &PathBroker) -> Result<(), ShellError> {
        let parsed = self.validate(snapshot)?;
        for p in self.file_paths(&parsed) {
            broker.refuse_unopened_network(&p)?;
            let normalized = crate::broker::normalize_existing_file(&p)?;
            if !broker.is_granted_normalized(&normalized)? {
                return Err(ShellError::BrokerDenied(
                    "setup recovery path is not authorized".into(),
                ));
            }
        }
        write_atomic(&self.path, snapshot)
    }

    /// The saved snapshot, if any. Recovered file paths are re-granted (best effort: a file deleted
    /// since the crash simply is not granted).
    pub fn load(&self, broker: &PathBroker) -> Result<Option<String>, ShellError> {
        let raw = match fs::read_to_string(&self.path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let parsed = self.validate(&raw)?;
        for p in self.file_paths(&parsed) {
            if crate::broker::refuse_new_network_link(&p).is_ok() {
                let _ = broker.grant_file(&p);
            }
        }
        Ok(Some(raw))
    }

    /// One-time migration of a snapshot an earlier version wrote to `legacy`.
    ///
    /// The legacy file is validated (size and version) and copied atomically to the current path,
    /// then removed. Authority is not re-checked here: [`RecoveryStore::save`] and
    /// [`RecoveryStore::load`] still apply it. An invalid legacy file is an error and is left in
    /// place. If the current snapshot already exists, the legacy file is left alone.
    pub fn migrate_legacy(&self, legacy: &Path) -> Result<MigrationOutcome, ShellError> {
        let raw = match fs::read_to_string(legacy) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(MigrationOutcome::NoLegacy)
            }
            Err(e) => return Err(e.into()),
        };
        if self.path.exists() {
            return Ok(MigrationOutcome::AlreadyCurrent);
        }
        self.validate(&raw)?;
        write_atomic(&self.path, &raw)?;
        let _ = fs::remove_file(legacy);
        Ok(MigrationOutcome::Migrated)
    }

    pub fn clear(&self) -> Result<(), ShellError> {
        for candidate in [
            self.path.clone(),
            sidecar(&self.path, "new"),
            sidecar(&self.path, "old"),
        ] {
            match fs::remove_file(candidate) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// `<path>.<suffix>`, appended to the whole file name (so `x.json` gives `x.json.new`).
fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

fn write_atomic(path: &Path, content: &str) -> Result<(), ShellError> {
    let parent = path
        .parent()
        .ok_or_else(|| ShellError::Invalid("setup recovery path has no parent".into()))?;
    fs::create_dir_all(parent)?;
    let (new, old) = (sidecar(path, "new"), sidecar(path, "old"));
    let _ = fs::remove_file(&new);
    let _ = fs::remove_file(&old);
    let mut f = OpenOptions::new().create_new(true).write(true).open(&new)?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    drop(f);
    if path.exists() {
        fs::rename(path, &old)?;
    }
    if let Err(e) = fs::rename(&new, path) {
        if old.exists() {
            let _ = fs::rename(&old, path);
        }
        return Err(e.into());
    }
    let _ = fs::remove_file(old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::broker::PathBroker;
    use crate::ShellError;

    // ---------------------------------------------------------------------------------------------
    // Stream observer
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Setup recovery
    // ---------------------------------------------------------------------------------------------

    fn snapshot_for(path: &Path) -> String {
        serde_json::json!({
            "version": 1,
            "documents": [{"document": {"path": path.to_string_lossy()}}]
        })
        .to_string()
    }

    #[test]
    fn an_exact_snapshot_path_is_used_verbatim_and_round_trips_through_the_broker() {
        let dir = tempfile::tempdir().unwrap();
        let exact = dir.path().join("custom").join("session.snapshot.json");
        let store = RecoveryStore::new(
            RecoverySpec::documents().at_path(&exact),
            &dir.path().join("state"),
        );
        assert_eq!(store.path(), exact.as_path());

        let doc = dir.path().join("doc.txt");
        std::fs::write(&doc, "x").unwrap();
        let broker = PathBroker::default();
        let raw = snapshot_for(&doc);

        // Authority: an ungranted document is refused before anything is written.
        assert!(matches!(
            store.save(&raw, &broker),
            Err(ShellError::BrokerDenied(_))
        ));
        assert!(!exact.exists());

        broker.grant_file(&doc).unwrap();
        store.save(&raw, &broker).unwrap();
        assert!(exact.exists());
        // Atomic write leaves no sidecar files behind.
        let names: Vec<String> = std::fs::read_dir(exact.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["session.snapshot.json".to_string()]);

        let reader = PathBroker::default();
        assert_eq!(store.load(&reader).unwrap().as_deref(), Some(raw.as_str()));
        assert!(
            reader.require_file(doc.to_str().unwrap()).is_ok(),
            "load re-grants"
        );

        store.clear().unwrap();
        assert_eq!(store.load(&reader).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_recovered_file_behind_a_new_link_to_another_computer_is_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("doc.txt"), "x").unwrap();
        // By its text the link names a share; here it leads to the file, so following it would work.
        let share = format!("/{}", root.join("doc.txt").display());
        let link = root.join("link.txt");
        std::os::unix::fs::symlink(share, &link).unwrap();
        let store = RecoveryStore::new(RecoverySpec::documents(), &root);
        std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        std::fs::write(store.path(), snapshot_for(&link)).unwrap();

        let broker = PathBroker::default();
        assert!(store.load(&broker).unwrap().is_some());
        assert!(broker
            .require_file(root.join("doc.txt").to_str().unwrap())
            .is_err());
    }

    #[test]
    fn a_snapshot_naming_an_unopened_network_document_is_refused_by_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecoveryStore::new(RecoverySpec::documents(), dir.path());
        // The file does not exist, so asking the disk first would answer something else.
        for path in [r"\\server\share\a.md", "//server/share/a.md"] {
            assert!(matches!(
                store.save(&snapshot_for(Path::new(path)), &PathBroker::default()),
                Err(ShellError::BrokerDenied(_))
            ));
        }
        assert!(!store.path().exists());
    }

    #[test]
    fn legacy_snapshot_migrates_once_and_never_clobbers_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("old").join("setup-recovery-v1.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let raw = r#"{"version":1,"documents":[]}"#;
        std::fs::write(&legacy, raw).unwrap();

        let store = RecoveryStore::new(
            RecoverySpec::documents().at_path(dir.path().join("current.json")),
            dir.path(),
        );
        assert_eq!(
            store.migrate_legacy(&legacy).unwrap(),
            MigrationOutcome::Migrated
        );
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), raw);
        assert!(!legacy.exists(), "a migrated legacy file is removed");
        assert_eq!(
            store.migrate_legacy(&legacy).unwrap(),
            MigrationOutcome::NoLegacy
        );

        // A current snapshot wins: the legacy file is kept, nothing is overwritten.
        std::fs::write(
            &legacy,
            r#"{"version":1,"documents":[{"document":{"path":"untitled:1"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            store.migrate_legacy(&legacy).unwrap(),
            MigrationOutcome::AlreadyCurrent
        );
        assert!(legacy.exists());
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), raw);
    }

    #[test]
    fn an_invalid_legacy_snapshot_is_an_error_and_is_left_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("legacy.json");
        std::fs::write(&legacy, r#"{"version":2,"documents":[]}"#).unwrap();
        let store = RecoveryStore::new(
            RecoverySpec::documents().at_path(dir.path().join("current.json")),
            dir.path(),
        );
        assert!(matches!(
            store.migrate_legacy(&legacy),
            Err(ShellError::Invalid(_))
        ));
        assert!(legacy.exists());
        assert!(!store.path().exists());
    }

    // ---------------------------------------------------------------------------------------------
    // Modular install
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // The broker as a plain library type
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Traffic lights without the shell plugin
    // ---------------------------------------------------------------------------------------------
}
