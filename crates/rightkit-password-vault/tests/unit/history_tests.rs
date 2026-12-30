use rightkit_password_vault::*;
use std::collections::BTreeMap;

const MAX_SYNCED_BODY_BYTES: usize = 250 * 1024;

fn vault() -> Result<(Vault, String)> {
    let vault = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    Ok((vault, collection))
}

fn login(collection: &str, password: &str) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: "Example".into(),
        username: Some("ada".into()),
        origins: vec!["https://example.com".into()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([("password".to_string(), SecretString::new(password.into()))]),
        meta: None,
        keep_history: true,
    }
}

#[test]
fn two_edits_between_syncs_replace_the_other_devices_revision() -> Result<()> {
    let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = here.collections()?.remove(0).id;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let item = here.save(login(&collection, "first"), 1)?.id;
    let shared = here.primary_revision(&item)?;
    let first = here.export_revision(&item, &shared)?;
    there.import_revision(&first, 2)?;

    for (at, password) in [(3, "second"), (4, "third")] {
        let mut draft = login(&collection, password);
        draft.id = Some(item.clone());
        here.save(draft, at)?;
    }
    let head = here.primary_revision(&item)?;
    assert!(here.export_superseding(&item, &[head]).is_err());
    let newest = here.export_superseding(&item, std::slice::from_ref(&shared))?;
    assert_eq!(newest.parents(), [shared]);
    there.import_revision(&newest, 5)?;
    assert!(there.conflicts()?.is_empty());
    assert!(there.reveal(&item, "password")?.expose() == "third");
    Ok(())
}

/// A vault holding revision one of an item, its collection, the item, that revision, and the ones written after it.
fn behind(edits: u64) -> Result<(Vault, String, String, String, Vec<RevisionEnvelope>)> {
    let (mut here, collection) = vault()?;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let item = here.save(login(&collection, "first"), 1)?.id;
    let shared = here.primary_revision(&item)?;
    there.import_revision(&here.export_revision(&item, &shared)?, 2)?;
    let mut later = Vec::new();
    for at in 0..edits {
        let mut draft = login(&collection, &format!("edit {at}"));
        draft.id = Some(item.clone());
        here.save(draft, 3 + at)?;
        let head = here.primary_revision(&item)?;
        later.push(here.export_revision(&item, &head)?);
    }
    Ok((there, collection, item, shared, later))
}

#[test]
fn a_revision_past_missing_ones_replaces_its_ancestor() -> Result<()> {
    for edits in [2, 3] {
        let (mut there, _, item, shared, later) = behind(edits)?;
        let [.., missing, newest] = later.as_slice() else {
            return Err(Error::Format("test envelopes"));
        };
        let only = [newest.revision().to_string()];
        there.import_revision_after(newest, 9, std::slice::from_ref(&shared))?;
        assert_eq!(there.head_ids(&item)?, only);
        assert!(there.conflicts()?.is_empty());
        // The missing parent turning up after all changes nothing, and the vault still opens.
        there.import_revision(missing, 10)?;
        assert_eq!(there.head_ids(&item)?, only);
        let mut reopened = Vault::open_from_bytes(&there.to_bytes()?)?;
        reopened.unlock("correct horse")?;
        assert_eq!(reopened.head_ids(&item)?, only);
    }
    Ok(())
}

#[test]
fn a_concurrent_edit_still_conflicts_past_missing_revisions() -> Result<()> {
    let (mut there, collection, item, shared, later) = behind(2)?;
    let mut mine = login(&collection, "mine");
    mine.id = Some(item.clone());
    there.save(mine, 8)?;
    let [.., newest] = later.as_slice() else {
        return Err(Error::Format("test envelopes"));
    };
    there.import_revision_after(newest, 9, std::slice::from_ref(&shared))?;
    assert_eq!(there.head_ids(&item)?.len(), 2);
    assert_eq!(there.conflicts()?.len(), 1);
    Ok(())
}

#[test]
fn an_edit_keeps_untouched_secrets_and_refuses_a_stale_revision() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let item = vault.save(login(&collection, "one"), 10)?;
    let patch = || ItemPatch {
        title: Some("Renamed".into()),
        ..ItemPatch::default()
    };
    let edited = vault.edit(&item.id, item.revision, patch(), 20)?;
    assert_eq!(edited.title, "Renamed");
    assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
    assert!(matches!(
        vault.edit(&item.id, item.revision, patch(), 30),
        Err(Error::Conflict)
    ));
    Ok(())
}

#[test]
fn a_version_can_be_revealed_restored_and_cleared() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let item = vault.save(login(&collection, "one"), 10)?;
    let mut patch = ItemPatch::default();
    patch
        .set_secrets
        .insert("password".into(), SecretString::new("two".into()));
    vault.edit(&item.id, item.revision, patch, 20)?;
    let versions = vault.versions(&item.id)?;
    assert_eq!(versions.len(), 1);
    let old = versions.first().ok_or(Error::Unknown("version"))?;
    assert_eq!(
        vault
            .reveal_version(&item.id, &old.revision, "password")?
            .expose(),
        "one"
    );
    vault.restore_version(&item.id, &old.revision.clone(), 30)?;
    assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
    assert_eq!(vault.versions(&item.id)?.len(), 2);
    vault.clear_history(&item.id, 40)?;
    assert!(vault.versions(&item.id)?.is_empty());
    assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
    Ok(())
}

#[test]
fn a_restore_never_brings_back_spent_codes_or_drops_a_file() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let mut first = login(&collection, "one");
    let codes = SecretString::new("aaaa\nbbbb\ncccc".into());
    first.secrets.insert("recovery_codes".into(), codes);
    let seed = SecretString::new("JBSWY3DPEHPK3PXP".into());
    first.secrets.insert("hotp_seed".into(), seed);
    first.fields.insert("hotp_counter".into(), "4".into());
    first.fields.insert("recovery_used".into(), "0".into());
    let item = vault.save(first, 10)?;
    let mut patch = ItemPatch {
        fields: Some(BTreeMap::from([
            ("hotp_counter".to_string(), "9".to_string()),
            ("recovery_used".to_string(), "0,1".to_string()),
        ])),
        ..ItemPatch::default()
    };
    for (name, value) in [("password", "two"), ("attachment.new", "sealed-key")] {
        let value = SecretString::new(value.into());
        patch.set_secrets.insert(name.into(), value);
    }
    vault.edit(&item.id, item.revision, patch, 20)?;
    let old = vault.versions(&item.id)?.remove(0).revision;
    let restored = vault.restore_version(&item.id, &old, 30)?;
    assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
    assert_eq!(
        restored.fields.get("hotp_counter").map(String::as_str),
        Some("9")
    );
    assert_eq!(
        restored.fields.get("recovery_used").map(String::as_str),
        Some("0,1")
    );
    assert_eq!(
        vault.reveal(&item.id, "attachment.new")?.expose(),
        "sealed-key"
    );
    Ok(())
}

#[test]
fn a_new_seed_and_new_codes_start_unused() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let mut first = login(&collection, "one");
    for (name, value) in [
        ("hotp_seed", "JBSWY3DPEHPK3PXP"),
        ("recovery_codes", "a1\nb2"),
    ] {
        let value = SecretString::new(value.into());
        first.secrets.insert(name.into(), value);
    }
    first.fields.insert("hotp_counter".into(), "57".into());
    first.fields.insert("recovery_used".into(), "0".into());
    let item = vault.save(first, 10)?;
    let codes = |text: &str| {
        let mut patch = ItemPatch::default();
        let text = SecretString::new(text.into());
        patch.set_secrets.insert("recovery_codes".into(), text);
        patch
    };
    let mut patch = codes("c3\nd4");
    let seed = SecretString::new("GEZDGNBVGY3TQOJQ".into());
    patch.set_secrets.insert("hotp_seed".into(), seed);
    let changed = vault.edit(&item.id, item.revision, patch, 20)?;
    assert_eq!(changed.fields.get("hotp_counter"), None);
    assert_eq!(changed.fields.get("recovery_used"), None);
    // The old codes again, in another order and with a new one: the spent one stays spent.
    let mut patch = codes("c3\nb2\na1");
    let seed = SecretString::new("jbsw y3dp ehpk 3pxp".into());
    patch.set_secrets.insert("hotp_seed".into(), seed);
    let back = vault.edit(&item.id, changed.revision, patch, 30)?;
    let field = |name: &str| back.fields.get(name).map(String::as_str);
    assert_eq!(field("recovery_used"), Some("2"));
    assert_eq!(field("hotp_counter"), Some("57"));
    Ok(())
}

#[test]
fn a_saved_item_always_fits_a_synced_revision() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let mut draft = login(&collection, "one");
    let note = SecretString::new("n".repeat(MAX_SYNCED_BODY_BYTES - 1024));
    draft.secrets.insert("note".into(), note);
    let item = vault.save(draft, 10)?;
    let head = vault.head_ids(&item.id)?.remove(0);
    let sent = vault.export_revision(&item.id, &head)?.to_bytes()?;
    assert!(sent.len() <= 512 * 1024, "{}", sent.len());
    let mut over = login(&collection, "one");
    let note = SecretString::new("n".repeat(MAX_SYNCED_BODY_BYTES));
    over.secrets.insert("note".into(), note);
    assert!(vault.save(over, 10).is_err());
    Ok(())
}

#[test]
fn history_is_bounded() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let mut item = vault.save(login(&collection, "0"), 1)?;
    for i in 1..30u64 {
        let mut patch = ItemPatch::default();
        patch
            .set_secrets
            .insert("password".into(), SecretString::new(i.to_string()));
        item = vault.edit(&item.id, item.revision, patch, i)?;
    }
    assert_eq!(vault.versions(&item.id)?.len(), MAX_VERSIONS);
    Ok(())
}

#[test]
fn a_trashed_item_is_absent_until_restored_and_purged_only_when_due() -> Result<()> {
    let (mut vault, collection) = vault()?;
    let item = vault.save(login(&collection, "one"), 10)?;
    vault.trash(&item.id, 20)?;
    assert!(vault.list()?.is_empty());
    assert!(vault.matches_for("https://example.com")?.is_empty());
    assert!(vault.get(&item.id).is_err());
    assert!(vault.reveal(&item.id, "password").is_err());
    assert_eq!(vault.collections()?.first().map(|c| c.items), Some(0));
    assert_eq!(vault.trashed()?.len(), 1);
    vault.untrash(&item.id, 30)?;
    assert_eq!(vault.reveal(&item.id, "password")?.expose(), "one");
    vault.trash(&item.id, 40)?;
    assert!(vault.purge_trash(41)?.is_empty());
    assert_eq!(
        vault.purge_trash(40 + TRASH_RETENTION_SECS)?,
        vec![item.id.clone()]
    );
    assert!(vault.trashed()?.is_empty());
    Ok(())
}
