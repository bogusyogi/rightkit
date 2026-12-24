//! A helper program installed beside the running program, else under the user's local data folder.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

type Answer = Option<(Instant, Option<PathBuf>)>;

/// Where one helper is looked for, with the last answer kept for `keep`.
pub struct CachedHelper {
    beside: &'static [&'static str],
    installed: &'static [&'static str],
    keep: Duration,
    last: Mutex<Answer>,
}

impl CachedHelper {
    /// `beside` is the helper's path under the running program's folder; `installed` its path
    /// under `LOCALAPPDATA`.
    pub const fn new(
        beside: &'static [&'static str],
        installed: &'static [&'static str],
        keep: Duration,
    ) -> Self {
        Self {
            beside,
            installed,
            keep,
            last: Mutex::new(None),
        }
    }

    /// The first of the two places that holds the file; `None` when neither does.
    pub fn locate(&self) -> Option<PathBuf> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, found)) = last.as_ref() {
            if at.elapsed() < self.keep {
                return found.clone();
            }
        }
        let found = self.look();
        *last = Some((Instant::now(), found.clone()));
        found
    }

    fn look(&self) -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let mut beside = exe.parent()?.to_path_buf();
        beside.extend(self.beside);
        let mut candidates = vec![beside];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let mut installed = PathBuf::from(local);
            // A relative one would be looked for in the current folder.
            if installed.is_absolute() {
                installed.extend(self.installed);
                candidates.push(installed);
            }
        }
        candidates.into_iter().find(|path| path.is_file())
    }
}
