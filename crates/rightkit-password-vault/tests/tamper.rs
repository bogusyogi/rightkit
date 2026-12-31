//! Someone who can write the vault file must not be able to change what it says without the unlock failing
//! (findings S5, S6), a replaced root key must open nothing (S8), and a weak or unconfirmed password is refused
//! (the C1 floor, S7). Synthetic data only, through the public API.

use std::collections::BTreeMap;

use rightkit_password_vault::{Error, ItemDraft, ItemKind, KdfParams, Result, SecretString, Vault};
use serde_json::{json, Value};

const PASSWORD: &str = "correct horse battery staple";

fn login(collection: &str, id: Option<String>, title: &str) -> ItemDraft {
    ItemDraft {
        id,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: title.to_string(),
        username: None,
        origins: vec!["https://example.test".into()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".to_string(),
            SecretString::new("synthetic-secret".into()),
        )]),
        meta: None,
        keep_history: true,
    }
}

/// A vault with a live item, an item with one earlier revision, and a deleted item.
fn seeded() -> Result<Vault> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Work", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let kept = vault.save(login(&collection, None, "Kept"), 1_000)?;
    vault.save(login(&collection, Some(kept.id), "Kept, edited"), 2_000)?;
    let gone = vault.save(login(&collection, None, "Gone"), 3_000)?;
    vault.delete_at(&gone.id, 4_000)?;
    Ok(vault)
}

fn file_of(vault: &Vault) -> Result<Value> {
    serde_json::from_slice(&vault.to_bytes()?).map_err(|_| Error::Format("test file"))
}

fn open(file: &Value) -> Result<Vault> {
    let bytes = serde_json::to_vec(file).map_err(|_| Error::Format("test file"))?;
    Vault::open_from_bytes(&bytes)
}

/// Every edit is refused: by the structural checks on open, or by the password unlock and the root key unlock.
fn refused(original: &Value, what: &str, edit: impl FnOnce(&mut Value)) -> Result<()> {
    let mut vault = open(original)?;
    vault.unlock(PASSWORD)?;
    let root = vault.export_root_key()?;
    let mut damaged = original.clone();
    edit(&mut damaged);
    assert_ne!(&damaged, original, "{what}: the edit changed nothing");
    let Ok(mut by_password) = open(&damaged) else {
        return Ok(());
    };
    assert!(
        by_password.unlock(PASSWORD).is_err(),
        "{what}: opened with the password"
    );
    let mut by_root = open(&damaged)?;
    assert!(
        by_root.unlock_with_root_key(root).is_err(),
        "{what}: opened with the root key"
    );
    assert!(!by_root.is_unlocked());
    Ok(())
}

fn revisions(file: &mut Value, item: usize) -> Option<&mut Vec<Value>> {
    file["items"][item]["revisions"].as_array_mut()
}

#[test]
fn a_changed_header_fails_every_unlock_path() -> Result<()> {
    let original = file_of(&seeded()?)?;
    refused(&original, "more memory", |f| {
        f["kdf"]["memory_kib"] = json!(128 * 1024)
    })?;
    refused(&original, "more passes", |f| {
        f["kdf"]["iterations"] = json!(3)
    })?;
    refused(&original, "another salt", |f| {
        f["salt"] = json!("00".repeat(16))
    })?;
    refused(&original, "unknown suite", |f| f["suite"] = json!(9))?;
    refused(&original, "older format", |f| {
        f["format"] = json!("rightkit-password-vault/2")
    })?;
    refused(&original, "no integrity value", |f| {
        if let Some(map) = f.as_object_mut() {
            map.remove("integrity");
        }
    })?;
    refused(&original, "an added field", |f| f["planted"] = json!(1))?;
    Ok(())
}

#[test]
fn changed_revision_flags_and_removed_or_swapped_records_fail_the_unlock() -> Result<()> {
    let original = file_of(&seeded()?)?;
    let item_count = original["items"].as_array().map_or(0, Vec::len);
    assert_eq!(item_count, 2);
    for item in 0..item_count {
        for (field, value) in [
            ("updated_at", json!(9_999)),
            ("parents", json!(["rev_00000000000000000000000000000000"])),
            ("tombstone", json!(true)),
            ("purge_after", json!(1)),
            ("n", json!(50)),
        ] {
            let mut changed = original.clone();
            let last = revisions(&mut changed, item).map_or(0, |r| r.len() - 1);
            if changed["items"][item]["revisions"][last][field] == value {
                continue;
            }
            refused(&original, field, |f| {
                f["items"][item]["revisions"][last][field] = value
            })?;
        }
    }
    refused(&original, "an item removed", |f| {
        if let Some(items) = f["items"].as_array_mut() {
            items.remove(0);
        }
        // With its manifest entry too: the sealed value covers the manifest.
        if let Some(manifest) = f["manifest"].as_object_mut() {
            let first = manifest.keys().next().cloned();
            if let Some(id) = first {
                manifest.remove(&id);
            }
        }
    })?;
    refused(&original, "a tombstone dropped to revive an item", |f| {
        if let Some(r) = revisions(f, 1) {
            r.pop();
        }
    })?;

    // An older copy of one item, put back into the newer file.
    let mut vault = open(&original)?;
    vault.unlock(PASSWORD)?;
    let id = vault.list()?.remove(0).id;
    let collection = vault.collection_of(&id)?;
    vault.save(login(&collection, Some(id), "Kept, edited again"), 5_000)?;
    let newer = file_of(&vault)?;
    let old_item = original["items"][0].clone();
    refused(&newer, "an old revision swapped in", |f| {
        f["items"][0] = old_item
    })?;
    Ok(())
}

#[test]
fn a_tombstone_from_another_device_is_authenticated_itself() -> Result<()> {
    let mut here = seeded()?;
    let id = here.list()?.remove(0).id;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock(PASSWORD)?;
    let revision = here.delete_at(&id, 6_000)?;
    let envelope = here.export_revision(&id, &revision)?;
    let mut map: Value = serde_json::from_slice(&envelope.to_bytes()?)
        .map_err(|_| Error::Format("test envelope"))?;
    for (field, value) in [
        ("purge_after", json!(6_001)),
        ("updated_at", json!(1)),
        ("item", json!("item_00000000000000000000000000000000")),
    ] {
        let mut damaged = map.clone();
        damaged[field] = value;
        let bytes = serde_json::to_vec(&damaged).map_err(|_| Error::Format("test envelope"))?;
        let parsed = rightkit_password_vault::RevisionEnvelope::from_bytes(&bytes)?;
        assert!(there.import_revision(&parsed, 7_000).is_err(), "{field}");
    }
    map["suite"] = json!(9);
    let bytes = serde_json::to_vec(&map).map_err(|_| Error::Format("test envelope"))?;
    assert!(rightkit_password_vault::RevisionEnvelope::from_bytes(&bytes).is_err());
    there.import_revision(&envelope, 7_000)?;
    assert!(there.get(&id).is_err());
    Ok(())
}

#[test]
fn a_rotated_root_refuses_the_old_one_and_its_new_writes_are_closed_to_it() -> Result<()> {
    let mut vault = seeded()?;
    let before = vault.to_bytes()?;
    let old_root = vault.export_root_key()?;
    vault.rotate_root()?;
    let collection = vault.collections()?.remove(0).id;
    vault.save(login(&collection, None, "After the revocation"), 8_000)?;
    let mut with_old = Vault::open_from_bytes(&vault.to_bytes()?)?;
    assert!(with_old.unlock_with_root_key(old_root).is_err());
    // The copy taken before the rotation still opens: rotation cannot recall it.
    let mut kept_copy = Vault::open_from_bytes(&before)?;
    kept_copy.unlock(PASSWORD)?;
    assert_eq!(kept_copy.list()?.len(), 1);
    Ok(())
}

#[test]
fn a_weak_password_is_refused_and_a_change_needs_the_current_one() -> Result<()> {
    assert!(matches!(
        Vault::create_in_memory("Password123!", "Work", KdfParams::minimum()),
        Err(Error::Invalid {
            what: "password",
            ..
        })
    ));
    let mut vault = Vault::create_in_memory(PASSWORD, "Work", KdfParams::minimum())?;
    let previous_key = vault.master_keys().map(|k| k.proof_public_key());
    assert!(vault.change_password(PASSWORD, "Password123!").is_err());
    assert!(matches!(
        vault.change_password("not the current password", "violet anchor pudding 41"),
        Err(Error::UnlockFailed)
    ));
    let change = vault.change_password(PASSWORD, "violet anchor pudding 41")?;
    assert_eq!(Some(change.previous.proof_public_key()), previous_key);
    assert_ne!(
        vault.master_keys().map(|k| k.proof_public_key()),
        previous_key
    );
    let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
    assert!(reopened.unlock(PASSWORD).is_err());
    reopened.unlock("violet anchor pudding 41")?;
    Ok(())
}

#[test]
fn one_password_typed_two_ways_opens_one_vault() -> Result<()> {
    let composed = "\u{e9}t\u{e9} anchor pudding violet";
    let decomposed = "e\u{301}te\u{301} anchor pudding violet";
    let vault = Vault::create_in_memory(composed, "Work", KdfParams::minimum())?;
    let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
    reopened.unlock(decomposed)?;
    Ok(())
}

#[test]
fn a_damaged_vault_opened_with_the_right_password_is_not_called_a_wrong_password() -> Result<()> {
    let mut damaged = file_of(&seeded()?)?;
    let header = damaged.as_object_mut().ok_or(Error::Format("test file"))?;
    header.insert("planted".to_string(), json!(1));
    let mut vault = open(&damaged)?;
    assert!(matches!(
        vault.unlock("not the current password"),
        Err(Error::UnlockFailed)
    ));
    assert!(matches!(
        vault.unlock(PASSWORD),
        Err(Error::Format("damaged"))
    ));
    assert!(!vault.is_unlocked());
    Ok(())
}
