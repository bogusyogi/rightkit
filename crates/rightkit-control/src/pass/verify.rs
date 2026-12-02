use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};
use std::time::SystemTime;

use super::record::{OwnerPass, PassRecord};
use super::{MachineFacts, PassError};

pub const OWNER_KEYS: &[[u8; 65]] = &[DELL_TPM_KEY];

const DELL_TPM_KEY: [u8; 65] = [
    0x04, 0x39, 0x2e, 0x0f, 0x92, 0x70, 0x97, 0x2c, 0xd1, 0x21, 0x90, 0x86, 0x69, 0x50, 0xc4, 0xe1,
    0xa2, 0xbf, 0xb9, 0x7b, 0xa8, 0xf1, 0x83, 0x0e, 0xd7, 0x97, 0x60, 0xc8, 0x02, 0x79, 0xb8, 0x9e,
    0x14, 0x0b, 0xb7, 0x02, 0x84, 0x54, 0x4a, 0xe7, 0x91, 0x4c, 0xf3, 0xe4, 0x53, 0x07, 0x0d, 0x59,
    0x47, 0xc7, 0x0c, 0x94, 0x60, 0x4b, 0x1b, 0x30, 0xc3, 0xc3, 0x49, 0xfe, 0x97, 0x90, 0xfc, 0xab,
    0xbb,
];

pub fn verify(
    record: &[u8],
    signature: &[u8],
    this: &MachineFacts,
    app: &str,
    now: SystemTime,
) -> Result<OwnerPass, PassError> {
    verify_with_keys(OWNER_KEYS, record, signature, this, app, now)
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
