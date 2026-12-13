//! Thin adapter over `rightkit_password_vault::totp` (RP-C21).
//! One canonical RFC 6238 implementation (SHA1, SHA256, SHA512) shared between native and WASM.
#![deny(unsafe_code)]

use rightkit_password_vault::totp as core_totp;

use crate::error::{CoreError, Result};

/// The secret field the vault keeps a seed under.
pub const SEED_FIELD: &str = core_totp::SEED_FIELD;

pub type Params = core_totp::Params;

pub fn parse(seed: &str) -> Result<Params> {
    core_totp::parse(seed)
        .map_err(|_| CoreError::invalid("The one-time code seed is not readable."))
}

pub fn code(params: &Params, now_seconds: u64) -> Result<(String, u64)> {
    let out = core_totp::code(params, now_seconds).map_err(|_| CoreError::internal())?;
    Ok((out.code, out.valid_for_seconds))
}
