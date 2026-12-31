use super::*;
use crate::{KdfParams, Vault};

const PASSWORD: &str = "correct horse battery staple";

#[test]
fn the_password_protects_only_where_no_fingerprint_can_be_used() {
    let usable = Some(Protection::BiometryCurrentSet);
    assert_eq!(protection_for(Fingerprint::Usable), usable);
    let absent = Some(Protection::UserPresence);
    assert_eq!(protection_for(Fingerprint::Absent), absent);
    // A reader that is only away chooses nothing.
    assert_eq!(protection_for(Fingerprint::NotNow), None);
    assert!(matches!(
        enrol_protection(Fingerprint::NotNow),
        Err(DeviceError::Unavailable)
    ));
    for (mechanism, protection, method) in [
        ("secure-enclave", Protection::BiometryCurrentSet, "touch_id"),
        ("secure-enclave", Protection::UserPresence, "mac_password"),
        ("windows-hello", Protection::BiometryCurrentSet, "hello"),
        ("none", Protection::BiometryCurrentSet, "none"),
    ] {
        assert_eq!(Method::of(mechanism, protection).as_str(), method);
    }
}

#[test]
fn a_record_without_a_protection_is_a_fingerprint_one() -> Result<(), serde_json::Error> {
    let old: Record = serde_json::from_str(
        r#"{"format":"f","account":"a","mechanism":"secure-enclave","blob":"00"}"#,
    )?;
    assert_eq!(old.method(), Method::TouchId);
    let password: Record = serde_json::from_str(
        r#"{"format":"f","account":"a","mechanism":"secure-enclave","blob":"00","protection":"user-presence"}"#,
    )?;
    assert_eq!(password.method(), Method::MacPassword);
    Ok(())
}

/// The OS key cannot run here, so this starts where it ends: the root it released, against the vault file (S5, S6).
#[test]
fn a_released_root_opens_only_the_untampered_vault_of_that_root(
) -> Result<(), Box<dyn std::error::Error>> {
    let namespace = Namespace::new("app.example.device-test")?;
    let dir = std::env::temp_dir().join(format!("rkpv-device-{}", std::process::id()));
    let path = dir.join("vault.rkpv");
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let device = DeviceUnlock::new(&namespace, &path, vault.account())?;
    let root = vault.export_root()?;
    let file: serde_json::Value = serde_json::from_slice(&vault.to_bytes()?)?;
    let opened =
        |file: &serde_json::Value, root: Key| -> Result<bool, Box<dyn std::error::Error>> {
            let mut vault = Vault::open_from_bytes(&serde_json::to_vec(file)?)?;
            Ok(device.open(&mut vault, root).is_ok() && vault.is_unlocked())
        };
    assert!(opened(&file, root.copy())?);
    for (field, value) in [
        ("salt", serde_json::json!("00".repeat(16))),
        (
            "kdf",
            serde_json::json!({ "memory_kib": 131_072, "iterations": 2, "lanes": 1 }),
        ),
        ("manifest", serde_json::json!({ "item_x": "00" })),
    ] {
        let mut damaged = file.clone();
        damaged[field] = value;
        assert!(!opened(&damaged, root.copy())?, "{field}");
    }
    vault.rotate_root()?;
    let rotated: serde_json::Value = serde_json::from_slice(&vault.to_bytes()?)?;
    assert!(!opened(&rotated, root.copy())?);
    Ok(())
}
