//! The settings file over the app's run: what loading it came to, what was last saved and whether
//! it may be written at all.

use rightkit_app_settings::{Persisted, SettingsPaths, persist_change};

use crate::StoreError;
use crate::model::{Host, PillSettings};

/// Where the host records what became of the file.
pub type Log = fn(&str, &[(&str, &str)]);

/// What is known of the file behind the running settings.
#[derive(Debug)]
pub struct Keeping<H: Host> {
    baseline: PillSettings<H>,
    writable: bool,
}

/// One save taken from the running settings, to be written without holding them.
#[derive(Debug)]
pub struct Pending<H: Host> {
    settings: PillSettings<H>,
    changed: bool,
    writable: bool,
}

impl<H: Host> Default for Keeping<H> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H: Host> Keeping<H> {
    pub const fn new() -> Self {
        Self {
            baseline: PillSettings::new(),
            writable: true,
        }
    }

    pub fn writable(&self) -> bool {
        self.writable
    }

    /// Loads the file and returns the settings to run on. `None`, leaving the defaults in place
    /// and never writing, when the app has no folder. A refused file is never overwritten.
    pub fn load(
        &mut self,
        paths: Result<SettingsPaths, StoreError>,
        log: Log,
    ) -> Option<PillSettings<H>> {
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => {
                log(
                    "settings_unavailable",
                    &[
                        ("reason", error.describe().as_str()),
                        ("action", "defaults_no_write"),
                    ],
                );
                self.writable = false;
                return None;
            }
        };
        let outcome = PillSettings::<H>::FILE.load(&paths);
        match &outcome.problem {
            Some(problem) => log(
                "settings_defaulted",
                &[
                    ("reason", problem.as_str()),
                    ("action", "defaults_never_overwrite"),
                ],
            ),
            None if outcome.file_found => log("settings_loaded", &[]),
            None => log("settings_absent", &[("action", "defaults")]),
        }
        self.baseline = outcome.settings.clone();
        self.writable = outcome.writable;
        Some(outcome.settings)
    }

    /// What the login item should be set to at start; `None` when the settings cannot be saved,
    /// which leaves it alone.
    pub fn login_entry(&self, settings: &PillSettings<H>) -> Option<bool> {
        self.writable.then_some(settings.launch_at_login)
    }

    pub fn pending(&self, settings: &PillSettings<H>) -> Pending<H> {
        Pending {
            settings: settings.clone(),
            changed: *settings != self.baseline,
            writable: self.writable,
        }
    }

    /// Makes a save that succeeded the one later changes are measured from.
    pub fn saved(&mut self, pending: Pending<H>) {
        self.baseline = pending.settings;
    }
}

impl<H: Host> Pending<H> {
    /// Writes a change, unless the file must not be written, and records what became of it.
    pub fn save(
        &self,
        paths: impl FnOnce() -> Result<SettingsPaths, StoreError>,
        log: Log,
    ) -> Persisted {
        let persisted = persist_change(self.changed, self.writable, || {
            paths().and_then(|paths| PillSettings::<H>::FILE.save(&paths, &self.settings))
        });
        match &persisted {
            Persisted::Unchanged => {}
            Persisted::NotWritable => log(
                "settings_persist_skipped",
                &[("reason", "unusable_or_unavailable")],
            ),
            Persisted::Saved => log("settings_saved", &[]),
            Persisted::Failed(reason) => {
                log("settings_save_failed", &[("reason", reason.as_str())]);
            }
        }
        persisted
    }
}

impl<H: Host> PillSettings<H> {
    /// Minimises the notch as it was left, where this build can minimise it.
    pub fn restore_minimised(&self) {
        rightkit_notch_ui::layout::set_minimised(
            self.notch_minimized && rightkit_notch_ui::layout::minimise_available(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testhost::Test;

    fn quiet(_: &str, _: &[(&str, &str)]) {}

    #[test]
    fn without_a_folder_nothing_is_written() {
        let mut keeping = Keeping::<Test>::new();
        assert!(
            keeping
                .load(Err(StoreError::NoBaseDirectory), quiet)
                .is_none()
        );
        let mut settings = PillSettings::<Test>::new();
        assert_eq!(keeping.login_entry(&settings), None);
        settings.folds = false;
        let persisted = keeping
            .pending(&settings)
            .save(|| Err(StoreError::NoBaseDirectory), quiet);
        assert_eq!(persisted, Persisted::NotWritable);
    }

    #[test]
    fn a_refused_file_is_never_written_over() {
        let dir = std::env::temp_dir().join(format!("rk-notch-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = PillSettings::<Test>::paths(Some(dir.clone())).expect("paths");
        PillSettings::<Test>::FILE
            .save(&paths, &PillSettings::<Test>::new())
            .expect("first save");
        assert!(PillSettings::<Test>::FILE.load(&paths).writable);
        std::fs::write(&paths.file, b"{not settings").expect("spoil the file");

        let mut keeping = Keeping::<Test>::new();
        let mut settings = keeping
            .load(Ok(paths.clone()), quiet)
            .expect("defaults to run on");
        assert!(!keeping.writable());
        assert_eq!(keeping.login_entry(&settings), None);
        settings.folds = false;
        let persisted = keeping.pending(&settings).save(|| Ok(paths.clone()), quiet);
        assert_eq!(persisted, Persisted::NotWritable);
        assert_eq!(std::fs::read(&paths.file).expect("file"), b"{not settings");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn a_saved_change_becomes_the_baseline() {
        let mut keeping = Keeping::<Test>::new();
        let mut settings = PillSettings::<Test>::new();
        assert_eq!(keeping.login_entry(&settings), Some(true));
        let unchanged = keeping
            .pending(&settings)
            .save(|| Err(StoreError::NoBaseDirectory), quiet);
        assert_eq!(unchanged, Persisted::Unchanged);
        settings.folds = false;
        keeping.saved(keeping.pending(&settings));
        assert!(!keeping.pending(&settings).changed);
    }
}
