//! The `mailto:` choice in Settings. Windows registers the scheme only when the user turns it on,
//! never over another program's registration without being told to, and turning it off removes
//! only this program's own entry. Other systems register through the package: `unsupported`.

use std::path::PathBuf;

use rightkit_tauri_shell::deep_link::{self, SchemeOwner};

use super::run_blocking;

const SCHEME: &str = "mailto";

fn executable() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("the program's path could not be read: {e}"))
}

#[tauri::command]
pub async fn mailto_status() -> Result<SchemeOwner, String> {
    let exe = executable()?;
    run_blocking("mailto_status", move || {
        deep_link::scheme_owner(SCHEME, &exe)
    })
    .await
}

/// Turn the registration on or off and answer who holds it afterwards. With another program's
/// entry in place, `replace` must be true; without it nothing is written and `other` comes back.
#[tauri::command]
pub async fn mailto_set(enabled: bool, replace: Option<bool>) -> Result<SchemeOwner, String> {
    let exe = executable()?;
    run_blocking("mailto_set", move || {
        if !enabled {
            deep_link::unregister_scheme(SCHEME, &exe)?;
        } else if deep_link::scheme_owner(SCHEME, &exe) != SchemeOwner::Other
            || replace == Some(true)
        {
            deep_link::register_scheme(SCHEME, &exe)?;
        }
        Ok(deep_link::scheme_owner(SCHEME, &exe))
    })
    .await?
}
