//! The first-run "setup is complete" flag, kept in an app-settings document.

use std::{fs, path::Path};

use rightkit_app_settings::{Document, Error as StoreError};
use serde::{Deserialize, Serialize};

/// What the page reads about setup.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupState {
    pub complete: bool,
    pub version: u32,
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
