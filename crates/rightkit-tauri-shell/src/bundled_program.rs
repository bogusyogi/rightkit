//! Where a packaged app's bundled program (a Tauri `externalBin`, such as an engine sidecar) is.

use std::path::PathBuf;

/// The path of the bundled program `program` (its name without the platform's executable suffix): beside this
/// executable when the file is there, else in the app's resource folder. Tauri places `externalBin` beside the
/// executable with the target triple stripped. No environment variable names another program. The file in the
/// resource folder is not checked: starting it fails if it is not there.
///
/// # Errors
///
/// This executable's folder is unknown, or the program is not beside it and there is no resource folder.
pub fn bundled_program_path(
    program: &str,
    package: &tauri::PackageInfo,
) -> std::io::Result<PathBuf> {
    // A name, not a path: `../x` or an absolute path would leave both folders.
    if std::path::Path::new(program).file_name() != Some(std::ffi::OsStr::new(program)) {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    rightkit_daemon::locate_program(program, || {
        tauri::utils::platform::resource_dir(package, &tauri::utils::Env::default())
            .map_err(std::io::Error::other)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_beside_this_executable_is_found_there() {
        let exe = std::env::current_exe().expect("test executable");
        let file = exe.file_name().and_then(|n| n.to_str()).expect("name");
        let program = file
            .strip_suffix(std::env::consts::EXE_SUFFIX)
            .expect("suffix");
        let package = tauri::PackageInfo {
            name: "synthetic".to_string(),
            version: "0.0.0".parse().expect("version"),
            authors: "",
            description: "",
            crate_name: "synthetic",
        };
        assert_eq!(bundled_program_path(program, &package).expect("path"), exe);
        assert!(bundled_program_path("../engine", &package).is_err());
    }
}
