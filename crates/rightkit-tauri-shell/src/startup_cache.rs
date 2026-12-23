//! Startup cache repair: keep the app's cache directory usable before a plugin needs it.
//!
//! Mechanism: host `startup_cache.rs`. A dangling symlink or a stray file where a cache directory
//! belongs makes `create_dir_all` fail with `AlreadyExists`, which aborts plugins that expect the
//! directory (`tauri-plugin-http` cookie cache). Cache content is disposable, so the bad entry is
//! replaced with a real directory.
//!
//! [`ensure_http_cache_dir`] resolves the platform user cache root (`~/Library/Caches`,
//! `%LOCALAPPDATA%`, or `$XDG_CACHE_HOME` / `~/.cache`) and repairs `<root>/<identifier>`. It needs
//! no Tauri handle, so it can run before the Tauri builder starts.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What a cache-directory repair did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheDirOutcome {
    /// The directory was already usable.
    Existing,
    /// Nothing was there; the directory was created.
    Created,
    /// A dangling symlink or a file was replaced with a directory.
    Repaired,
}

/// Make `path` a usable directory, replacing a dangling symlink or a regular file.
pub fn ensure_cache_dir(path: &Path) -> io::Result<CacheDirOutcome> {
    let mut repaired = false;
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Ok(CacheDirOutcome::Existing),
        Ok(m) if m.file_type().is_symlink() => {
            if fs::metadata(path).is_ok_and(|t| t.is_dir()) {
                return Ok(CacheDirOutcome::Existing);
            }
            fs::remove_file(path)?;
            repaired = true;
        }
        Ok(_) => {
            fs::remove_file(path)?;
            repaired = true;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::create_dir_all(path)?;
    Ok(if repaired {
        CacheDirOutcome::Repaired
    } else {
        CacheDirOutcome::Created
    })
}

/// The platform user cache root that Tauri and `dirs` agree on.
pub fn user_cache_root() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Caches"))
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|h| !h.is_empty())
                    .map(|h| PathBuf::from(h).join(".cache"))
            })
    }
}

/// Repair `<user cache root>/<identifier>` so a plugin can create its cookie or HTTP cache there.
/// `identifier` is one path component (usually the bundle identifier): empty values, separators,
/// `.` and `..` are refused. The root is [`user_cache_root`]; an app whose Tauri resolves the cache
/// directory differently (for example through `dirs::cache_dir()` or the Tauri path resolver) uses
/// [`ensure_http_cache_dir_with`].
pub fn ensure_http_cache_dir(identifier: &str) -> io::Result<CacheDirOutcome> {
    ensure_http_cache_dir_with(identifier, user_cache_root)
}

/// [`ensure_http_cache_dir`] with a caller-supplied cache root, so the repaired directory is exactly
/// the one the app's Tauri resolves:
///
/// ```no_run
/// use rightkit_tauri_shell::startup_cache::{ensure_http_cache_dir_with, user_cache_root};
/// # let identifier = "com.example.myapp";
/// ensure_http_cache_dir_with(identifier, user_cache_root)?;
/// // or, once an AppHandle exists: || app.path().cache_dir().ok()
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// `root` returns `None` when it cannot resolve a cache directory (reported as `NotFound`). The
/// identifier rules are the same, and are checked before `root` is called.
pub fn ensure_http_cache_dir_with<F>(identifier: &str, root: F) -> io::Result<CacheDirOutcome>
where
    F: FnOnce() -> Option<PathBuf>,
{
    let valid = !identifier.is_empty()
        && identifier != "."
        && identifier != ".."
        && !identifier.contains(['/', '\\', '\0']);
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cache identifier must be one path component",
        ));
    }
    let root = root().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "user cache directory unavailable")
    })?;
    ensure_cache_dir(&root.join(identifier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dirs_are_created_kept_or_repaired() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("cache");
        assert_eq!(ensure_cache_dir(&dir).unwrap(), CacheDirOutcome::Created);
        assert_eq!(ensure_cache_dir(&dir).unwrap(), CacheDirOutcome::Existing);
        let file = root.path().join("was-a-file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(ensure_cache_dir(&file).unwrap(), CacheDirOutcome::Repaired);
        assert!(file.is_dir());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    // ---------------------------------------------------------------------------------------------
    // Stream caps
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Stream observer
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Clipboard
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Setup recovery
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Cache-directory repair
    // ---------------------------------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_is_replaced_by_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("cache");
        std::os::unix::fs::symlink(dir.path().join("gone"), &link).unwrap();
        assert_eq!(ensure_cache_dir(&link).unwrap(), CacheDirOutcome::Repaired);
        assert!(link.is_dir());
        assert!(!std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn http_cache_identifier_must_be_one_path_component() {
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            let err = ensure_http_cache_dir(bad).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn http_cache_dir_with_uses_the_caller_root_and_validates_the_identifier() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let outcome = ensure_http_cache_dir_with("com.example.app", || Some(root.clone())).unwrap();
        assert_eq!(outcome, CacheDirOutcome::Created);
        assert!(root.join("com.example.app").is_dir());
        assert_eq!(
            ensure_http_cache_dir_with("com.example.app", || Some(root.clone())).unwrap(),
            CacheDirOutcome::Existing
        );
        // A file where the directory belongs is repaired under the supplied root.
        std::fs::remove_dir(root.join("com.example.app")).unwrap();
        std::fs::write(root.join("com.example.app"), b"stray").unwrap();
        assert_eq!(
            ensure_http_cache_dir_with("com.example.app", || Some(root.clone())).unwrap(),
            CacheDirOutcome::Repaired
        );
        let none = ensure_http_cache_dir_with("x", || None).unwrap_err();
        assert_eq!(none.kind(), std::io::ErrorKind::NotFound);
        let bad = ensure_http_cache_dir_with("../x", || -> Option<std::path::PathBuf> {
            panic!("root must not be resolved for an invalid identifier")
        })
        .unwrap_err();
        assert_eq!(bad.kind(), std::io::ErrorKind::InvalidInput);
    }

    // ---------------------------------------------------------------------------------------------
    // Modular install
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Idle failure callback
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // The broker as a plain library type
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Watchdog
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Traffic lights without the shell plugin
    // ---------------------------------------------------------------------------------------------
}
