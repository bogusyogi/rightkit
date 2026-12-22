//! The Downloads folder. UI-free, so the engine (core) and the shell share it.
//! File-name sanitising and collision-free creation are `rightkit_fs`'s
//! (`sanitize_file_name_with`, `create_download_file`).

use std::path::PathBuf;

/// The user's Downloads folder.
pub(crate) fn downloads_dir() -> Result<PathBuf, String> {
    dirs::download_dir().ok_or_else(|| "no Downloads directory".to_string())
}
