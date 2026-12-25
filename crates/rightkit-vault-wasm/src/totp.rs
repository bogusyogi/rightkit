//! Thin adapter over `rightkit_password_vault::Vault::totp` (RP-C21): the seed fields accepted and the RFC 6238 code
//! are the native engine's own. This file only words the refusal.
#![deny(unsafe_code)]

use rightkit_password_vault::{Error as VaultError, Vault};

use crate::error::{from_vault, CoreError, Result};

/// The item's current code and the seconds it stays valid.
pub fn current(vault: &Vault, item_id: &str, now_seconds: u64) -> Result<(String, u64)> {
    let out = vault
        .totp(item_id, now_seconds)
        .map_err(|error| match error {
            VaultError::Invalid { .. } => {
                CoreError::invalid("The one-time code seed is not readable.")
            }
            other => from_vault(other),
        })?;
    Ok((out.code, out.valid_for_seconds))
}
