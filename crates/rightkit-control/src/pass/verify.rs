use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};
use std::time::SystemTime;

use super::record::{OwnerPass, PassRecord};
use super::{MachineFacts, PassError};

/// The owner's keys: a pass signed with one of them opens the owner door on every system.
pub const OWNER_KEYS: &[[u8; 65]] = &[DELL_TPM_KEY, MAC_SECURE_ENCLAVE_KEY];

const DELL_TPM_KEY: [u8; 65] = [
    0x04, 0x39, 0x2e, 0x0f, 0x92, 0x70, 0x97, 0x2c, 0xd1, 0x21, 0x90, 0x86, 0x69, 0x50, 0xc4, 0xe1,
    0xa2, 0xbf, 0xb9, 0x7b, 0xa8, 0xf1, 0x83, 0x0e, 0xd7, 0x97, 0x60, 0xc8, 0x02, 0x79, 0xb8, 0x9e,
    0x14, 0x0b, 0xb7, 0x02, 0x84, 0x54, 0x4a, 0xe7, 0x91, 0x4c, 0xf3, 0xe4, 0x53, 0x07, 0x0d, 0x59,
    0x47, 0xc7, 0x0c, 0x94, 0x60, 0x4b, 0x1b, 0x30, 0xc3, 0xc3, 0x49, 0xfe, 0x97, 0x90, 0xfc, 0xab,
    0xbb,
];

const MAC_SECURE_ENCLAVE_KEY: [u8; 65] = [
    0x04, 0x61, 0x2b, 0x07, 0x51, 0xa5, 0x14, 0x19, 0x75, 0x95, 0xc1, 0x03, 0x67, 0xa7, 0xc2, 0x60,
    0xd5, 0x31, 0x1c, 0xe8, 0xc7, 0x03, 0x0f, 0x2b, 0xdf, 0x64, 0x74, 0x58, 0x6f, 0x41, 0x91, 0xf2,
    0xa2, 0x09, 0x58, 0x7f, 0x01, 0x47, 0xba, 0x1b, 0x8c, 0x84, 0x77, 0x8b, 0xcc, 0x5c, 0x53, 0xea,
    0x28, 0x4f, 0xee, 0x1a, 0xc7, 0x1d, 0x5e, 0x15, 0xab, 0x83, 0x59, 0xf5, 0x37, 0x49, 0x8e, 0x8f,
    0x80,
];

/// The Linux development keys (ruling K12, bogusyogi/orthic#48), trusted on Linux only, so no Windows
/// or macOS build carries them. While the Linux build is in development, each cloud lane that runs
/// Linux journeys makes its own key in its own session and adds only the public half here, one entry
/// per lane with a comment naming it; the private half never leaves that session. A lane that loses
/// its session adds a new key and its old entry is removed. No Linux release may carry any of these:
/// `@rightkit/release` (`linux-owner-key.json`, which lists the same keys) refuses to pack or publish
/// a Linux artifact that contains one, and refuses one that lacks the owner's real Linux key.
#[cfg(target_os = "linux")]
pub const LINUX_DEVELOPMENT_KEYS: &[[u8; 65]] = &[
    // CodeRight cloud
    [
        0x04, 0xce, 0xf7, 0xc9, 0x94, 0x6a, 0xee, 0xe9, 0xdc, 0x80, 0x64, 0xe4, 0x3e, 0x6b, 0xfe,
        0xab, 0x0e, 0xd4, 0xb2, 0xd1, 0x2b, 0x55, 0xee, 0x42, 0x9d, 0x6e, 0x75, 0x4a, 0x9d, 0x82,
        0xd9, 0x91, 0x4e, 0x6e, 0x97, 0x55, 0x7c, 0x70, 0xb6, 0x2f, 0x69, 0xdf, 0xcc, 0xa1, 0x3a,
        0x49, 0x6a, 0x64, 0xf1, 0x78, 0xc5, 0xbc, 0x7c, 0x86, 0x69, 0xec, 0xc8, 0x3c, 0x6d, 0xe0,
        0xbc, 0x33, 0xd3, 0x6c, 0x6b,
    ],
];

/// The Linux development keys: none outside Linux.
#[cfg(not(target_os = "linux"))]
pub const LINUX_DEVELOPMENT_KEYS: &[[u8; 65]] = &[];

pub fn verify(
    record: &[u8],
    signature: &[u8],
    this: &MachineFacts,
    app: &str,
    now: SystemTime,
) -> Result<OwnerPass, PassError> {
    let trusted: Vec<[u8; 65]> = OWNER_KEYS
        .iter()
        .chain(LINUX_DEVELOPMENT_KEYS)
        .copied()
        .collect();
    verify_with_keys(&trusted, record, signature, this, app, now)
}

pub fn verify_with_keys(
    keys: &[[u8; 65]],
    record: &[u8],
    signature: &[u8],
    this: &MachineFacts,
    app: &str,
    now: SystemTime,
) -> Result<OwnerPass, PassError> {
    let signed = keys.iter().any(|key| {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key)
            .verify(record, signature)
            .is_ok()
    });
    if !signed {
        return Err(PassError::BadSignature);
    }
    let parsed = PassRecord::parse(record)?;
    if parsed.machine_id()? != this.machine_id_sha256 {
        return Err(PassError::OtherMachine);
    }
    if parsed.os_account_sid != this.os_account_sid {
        return Err(PassError::OtherAccount);
    }
    if !parsed.apps.iter().any(|listed| listed == app) {
        return Err(PassError::AppNotListed);
    }
    let not_after = parsed.expiry()?;
    if now > not_after {
        return Err(PassError::Expired);
    }
    Ok(OwnerPass {
        apps: parsed.apps,
        not_after,
    })
}
