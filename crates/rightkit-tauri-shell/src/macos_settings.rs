//! macOS grant panes for a command every platform registers: elsewhere there is nothing to open.

use crate::{os_settings, SettingsPane, ShellError};

/// [`os_settings::open_pane`] on macOS; `Ok` elsewhere.
pub fn open_pane(pane: SettingsPane) -> Result<(), ShellError> {
    if cfg!(target_os = "macos") {
        os_settings::open_pane(pane)
    } else {
        Ok(())
    }
}

/// Open a System Settings pane by its `x-apple.systempreferences:` URL on macOS; `Ok` elsewhere.
pub fn open_url(url: &str) -> std::io::Result<()> {
    if cfg!(target_os = "macos") {
        rightkit_child_process::open_url(url)
    } else {
        Ok(())
    }
}
