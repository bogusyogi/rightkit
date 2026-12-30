//! The sealed vault (format 3) as whoever holds it can rewrite it: contract C5, and the floor of C1. The same bytes
//! are what a recovery or a new device is handed by the server. Made-up data only.

use std::collections::BTreeMap;

use rightkit_password_vault::{
    ItemDraft, ItemKind, KdfParams, RecoveryMethod, Result, RootKey, SecretString, Vault,
};
use serde_json::{json, Value};

const PASSWORD: &str = "made-up passphrase for tests 42";

struct Kit {
    vault: Vault,
    collection: String,
}

fn kit() -> Result<Kit> {
    let params = KdfParams {
        iterations: 3,
        ..KdfParams::minimum()
    };
    let vault = Vault::create_in_memory(PASSWORD, "Personal", params)?;
    let collection = vault.collections()?.remove(0).id;
    Ok(Kit { vault, collection })
}

impl Kit {
    fn save(&mut self, title: &str, now: u64) -> Result<String> {
        let draft = ItemDraft {
            id: None,
            collection: self.collection.clone(),
            kind: ItemKind::Password,
            title: title.into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([(
                "password".to_string(),
                SecretString::new("made-up-secret".into()),
            )]),
            meta: None,
            keep_history: true,
        };
        Ok(self.vault.save(draft, now)?.id)
    }

    fn json(&self) -> Value {
        let bytes = self.vault.to_bytes().unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    /// What Touch ID, Face ID, Hello or a passkey unlock holds.
    fn device_key(&self) -> Result<RootKey> {
        self.vault.export_root_key()
    }
}

fn open(file: &Value) -> Result<Vault> {
    Vault::open_from_bytes(file.to_string().as_bytes())
}

const PRF: [u8; 32] = [5; 32];
const CODE: &[u8] = b"RPR10123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Refused on every unlock path: password, device key, recovery code, recovery passkey. `Err` only if the test
/// itself cannot run.
fn refused(file: &Value, kit: &Kit) -> Result<bool> {
    let by_password = open(file)
        .and_then(|mut vault| vault.unlock(PASSWORD))
        .is_err();
    let key = kit.device_key()?;
    let on_device = open(file)
        .and_then(|mut vault| vault.unlock_with_root_key(key))
        .is_err();
    let mut recovered = false;
    for (method, secret) in [
        (RecoveryMethod::Code, CODE),
        (RecoveryMethod::PasskeyPrf, &PRF[..]),
    ] {
        let wrap = kit.vault.recovery_wrap(method, secret)?;
        recovered |= open(file)
            .and_then(|mut vault| vault.unlock_with_recovery(secret, &wrap))
            .is_ok();
    }
    Ok(by_password && on_device && !recovered)
}

#[test]
fn the_untouched_file_opens_both_ways() -> Result<()> {
    let kit = kit()?;
    let mut by_password = open(&kit.json())?;
    by_password.unlock(PASSWORD)?;
    let mut on_device = open(&kit.json())?;
    on_device.unlock_with_root_key(kit.device_key()?)?;
    Ok(())
}

#[test]
fn changed_kdf_settings_or_salt_open_neither_way() -> Result<()> {
    let kit = kit()?;
    // Lower but still allowed, higher, and another salt.
    for (at, value) in [
        ("iterations", json!(2)),
        ("lanes", json!(2)),
        ("memory_kib", json!(128 * 1024)),
    ] {
        let mut file = kit.json();
        file["kdf"][at] = value;
        assert!(refused(&file, &kit)?, "{at}");
    }
    let mut file = kit.json();
    file["salt"] = json!("00".repeat(16));
    assert!(refused(&file, &kit)?, "salt");
    Ok(())
}

#[test]
fn kdf_memory_below_64_mib_is_not_read() -> Result<()> {
    let kit = kit()?;
    for memory in [1024, 19 * 1024, 64 * 1024 - 1] {
        let mut file = kit.json();
        file["kdf"]["memory_kib"] = json!(memory);
        assert!(open(&file).is_err(), "{memory}");
    }
    Ok(())
}

#[test]
fn an_unknown_suite_or_an_older_format_is_not_read() -> Result<()> {
    let kit = kit()?;
    for (at, value) in [
        ("suite", json!(2)),
        ("suite", json!(0)),
        ("format", json!("rightkit-password-vault/2")),
        ("format", json!("rightkit-password-vault/99")),
    ] {
        let mut file = kit.json();
        assert!(!file[at].is_null(), "the file's shape changed");
        file[at] = value;
        assert!(open(&file).is_err(), "{at}");
    }
    Ok(())
}

#[test]
fn another_vaults_root_key_or_integrity_value_is_refused() -> Result<()> {
    let mine = kit()?;
    let other = kit()?;
    for at in ["root_key", "integrity"] {
        let mut file = mine.json();
        assert!(!file[at].is_null(), "the file's shape changed");
        file[at] = other.json()[at].clone();
        assert!(refused(&file, &mine)?, "{at}");
    }
    let mut file = mine.json();
    if let Some(map) = file.as_object_mut() {
        map.remove("integrity");
    }
    assert!(refused(&file, &mine)?, "no integrity value");
    Ok(())
}

#[test]
fn a_secret_moved_from_one_item_to_another_is_refused() -> Result<()> {
    let mut kit = kit()?;
    kit.save("first", 1)?;
    kit.save("second", 2)?;
    let mut file = kit.json();
    let donor = file["items"][1]["revisions"][0]["body"].clone();
    assert!(donor.is_object(), "the file's shape changed");
    file["items"][0]["revisions"][0]["body"] = donor;
    assert!(refused(&file, &kit)?);
    Ok(())
}

/// The attacker knows the layout: the manifest goes back with the items.
#[test]
fn a_deleted_item_put_back_from_an_old_copy_is_refused() -> Result<()> {
    let mut kit = kit()?;
    let id = kit.save("first", 1)?;
    let before = kit.json();
    kit.vault.delete_at(&id, 2)?;
    let mut file = kit.json();
    file["items"] = before["items"].clone();
    assert!(refused(&file, &kit)?, "items alone");
    assert!(before["manifest"].is_object(), "the file's shape changed");
    file["manifest"] = before["manifest"].clone();
    assert!(refused(&file, &kit)?, "items and manifest");
    Ok(())
}

#[test]
fn a_removed_item_is_noticed_on_unlock() -> Result<()> {
    let mut kit = kit()?;
    kit.save("first", 1)?;
    let mut file = kit.json();
    file["items"] = json!([]);
    assert!(refused(&file, &kit)?, "item alone");
    file["manifest"] = json!({});
    assert!(refused(&file, &kit)?, "item and manifest entry");
    Ok(())
}

#[test]
fn a_changed_revision_time_is_refused() -> Result<()> {
    let mut kit = kit()?;
    kit.save("first", 1)?;
    let mut file = kit.json();
    let time = &mut file["items"][0]["revisions"][0]["updated_at"];
    assert!(time.is_u64(), "the file's shape changed");
    *time = json!(999_999);
    assert!(refused(&file, &kit)?);
    Ok(())
}

/// Contract C5: changing the master password needs the current one and replaces the Worker proof key.
#[test]
fn a_new_master_password_needs_the_old_one_and_retires_its_proof_key() -> Result<()> {
    let mut kit = kit()?;
    let next = "another made-up passphrase 77";
    let registered = |vault: &Vault| vault.master_keys().map(|k| k.proof_public_key());
    let old = registered(&kit.vault);
    assert!(old.is_some());
    assert!(kit
        .vault
        .change_password("not the current passphrase 1", next)
        .is_err());
    assert_eq!(registered(&kit.vault), old);
    kit.vault.change_password(PASSWORD, next)?;
    assert_ne!(registered(&kit.vault), old);
    assert!(open(&kit.json())?.unlock(PASSWORD).is_err());
    Ok(())
}

/// Contract C5: after a revocation rotates the root key, the revoked device's copy of the old one opens nothing new.
#[test]
fn a_rotated_root_key_shuts_out_the_old_one() -> Result<()> {
    let mut kit = kit()?;
    let held_by_revoked_device = kit.device_key()?;
    kit.vault.rotate_root()?;
    kit.save("written after the revocation", 2)?;
    assert!(open(&kit.json())?
        .unlock_with_root_key(held_by_revoked_device)
        .is_err());
    Ok(())
}

/// R9: the recovery wraps are stored by the host, so whoever holds the host can offer any of them.
#[test]
fn a_foreign_altered_or_stale_recovery_wrap_opens_nothing() -> Result<()> {
    let mut mine = kit()?;
    let other = kit()?;
    let good = mine.vault.recovery_wrap(RecoveryMethod::PasskeyPrf, &PRF)?;
    open(&mine.json())?.unlock_with_recovery(&PRF, &good)?;

    let foreign = other
        .vault
        .recovery_wrap(RecoveryMethod::PasskeyPrf, &PRF)?;
    assert!(open(&mine.json())?
        .unlock_with_recovery(&PRF, &foreign)
        .is_err());
    let mut wrong_secret = PRF;
    wrong_secret[0] ^= 1;
    assert!(open(&mine.json())?
        .unlock_with_recovery(&wrong_secret, &good)
        .is_err());

    let mut altered = serde_json::to_value(&good).unwrap_or(Value::Null);
    assert!(altered["suite"].is_u64(), "the wrap's shape changed");
    altered["suite"] = json!(9);
    let altered = serde_json::from_value(altered).ok();
    assert!(altered.is_some_and(|wrap| open(&mine.json())
        .and_then(|mut vault| vault.unlock_with_recovery(&PRF, &wrap))
        .is_err()));

    mine.vault.rotate_root()?;
    assert!(open(&mine.json())?
        .unlock_with_recovery(&PRF, &good)
        .is_err());
    Ok(())
}
