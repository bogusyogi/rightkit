//! Canonical paths without the Windows `\\?\` verbatim prefix.
//!
//! `std::fs::canonicalize` returns `\\?\C:\dir` on Windows. That prefix leaks into webview asset
//! URLs, child-process arguments (`explorer`, `rundll32`, `ffmpeg`) and user-facing text.
//! [`canonicalize_plain`] resolves the path and drops the prefix when that is safe.
//!
//! The rule is deliberately narrow: only `\\?\<drive>:` (a verbatim drive path) is stripped.
//! `\\?\UNC\server\share`, device paths (`\\.\` and `\\?\Volume{...}`) and any path that is not
//! valid UTF-8 are returned unchanged, because stripping them changes what they name.

use std::path::{Path, PathBuf};

/// [`std::fs::canonicalize`], then [`plain_path`]. On non-Windows targets it is exactly
/// `std::fs::canonicalize`. Errors are the canonicalize errors unchanged.
pub fn canonicalize_plain(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(plain_path)
}

/// `path` as a NUL-terminated string for a direct Win32 call. Those calls refuse a path of 260
/// characters or more unless it has the `\\?\` prefix, which `std::fs` adds by itself; so does this,
/// for a long path only.
#[cfg(all(windows, feature = "fs"))]
pub(crate) fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    /// Below 260: a folder may be no longer than this, to leave room for a short name in it.
    const LONG: usize = 248;
    let units = |path: &Path| path.as_os_str().encode_wide().collect::<Vec<u16>>();
    let full = std::path::absolute(path).ok().map(|full| {
        let text = units(&full);
        (full, text)
    });
    let mut wide = match full {
        Some((full, text)) if text.len() >= LONG => {
            let (prefix, rest) = match full.components().next() {
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => {
                    (r"\\?\", text.as_slice())
                }
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..)) => {
                    (r"\\?\UNC\", &text[2..])
                }
                _ => ("", text.as_slice()),
            };
            prefix.encode_utf16().chain(rest.iter().copied()).collect()
        }
        _ => units(path),
    };
    wide.push(0);
    wide
}

/// Drop a leading `\\?\` from a verbatim drive path (`\\?\C:\x` becomes `C:\x`). Anything else,
/// including `\\?\UNC\...`, device paths and non-UTF-8 paths, is returned unchanged. A pure string
/// transform: it does not touch the filesystem and behaves the same on every platform, so a path
/// that does not start with the prefix is never altered.
pub fn plain_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(strip_verbatim_drive) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

fn strip_verbatim_drive(s: &str) -> Option<&str> {
    let rest = s.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    // `\\?\C:` must be followed by a separator or end, so `\\?\C:foo` style oddities stay as is.
    let bounded = b.len() == 2 || b[2] == b'\\';
    (drive && bounded).then_some(rest)
}
