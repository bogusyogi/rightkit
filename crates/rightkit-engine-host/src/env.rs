//! The engine's view of its own process environment: operating system, executable location, the
//! app's data root and the user's home. Fields are public and injectable, so a host builds it from
//! its own resolution (app ids, data roots).

use std::path::{Path, PathBuf};

use rightkit_roots::mode;
pub use rightkit_roots::AppRoot;

/// Inputs to path resolution.
#[derive(Debug, Clone)]
pub struct Env {
    /// `std::env::consts::OS` (`macos`, `windows`, ...).
    pub os: String,
    /// The engine executable, when known.
    pub exe: Option<PathBuf>,
    /// The app's data root.
    pub app_root: AppRoot,
    /// The user's home folder, when known.
    pub home: Option<PathBuf>,
}

impl Env {
    /// An environment from explicit parts.
    pub fn new(
        os: impl Into<String>,
        exe: Option<PathBuf>,
        app_root: AppRoot,
        home: Option<PathBuf>,
    ) -> Self {
        Self {
            os: os.into(),
            exe,
            app_root,
            home,
        }
    }

    /// The running engine's environment for the app `id` whose data folder is `dir`: this system,
    /// this executable, the app's data root and the account's home folder. It decides the process
    /// mode, so a host calls it first in `main`. Exits with status 2, naming `engine`, when the
    /// data root or the home folder cannot be resolved.
    pub fn for_app_or_exit(engine: &str, id: &'static str, dir: &'static str) -> Self {
        let app = mode::AppId::with_dir(id, dir);
        let mode = mode::init_or_exit(&app);
        let resolve = || -> Result<AppRoot, Box<dyn std::error::Error>> {
            Ok(mode::roots(&app, mode)?.suite.app_root(dir)?)
        };
        let app_root = resolve().unwrap_or_else(|error| {
            eprintln!("{engine}: {error}");
            std::process::exit(2);
        });
        let home = rightkit_fs::account_home().unwrap_or_else(|error| {
            eprintln!("{engine}: resolving user home: {error}");
            std::process::exit(2);
        });
        Self::new(
            std::env::consts::OS,
            std::env::current_exe().ok(),
            app_root,
            Some(home),
        )
    }

    /// The folder the engine's bundled resources resolve from: see [`resource_dir`].
    pub fn resource_dir(&self) -> Option<PathBuf> {
        resource_dir(&self.os, self.exe.as_deref()?)
    }
}

/// Where an executable's bundled resources resolve from. On `macos`, an executable in a bundle
/// (`<App>.app/Contents/MacOS/<exe>`) resolves to `Contents/Resources`; on `windows`, to the
/// executable's folder. Anything else (a bare macOS binary, another system) is unresolved (`None`).
/// The one rule for engines and their `doctor` report.
pub fn resource_dir(os: &str, exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    match os {
        "macos" => {
            let in_bundle = dir.ends_with("Contents/MacOS")
                && dir
                    .parent()
                    .and_then(Path::parent)
                    .is_some_and(|app| app.extension().is_some_and(|e| e == "app"));
            in_bundle
                .then(|| dir.parent().map(|c| c.join("Resources")))
                .flatten()
        }
        "windows" => Some(dir.to_path_buf()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bundle-shape inputs cannot be supplied through an installed-process e2e.
    fn env(os: &str, exe: &str, suite: &rightkit_roots::Suite) -> Env {
        Env::new(
            os,
            Some(PathBuf::from(exe)),
            suite.app_root("TestApp").unwrap(),
            None,
        )
    }

    #[test]
    fn mac_bundle_resolves_resources() {
        let suite = rightkit_roots::Suite::per_run_temp("rightkit-env-test").unwrap();
        let e = env(
            "macos",
            "/Applications/Test.app/Contents/MacOS/test-engine",
            &suite,
        );
        assert_eq!(
            e.resource_dir().unwrap(),
            Path::new("/Applications/Test.app/Contents/Resources")
        );
    }

    #[test]
    fn mac_outside_bundle_is_unresolved() {
        let suite = rightkit_roots::Suite::per_run_temp("rightkit-env-test").unwrap();
        assert!(env("macos", "/repo/target/debug/test-engine", &suite)
            .resource_dir()
            .is_none());
    }

    #[test]
    fn windows_uses_exe_directory() {
        let suite = rightkit_roots::Suite::per_run_temp("rightkit-env-test").unwrap();
        let e = env("windows", "/opt/Test/test-engine.exe", &suite);
        assert_eq!(e.resource_dir().unwrap(), Path::new("/opt/Test"));
    }
}
