//! The open path: where the store is, and how it is created or migrated.

use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::Connection;
use rightkit_db::{DbOptions, MigrateOptions, MigrationReport};
use rightkit_spend::Ledger;

use crate::schema::{self, JobTableStep};
use crate::Fail;

/// One application's channel store: the database file name existing data uses, and the publish job table step.
#[derive(Clone, Copy, Debug)]
pub struct ChannelStore {
    /// File name of the database under the store directory.
    pub db_file: &'static str,
    /// Creates the publish job table (schema v5).
    pub publish_jobs: JobTableStep,
}

impl ChannelStore {
    pub fn db_path(&self, root: &Path) -> PathBuf {
        root.join(self.db_file)
    }

    /// Open the store under `root`, creating or migrating it to the current schema.
    pub fn open(&self, root: &Path) -> Result<(Connection, MigrationReport), Fail> {
        std::fs::create_dir_all(root)
            .map_err(|e| ("io_error", format!("create data root: {e}")))?;
        let mut options = DbOptions::new(self.db_path(root));
        options.foreign_keys = true;
        // The ledger's tables belong to `rightkit-spend`; create them with the store file.
        attach_ledger(&options)?;
        options
            .open_writer_migrated(
                &schema::migrations(self.publish_jobs),
                &MigrateOptions::default(),
            )
            .map_err(|e| ("db_error", format!("open channel store: {e}")))
    }
}

/// Creates or upgrades the spend ledger's tables in the store file, before the store's own migrations run.
/// `rightkit-spend` owns that schema and keeps its version in `rightkit_spend_meta`; `user_version` is
/// untouched. Idempotent.
pub(crate) fn attach_ledger(options: &DbOptions) -> Result<(), Fail> {
    let conn = options
        .open_writer()
        .map_err(|e| ("db_error", format!("open channel store: {e}")))?;
    Ledger::attach(conn)
        .map(|_| ())
        .map_err(|e| ("db_error", e.to_string()))
}
