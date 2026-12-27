//! Rebuildable device-local chooser projection. Existing SQLCipher handles encryption;
//! owner-provided index key must be independent of the vault root and never synced.

use std::path::Path;

use rightkit_db::rusqlite::{params, OptionalExtension};
use rightkit_db::{DbOptions, JournalSelect};
use zeroize::Zeroizing;

use super::{record_store, ItemKind, Vault, AGENT_COLLECTION};
use crate::{Error, ItemSummary, Origin, Result, RootKey};

const MAX_ROWS: usize = 250_000;
const MAX_RESULTS: usize = 32;

fn database_error<T>(_: T) -> Error {
    Error::Io("chooser index operation failed".into())
}

fn options(path: &Path, key: &Zeroizing<[u8; 32]>) -> DbOptions {
    let mut opts = DbOptions::new(path)
        .with_raw_key(**key)
        .without_optimize_on_open();
    opts.journal = JournalSelect::Delete;
    opts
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
    let hidden: std::collections::BTreeSet<_> = vault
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
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(database_error)?;
        let tx = conn.transaction().map_err(database_error)?;
        tx.execute_batch(
            "CREATE TABLE chooser_snapshot (slot INTEGER PRIMARY KEY CHECK(slot = 1), store TEXT NOT NULL, generation INTEGER NOT NULL) STRICT;
             CREATE TABLE chooser_origins (origin TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(origin,id)) STRICT, WITHOUT ROWID;",
        ).map_err(database_error)?;
        tx.execute(
            "INSERT INTO chooser_snapshot VALUES (1, ?1, ?2)",
            params![store, generation],
        )
        .map_err(database_error)?;
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO chooser_origins VALUES (?1, ?2)")
                .map_err(database_error)?;
            let mut count = 0usize;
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
        tx.commit().map_err(database_error)
    })();
    if built.is_err() {
        let _cleanup = std::fs::remove_file(stage);
    }
    built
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
        .map_err(database_error)?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(database_error)?;
    let snapshot = conn.transaction().map_err(database_error)?;
    let (store, generation): (String, i64) = snapshot
        .query_row(
            "SELECT store, generation FROM chooser_snapshot WHERE slot = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(database_error)?
        .ok_or(Error::Format("chooser index missing binding"))?;
    let ids = {
        let mut stmt = snapshot
            .prepare("SELECT id FROM chooser_origins WHERE origin = ?1 ORDER BY id LIMIT ?2")
            .map_err(database_error)?;
        let rows = stmt
            .query_map(params![target.to_string(), (MAX_RESULTS + 1) as i64], |r| {
                r.get::<_, String>(0)
            })
            .map_err(database_error)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(database_error)?
    };
    if ids.len() > MAX_RESULTS {
        return Err(Error::Format("chooser index result budget"));
    }
    snapshot.commit().map_err(database_error)?;
    let selection: Vec<_> = ids.iter().map(String::as_str).collect();
    super::selected_read::read_bound_login_candidates(
        vault_path,
        &selection,
        root,
        Some((&store, generation)),
    )
}
