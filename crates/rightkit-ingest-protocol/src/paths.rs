//! Path-resolution helpers shared by the Tauri shell, the engine sidecar, and
//! the engine's runtime lookup. [`app_data_root`] touches OS state (via `dirs`/`current_dir`),
//! because that is the single canonical data-root chain every process must agree on — see its
//! doc comment for why this used to be five drifting copies. It reads no environment variable;
//! a test injects its root through [`isolate_user_folders`], [`pin_app_data_root`] or
//! [`app_data_root_for`], and a process that chose no folder is refused.

use crate::host::host;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Whose folders this process works in. Unset until the process says so.
#[derive(Debug)]
enum UserFolders {
    Real,
    Isolated(PathBuf),
}

static USER_FOLDERS: OnceLock<UserFolders> = OnceLock::new();

/// Allow the signed-in user's real folders and credentials. The app's own start calls this
/// (`engine_main`, the shell's `start`); a test never does. After [`isolate_user_folders`] it changes
/// nothing, so a test may run the app's start on its own folder.
pub fn use_real_user_folders() {
    let _ = USER_FOLDERS.set(UserFolders::Real);
}

/// Keep every folder this module resolves under `root`, for the whole process: the private data, the
/// downloads, the shared suite and its models. The OS credential store is closed. A test or a test
/// program calls this first.
///
/// # Panics
/// When `root` is relative, or the process already works in other folders.
pub fn isolate_user_folders(root: &Path) {
    assert!(root.is_absolute(), "the isolated folder is not absolute");
    match USER_FOLDERS.get_or_init(|| UserFolders::Isolated(root.to_path_buf())) {
        UserFolders::Isolated(kept) if kept == root => {}
        _ => panic!("this process already works in other user folders"),
    }
}

/// The isolated root, or `None` for the real folders. A process that chose neither ends here: nothing
/// about it (its path, its environment) is taken as a sign that it may touch a user's data.
fn isolated_in(folders: Option<&UserFolders>) -> Option<&Path> {
    match folders {
        Some(UserFolders::Real) => None,
        Some(UserFolders::Isolated(root)) => Some(root),
        None => panic!(
            "no user folders were chosen: a test calls isolate_user_folders with its own folder, an app calls use_real_user_folders at its start"
        ),
    }
}

pub(crate) fn isolated_root() -> Option<&'static Path> {
    isolated_in(USER_FOLDERS.get())
}

/// The RightKit suite root an isolated process must use instead of the machine-wide one:
/// `<root>/shared`. `None` with the real folders. Callers pass it to the RightKit and speech/OCR
/// APIs that take a suite root (injection), never through an environment variable.
pub fn suite_root_override() -> Option<PathBuf> {
    isolated_root().map(|root| root.join("shared"))
}

/// The models directory an isolated process must use instead of the real shared store:
/// `<root>/shared/models`. `None` with the real folders.
pub fn models_root_override() -> Option<PathBuf> {
    suite_root_override().map(|suite| suite.join("models"))
}

/// The user's Downloads folder (`rightkit_fs::app_dirs::user_dirs::downloads`), or `<root>/downloads`
/// in an isolated process.
pub fn download_dir() -> Option<PathBuf> {
    match isolated_root() {
        Some(root) => Some(root.join("downloads")),
        None => rightkit_fs::app_dirs::user_dirs::downloads(),
    }
}

/// Canonical private settings/history root. Model fallback paths are owned by
/// `rightkit-models::paths` under `Orthic Labs/shared`; they no longer
/// use this private root. Existing settings/history remain readable in place.
/// Order: the root a process pinned with [`pin_app_data_root`], then the isolated root
/// ([`isolate_user_folders`]), then the OS data folder ([`use_real_user_folders`]).
/// If OS data discovery fails, use an absolute temporary location, independent of the caller's cwd. No environment variable is read.
pub fn app_data_root() -> PathBuf {
    app_data_root_for(pinned_root())
}

static PINNED_ROOT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn pinned_root() -> Option<PathBuf> {
    PINNED_ROOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Make `root` this process's private data root for every later
/// [`app_data_root`] caller. The engine sidecar pins the root the shell sent in
/// Init, and the headless CLI pins its `--workspace` folder, so every helper
/// agrees with them without an environment variable.
pub fn pin_app_data_root(root: &Path) {
    *PINNED_ROOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(root.to_path_buf());
}

/// Undo [`pin_app_data_root`]: later [`app_data_root`] callers resolve the default chain again.
/// A test that pins a root releases it when it ends.
pub fn release_app_data_root() {
    *PINNED_ROOT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Same resolution chain as [`app_data_root`], but with the pinned root injected as a
/// parameter instead of read from the process-wide pin.
///
/// This is the injection seam for unit tests: they exercise every arm of the chain without
/// touching process-wide state (a test run executes the tests of a crate in parallel threads
/// of one process, so two tests racing on the shared pin is a real flaky-test hazard).
pub fn app_data_root_for(pinned: Option<PathBuf>) -> PathBuf {
    if let Some(path) = pinned {
        return path;
    }
    if let Some(root) = isolated_root() {
        return root.join("data").join(host().data_folder);
    }
    // The owner's per-user data folder, flat (`<base>/<data folder>`, no org folder) and without the
    // dev namespace, so installed and dev builds keep sharing the existing private root.
    rightkit_fs::app_dirs::AppDirs::resolve_with_options(
        rightkit_fs::app_dirs::AppId::new(host().data_folder, None),
        &rightkit_fs::app_dirs::Options::current().dev(false),
    )
    .map(|dirs| dirs.data)
    .unwrap_or_else(|_| {
        std::env::temp_dir()
            .join("Orthic Labs")
            .join(host().data_folder)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adapted: the guard now isolates the user folders, so every resolver stays under the
    /// temporary root that the test process chose (no real folder, no environment variable).
    #[test]
    fn resolvers_never_leave_the_temp_root_under_test() {
        crate::tests::install_for_tests();
        let temp = std::env::temp_dir();
        for path in [
            app_data_root_for(None),
            download_dir().unwrap(),
            suite_root_override().unwrap(),
            models_root_override().unwrap(),
        ] {
            assert!(
                path.starts_with(&temp),
                "{} left the temp dir",
                path.display()
            );
        }
    }
}
