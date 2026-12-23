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

/// A download that is in its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedDownload {
    /// The path used.
    pub path: PathBuf,
    /// What the scanner said: [`ScanVerdict::Clean`] when it reported nothing, or
    /// [`ScanVerdict::Unavailable`] for a file that was saved but not scanned. Tell the user about
    /// the second one, and do not call the first one safe.
    pub scan: ScanVerdict,
}

/// [`publish_download_scanned`] for a caller that does not need to know whether the file was
/// scanned: only the path is returned.
pub fn publish_download(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    options: &NameOptions,
) -> Result<PathBuf, PublishDownloadError> {
    publish_download_scanned(dir, name, bytes, options).map(|saved| saved.path)
}

/// Write `bytes` into the existing folder `dir` under `name`, and return the path used and the
/// scanner's verdict.
///
/// `name` is untrusted: it is cleaned with [`sanitize_file_name_with`] and `options`. A taken name
/// is never overwritten, even one that appears while writing; the next of
/// [`numbered_candidates`] is used. The file appears whole or not at all.
///
/// Before it appears, the OS scanner reads the flushed temp file and is waited for without a time
/// limit. Only [`ScanVerdict::Threat`] blocks: where there is no scanner (every platform but
/// Windows) or it gave no answer, the file is saved and [`SavedDownload::scan`] says so. The call blocks the thread while writing and scanning.
///
/// On `Err` nothing is published, and the temp file is removed, retrying while another program (a
/// scanner) holds it. One still held after [`crate::transient::TRANSIENT_RETRY`] stays in `dir`
/// under its `.rktmp-` name. A step that fails after the file is in place (the directory
/// sync, removing a second temp name) is not an error: the path is returned.
pub fn publish_download_scanned(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    options: &NameOptions,
) -> Result<SavedDownload, PublishDownloadError> {
    publish_with(dir, name, bytes, options, |temp| {
        scan_file_with_timeout(temp, None)
    })
}

fn publish_with(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    options: &NameOptions,
    scan: impl Fn(&Path) -> ScanVerdict,
) -> Result<SavedDownload, PublishDownloadError> {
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
        let mut verdict = ScanVerdict::Unavailable;
        let committed = writer.commit_checked(|temp| {
            verdict = scan(temp);
            if verdict == ScanVerdict::Threat {
                return Err(std::io::Error::other("threat found"));
            }
            Ok(())
        });
        let error = match committed {
            Err(e) if !e.target_replaced() => e,
            _ => {
                return Ok(SavedDownload {
                    path,
                    scan: verdict,
                })
            }
        };
        // The writer tried once to remove the temp file; a scanner may have refused that.
        remove_leftover(&temp, key);
        match error {
            FsError::AlreadyExists(_) => continue,
            _ if verdict == ScanVerdict::Threat => return Err(PublishDownloadError::Blocked),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every verdict, on every platform: the scanner's answer is given, the files are real.
    #[test]
    fn a_threat_is_refused_and_a_file_that_was_not_scanned_says_so() {
        let d = std::env::temp_dir().join(format!("rk-download-verdict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let save = |name: &str, verdict: ScanVerdict| {
            publish_with(&d, name, b"body", &NameOptions::default(), |temp| {
                assert_eq!(std::fs::read(temp).unwrap(), b"body");
                verdict
            })
        };
        assert!(matches!(
            save("a.txt", ScanVerdict::Threat),
            Err(PublishDownloadError::Blocked)
        ));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        for (name, verdict) in [
            ("b.txt", ScanVerdict::Clean),
            ("c.txt", ScanVerdict::Unavailable),
        ] {
            let saved = save(name, verdict).unwrap();
            assert_eq!((saved.path, saved.scan), (d.join(name), verdict));
            assert_eq!(std::fs::read(d.join(name)).unwrap(), b"body");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
