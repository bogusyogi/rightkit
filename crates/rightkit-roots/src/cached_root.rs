//! An app's state folder, resolved once and again only when the environment moves it.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::{AppRoot, Suite};
use rightkit_fs::{AppDirs, AppDirsOptions, AppDirsOs, AppId};

/// Keep one in a `static`.
pub struct CachedAppRoot(Mutex<Option<(PathBuf, PathBuf)>>);

impl CachedAppRoot {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// The app root of `app`, under the suite beside `vendor`'s local folder for it. `env` reads an
    /// environment variable.
    pub fn resolve(
        &self,
        app: &'static str,
        vendor: &'static str,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Option<PathBuf> {
        let dirs = AppDirs::resolve_with(
            &AppId::new(app, Some(vendor)),
            &AppDirsOptions::new(AppDirsOs::current()),
            &|key| env(key),
        )
        .ok()?;
        self.at(app, dirs.local)
    }

    /// The same for a Windows host that needs only `%LOCALAPPDATA%`: `base` is its value and the
    /// app's local folder is `<base>/<vendor>/<app>`. A relative `base` is refused.
    pub fn resolve_below(&self, app: &str, vendor: &str, base: PathBuf) -> Option<PathBuf> {
        if !base.is_absolute() {
            return None;
        }
        self.at(app, base.join(vendor).join(app))
    }

    fn at(&self, app: &str, wanted: PathBuf) -> Option<PathBuf> {
        let mut resolved = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match resolved.as_ref() {
            Some((from, root)) if *from == wanted => return Some(root.clone()),
            _ => {}
        }
        let suite = Suite::at(wanted.parent()?.join("shared")).ok()?;
        let root = AppRoot::new(&suite, app).ok()?.root().to_path_buf();
        *resolved = Some((wanted, root.clone()));
        Some(root)
    }
}

impl Default for CachedAppRoot {
    fn default() -> Self {
        Self::new()
    }
}
