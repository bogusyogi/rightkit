use super::*;

fn draft(collection: &str, id: Option<String>) -> ItemDraft {
    ItemDraft {
        id,
        collection: collection.to_string(),
        kind: ItemKind::Password,
        title: "Synthetic login".into(),
        username: None,
        origins: Vec::new(),
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".to_string(),
            SecretString::new("synthetic-password-1".into()),
        )]),
        meta: None,
        keep_history: true,
    }
}

/// The envelope as the JSON object a transport carries, so a test can add or remove one part.
fn as_map(envelope: &RevisionEnvelope) -> Result<serde_json::Map<String, serde_json::Value>> {
    match serde_json::from_slice(&envelope.to_bytes()?) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        _ => Err(Error::Format("test envelope")),
    }
}

fn as_bytes(map: serde_json::Map<String, serde_json::Value>) -> Result<Vec<u8>> {
    serde_json::to_vec(&map).map_err(|_| Error::Format("test envelope"))
}

#[test]
fn an_item_moved_on_another_device_moves_here_and_takes_later_changes() -> Result<()> {
    let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let personal = here.collections()?.remove(0).id;
    let work = here.add_collection("Work")?.id;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let item = here.save(draft(&personal, None), 1)?.id;
    let mut sent = Vec::new();
    for (at, collection, password) in [
        (2, &personal, "synthetic-password-1"),
        (3, &work, "synthetic-password-1"),
        (4, &work, "synthetic-password-2"),
    ] {
        let mut next = draft(collection, Some(item.clone()));
        next.secrets.insert(
            "password".to_string(),
            SecretString::new(password.to_string()),
        );
        here.save(next, at)?;
        let head = here.primary_revision(&item)?;
        sent.push(here.export_revision(&item, &head)?);
    }
    let [before, moved, after] = sent.as_slice() else {
        return Err(Error::Format("test envelopes"));
    };
    there.import_revision(before, 5)?;
    // Not following the head held there, so not a move it can place.
    assert!(there.import_revision(after, 5).is_err());
    there.import_revision(moved, 5)?;
    there.import_revision(after, 5)?;
    assert_eq!(there.collection_of(&item)?, work);
    assert!(there.conflicts()?.is_empty());
    assert!(there.reveal(&item, "password")?.expose() == "synthetic-password-2");
    // A revision from before the move changes nothing when it comes again.
    there.import_revision(before, 6)?;
    assert_eq!(there.collection_of(&item)?, work);
    Ok(())
}

#[test]
fn a_tombstone_carries_no_key_and_no_payload() -> Result<()> {
    let mut vault = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let first = vault.save(draft(&collection, None), 1_000)?;
    let second = vault.save(draft(&collection, Some(first.id.clone())), 2_000)?;
    let live_revision = vault.heads(&second.id)?.remove(0).revision;
    let live = as_map(&vault.export_revision(&second.id, &live_revision)?)?;
    let tombstone_revision = vault.delete_at(&second.id, 3_000)?;
    let tombstone = as_map(&vault.export_revision(&second.id, &tombstone_revision)?)?;

    assert!(RevisionEnvelope::from_bytes(&as_bytes(live.clone())?).is_ok());
    assert!(RevisionEnvelope::from_bytes(&as_bytes(tombstone.clone())?)?.is_tombstone());

    // A tombstone that still carries the live revision's key or body is refused.
    for part in ["key", "body"] {
        let mut map = tombstone.clone();
        map.insert(part.to_string(), live[part].clone());
        assert!(
            RevisionEnvelope::from_bytes(&as_bytes(map)?).is_err(),
            "a tombstone with its {part}"
        );
    }
    // A tombstone needs a parent.
    let mut no_parent = tombstone.clone();
    no_parent.insert("parents".to_string(), serde_json::json!([]));
    assert!(RevisionEnvelope::from_bytes(&as_bytes(no_parent)?).is_err());
    // A live revision without its sealed key is refused, and the tombstone flag cannot be set on it.
    let mut no_key = live.clone();
    no_key.remove("key");
    assert!(RevisionEnvelope::from_bytes(&as_bytes(no_key)?).is_err());
    let mut flagged = live.clone();
    flagged.insert("tombstone".to_string(), serde_json::json!(true));
    assert!(RevisionEnvelope::from_bytes(&as_bytes(flagged)?).is_err());
    Ok(())
}
