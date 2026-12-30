//! Thin adapter over `rightkit_password_vault::Vault::totp` (RP-C21) and account-level TOTP enrolment.
#![deny(unsafe_code)]

use data_encoding::BASE32_NOPAD;
use rightkit_password_vault::totp as vault_totp;
use rightkit_password_vault::{Error as VaultError, Vault};
use zeroize::Zeroizing;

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

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'@') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Generate a fresh 20-byte Base32 TOTP seed and `otpauth://` provisioning URI for authenticator enrolment.
pub fn generate_enrollment(
    email: &str,
    issuer: &str,
) -> Result<(Zeroizing<String>, Zeroizing<String>)> {
    let email = email.trim();
    let issuer = issuer.trim();
    if email.is_empty() || issuer.is_empty() {
        return Err(CoreError::invalid("Enter an email address first."));
    }
    let mut raw = Zeroizing::new([0u8; 20]);
    getrandom::fill(raw.as_mut_slice()).map_err(|_| CoreError::internal())?;
    let seed = Zeroizing::new(BASE32_NOPAD.encode(raw.as_slice()));
    let enc_issuer = percent_encode(issuer);
    let enc_email = percent_encode(email);
    let uri = Zeroizing::new(format!(
        "otpauth://totp/{enc_issuer}:{enc_email}?secret={}&issuer={enc_issuer}&digits=6&period=30",
        seed.as_str()
    ));
    Ok((seed, uri))
}

/// Verify a user-entered 6-digit TOTP confirmation code against `seed` within ±1 time step (30s).
pub fn verify_code(seed: &str, code: &str, now_seconds: u64) -> bool {
    let code = code.trim();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(params) = vault_totp::parse(seed) else {
        return false;
    };
    let step = vault_totp::code(&params, now_seconds)
        .map(|c| c.period.max(1))
        .unwrap_or(30);
    [
        now_seconds.saturating_sub(step),
        now_seconds,
        now_seconds.saturating_add(step),
    ]
    .into_iter()
    .any(|ts| vault_totp::code(&params, ts).is_ok_and(|c| c.code == code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_generates_valid_base32_seed_and_verifies_current_code() -> Result<()> {
        let (seed, uri) = generate_enrollment("alice@example.com", "Ward")?;
        assert_eq!(seed.len(), 32);
        assert!(uri.starts_with("otpauth://totp/Ward:alice@example.com?secret="));
        let params = vault_totp::parse(&seed).map_err(from_vault)?;
        let expected = vault_totp::code(&params, 1_700_000_000)
            .map_err(from_vault)?
            .code;
        assert!(verify_code(&seed, &expected, 1_700_000_000));
        assert!(verify_code(&seed, &expected, 1_700_000_030));
        assert!(!verify_code(&seed, "000000", 1_700_000_000));
        Ok(())
    }
}
