use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A bundle directory under cargo's per-target temp area. Read-only bundles
/// are made writable again before the directory is removed.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("rk-record-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    pub fn bundle(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        make_writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The permissions of a file that was never read-only: on Windows, setting them on a frozen file or
/// folder clears its read-only flag.
#[cfg(not(unix))]
fn never_read_only() -> std::io::Result<std::fs::Permissions> {
    static READ: std::sync::OnceLock<std::fs::Permissions> = std::sync::OnceLock::new();
    if let Some(read) = READ.get() {
        return Ok(read.clone());
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "never-read-only-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let read = std::fs::File::create(&path)?.metadata()?.permissions();
    std::fs::remove_file(&path)?;
    Ok(READ.get_or_init(|| read).clone())
}

/// Restores write permission under `path`, so a test can tamper with a sealed bundle.
pub fn make_writable(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable(&entry.path());
            }
        }
    }
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(meta.permissions().mode() | 0o700)
    };
    #[cfg(not(unix))]
    let Ok(permissions) = never_read_only() else {
        return;
    };
    let _ = fs::set_permissions(path, permissions);
}
