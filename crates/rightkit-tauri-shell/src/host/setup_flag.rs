//! The first-run "setup is complete" flag, kept in an app-settings document.

use std::{fs, path::Path};

use rightkit_app_settings::{Document, Error as StoreError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Wry};

/// What the page reads about setup.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupState {
    pub complete: bool,
    pub version: u32,
}

/// Whether setup is still to be done. A state that cannot be read counts as not done.
pub fn setup_pending<E>(state: Result<SetupState, E>) -> bool {
    !state.is_ok_and(|state| state.complete)
}

/// What [`SetupFlag::finish`] tells the host's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupFinish {
    /// The flag is written.
    Completed,
    /// The setup window did not close.
    WindowCloseFailed,
}

#[cfg(feature = "logs")]
impl SetupFinish {
    /// The log level, event name and fields of this outcome, `setup` being the setup window.
    #[must_use]
    pub fn log_entry(
        self,
        setup: &'static str,
    ) -> (
        rightkit_logs::Level,
        &'static str,
        [(&'static str, &'static str); 1],
    ) {
        use rightkit_logs::Level;
        match self {
            Self::Completed => (
                Level::Info,
                "onboarding_outcome",
                [("outcome", "completed")],
            ),
            Self::WindowCloseFailed => (
                Level::Warn,
                "onboarding_window_close_failed",
                [("window", setup)],
            ),
        }
    }
}

/// The app's flag document.
#[derive(Debug, Clone, Copy)]
pub struct SetupFlag {
    pub namespace: &'static str,
    pub schema_version: u32,
    /// The version reported in [`SetupState`].
    pub state_version: u32,
}

impl SetupFlag {
    pub fn pending(&self) -> SetupState {
        SetupState {
            complete: false,
            version: self.state_version,
        }
    }

    pub fn done(&self) -> SetupState {
        SetupState {
            complete: true,
            version: self.state_version,
        }
    }

    fn open(&self, path: &Path) -> Result<Document, String> {
        Document::open_path(path, self.namespace).map_err(|e| e.to_string())
    }

    /// Anything other than a readable `complete: true` is pending.
    pub fn resolve_state_at(&self, path: &Path) -> SetupState {
        let state = match self
            .open(path)
            .and_then(|doc| doc.get().map_err(|e| e.to_string()))
        {
            Ok(state) => state,
            Err(_) => return self.pending(),
        };
        match state {
            Some(state) => {
                if state.value.get("complete").and_then(|v| v.as_bool()) == Some(true) {
                    self.done()
                } else {
                    self.pending()
                }
            }
            None => self.pending(),
        }
    }

    /// Write `complete: true`. A published file whose directory sync failed counts as written.
    pub fn try_complete_at(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
        }
        let doc = self.open(path)?;
        match doc.patch(
            self.schema_version,
            &serde_json::json!({ "complete": true }),
            None,
        ) {
            Ok(_) => Ok(()),
            Err(StoreError::Replaced { .. }) => Ok(()),
            Err(e) => Err(format!("write onboarding state: {e}")),
        }
    }

    /// Finish setup: write the flag, reveal the window `reveal` (`None` for a launch that stays
    /// hidden), then close the window `setup_window`.
    ///
    /// # Errors
    ///
    /// The flag could not be written; no window is touched, so the user can try again.
    pub fn finish(
        &self,
        app: &AppHandle<Wry>,
        path: &Path,
        reveal: Option<&str>,
        setup_window: &str,
        report: impl Fn(SetupFinish),
    ) -> Result<SetupState, String> {
        self.finish_in_order(
            path,
            report,
            || {
                if reveal.is_some() {
                    crate::windows::reveal(app, reveal);
                }
            },
            || {
                app.get_webview_window(setup_window)
                    .is_none_or(|window| window.close().is_ok())
            },
        )
    }

    fn finish_in_order(
        &self,
        path: &Path,
        report: impl Fn(SetupFinish),
        reveal: impl FnOnce(),
        close: impl FnOnce() -> bool,
    ) -> Result<SetupState, String> {
        self.try_complete_at(path)?;
        report(SetupFinish::Completed);
        reveal();
        if !close() {
            report(SetupFinish::WindowCloseFailed);
        }
        Ok(self.done())
    }
}

/// The app's folder `name` under its configuration directory `base`, created when missing.
///
/// # Errors
///
/// The folder could not be created.
pub fn ensure_app_dir(base: &Path, name: &str) -> Result<std::path::PathBuf, String> {
    let dir = base.join(name);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create config dir {}: {e}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const FLAG: SetupFlag = SetupFlag {
        namespace: "test-setup",
        schema_version: 1,
        state_version: 1,
    };

    fn finish(path: &Path) -> (Result<SetupState, String>, Vec<String>) {
        let steps = RefCell::new(Vec::new());
        let result = FLAG.finish_in_order(
            path,
            |event| steps.borrow_mut().push(format!("{event:?}")),
            || {
                assert!(FLAG.resolve_state_at(path).complete);
                steps.borrow_mut().push("reveal".into());
            },
            || {
                steps.borrow_mut().push("close".into());
                false
            },
        );
        (result, steps.into_inner())
    }

    #[test]
    fn the_flag_is_written_before_the_windows_change() {
        let dir = tempfile::tempdir().unwrap();
        let (result, steps) = finish(&dir.path().join("setup.json"));
        assert!(result.unwrap().complete);
        assert_eq!(steps, ["Completed", "reveal", "close", "WindowCloseFailed"]);
    }

    #[test]
    fn a_flag_that_cannot_be_written_leaves_the_windows_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, b"x").unwrap();
        let (result, steps) = finish(&file.join("setup.json"));
        assert!(result.is_err());
        assert!(steps.is_empty());
    }
    #[cfg(feature = "logs")]
    #[test]
    fn each_setup_outcome_is_logged_under_its_own_event() {
        use rightkit_logs::Level;
        assert_eq!(
            SetupFinish::Completed.log_entry("setup"),
            (
                Level::Info,
                "onboarding_outcome",
                [("outcome", "completed")]
            )
        );
        assert_eq!(
            SetupFinish::WindowCloseFailed.log_entry("setup"),
            (
                Level::Warn,
                "onboarding_window_close_failed",
                [("window", "setup")]
            )
        );
    }
}
