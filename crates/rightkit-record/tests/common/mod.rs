#![allow(dead_code)]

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

    pub fn path(&self) -> &Path {
        &self.0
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

/// Restores write permission under `path`, so a test can tamper with a sealed bundle.
// Windows has no world-writable hazard: `set_readonly(false)` is the only way to clear the flag there.
#[allow(clippy::permissions_set_readonly_false)]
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
    let mut permissions = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o700);
    }
    #[cfg(not(unix))]
    {
        permissions.set_readonly(false);
    }
    let _ = fs::set_permissions(path, permissions);
}
