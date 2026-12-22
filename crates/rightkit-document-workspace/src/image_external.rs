//! Opening a picture in the system's image editor.

use crate::WorkspaceError;
use rightkit_child_process::reveal::{self, PathScope};
use std::path::Path;

const EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff"];

/// Paint in the Windows system folder, found through the known-folder API and never through
/// `SystemRoot` or `PATH`, which the process that started the app controls.
#[cfg(windows)]
fn paint() -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_System, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned string is NUL-terminated, read once, then freed with its own allocator.
    let folder = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_System, KF_FLAG_DEFAULT, None).ok()?;
        let folder = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        folder.ok()?
    };
    let program = Path::new(&folder).join("mspaint.exe");
    program.is_file().then_some(program)
}

/// Open `path` in Paint on Windows, and in the system's default program elsewhere or when Paint is
/// missing. The caller has already authorized the path; a file that is not a picture (a script, an
/// app, a shortcut) is refused.
pub fn edit(path: &str) -> Result<(), WorkspaceError> {
    let picture = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.iter().any(|e| extension.eq_ignore_ascii_case(e)));
    if !picture {
        return Err(WorkspaceError::Other(
            "blocked: only image files open in an external editor".into(),
        ));
    }
    #[cfg(windows)]
    if let Some(program) = paint() {
        let mut paint = rightkit_child_process::OwnedCommand::new(program);
        paint.command_mut().arg(path);
        // Paint outlives this call and is not ended when the handle drops.
        if paint.spawn_uncontained_detached().is_ok() {
            return Ok(());
        }
    }
    let scope = PathScope::new([path]).map_err(|e| WorkspaceError::Other(e.to_string()))?;
    reveal::open(Path::new(path), &scope).map_err(|e| WorkspaceError::Other(e.to_string()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_pictures_leave_for_another_program() {
        for path in [
            "/tmp/run.command",
            "/tmp/App.app",
            "/tmp/link.lnk",
            "/tmp/png",
        ] {
            assert!(super::edit(path).is_err(), "{path}");
        }
    }
}
