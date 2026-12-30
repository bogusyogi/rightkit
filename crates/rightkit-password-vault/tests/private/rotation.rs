use super::*;

const PASSWORD: &str = "correct horse battery";

fn note(collection: &str, text: &str) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind: ItemKind::Note,
        title: "Note".into(),
        username: None,
        origins: Vec::new(),
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([("note".to_string(), SecretString::new(text.into()))]),
        meta: None,
        keep_history: true,
    }
}

#[test]
fn a_rotated_root_leaves_the_old_root_nothing_and_keeps_the_password() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let work = vault.add_collection("Work")?.id;
    let away = vault.save(note(&work, "away"), 1)?;
    let item = vault.save(note(&collection, "kept"), 1)?;
    vault.set_local_record("settings", Some(b"local"))?;
    let detached = vault.detached_copy(&work)?;
    vault.remove_collection(&work, &detached)?;
    let old_root = copy(&vault.keys()?.root)?;

    let rotation = vault.rotate_root()?;
    assert_eq!(rotation.items, vec![item.id.clone()]);
    assert_eq!(rotation.epochs, vec![(collection.clone(), 2)]);
    for id in &rotation.items {
        vault.reseal(id, 2)?;
    }

    let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
    assert!(reopened.unlock_with_root(old_root).is_err());
    reopened.unlock(PASSWORD)?;
    assert_eq!(reopened.reveal(&item.id, "note")?.expose(), "kept");
    assert_eq!(reopened.primary_live_epoch(&item.id)?, 2);
    assert_eq!(
        reopened
            .local_record("settings")?
            .as_deref()
            .map(Vec::as_slice),
        Some(&b"local"[..])
    );
    // A collection taken off before the rotation still comes back.
    reopened.attach_collection(&detached)?;
    assert_eq!(reopened.reveal(&away.id, "note")?.expose(), "away");
    Ok(())
}

#[test]
fn rotating_after_a_root_key_unlock_needs_the_password() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let root = copy(&vault.keys()?.root)?;
    vault.lock();
    vault.unlock_with_root(root)?;
    assert!(vault.rotate_root().is_err());
    assert!(vault.confirm_password("not the password").is_err());
    vault.confirm_password(PASSWORD)?;
    vault.rotate_root()?;
    Ok(())
}

#[test]
fn a_local_record_is_bound_to_its_name() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    vault.set_local_record("a", Some(b"one"))?;
    let records = vault.file.extra.get_mut(LOCAL_RECORDS);
    if let Some(records) = records.and_then(serde_json::Value::as_object_mut) {
        if let Some(value) = records.get("a").cloned() {
            records.insert("b".into(), value);
        }
    }
    assert!(vault.local_record("a")?.is_some());
    assert!(matches!(
        vault.local_record("b"),
        Err(Error::Authentication)
    ));
    vault.set_local_record("a", None)?;
    assert!(vault.local_record("a")?.is_none());
    Ok(())
}

#[test]
fn a_collection_leaves_the_file_and_comes_back() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let work = vault.add_collection("Work")?.id;
    let item = vault.save(note(&work, "away"), 1)?;
    let stale = vault.detached_copy(&work)?;
    vault.save(note(&work, "later"), 2)?;
    assert!(matches!(
        vault.remove_collection(&work, &stale),
        Err(Error::Conflict)
    ));
    let copy = vault.detached_copy(&work)?;
    vault.remove_collection(&work, &copy)?;
    let bytes = vault.to_bytes()?;
    assert!(!String::from_utf8_lossy(&bytes).contains(&work));
    assert!(vault.get(&item.id).is_err());
    assert_eq!(vault.attach_collection(&copy)?.items, 2);
    assert_eq!(vault.reveal(&item.id, "note")?.expose(), "away");
    let personal = vault.collections()?.remove(0).id;
    let copy = vault.detached_copy(&personal)?;
    let mut other = Vault::create_in_memory(PASSWORD, "Other", KdfParams::minimum())?;
    assert!(other.attach_collection(&copy).is_err());
    Ok(())
}
