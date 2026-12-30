//! Registration of the plugin with Windows: what makes it appear under Settings > Accounts > Passkeys > Advanced
//! options. The call needs the package identity of the MSIX that declares the COM server, so it fails when run from an
//! unpackaged build.
//!
//! The person must still switch the provider on in Settings; no code can do that for them, by design. [`status`] reports
//! whether they have.

#![forbid(unsafe_code)]

use windows::core::GUID;

use super::ffi::api;
use crate::plugin::engine::{passkeys_to_sync, Engine};
use crate::plugin::host::{PluginState, RegisterError};
use crate::plugin::response::authenticator_info;
use crate::AAGUID;

/// Registers the plugin under `display_name`, the name shown in Settings and in the passkey chooser, and returns the
/// size of the operation-signing public key the OS issued.
pub fn register(clsid: u128, display_name: &str) -> Result<usize, RegisterError> {
    let info = authenticator_info(&AAGUID);
    Ok(api().add_authenticator(display_name, &GUID::from_u128(clsid), &info)?)
}

/// Removes the registration.
pub fn unregister(clsid: u128) -> Result<(), RegisterError> {
    Ok(api().remove_authenticator(&GUID::from_u128(clsid))?)
}

/// Gives Windows the vault's current passkeys, replacing what it held, and returns how many. A locked vault or an
/// answer that is not whole changes nothing.
pub fn sync_passkeys(clsid: u128, engine: &dyn Engine) -> Result<usize, RegisterError> {
    let list = passkeys_to_sync(engine).map_err(|_| RegisterError::BadResult)?;
    api().replace_credentials(&GUID::from_u128(clsid), &list)?;
    Ok(list.len())
}

pub fn status(clsid: u128) -> Result<PluginState, RegisterError> {
    PluginState::from_authenticator_state(api().state(&GUID::from_u128(clsid))?)
}
