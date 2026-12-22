//! Save bytes that came from elsewhere (an attachment, an export) into a folder the user picked.

use crate::malware_scan::{scan_file_with_timeout, ScanVerdict};
use crate::transient::retry_transient;
use crate::{
    numbered_candidates, sanitize_file_name_with, AtomicOptions, AtomicWriteOptions, AtomicWriter,
    FileKey, FsError, NameOptions, ReplaceMode,
};
use std::path::{Path, PathBuf};

/// Why [`publish_download`] saved nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PublishDownloadError {
    /// The OS malware scanner reported a threat.
    #[error("blocked by the malware scanner")]
    Blocked,
    /// The name and every numbered variant of it are taken. Holds the sanitised name.
    #[error("no free file name for {0}")]
    NoFreeName(String),
    #[error(transparent)]
    Fs(#[from] FsError),
}

/// Write `bytes` into the existing folder `dir` under `name`, and return the path used.
///
/// `name` is untrusted: it is cleaned with [`sanitize_file_name_with`] and `options`. A taken name
/// is never overwritten, even one that appears while writing; the next of
/// [`numbered_candidates`] is used. The file appears whole or not at all.
///
/// Before it appears, the OS scanner reads the flushed temp file and is waited for without a time
/// limit. Only [`ScanVerdict::Threat`] blocks: where there is no scanner (every platform but
/// Windows) the file is saved unscanned. The call blocks the thread while writing and scanning.
///
/// On `Err` nothing is published, and the temp file is removed, retrying while another program (a
/// scanner) holds it. One still held after [`crate::transient::TRANSIENT_RETRY`] stays in `dir`
/// under its `.rktmp-` name. A step that fails after the file is in place (the directory
/// sync, removing a second temp name) is not an error: the path is returned.
pub fn publish_download(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    options: &NameOptions,
) -> Result<PathBuf, PublishDownloadError> {
    let safe = sanitize_file_name_with(name, options);
    let mut write: AtomicWriteOptions = AtomicOptions::default().into();
    write.replace = ReplaceMode::NoReplace;
    for candidate in numbered_candidates(&safe, crate::names::MAX_UNIQUE_TRIES) {
        let path = dir.join(&candidate);
        if path.symlink_metadata().is_ok() {
            continue; // taken: only a shortcut, the publish below is what decides
        }
        let mut writer = AtomicWriter::create_with(&path, write)?;
        let temp = writer.temp_path().to_path_buf();
        let key = FileKey::of_path(&temp).ok();
        if let Err(e) = writer.write_all(bytes) {
            drop(writer);
            remove_leftover(&temp, key);
            return Err(e.into());
        }
        let mut blocked = false;
        let committed = writer.commit_checked(|temp| {
            if scan_file_with_timeout(temp, None) == ScanVerdict::Threat {
                blocked = true;
                return Err(std::io::Error::other("threat found"));
            }
            Ok(())
        });
        let error = match committed {
            Ok(()) => return Ok(path),
            Err(e) if e.target_replaced() => return Ok(path),
            Err(e) => e,
        };
        // The writer tried once to remove the temp file; a scanner may have refused that.
        remove_leftover(&temp, key);
        match error {
            FsError::AlreadyExists(_) => continue,
            _ if blocked => return Err(PublishDownloadError::Blocked),
            e => return Err(e.into()),
        }
    }
    Err(PublishDownloadError::NoFreeName(safe))
}

/// Remove the unpublished temp file if it is still the one identified by `key`, riding out a
/// passing hold.
fn remove_leftover(temp: &Path, key: Option<FileKey>) {
    let Some(key) = key else { return };
    let _ = retry_transient(|| match FileKey::of_path(temp) {
        Ok(found) if found == key => std::fs::remove_file(temp),
        Err(FsError::Io { source, .. }) => Err(source),
        _ => Ok(()),
    });
}
