use super::*;
use crate::{ItemDraft, ItemKind, SecretString};
use std::collections::BTreeMap;

fn draft(collection: &str, id: Option<String>) -> ItemDraft {
    ItemDraft {
        id,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: "Synthetic login".into(),
        username: None,
        origins: vec!["https://selected.test".into()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".to_string(),
            SecretString::new("synthetic-test-password".into()),
        )]),
        meta: None,
        keep_history: true,
    }
}

// rk-test: contract
#[test]
fn selected_snapshot_reads_the_same_revision_without_changing_the_source() -> Result<()> {
    let mut source = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = source.collections()?.remove(0).id;
    let _ = source.save(draft(&collection, None), 1)?;
    let item = source.save(draft(&collection, None), 2)?;
    let _ = source.save(draft(&collection, None), 3)?;
    let bytes = source.to_bytes()?;
    let mut selected = super::VaultItemReader::read(bytes.as_slice(), &item.id)?;
    assert_eq!(selected.account(), source.account());
    assert!(matches!(selected.summary(), Err(Error::Locked)));
    selected.unlock("correct horse")?;
    assert_eq!(selected.summary()?.title, source.get(&item.id)?.title);
    assert_eq!(selected.summary()?.revision, source.get(&item.id)?.revision);
    assert!(
        selected.vault.reveal(&item.id, "password")?.expose()
            == source.reveal(&item.id, "password")?.expose()
    );
    selected.lock();
    assert!(matches!(
        selected.vault.reveal(&item.id, "password"),
        Err(Error::Locked)
    ));
    assert_eq!(source.to_bytes()?, bytes);
    Ok(())
}

// rk-test: contract
#[test]
fn selected_snapshot_refuses_a_duplicate_or_malformed_unselected_record() -> Result<()> {
    let mut source = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = source.collections()?.remove(0).id;
    let selected = source.save(draft(&collection, None), 1)?;
    let _ = source.save(draft(&collection, None), 2)?;
    let bytes = source.to_bytes()?;
    let original: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| Error::Format("test file"))?;
    let other = original["items"][1].clone();
    let mut duplicate = original.clone();
    duplicate["items"]
        .as_array_mut()
        .ok_or(Error::Format("test items"))?
        .push(other);
    let mut malformed = original;
    malformed["items"][1]["revisions"] = serde_json::json!([]);
    for damaged in [duplicate, malformed] {
        let serialized = serde_json::to_vec(&damaged).map_err(|_| Error::Format("test file"))?;
        assert!(Vault::open_from_bytes(&serialized).is_err());
        assert!(matches!(
            super::VaultItemReader::read(serialized.as_slice(), &selected.id),
            Err(Error::Format(_))
        ));
    }
    Ok(())
}

// rk-test: contract
#[test]
fn selected_snapshot_never_selects_a_tombstone_or_trailing_object() -> Result<()> {
    let mut source = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = source.collections()?.remove(0).id;
    let item = source.save(draft(&collection, None), 1)?;
    let _ = source.delete_at(&item.id, 2)?;
    let mut bytes = source.to_bytes()?;
    let mut selected = super::VaultItemReader::read(bytes.as_slice(), &item.id)?;
    selected.unlock("correct horse")?;
    assert!(matches!(
        selected.vault.reveal(&item.id, "password"),
        Err(Error::Unknown("item"))
    ));
    assert!(matches!(
        super::VaultItemReader::read(bytes.as_slice(), "not-in-this-vault"),
        Err(Error::Unknown("item"))
    ));
    bytes.extend_from_slice(b"{}");
    assert!(matches!(
        super::VaultItemReader::read(bytes.as_slice(), &item.id),
        Err(Error::Format(_))
    ));
    Ok(())
}
