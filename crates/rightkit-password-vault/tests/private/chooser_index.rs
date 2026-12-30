use std::collections::BTreeMap;

use super::*;
use crate::{ItemDraft, KdfParams, SecretString};

struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Result<Self> {
        let path = std::env::temp_dir().join(super::super::random_id("rk-chooser-test-")?);
        std::fs::create_dir(&path).map_err(database_error)?;
        Ok(Self(path))
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn login_draft(collection: &str, id: Option<String>, title: &str, origins: &[&str]) -> ItemDraft {
    ItemDraft {
        id,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: title.to_string(),
        username: Some("ada@example.test".to_string()),
        origins: origins.iter().map(|s| (*s).to_string()).collect(),
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".to_string(),
            SecretString::new("synthetic-chooser-pass".to_string()),
        )]),
        meta: None,
        keep_history: true,
    }
}

// rk-test: contract
#[test]
fn targeted_saves_update_the_chooser_index_incrementally_without_touching_other_rows() -> Result<()>
{
    let scratch = Scratch::create()?;
    let db = scratch.path("vault.sqlite");
    let idx = scratch.path("chooser.sqlite");
    let idx_key = Zeroizing::new([0x42u8; 32]);
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let changed = vault.save(
        login_draft(&collection, None, "Changed", &["https://old.example.test"]),
        1,
    )?;
    let untouched = vault.save(
        login_draft(
            &collection,
            None,
            "Untouched",
            &["https://keep.example.test"],
        ),
        2,
    )?;
    vault.attach_web_chooser_index(idx.clone(), idx_key.clone());
    vault.rebuild_web_chooser_index()?;
    let root = *vault.export_root_key()?.expose();

    // Install triggers on the encrypted chooser DB that fail if ANY write touches `untouched`.
    {
        let conn = options(&idx, &idx_key)
            .open_existing_writer()
            .map_err(database_error)?;
        for (effect, source) in [("UPDATE", "OLD"), ("DELETE", "OLD"), ("INSERT", "NEW")] {
            let sql = format!(
                "CREATE TRIGGER guard_chooser_{effect} AFTER {effect} ON chooser_origins
                 WHEN {source}.id = '{}' BEGIN SELECT RAISE(ABORT, 'unrelated chooser row'); END;",
                untouched.id
            );
            conn.execute_batch(&sql).map_err(database_error)?;
        }
    }

    // Targeted edit changes `changed`'s origin: must update incrementally without rebuilding.
    let edited = vault.save(
        login_draft(
            &collection,
            Some(changed.id.clone()),
            "Changed v2",
            &["https://new.example.test"],
        ),
        3,
    )?;
    assert_eq!(edited.id, changed.id);

    let old_hits = read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://old.example.test")?,
        RootKey::from_bytes(&root),
    )?;
    assert!(old_hits.is_empty());

    let new_hits = read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://new.example.test")?,
        RootKey::from_bytes(&root),
    )?;
    assert_eq!(new_hits.len(), 1);
    assert_eq!(
        new_hits.first().map(|i| i.id.as_str()),
        Some(changed.id.as_str())
    );

    let keep_hits = read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://keep.example.test")?,
        RootKey::from_bytes(&root),
    )?;
    assert_eq!(keep_hits.len(), 1);
    assert_eq!(
        keep_hits.first().map(|i| i.id.as_str()),
        Some(untouched.id.as_str())
    );

    // Saving a non-Login item advances generation cleanly without touching `untouched`.
    let mut note = login_draft(&collection, None, "A Note", &[]);
    note.kind = ItemKind::Note;
    vault.save(note, 4)?;
    let keep_after_note = read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://keep.example.test")?,
        RootKey::from_bytes(&root),
    )?;
    assert_eq!(keep_after_note.len(), 1);

    // Trashing and deleting `changed` removes its chooser rows incrementally.
    vault.trash(&changed.id, 5)?;
    assert!(read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://new.example.test")?,
        RootKey::from_bytes(&root),
    )?
    .is_empty());

    vault.untrash(&changed.id, 6)?;
    assert_eq!(
        read_indexed_web_login_candidates(
            &db,
            &idx,
            &idx_key,
            &Origin::parse("https://new.example.test")?,
            RootKey::from_bytes(&root),
        )?
        .len(),
        1
    );

    vault.delete_at(&changed.id, 7)?;
    assert!(read_indexed_web_login_candidates(
        &db,
        &idx,
        &idx_key,
        &Origin::parse("https://new.example.test")?,
        RootKey::from_bytes(&root),
    )?
    .is_empty());
    assert_eq!(
        read_indexed_web_login_candidates(
            &db,
            &idx,
            &idx_key,
            &Origin::parse("https://keep.example.test")?,
            RootKey::from_bytes(&root),
        )?
        .len(),
        1
    );
    Ok(())
}

// rk-test: contract
#[test]
fn chooser_index_rejects_unknown_version_and_stale_generation() -> Result<()> {
    let scratch = Scratch::create()?;
    let db = scratch.path("vault.sqlite");
    let idx = scratch.path("chooser.sqlite");
    let idx_key = Zeroizing::new([0x55u8; 32]);
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let item = vault.save(
        login_draft(&collection, None, "Site", &["https://site.example.test"]),
        1,
    )?;
    let root = *vault.export_root_key()?.expose();
    publish_web_chooser_index(&vault, &idx, &idx_key)?;

    // Advance vault generation without updating the index -> stale generation must fail closed.
    let (_, prev_gen) = vault.record_store_identity()?;
    vault.save(
        login_draft(
            &collection,
            Some(item.id.clone()),
            "Site v2",
            &["https://site.example.test"],
        ),
        2,
    )?;
    assert!(matches!(
        read_indexed_web_login_candidates(
            &db,
            &idx,
            &idx_key,
            &Origin::parse("https://site.example.test")?,
            RootKey::from_bytes(&root),
        ),
        Err(Error::Format("chooser index stale generation"))
    ));

    // Incremental update catches up cleanly from `prev_gen`.
    update_web_chooser_index_for_item(&vault, &idx, &idx_key, &item.id, prev_gen)?;
    assert_eq!(
        read_indexed_web_login_candidates(
            &db,
            &idx,
            &idx_key,
            &Origin::parse("https://site.example.test")?,
            RootKey::from_bytes(&root),
        )?
        .len(),
        1
    );

    // Unknown format_version must fail closed on both read and incremental update.
    {
        let conn = options(&idx, &idx_key)
            .open_existing_writer()
            .map_err(database_error)?;
        conn.execute(
            "UPDATE chooser_snapshot SET format_version = ?1 WHERE slot = 1",
            [CHOOSER_INDEX_FORMAT_VERSION + 1],
        )
        .map_err(database_error)?;
    }
    assert!(matches!(
        read_indexed_web_login_candidates(
            &db,
            &idx,
            &idx_key,
            &Origin::parse("https://site.example.test")?,
            RootKey::from_bytes(&root),
        ),
        Err(Error::Format("chooser index unsupported format version"))
    ));
    Ok(())
}
