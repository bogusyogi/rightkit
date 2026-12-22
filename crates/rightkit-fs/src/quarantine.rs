//! Mark a saved file as downloaded, so macOS Gatekeeper checks it when it is first opened.

use std::io;
use std::path::Path;

/// Set `com.apple.quarantine` on the file at `path`, naming `agent` as the program that saved it.
/// The mark stays with the file through a rename on the same volume. A symlink is not followed.
/// Does nothing on other platforms.
#[cfg(target_os = "macos")]
pub fn mark_downloaded(path: &Path, agent: &str) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let path = CString::new(path.as_os_str().as_bytes())?;
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // flags;hex time;agent;event id. `;` separates the fields.
    let value = format!("0081;{seconds:08x};{};", agent.replace(';', " "));
    // SAFETY: both strings are NUL-terminated and `value` is valid for `value.len()` bytes, for
    // the length of the call.
    let rc = unsafe {
        libc::setxattr(
            path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Set `com.apple.quarantine` on macOS; this platform has no such mark, so nothing is done.
#[cfg(not(target_os = "macos"))]
pub fn mark_downloaded(_path: &Path, _agent: &str) -> io::Result<()> {
    Ok(())
}
