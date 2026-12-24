//! Locating an mpv executable.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "mpv.exe"
    } else {
        "mpv"
    }
}

/// Finds mpv. Order: `extra` (the host's own staged or configured paths, first match wins), then on Windows
/// `mpv.exe` next to the running executable (where the bundle puts the staged build), then `PATH`, then the usual
/// install locations: macOS `/opt/homebrew/bin/mpv`, `/usr/local/bin/mpv`, `/Applications/mpv.app/Contents/MacOS/mpv`;
/// Windows `%ProgramFiles%\mpv\mpv.exe`. Only absolute paths to existing files are returned.
///
/// The caller reads the environment and passes in `path` (the `PATH` value) and `program_files` (the `ProgramFiles`
/// value); `None` skips that location.
pub fn find_mpv(
    extra: &[PathBuf],
    path: Option<&OsStr>,
    program_files: Option<&OsStr>,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = extra.to_vec();
    if cfg!(windows) {
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            candidates.push(dir.join(exe_name()));
        }
    }
    if let Some(path) = path {
        candidates.extend(std::env::split_paths(path).map(|d| d.join(exe_name())));
    }
    if cfg!(target_os = "macos") {
        candidates.extend(
            [
                "/opt/homebrew/bin/mpv",
                "/usr/local/bin/mpv",
                "/Applications/mpv.app/Contents/MacOS/mpv",
            ]
            .map(PathBuf::from),
        );
    }
    if cfg!(windows) {
        if let Some(pf) = program_files {
            candidates.push(PathBuf::from(pf).join("mpv").join(exe_name()));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.is_absolute() && p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn extra_paths_win_and_relative_paths_are_ignored() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let found = find_mpv(
            &[PathBuf::from("relative/mpv"), file.path().to_path_buf()],
            None,
            None,
        );
        assert_eq!(found.as_deref(), Some(file.path()));
    }
}
