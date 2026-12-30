//! Tests of `src/vault/record_store.rs`, which includes this file as its test module.
use super::*;
use crate::{ItemDraft, ItemKind, KdfParams, SecretString, Vault, VaultItemReader};
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Fixture(PathBuf);
impl Fixture {
    fn create() -> Result<Self> {
        let path = std::env::temp_dir().join(super::super::random_id("rk-record-store-test-")?);
        std::fs::create_dir(&path).map_err(disk_error)?;
        Ok(Self(path))
    }
    fn path(&self, leaf: &str) -> PathBuf {
        self.0.join(leaf)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn draft(collection: &str, id: Option<String>, title: &str) -> ItemDraft {
    ItemDraft {
        id,
        collection: collection.into(),
        kind: ItemKind::Login,
        title: title.into(),
        username: None,
        origins: vec!["https://record-store.test".into()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([(
            "password".into(),
            SecretString::new("fabricated-for-store-check".into()),
        )]),
        meta: None,
        keep_history: true,
    }
}

// rk-test: contract
#[test]
fn new_native_database_reopens_and_selected_read_matches_the_sealed_snapshot() -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("native.vault");
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let _ = vault.save(draft(&collection, None, "first fabricated login"), 1)?;
    let item = vault.save(draft(&collection, None, "selected fabricated login"), 2)?;
    let portable = vault.to_bytes()?;
    drop(vault);
    assert!(is_record_store(&db)?);
    let reopened = Vault::open(&db)?;
    assert_eq!(reopened.to_bytes()?, portable);
    assert_eq!(Vault::open_from_bytes(&portable)?.to_bytes()?, portable);
    let mut reader = VaultItemReader::open(&db, &item.id)?;
    assert!(matches!(reader.summary(), Err(Error::Locked)));
    reader.unlock("synthetic fixture")?;
    assert_eq!(reader.summary()?.title, item.title);
    let header = std::fs::read(&db).map_err(disk_error)?;
    assert!(!header
        .windows(b"fabricated-for-store-check".len())
        .any(|span| span == b"fabricated-for-store-check"));
    assert!(!header
        .windows(b"selected fabricated login".len())
        .any(|span| span == b"selected fabricated login"));
    Ok(())
}

// rk-test: contract
#[test]
fn writer_generation_refuses_a_stale_change_and_preserves_the_winner() -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("native.vault");
    let mut writer =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = writer.collections()?.remove(0).id;
    let mut stale = Vault::open(&db)?;
    stale.unlock("synthetic fixture")?;
    let won = writer.save(draft(&collection, None, "preserved winner"), 1)?;
    let rejected = stale.save(draft(&collection, None, "stale edit"), 2);
    assert!(matches!(rejected, Err(Error::Conflict)));
    let mut reopened = Vault::open(&db)?;
    reopened.unlock("synthetic fixture")?;
    let list = reopened.list()?;
    assert_eq!(list.len(), 1);
    assert_eq!(list.first().ok_or(Error::Unknown("item"))?.id, won.id);
    assert!(!stale.is_unlocked());
    assert!(matches!(stale.to_bytes(), Err(Error::Conflict)));
    Ok(())
}

// rk-test: contract
#[test]
fn portable_stage_is_exact_exclusive_and_keeps_the_source() -> Result<()> {
    let f = Fixture::create()?;
    let source = f.path("original.rkpv");
    let candidate = f.path("record.vault");
    let mut vault = Vault::create(
        &source,
        "synthetic fixture",
        "Personal",
        KdfParams::minimum(),
    )?;
    let collection = vault.collections()?.remove(0).id;
    let item = vault.save(draft(&collection, None, "portable"), 1)?;
    let _ = vault.save(draft(&collection, Some(item.id), "portable revision"), 2)?;
    let original = std::fs::read(&source).map_err(disk_error)?;
    vault.stage_record_store(&candidate)?;
    assert_eq!(std::fs::read(&source).map_err(disk_error)?, original);
    assert!(matches!(
        vault.stage_record_store(&candidate),
        Err(Error::AlreadyExists)
    ));
    assert_eq!(Vault::open(&candidate)?.to_bytes()?, vault.to_bytes()?);
    Ok(())
}

// rk-test: contract
#[test]
fn oversized_portable_record_cannot_publish_or_replace_a_committed_store() -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("native.vault");
    let candidate = f.path("candidate.vault");
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let _ = vault.save(draft(&collection, None, "committed"), 1)?;
    let committed = vault.to_bytes()?;
    let (mut too_large, stamp) = read(&db, None)?;
    // A fabricated sealed envelope tests storage bounds, not credential or cryptographic content.
    let revision = too_large
        .items
        .first_mut()
        .and_then(|item| item.revisions.first_mut())
        .and_then(|revision| revision.body.as_mut())
        .ok_or(Error::Format("test record"))?;
    revision.c = "a0".repeat(MAX_REVISION_BYTES / 2);
    let portable = serde_json::to_vec(&too_large).map_err(|_| Error::Format("test record"))?;
    let parsed = Vault::open_from_bytes(&portable)?;
    assert!(matches!(
        parsed.stage_record_store(&candidate),
        Err(Error::Format("record store revision or vault too large"))
    ));
    assert!(!candidate.exists());
    let generation = stamp.generation.load(Ordering::Relaxed);
    assert!(matches!(
        persist(&db, &too_large, &stamp),
        Err(Error::Format("record store revision or vault too large"))
    ));
    let (_, observed) = read(&db, None)?;
    assert_eq!(observed.generation.load(Ordering::Relaxed), generation);
    assert_eq!(Vault::open(&db)?.to_bytes()?, committed);
    Ok(())
}

// rk-test: contract
#[test]
fn editing_one_item_does_not_touch_another_items_rows() -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("native.vault");
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let changed = vault.save(draft(&collection, None, "old"), 1)?;
    let untouched = vault.save(draft(&collection, None, "untouched"), 2)?;
    {
        let conn = connect(&db, false)?;
        // Install row-effect guards in the synthetic database. A write that merely
        // reproduces identical bytes still fails, as would delete + reinsert.
        for (table, column) in [("vault_items", "id"), ("vault_revisions", "item_id")] {
            for (effect, source) in [("UPDATE", "OLD"), ("DELETE", "OLD"), ("INSERT", "NEW")] {
                let sql = format!(
                    "CREATE TRIGGER fixture_{table}_{effect} AFTER {effect} ON {table}
                     WHEN {source}.{column} = '{}' BEGIN SELECT RAISE(ABORT, 'unrelated row'); END;",
                    untouched.id,
                );
                conn.execute_batch(&sql).map_err(disk_error)?;
            }
        }
    }
    let changed_id = changed.id.clone();
    let edited = vault.save(draft(&collection, Some(changed_id.clone()), "new"), 3)?;
    assert_eq!(edited.id, changed_id);
    let conn = connect(&db, false)?;
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM vault_revisions WHERE item_id = ?1",
            [&changed_id],
            |r| r.get(0),
        )
        .map_err(disk_error)?;
    assert_eq!(count, 2);
    assert_eq!(Vault::open(&db)?.to_bytes()?, vault.to_bytes()?);
    Ok(())
}

// rk-test: contract
#[test]
fn selected_read_does_not_load_an_unrelated_row_but_full_read_rejects_it() -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("native.vault");
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let selected = vault.save(draft(&collection, None, "selected"), 1)?;
    let other = vault.save(draft(&collection, None, "unselected"), 2)?;
    drop(vault);
    {
        let db = connect(&db, false)?;
        db.execute(
            "UPDATE vault_revisions SET envelope = ?1 WHERE item_id = ?2",
            params![b"fabricated malformed blob".as_slice(), other.id],
        )
        .map_err(disk_error)?;
    }
    assert!(matches!(Vault::open(&db), Err(Error::Format(_))));
    let mut reader = VaultItemReader::open(&db, &selected.id)?;
    reader.unlock("synthetic fixture")?;
    assert_eq!(reader.summary()?.title, "selected");
    Ok(())
}

// rk-test: contract
#[test]
fn hot_rollback_journal_refuses_read_only_opens_and_recovers_only_via_owner() -> Result<()> {
    let f = Fixture::create()?;
    let live = f.path("live.vault");
    let crashed = f.path("crashed.vault");
    let crashed_journal = rollback_journal_path(&crashed);
    let mut vault = Vault::create_record_store(
        &live,
        "synthetic fixture",
        "Personal",
        KdfParams::minimum(),
    )?;
    let collection = vault.collections()?.remove(0).id;
    let saved = vault.save(draft(&collection, None, "committed before crash"), 1)?;
    let committed_bytes = vault.to_bytes()?;
    #[cfg(feature = "root-key")]
    let root_key = *vault.export_root_key()?.expose();
    drop(vault);

    // Capture a real SQLite DELETE-mode hot rollback journal from an uncommitted transaction
    // whose dirty pages spilled to disk before rollback.
    {
        let mut conn = connect(&live, false)?;
        conn.pragma_update(None, "cache_size", 1)
            .map_err(disk_error)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .map_err(disk_error)?;
        tx.execute(
            "UPDATE vault_header SET generation = generation + 1 WHERE slot = 1",
            [],
        )
        .map_err(disk_error)?;
        // Insert enough uncommitted payload to force pager spill into both DB and rollback journal.
        let spill = vec![b'x'; 16 * 1024];
        for idx in 0..8 {
            let item_id = format!("item_spill_{idx}");
            tx.execute(
                "INSERT INTO vault_items (id, position, collection) VALUES (?1, ?2, ?3)",
                params![&item_id, 100 + idx, &collection],
            )
            .map_err(disk_error)?;
            tx.execute(
                "INSERT INTO vault_revisions (item_id, id, position, envelope) VALUES (?1, ?2, 0, ?3)",
                params![&item_id, format!("rev_spill_{idx}"), &spill],
            )
            .map_err(disk_error)?;
        }
        let live_journal = rollback_journal_path(&live);
        assert!(
            live_journal.exists(),
            "SQLite DELETE transaction must have created a rollback journal"
        );
        std::fs::copy(&live, &crashed).map_err(disk_error)?;
        std::fs::copy(&live_journal, &crashed_journal).map_err(disk_error)?;
        drop(tx);
    }

    let db_before = std::fs::read(&crashed).map_err(disk_error)?;
    let journal_before = std::fs::read(&crashed_journal).map_err(disk_error)?;
    assert!(
        journal_before.starts_with(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]),
        "captured journal must carry the SQLite hot rollback journal header"
    );

    // Read-only opens must fail closed with the exact recovery message and leave files untouched.
    let open_err = Vault::open(&crashed)
        .err()
        .ok_or(Error::Format("expected recovery error"))?;
    assert!(
        open_err.needs_owner_recovery(),
        "unexpected error: {open_err}"
    );
    assert_eq!(std::fs::read(&crashed).map_err(disk_error)?, db_before);
    assert_eq!(
        std::fs::read(&crashed_journal).map_err(disk_error)?,
        journal_before
    );

    let reader_err = VaultItemReader::open(&crashed, &saved.id)
        .err()
        .ok_or(Error::Format("expected recovery error"))?;
    assert!(reader_err.needs_owner_recovery());
    assert_eq!(std::fs::read(&crashed).map_err(disk_error)?, db_before);
    assert_eq!(
        std::fs::read(&crashed_journal).map_err(disk_error)?,
        journal_before
    );

    #[cfg(feature = "root-key")]
    {
        let cand_err = crate::read_login_candidates(
            &crashed,
            &[saved.id.as_str()],
            crate::RootKey::from_bytes(&root_key),
        )
        .err()
        .ok_or(Error::Format("expected recovery error"))?;
        assert!(cand_err.needs_owner_recovery());
        assert_eq!(std::fs::read(&crashed).map_err(disk_error)?, db_before);
        assert_eq!(
            std::fs::read(&crashed_journal).map_err(disk_error)?,
            journal_before
        );
    }

    // Missing paths must never be created by read-only or owner opens.
    let missing = f.path("never-created.vault");
    assert!(matches!(Vault::open(&missing), Err(Error::NotFound)));
    assert!(matches!(
        VaultItemReader::open(&missing, &saved.id),
        Err(Error::NotFound)
    ));
    assert!(matches!(Vault::open_owner(&missing), Err(Error::NotFound)));
    assert!(!missing.exists());

    // Only the owner open may recover the hot rollback journal.
    let mut recovered = Vault::open_owner(&crashed)?;
    assert!(!crashed_journal.exists());
    assert_eq!(recovered.to_bytes()?, committed_bytes);
    recovered.unlock("synthetic fixture")?;
    let items = recovered.list()?;
    assert_eq!(items.len(), 1);
    assert_eq!(
        items.first().map(|i| i.title.as_str()),
        Some("committed before crash")
    );

    // After owner recovery, read-only opens succeed again.
    let mut reader = VaultItemReader::open(&crashed, &saved.id)?;
    reader.unlock("synthetic fixture")?;
    assert_eq!(reader.summary()?.title, "committed before crash");
    Ok(())
}

// rk-test: contract
#[test]
fn concurrent_owner_write_with_active_rollback_journal_does_not_fail_readonly_open(
) -> Result<()> {
    let f = Fixture::create()?;
    let db = f.path("active-write.vault");
    let mut vault =
        Vault::create_record_store(&db, "synthetic fixture", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let saved = vault.save(draft(&collection, None, "concurrent read target"), 1)?;
    #[cfg(feature = "root-key")]
    let root_key = *vault.export_root_key()?.expose();
    drop(vault);

    // Hold an active DELETE-mode EXCLUSIVE write transaction with a live rollback journal
    // on disk while read-only opens begin, then commit cleanly inside SQLite's busy timeout.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let writer_db = db.clone();
    let writer = std::thread::spawn(move || -> Result<()> {
        let mut conn = connect(&writer_db, false)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .map_err(disk_error)?;
        tx.execute(
            "UPDATE vault_header SET generation = generation + 1 WHERE slot = 1",
            [],
        )
        .map_err(disk_error)?;
        if !rollback_journal_path(&writer_db).exists() {
            let _ = ready_tx.send(Err(Error::Format("expected active rollback journal")));
            return Err(Error::Format("expected active rollback journal"));
        }
        let _ = ready_tx.send(Ok(()));
        std::thread::sleep(std::time::Duration::from_millis(150));
        tx.commit().map_err(disk_error)?;
        Ok(())
    });

    ready_rx
        .recv()
        .map_err(|_| Error::Format("writer thread exited early"))??;
    assert!(
        rollback_journal_path(&db).exists(),
        "active rollback journal must exist when read-only open begins"
    );

    // Read-only open must wait for the active owner write via busy_timeout rather than
    // misclassifying the transient rollback journal as an unrecovered crash.
    let mut opened = Vault::open(&db)?;
    writer
        .join()
        .map_err(|_| Error::Format("writer thread panicked"))??;
    assert!(!rollback_journal_path(&db).exists());
    opened.unlock("synthetic fixture")?;
    assert_eq!(opened.get(&saved.id)?.title, "concurrent read target");

    let mut reader = VaultItemReader::open(&db, &saved.id)?;
    reader.unlock("synthetic fixture")?;
    assert_eq!(reader.summary()?.title, "concurrent read target");
    #[cfg(feature = "root-key")]
    {
        let candidates = crate::read_login_candidates(
            &db,
            &[saved.id.as_str()],
            crate::RootKey::from_bytes(&root_key),
        )?;
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates.first().map(|c| c.title.as_str()),
            Some("concurrent read target")
        );
    }
    Ok(())
}
