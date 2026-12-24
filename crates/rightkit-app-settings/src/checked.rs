//! A settings file that is checked before use: it and its folder must be private to the owner and
//! must not be links; a file that cannot be read, or is from another schema version, is never
//! overwritten; and a save that fails leaves the old file. The file name, the schema and the
//! document's table are the host's.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::{
    has_duplicate_keys, Error, FileFormat, FileStoreError, OnCorrupt, OnRefused, ParseError,
    Refusal, Schema, Store, StoreOptions, WriteSecurity,
};

/// Where the settings file is.
#[derive(Clone, Debug)]
pub struct SettingsPaths {
    pub dir: PathBuf,
    pub file: PathBuf,
}

/// What a load found. `writable` is false for a file that must be left as it is.
#[derive(Debug)]
pub struct LoadOutcome<T> {
    pub settings: T,
    pub writable: bool,
    pub problem: Option<String>,
    pub file_found: bool,
}

/// What became of a change that had to be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Persisted {
    Saved,
    Unchanged,
    NotWritable,
    Failed(String),
}

/// Saves only a change, and never over a file the load refused.
pub fn persist_change(
    changed: bool,
    writable: bool,
    save: impl FnOnce() -> Result<(), FileStoreError>,
) -> Persisted {
    if !changed {
        return Persisted::Unchanged;
    }
    if !writable {
        return Persisted::NotWritable;
    }
    match save() {
        Ok(()) => Persisted::Saved,
        Err(error) => Persisted::Failed(error.describe()),
    }
}

/// The description of one host's checked settings file: flat JSON with a byte order mark, sorted
/// keys and a final newline.
pub struct CheckedFile<T> {
    /// The store's schema namespace.
    pub namespace: &'static str,
    pub schema_version: u32,
    /// The member of the document that holds `schema_version`.
    pub version_key: &'static str,
    pub max_bytes: usize,
    pub decode: fn(&Value) -> Result<T, ParseError>,
    pub encode: fn(&T) -> Result<Value, ParseError>,
    /// The settings when there is no file yet.
    pub fresh: fn() -> T,
    /// The settings when the file is refused.
    pub fallback: fn() -> T,
    /// Whether an object that is broader than owner-only was accepted by the host's earlier
    /// permission policy. Such a file is read and then rewritten owner-only.
    pub previously_accepted: fn(&Path) -> bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Trust {
    OwnerOnly,
    PreviouslyAccepted,
}

fn trust_reason(error: &rightkit_fs::FsError) -> String {
    match error {
        rightkit_fs::FsError::NotOwned(_) => "foreign_owner".to_string(),
        rightkit_fs::FsError::TooPermissive(_) => "too_permissive".to_string(),
        rightkit_fs::FsError::Symlink(_) => "reparse_point".to_string(),
        other => format!("check:{other}"),
    }
}

fn untrusted_detail(problem: String) -> FileStoreError {
    FileStoreError::Untrusted(problem.replacen("_untrusted:", ":", 1))
}

#[cfg(windows)]
fn is_link(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    crate::fields::is_reparse_attributes(meta.file_attributes())
}

#[cfg(not(windows))]
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

impl<T> CheckedFile<T> {
    fn options(&self) -> StoreOptions {
        StoreOptions::new(Schema::new(self.namespace, self.schema_version))
            .format(FileFormat::Flat)
            .flat_version_key(self.version_key)
            .defaults_provider(|| json!({}))
            .on_corrupt(OnCorrupt::Refuse)
            .on_refused(OnRefused::ReadOnlyDefaults)
            .sidecars(false)
            .max_bytes(self.max_bytes as u64)
            .utf8_bom(true)
            .pretty_sorted_newline(true)
            .write_security(WriteSecurity::OwnerPrivate)
    }

    fn classify_trust(&self, path: &Path, what: &str) -> Result<Trust, String> {
        match rightkit_fs::private::verify_owner_only(path) {
            Ok(()) => Ok(Trust::OwnerOnly),
            Err(error @ rightkit_fs::FsError::TooPermissive(_)) => {
                if (self.previously_accepted)(path) {
                    Ok(Trust::PreviouslyAccepted)
                } else {
                    Err(format!("{what}_untrusted:{}", trust_reason(&error)))
                }
            }
            Err(error) => Err(format!("{what}_untrusted:{}", trust_reason(&error))),
        }
    }

    fn read_bounded(&self, path: &Path) -> Result<Vec<u8>, String> {
        let file = fs::File::open(path).map_err(|e| format!("read:{e}"))?;
        let mut bytes = Vec::new();
        file.take(self.max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("read:{e}"))?;
        Ok(bytes)
    }

    fn read_previously_accepted(&self, path: &Path) -> Result<T, String> {
        let bytes = self.read_bounded(path)?;
        if bytes.len() > self.max_bytes {
            return Err(ParseError::Oversized.as_str().into());
        }
        if has_duplicate_keys(&bytes) {
            return Err(ParseError::Malformed.as_str().into());
        }
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let document: Value = serde_json::from_slice(bytes)
            .map_err(|_| String::from(ParseError::Malformed.as_str()))?;
        (self.decode)(&document).map_err(|error| error.as_str().into())
    }

    /// Reads and decodes the file at `path` without the permission checks; writes nothing. The
    /// error is the problem word `load` reports.
    pub fn read(&self, path: &Path) -> Result<T, String> {
        let bytes = self.read_bounded(path)?;
        if bytes.len() <= self.max_bytes && has_duplicate_keys(&bytes) {
            return Err(ParseError::Malformed.as_str().into());
        }
        let store =
            Store::<Value>::open_read_only(path, self.options()).map_err(|error| match error {
                Error::Io(error) => format!("read:{error}"),
                Error::NewerSchema { .. } => ParseError::UnknownVersion.as_str().into(),
                _ => ParseError::Malformed.as_str().to_string(),
            })?;
        match store.refusal() {
            None => {}
            Some(Refusal::NewerSchema { .. }) => {
                return Err(ParseError::UnknownVersion.as_str().into());
            }
            Some(Refusal::Oversized { .. }) => return Err(ParseError::Oversized.as_str().into()),
            Some(_) => return Err(ParseError::Malformed.as_str().into()),
        }
        (self.decode)(&store.get()).map_err(|error| error.as_str().into())
    }

    fn first_run(&self) -> LoadOutcome<T> {
        LoadOutcome {
            settings: (self.fresh)(),
            writable: true,
            problem: None,
            file_found: false,
        }
    }

    fn refused(&self, problem: String, file_found: bool) -> LoadOutcome<T> {
        LoadOutcome {
            settings: (self.fallback)(),
            writable: false,
            problem: Some(problem),
            file_found,
        }
    }

    pub fn load(&self, paths: &SettingsPaths) -> LoadOutcome<T> {
        match fs::symlink_metadata(&paths.dir) {
            Ok(meta) => {
                if is_link(&meta) || !meta.is_dir() {
                    return self.refused("directory_reparse_or_not_dir".into(), false);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.first_run(),
            Err(e) => return self.refused(format!("directory_stat:{e}"), false),
        }
        if let Err(problem) = self.classify_trust(&paths.dir, "directory") {
            return self.refused(problem, false);
        }
        let meta = match fs::symlink_metadata(&paths.file) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.first_run(),
            Err(e) => return self.refused(format!("file_stat:{e}"), false),
        };
        if is_link(&meta) || !meta.is_file() {
            return self.refused("file_reparse_or_not_regular".into(), true);
        }
        match self.classify_trust(&paths.file, "file") {
            Ok(Trust::OwnerOnly) => {}
            Ok(Trust::PreviouslyAccepted) => {
                let settings = match self.read_previously_accepted(&paths.file) {
                    Ok(settings) => settings,
                    Err(problem) => return self.refused(problem, true),
                };
                let republished = (self.encode)(&settings)
                    .map_err(|e| format!("republish:{}", e.as_str()))
                    .and_then(|document| {
                        self.publish(paths, document)
                            .map_err(|e| format!("republish:{}", e.describe()))
                    });
                if let Err(problem) = republished {
                    return self.refused(problem, true);
                }
                if let Err(problem) = self.classify_trust(&paths.file, "file") {
                    return self.refused(problem, true);
                }
            }
            Err(problem) => return self.refused(problem, true),
        }
        match self.read(&paths.file) {
            Ok(settings) => LoadOutcome {
                settings,
                writable: true,
                problem: None,
                file_found: true,
            },
            Err(problem) => self.refused(problem, true),
        }
    }

    pub fn save(&self, paths: &SettingsPaths, settings: &T) -> Result<(), FileStoreError> {
        let document = (self.encode)(settings).map_err(FileStoreError::Encode)?;
        match fs::symlink_metadata(&paths.dir) {
            Ok(meta) => {
                if is_link(&meta) {
                    return Err(FileStoreError::ReparsePoint("directory"));
                }
                if !meta.is_dir() {
                    return Err(FileStoreError::NotRegular("directory"));
                }
                self.classify_trust(&paths.dir, "directory")
                    .map_err(untrusted_detail)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match rightkit_fs::private::ensure_private_dir(&paths.dir) {
                    Ok(()) => {}
                    Err(create_err) => {
                        let meta = match fs::symlink_metadata(&paths.dir) {
                            Ok(meta) => meta,
                            Err(_) => {
                                return Err(FileStoreError::Io(
                                    "create_dir",
                                    std::io::Error::other(create_err),
                                ));
                            }
                        };
                        if is_link(&meta) {
                            return Err(FileStoreError::ReparsePoint("directory"));
                        }
                        if !meta.is_dir() {
                            return Err(FileStoreError::NotRegular("directory"));
                        }
                        self.classify_trust(&paths.dir, "directory")
                            .map_err(untrusted_detail)?;
                    }
                }
            }
            Err(e) => return Err(FileStoreError::Io("stat_dir", e)),
        }
        match fs::symlink_metadata(&paths.file) {
            Ok(meta) => {
                if is_link(&meta) {
                    return Err(FileStoreError::ReparsePoint("file"));
                }
                if !meta.is_file() {
                    return Err(FileStoreError::NotRegular("file"));
                }
                self.classify_trust(&paths.file, "file")
                    .map_err(untrusted_detail)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(FileStoreError::Io("stat_file", e)),
        }
        self.publish(paths, document)
    }

    fn publish(&self, paths: &SettingsPaths, document: Value) -> Result<(), FileStoreError> {
        let store = Store::<Value>::open_path(&paths.file, self.options())
            .map_err(|e| FileStoreError::Io("open", std::io::Error::other(e)))?;
        store
            .update(|current| {
                *current = document;
                Ok(())
            })
            .map_err(|e| FileStoreError::Io("write", std::io::Error::other(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_to_a_writable_file_is_saved() {
        let never = || -> Result<(), FileStoreError> { Err(FileStoreError::NoBaseDirectory) };
        assert_eq!(persist_change(false, false, never), Persisted::Unchanged);
        assert_eq!(persist_change(true, false, never), Persisted::NotWritable);
        assert_eq!(
            persist_change(true, true, never),
            Persisted::Failed("no_base_directory".into())
        );
        assert_eq!(persist_change(true, true, || Ok(())), Persisted::Saved);
    }
}
