//! The native verdict over the published license-v2 vector: valid, expired, tampered and missing.
//! Public test material only; no keychain, network or user data.

use rightkit_license::{
    LifecyclePolicy, MemoryClockStore, NativeCredential, NativeEngineEntitlements,
    NativeEntitlementSource, NativeSignedCredential, NativeSourceError, ProcessAnchor,
};

// test-vectors/license-v2.json: the public key, and the token for app heardright, device dev-1.
const LICENSE_KEY: [u8; 32] = [
    0x6c, 0x8e, 0xdc, 0x05, 0x9a, 0x57, 0x7c, 0xb4, 0xf4, 0x1f, 0x19, 0xcc, 0x00, 0x9b, 0x54, 0xa5,
    0x10, 0xe3, 0x86, 0x57, 0x3d, 0x42, 0xc7, 0xee, 0xa8, 0xdb, 0x80, 0x91, 0x27, 0xeb, 0x50, 0xd3,
];
const LICENSE_TOKEN: &str = "eyJ2IjoyLCJpZCI6ImxpY18xIiwiYXBwIjoiaGVhcmRyaWdodCIsInRpZXIiOiJwcm8iLCJmZWF0dXJlcyI6WyJ3YWtlX3dvcmQiLCJ2b2ljZV9jb21tYW5kcyJdLCJkZXZpY2VfaWQiOiJkZXYtMSIsImlhdCI6MTAwMCwiZXhwIjo5OTk5OTk5OTk5fQ.JNmWEwG16VehpwJz9SooQIia0k1Ht0c150jca86h7sAnFj9tKuPO8yZhfyR48vx3Yd_03RQyYYtbKm08TCgsBg";
const NOW: i64 = 2000;

/// `None` is a store that holds no record.
struct Source(Option<String>);

impl NativeEntitlementSource for Source {
    fn read(&self) -> Result<NativeCredential, NativeSourceError> {
        Ok(match &self.0 {
            None => NativeCredential::Absent,
            Some(token) => NativeCredential::Signed(NativeSignedCredential {
                token: token.clone(),
                device_binding: "dev-1".to_string(),
                clock_initialized: false,
                revision: "1".to_string(),
                lease_end: None,
            }),
        })
    }

    fn mark_clock_initialized(
        &self,
        _credential: &NativeSignedCredential,
    ) -> Result<(), NativeSourceError> {
        Ok(())
    }
}

fn grants(token: Option<String>, wall: i64) -> bool {
    NativeEngineEntitlements::new(
        Source(token),
        MemoryClockStore::new(),
        ProcessAnchor::new(wall),
        LICENSE_KEY,
        "heardright",
        LifecyclePolicy {
            grace_secs: 0,
            lifetime_survives_rollback: true,
        },
    )
    .current_at(wall)
    .is_ok_and(|report| report.grants_access())
}

#[test]
fn a_valid_entitlement_grants_access() {
    assert!(grants(Some(LICENSE_TOKEN.to_string()), NOW));
}

#[test]
fn an_expired_entitlement_grants_nothing() {
    assert!(!grants(Some(LICENSE_TOKEN.to_string()), 10_000_000_000));
}

#[test]
fn a_tampered_entitlement_grants_nothing() {
    assert!(!grants(Some(format!("f{}", &LICENSE_TOKEN[1..])), NOW));
}

#[test]
fn a_missing_entitlement_grants_nothing() {
    assert!(!grants(None, NOW));
}
