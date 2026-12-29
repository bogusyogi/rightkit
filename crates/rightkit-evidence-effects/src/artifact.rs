use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::error::EffectError;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const TEMP_ATTEMPTS: u32 = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactRecord {
    pub path: String,
    pub digest: String,
    pub bytes: usize,
    pub immutable: bool,
}

pub trait ArtifactSink: Send + Sync {
    fn reserve(&self, paths: &[&str]) -> Result<(), EffectError> {
        for path in paths {
            validate_path(path)?;
        }
        Ok(())
    }
    fn write(&self, path: &str, bytes: &[u8]) -> Result<ArtifactRecord, EffectError>;
}

#[derive(Clone, Debug)]
pub struct ArtifactWriter {
    root: PathBuf,
}

impl ArtifactWriter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn write_immutable(&self, path: &str, bytes: &[u8]) -> Result<ArtifactRecord, EffectError> {
        self.write_immutable_with(path, bytes, |file, data| {
            file.write_all(data)?;
            file.sync_all()
        })
    }

    fn write_immutable_with(
        &self,
        path: &str,
        bytes: &[u8],
        write_temp: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>,
    ) -> Result<ArtifactRecord, EffectError> {
        validate_path(path)?;
        let target = self.root.join(path);
        let file_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| EffectError::ArtifactFailed("artifact path has no file name".into()))?;
        let parent = target
            .parent()
            .ok_or_else(|| EffectError::ArtifactFailed("artifact path has no parent".into()))?;
        fs::create_dir_all(parent).map_err(io_message)?;
        let (temp, mut file) = create_sibling_temp(parent, file_name).map_err(io_message)?;
        let write_result = write_temp(&mut file, bytes);
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(io_message(error));
        }
        if let Err(error) = publish_no_replace(&temp, &target) {
            let _ = fs::remove_file(&temp);
            return Err(io_message(error));
        }
        let digest = format!("sha256:{}", hex_encode(&Sha256::digest(bytes)));
        Ok(ArtifactRecord {
            path: path.into(),
            digest,
            bytes: bytes.len(),
            immutable: true,
        })
    }
}

impl ArtifactSink for ArtifactWriter {
    fn write(&self, path: &str, bytes: &[u8]) -> Result<ArtifactRecord, EffectError> {
        self.write_immutable(path, bytes)
    }
}

fn create_sibling_temp(parent: &Path, file_name: &str) -> io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    let mut last_exists = None;
    for _ in 0..TEMP_ATTEMPTS {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".{file_name}.tmp-{pid}-{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_exists = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_exists.unwrap_or_else(|| io::Error::other("temp file name collisions")))
}

#[cfg(windows)]
fn publish_no_replace(temp: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    // The raw call has no long-path handling; the canonical parent carries the `\\?\` prefix.
    let parent = fs::canonicalize(temp.parent().unwrap_or(temp))?;
    let temp = parent.join(temp.file_name().unwrap_or_default());
    let target = parent.join(target.file_name().unwrap_or_default());
    let mut wide_from: Vec<u16> = temp.as_os_str().encode_wide().collect();
    wide_from.push(0);
    let mut wide_to: Vec<u16> = target.as_os_str().encode_wide().collect();
    wide_to.push(0);
    // SAFETY: both slices are NUL-terminated UTF-16 buffers that outlive the call.
    let ok = unsafe { MoveFileExW(wide_from.as_ptr(), wide_to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_no_replace(temp: &Path, target: &Path) -> io::Result<()> {
    match fs::hard_link(temp, target) {
        Ok(()) => {
            let _ = fs::remove_file(temp);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        Err(_) => reserve_and_rename(temp, target),
    }
}

/// For a volume without hard links (exFAT, some network shares): the exclusive create claims the
/// name, so the rename replaces only the empty file made here.
#[cfg(not(windows))]
fn reserve_and_rename(temp: &Path, target: &Path) -> io::Result<()> {
    drop(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?,
    );
    fs::rename(temp, target).inspect_err(|_| {
        let _ = fs::remove_file(target);
    })
}

fn validate_path(path: &str) -> Result<(), EffectError> {
    // Components, not text: on Windows `\` separates and `C:` is a prefix.
    let escapes = Path::new(path).components().any(|part| {
        matches!(
            part,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    if path.is_empty() || escapes {
        return Err(EffectError::ArtifactFailed(
            "artifact path escapes sink".into(),
        ));
    }
    Ok(())
}

fn io_message(error: io::Error) -> EffectError {
    EffectError::ArtifactFailed(error.to_string())
}
fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rightkit-evidence-effects-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn nested_relative_paths_are_accepted() {
        assert!(validate_path("request-1/stdout").is_ok());
    }

    #[test]
    fn parent_and_absolute_paths_are_refused() {
        assert!(validate_path("../x").is_err());
        assert!(validate_path("a/../../x").is_err());
        assert!(validate_path("/etc/x").is_err());
        assert!(validate_path("").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_forms_are_refused() {
        assert!(validate_path("..\\x").is_err());
        assert!(validate_path("C:x").is_err());
        assert!(validate_path("\\\\server\\share\\x").is_err());
    }

    #[test]
    fn partial_write_failure_cleans_up_temp_and_retry_succeeds() {
        let dir = TestDir::new("partial-retry");
        let writer = ArtifactWriter::new(&dir.0);
        let payload = b"complete-artifact-payload";

        let err = writer
            .write_immutable_with("req-1/stdout", payload, |file, data| {
                file.write_all(&data[..8])?;
                Err(io::Error::other("simulated disk failure"))
            })
            .expect_err("partial write must fail");
        assert!(matches!(err, EffectError::ArtifactFailed(_)));
        assert!(!dir.0.join("req-1/stdout").exists());
        assert_eq!(fs::read_dir(dir.0.join("req-1")).unwrap().count(), 0);

        let record = writer
            .write_immutable("req-1/stdout", payload)
            .expect("retry after transient failure must succeed");
        assert_eq!(record.path, "req-1/stdout");
        assert_eq!(record.bytes, payload.len());
        assert!(record.immutable);
        assert_eq!(fs::read(dir.0.join("req-1/stdout")).unwrap(), payload);
        assert_eq!(fs::read_dir(dir.0.join("req-1")).unwrap().count(), 1);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_volume_without_hard_links_still_publishes_and_never_replaces() {
        let dir = TestDir::new("no-links");
        let (temp, target) = (dir.0.join("t"), dir.0.join("out"));
        fs::write(&temp, b"first").unwrap();
        reserve_and_rename(&temp, &target).unwrap();
        fs::write(&temp, b"second").unwrap();
        let err = reserve_and_rename(&temp, &target).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"first");
    }

    #[test]
    fn existing_different_record_is_not_overwritten_and_leaves_no_temp() {
        let dir = TestDir::new("no-replace");
        let writer = ArtifactWriter::new(&dir.0);
        let original = b"original-evidence-record";
        let replacement = b"different-evidence-record";

        writer
            .write_immutable("req-2/stdout", original)
            .expect("initial publish");
        let err = writer
            .write_immutable("req-2/stdout", replacement)
            .expect_err("existing immutable artifact must not be overwritten");
        assert!(matches!(err, EffectError::ArtifactFailed(_)));
        assert_eq!(fs::read(dir.0.join("req-2/stdout")).unwrap(), original);
        assert_eq!(fs::read_dir(dir.0.join("req-2")).unwrap().count(), 1);
    }
}
