//! Rebuildable device-local chooser projection. Existing SQLCipher handles encryption;
//! owner-provided index key must be independent of the vault root and never synced.
//!
//! Format is intentionally unfrozen behind [`CHOOSER_INDEX_FORMAT_VERSION`] until
//! external cryptographic review completes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::{params, OptionalExtension, TransactionBehavior};
use rightkit_db::{DbOptions, DurabilityProfile, JournalSelect};
use zeroize::Zeroizing;

use super::{record_store, ItemKind, Vault, AGENT_COLLECTION};
use crate::{Error, ItemSummary, Origin, Result, RootKey};

/// Explicit unfrozen schema version for the device-local encrypted chooser index.
/// Readers and incremental updaters fail closed on any other version.
pub const CHOOSER_INDEX_FORMAT_VERSION: i64 = 1;

const MAX_ROWS: usize = 250_000;
const MAX_RESULTS: usize = 32;

pub(super) struct AttachedChooserIndex {
    pub(super) path: PathBuf,
    pub(super) key: Zeroizing<[u8; 32]>,
}

fn database_error<T>(_: T) -> Error {
    Error::Io("chooser index operation failed".into())
}

fn options(path: &Path, key: &Zeroizing<[u8; 32]>) -> DbOptions {
    let mut opts = DbOptions::new(path)
        .with_raw_key(**key)
        .without_optimize_on_open();
    opts.journal = JournalSelect::Delete;
    opts.durability = DurabilityProfile::Full;
    opts
}

struct StageDir(PathBuf);

impl StageDir {
    fn create(parent: &Path) -> Result<Self> {
        let path = parent.join(super::random_id(".chooser-stage-")?);
        std::fs::create_dir(&path).map_err(database_error)?;
        let dir = Self(path);
        rightkit_fs::ensure_private_dir(&dir.0).map_err(database_error)?;
        Ok(dir)
    }
}

impl Drop for StageDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build a separate, disposable index in an owner-controlled private directory. The
/// owner keeps the independently generated random key in the local OS keystore;
/// never pass the vault root here. Publish this staged path only after success. It
/// is bound to the exact record-store incarnation and generation held by `vault`.
pub fn stage_web_chooser_index(
    vault: &Vault,
    stage: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
) -> Result<()> {
    let (store, generation) = record_store::identity(
        vault
            .record_stamp
            .as_ref()
            .ok_or(Error::Format("record store required"))?,
    )?;
    let hidden: BTreeSet<_> = vault
        .collection_names()?
        .into_iter()
        .filter_map(|(id, name)| (name == AGENT_COLLECTION).then_some(id))
        .collect();
    // Encrypted pages from the first write. A crash leaves an unpublished, rebuildable stage.
    drop(rightkit_fs::create_private_new(stage).map_err(database_error)?);
    let built = (|| {
        let mut conn = options(stage, independent_key)
            .open_writer()
            .map_err(database_error)?;
        if rightkit_db::journal_mode(&conn).map_err(database_error)? != "delete" {
            return Err(Error::Format("chooser index rollback journal required"));
        }
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(database_error)?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(database_error)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        tx.execute_batch(
            "CREATE TABLE chooser_snapshot (
               slot INTEGER PRIMARY KEY CHECK(slot = 1),
               format_version INTEGER NOT NULL,
               store TEXT NOT NULL,
               generation INTEGER NOT NULL CHECK(generation > 0),
               row_count INTEGER NOT NULL CHECK(row_count >= 0)
             ) STRICT;
             CREATE TABLE chooser_origins (
               origin TEXT NOT NULL,
               id TEXT NOT NULL,
               PRIMARY KEY(origin, id)
             ) STRICT, WITHOUT ROWID;
             CREATE INDEX chooser_origins_by_item ON chooser_origins (id);",
        )
        .map_err(database_error)?;
        let mut count = 0usize;
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO chooser_origins VALUES (?1, ?2)")
                .map_err(database_error)?;
            for item in vault.list()? {
                if item.kind != ItemKind::Login || hidden.contains(&item.collection) {
                    continue;
                }
                for saved in item.origins {
                    let Ok(origin) = Origin::parse(&saved) else {
                        continue;
                    };
                    count += insert
                        .execute(params![origin.to_string(), &item.id])
                        .map_err(database_error)?;
                    if count > MAX_ROWS {
                        return Err(Error::Format("chooser index row budget"));
                    }
                }
            }
        }
        tx.execute(
            "INSERT INTO chooser_snapshot (slot, format_version, store, generation, row_count)
             VALUES (1, ?1, ?2, ?3, ?4)",
            params![
                CHOOSER_INDEX_FORMAT_VERSION,
                store,
                generation,
                count as i64
            ],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)
    })();
    if built.is_err() {
        let _cleanup = std::fs::remove_file(stage);
    }
    built
}

/// Stage a complete encrypted chooser index in a private sibling directory and
/// atomically publish it at `target`. Existing stale/corrupt index files are replaced
/// only after the new encrypted index commits cleanly.
pub fn publish_web_chooser_index(
    vault: &Vault,
    target: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
) -> Result<()> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    rightkit_fs::ensure_private_dir(parent).map_err(database_error)?;
    let work = StageDir::create(parent)?;
    let staged = work.0.join("chooser.sqlite");
    stage_web_chooser_index(vault, &staged, independent_key)?;
    rightkit_fs::atomic::publish_replacing(&staged, target).map_err(database_error)
}

/// Incrementally update an existing encrypted chooser index for one changed item without
/// rebuilding from or decrypting unrelated items in the vault.
///
/// The index must already match `(store, previous_generation)` and
/// [`CHOOSER_INDEX_FORMAT_VERSION`]; otherwise this fails closed with a stale-generation or
/// version format error so the owner rebuilds from a clean snapshot.
pub fn update_web_chooser_index_for_item(
    vault: &Vault,
    index_path: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
    item_id: &str,
    previous_generation: i64,
) -> Result<()> {
    let (store, next_generation) = record_store::identity(
        vault
            .record_stamp
            .as_ref()
            .ok_or(Error::Format("record store required"))?,
    )?;
    if previous_generation < 1 || next_generation <= previous_generation {
        return Err(Error::Format("chooser index stale generation"));
    }
    let origins = eligible_origins_for_item(vault, item_id)?;
    apply_item_origins(
        index_path,
        independent_key,
        store,
        previous_generation,
        next_generation,
        item_id,
        &origins,
    )
}

fn eligible_origins_for_item(vault: &Vault, item_id: &str) -> Result<Vec<String>> {
    let hidden: BTreeSet<_> = vault
        .collection_names()?
        .into_iter()
        .filter_map(|(id, name)| (name == AGENT_COLLECTION).then_some(id))
        .collect();
    let collection = match vault.collection_of(item_id) {
        Ok(collection) => collection,
        Err(Error::Unknown(_)) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if hidden.contains(&collection) {
        return Ok(Vec::new());
    }
    let summary = match vault.get(item_id) {
        Ok(summary) => summary,
        Err(Error::Unknown(_)) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if summary.kind != ItemKind::Login {
        return Ok(Vec::new());
    }
    let unique: BTreeSet<String> = summary
        .origins
        .iter()
        .filter_map(|saved| Origin::parse(saved).ok().map(|origin| origin.to_string()))
        .collect();
    Ok(unique.into_iter().collect())
}

fn apply_item_origins(
    index_path: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
    store: &str,
    previous_generation: i64,
    next_generation: i64,
    item_id: &str,
    origins: &[String],
) -> Result<()> {
    let mut conn = options(index_path, independent_key)
        .open_existing_writer()
        .map_err(database_error)?;
    if rightkit_db::journal_mode(&conn).map_err(database_error)? != "delete" {
        return Err(Error::Format("chooser index rollback journal required"));
    }
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(database_error)?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(database_error)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(database_error)?;
    let snapshot: Option<(i64, String, i64, i64)> = tx
        .query_row(
            "SELECT format_version, store, generation, row_count FROM chooser_snapshot WHERE slot = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(database_error)?;
    let (format_version, stored_store, stored_generation, stored_rows) =
        snapshot.ok_or(Error::Format("chooser index missing binding"))?;
    if format_version != CHOOSER_INDEX_FORMAT_VERSION {
        return Err(Error::Format("chooser index unsupported format version"));
    }
    if stored_store != store || stored_generation != previous_generation {
        return Err(Error::Format("chooser index stale generation"));
    }
    let stored_rows =
        usize::try_from(stored_rows).map_err(|_| Error::Format("chooser index row budget"))?;
    let removed = tx
        .execute("DELETE FROM chooser_origins WHERE id = ?1", [item_id])
        .map_err(database_error)?;
    let mut added = 0usize;
    {
        let mut insert = tx
            .prepare("INSERT OR IGNORE INTO chooser_origins VALUES (?1, ?2)")
            .map_err(database_error)?;
        for origin in origins {
            added = added.saturating_add(
                insert
                    .execute(params![origin, item_id])
                    .map_err(database_error)?,
            );
        }
    }
    let next_rows = stored_rows.saturating_sub(removed).saturating_add(added);
    if next_rows > MAX_ROWS {
        return Err(Error::Format("chooser index row budget"));
    }
    let updated = tx
        .execute(
            "UPDATE chooser_snapshot SET generation = ?1, row_count = ?2
             WHERE slot = 1 AND format_version = ?3 AND store = ?4 AND generation = ?5",
            params![
                next_generation,
                next_rows as i64,
                CHOOSER_INDEX_FORMAT_VERSION,
                store,
                previous_generation
            ],
        )
        .map_err(database_error)?;
    if updated != 1 {
        return Err(Error::Format("chooser index stale generation"));
    }
    tx.commit().map_err(database_error)
}

/// Read at most 32 exact-origin candidates. An oversized result asks the caller
/// to use the full UI rather than silently dropping a possible account. The
/// generation is re-checked in the same vault transaction that loads candidate
/// rows. This does not authorize fill; the provider must still check the actual
/// caller/target and the vault must be authenticated with its own root key.
pub fn read_indexed_web_login_candidates(
    vault_path: &Path,
    index_path: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
    target: &Origin,
    root: RootKey,
) -> Result<Vec<ItemSummary>> {
    let mut conn = options(index_path, independent_key)
        .open_read_only()
        .map_err(|err| record_store::readonly_db_error(index_path, err))?;
    if rightkit_db::journal_mode(&conn)
        .map_err(|err| record_store::readonly_db_error(index_path, err))?
        != "delete"
    {
        return Err(Error::Format("chooser index rollback journal required"));
    }
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(|err| record_store::readonly_sql_error(index_path, err))?;
    let snapshot = conn
        .transaction()
        .map_err(|err| record_store::readonly_sql_error(index_path, err))?;
    let (format_version, store, generation): (i64, String, i64) = snapshot
        .query_row(
            "SELECT format_version, store, generation FROM chooser_snapshot WHERE slot = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|err| record_store::readonly_sql_error(index_path, err))?
        .ok_or(Error::Format("chooser index missing binding"))?;
    if format_version != CHOOSER_INDEX_FORMAT_VERSION {
        return Err(Error::Format("chooser index unsupported format version"));
    }
    let ids = {
        let mut stmt = snapshot
            .prepare("SELECT id FROM chooser_origins WHERE origin = ?1 ORDER BY id LIMIT ?2")
            .map_err(|err| record_store::readonly_sql_error(index_path, err))?;
        let rows = stmt
            .query_map(params![target.to_string(), (MAX_RESULTS + 1) as i64], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|err| record_store::readonly_sql_error(index_path, err))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|err| record_store::readonly_sql_error(index_path, err))?
    };
    if ids.len() > MAX_RESULTS {
        return Err(Error::Format("chooser index result budget"));
    }
    snapshot
        .commit()
        .map_err(|err| record_store::readonly_sql_error(index_path, err))?;
    let selection: Vec<_> = ids.iter().map(String::as_str).collect();
    super::selected_read::read_bound_login_candidates(
        vault_path,
        &selection,
        root,
        Some((&store, generation)),
    )
}

#[cfg(test)]
mod tests {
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

    fn login_draft(
        collection: &str,
        id: Option<String>,
        title: &str,
        origins: &[&str],
    ) -> ItemDraft {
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
    fn targeted_saves_update_the_chooser_index_incrementally_without_touching_other_rows(
    ) -> Result<()> {
        let scratch = Scratch::create()?;
        let db = scratch.path("vault.sqlite");
        let idx = scratch.path("chooser.sqlite");
        let idx_key = Zeroizing::new([0x42u8; 32]);
        let (mut vault, _) =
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
        let (mut vault, _) =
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
}
