//! Path-resolution helpers shared by the Tauri shell, the engine sidecar, and
//! the engine's runtime lookup. [`app_data_root`] touches OS state (via `dirs`/`current_dir`),
//! because that is the single canonical data-root chain every process must agree on — see its
//! doc comment for why this used to be five drifting copies. It reads no environment variable;
//! a test injects its root through [`pin_app_data_root`] or [`app_data_root_for`].

use crate::host::host;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// True when this process must never touch a real per-user folder: the
/// executable sits directly in a build `deps/` or `examples/` directory (test
/// binaries, integration tests, examples) whose parent has a `.fingerprint`
/// sibling. No environment variable is read. A plain `debug/` or `release/`
/// binary (dev builds) and any installed app are not classified as tests.
pub fn is_test_process() -> bool {
    static CARGO_TEST_EXE: OnceLock<bool> = OnceLock::new();
    *CARGO_TEST_EXE.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| cargo_test_profile_dir(&exe).map(|dir| dir.join(".fingerprint")))
            .is_some_and(|fingerprint| fingerprint.is_dir())
    })
}

/// The Cargo profile directory when `exe` lies directly in its `deps/` or
/// `examples/` directory; pure path logic, no filesystem access.
fn cargo_test_profile_dir(exe: &Path) -> Option<&Path> {
    let dir = exe.parent()?;
    match dir.file_name().and_then(|name| name.to_str()) {
        Some("deps" | "examples") => dir.parent(),
        _ => None,
    }
}

/// Per-process temp root every real-folder default resolves into under test.
/// Created on first use. RightKit's own shared-store defaults are never consulted
/// under test: every caller resolves its models root through this root (see
/// `rightkit_ingest_engine::model_report::models_root`), so no suite-root environment
/// variable is read or set.
pub fn test_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("ingest-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        root
    })
    .clone()
}

/// The shared models directory under test: `<test root>/shared/models`.
pub fn test_models_root() -> PathBuf {
    test_root().join("shared").join("models")
}

/// The RightKit suite root a test process must use instead of the machine-wide one:
/// `<test root>/shared`. `None` outside a test process. Callers pass it to the RightKit and
/// speech/OCR APIs that take a suite root (injection), never through an environment variable.
pub fn suite_root_override() -> Option<PathBuf> {
    is_test_process().then(|| test_root().join("shared"))
}

/// The models directory a test process must use instead of the real shared store:
/// [`test_models_root`]. `None` outside a test process.
pub fn models_root_override() -> Option<PathBuf> {
    is_test_process().then(test_models_root)
}

fn guarded(sub: &str, real: fn() -> Option<PathBuf>) -> Option<PathBuf> {
    if is_test_process() {
        Some(test_root().join(sub))
    } else {
        real()
    }
}

/// The user's Downloads folder (`rightkit_fs::app_dirs::user_dirs::downloads`), or the temp root under test.
pub fn download_dir() -> Option<PathBuf> {
    guarded("downloads", rightkit_fs::app_dirs::user_dirs::downloads)
}

/// Canonical private settings/history root. Model fallback paths are owned by
/// `rightkit-models::paths` under `Orthic Labs/shared`; they no longer
/// use this private root. Existing settings/history remain readable in place.
/// Order: the root a process pinned with [`pin_app_data_root`], then the OS data
/// folder. If OS data discovery fails, use an absolute temporary location,
/// independent of the caller's cwd. No environment variable is read.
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
    if is_test_process() {
        return test_root().join("data").join(host().data_folder);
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
    use crate::test_support::install_host;
    use std::path::{Path, PathBuf};

    #[test]
    fn cargo_test_profile_dir_finds_the_profile_of_test_and_example_binaries() {
        assert_eq!(
            cargo_test_profile_dir(Path::new("/w/target/debug/deps/app-1a2b")),
            Some(Path::new("/w/target/debug"))
        );
        assert_eq!(
            cargo_test_profile_dir(Path::new("/w/built/release/examples/demo")),
            Some(Path::new("/w/built/release"))
        );
    }

    #[test]
    fn cargo_test_profile_dir_ignores_binaries_outside_deps_and_examples() {
        assert_eq!(
            cargo_test_profile_dir(Path::new("/w/target/debug/app")),
            None
        );
        assert_eq!(
            cargo_test_profile_dir(Path::new("/Applications/App.app/Contents/MacOS/app")),
            None
        );
        assert_eq!(cargo_test_profile_dir(Path::new("/app")), None);
    }

    #[test]
    fn test_process_paths_stay_under_the_temp_test_root() {
        // Holds for a `cargo test` binary: it sits in `target/<profile>/deps` beside `.fingerprint`.
        assert!(is_test_process());
        let root = test_root();
        assert!(root.is_dir());
        assert!(root.starts_with(std::env::temp_dir()));
        assert_eq!(test_models_root(), root.join("shared").join("models"));
        assert_eq!(suite_root_override(), Some(root.join("shared")));
        assert_eq!(models_root_override(), Some(test_models_root()));
        assert_eq!(download_dir(), Some(root.join("downloads")));
    }

    #[test]
    fn app_data_root_for_returns_an_injected_root_unchanged() {
        let injected = PathBuf::from("/injected/root");
        assert_eq!(app_data_root_for(Some(injected.clone())), injected);
    }

    #[test]
    fn app_data_root_for_without_a_pin_uses_the_test_data_folder_under_test() {
        install_host();
        assert_eq!(
            app_data_root_for(None),
            test_root().join("data").join("TestProduct")
        );
    }

    #[test]
    fn pinned_root_drives_app_data_root_and_license_dir_until_released() {
        // Only this test reads the process-wide pin, so it cannot race another test.
        install_host();
        let pinned = test_root().join("pinned");
        pin_app_data_root(&pinned);
        assert_eq!(app_data_root(), pinned);
        assert_eq!(crate::license::license_dir(), pinned.join("license"));
        release_app_data_root();
        assert_eq!(
            app_data_root(),
            test_root().join("data").join("TestProduct")
        );
    }
}
