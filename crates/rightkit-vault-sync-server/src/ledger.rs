//! Durable ledger of sealed files: space is reserved before an upload, committed once, and
//! reservations nobody finished are reconciled. The SQL here runs on both SQLite and D1; the
//! per-account totals are kept by triggers (`migrations/0006_file_ledger.sql`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;

use crate::auth::Scope;
use crate::error::{Result, ServerError};

/// Ledger tables and triggers, identical on D1 and SQLite.
pub const LEDGER_SCHEMA_SQL: &str =
    include_str!("../../rightkit-vault-sync-worker/migrations/0006_file_ledger.sql");

/// `?1 app, ?2 account, ?3 id, ?4 size, ?5 sha256, ?6 now, ?7 byte cap, ?8 file cap`.
/// One statement, so parallel uploads cannot pass the caps together. A committed row is left as
/// it is: another upload of that id may have finished since this one looked.
pub const RESERVE_SQL: &str = "
INSERT INTO v2_files (app, account_id, id, size, sha256, state, at, expires_at)
SELECT ?1, ?2, ?3, ?4, ?5, 0, ?6, NULL
WHERE COALESCE((SELECT bytes FROM v2_file_usage WHERE app = ?1 AND account_id = ?2), 0)
      + MAX(0, ?4 - COALESCE((SELECT size FROM v2_files WHERE app = ?1 AND account_id = ?2 AND id = ?3), 0)) <= ?7
  AND (EXISTS (SELECT 1 FROM v2_files WHERE app = ?1 AND account_id = ?2 AND id = ?3)
       OR COALESCE((SELECT files FROM v2_file_usage WHERE app = ?1 AND account_id = ?2), 0) < ?8)
ON CONFLICT (app, account_id, id) DO UPDATE SET
  size = CASE state WHEN 0 THEN MAX(size, excluded.size) ELSE size END,
  sha256 = CASE state WHEN 0 THEN excluded.sha256 ELSE sha256 END,
  at = CASE state WHEN 0 THEN excluded.at ELSE at END,
  expires_at = CASE state WHEN 0 THEN NULL ELSE expires_at END";
/// `?1 app, ?2 account, ?3 id, ?4 size, ?5 sha256, ?6 uploaded, ?7 expiry`.
pub const COMMIT_SQL: &str = "
UPDATE v2_files SET size = ?4, sha256 = ?5, state = 1, at = ?6, expires_at = ?7
WHERE app = ?1 AND account_id = ?2 AND id = ?3 AND state = 0";
/// `?1 app, ?2 account, ?3 id, ?4 sha256`.
pub const RELEASE_SQL: &str =
    "DELETE FROM v2_files WHERE app = ?1 AND account_id = ?2 AND id = ?3 AND state = 0 AND sha256 = ?4";
/// `?1 app, ?2 account, ?3 JSON array of ids`.
pub const REMOVE_SQL: &str = "DELETE FROM v2_files
WHERE app = ?1 AND account_id = ?2 AND id IN (SELECT value FROM json_each(?3))";
/// `?1 app, ?2 account, ?3 JSON array of [id, size, uploaded]`.
pub const BACKFILL_SQL: &str = "
INSERT OR IGNORE INTO v2_files (app, account_id, id, size, sha256, state, at, expires_at)
SELECT ?1, ?2, json_extract(value, '$[0]'), json_extract(value, '$[1]'), NULL, 1, json_extract(value, '$[2]'), NULL
FROM json_each(?3)";
/// `?1 app, ?2 account`.
pub const MARK_BACKFILLED_SQL: &str = "
INSERT INTO v2_file_usage (app, account_id, files, bytes, backfilled) VALUES (?1, ?2, 0, 0, 1)
ON CONFLICT (app, account_id) DO UPDATE SET backfilled = 1";
/// `?1 app, ?2 account`.
pub const IS_BACKFILLED_SQL: &str =
    "SELECT backfilled FROM v2_file_usage WHERE app = ?1 AND account_id = ?2";
/// `?1 app, ?2 account, ?3 id`.
pub const FIND_SQL: &str = "SELECT app, account_id, id, size, sha256, state, at, expires_at
FROM v2_files WHERE app = ?1 AND account_id = ?2 AND id = ?3";
/// `?1 app, ?2 account, ?3 after id, ?4 now, ?5 limit`.
pub const PAGE_SQL: &str = "SELECT app, account_id, id, size, sha256, state, at, expires_at
FROM v2_files WHERE app = ?1 AND account_id = ?2 AND id > ?3 AND state = 1
  AND (expires_at IS NULL OR expires_at > ?4) ORDER BY id LIMIT ?5";
/// `?1 reservations older than this, ?2 now, ?3 limit`.
pub const DUE_SQL: &str = "SELECT app, account_id, id, size, sha256, state, at, expires_at
FROM v2_files WHERE (state = 0 AND at < ?1) OR (expires_at IS NOT NULL AND expires_at <= ?2) LIMIT ?3";

/// One ledger row. `at` is the reservation time until committed, the upload time after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerFile {
    pub app: String,
    pub account: String,
    pub id: String,
    pub size: u64,
    /// Lowercase hex; unknown for rows backfilled from a blob listing.
    pub sha256: Option<String>,
    pub committed: bool,
    pub at: i64,
    pub expires_at: Option<i64>,
}

/// Account limits a reservation must stay inside.
#[derive(Clone, Copy, Debug)]
pub struct FileCaps {
    pub bytes: u64,
    pub files: u64,
}

/// The file ledger of one storage backend.
#[async_trait(?Send)]
pub trait FileLedger {
    async fn is_backfilled(&self, scope: &Scope) -> Result<bool>;
    /// Add already stored files (existing rows win) and, when `done`, never ask again.
    async fn backfill(&self, scope: &Scope, files: &[LedgerFile], done: bool) -> Result<()>;
    /// Hold room for `file`; `false` when the caps do not allow it. A committed row is left as
    /// it is.
    async fn reserve(&self, file: &LedgerFile, caps: FileCaps) -> Result<bool>;
    /// Commit a reservation once; a committed row is left as it is. `false` when there is no row.
    async fn commit(&self, file: &LedgerFile) -> Result<bool>;
    /// Drop a reservation made for these bytes.
    async fn release(&self, file: &LedgerFile) -> Result<()>;
    async fn remove(&self, scope: &Scope, ids: &[String]) -> Result<()>;
    async fn find(&self, scope: &Scope, id: &str) -> Result<Option<LedgerFile>>;
    /// Committed, unexpired files with ids after `after`, in id order.
    async fn page(
        &self,
        scope: &Scope,
        after: &str,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<LedgerFile>>;
    /// Rows of any account that need reconciling: abandoned reservations and expired files.
    async fn due(&self, stale_before: i64, now_ms: i64, limit: usize) -> Result<Vec<LedgerFile>>;
}

#[derive(Default)]
struct Held {
    files: BTreeMap<(String, String, String), LedgerFile>,
    backfilled: BTreeSet<(String, String)>,
}

/// Ledger of the in-memory store.
#[derive(Default)]
pub struct MemoryFileLedger {
    held: Mutex<Held>,
}

fn key(file: &LedgerFile) -> (String, String, String) {
    (file.app.clone(), file.account.clone(), file.id.clone())
}

fn owned(scope: &Scope, file: &LedgerFile) -> bool {
    file.app == scope.app() && file.account == scope.account()
}

impl MemoryFileLedger {
    fn lock(&self) -> Result<MutexGuard<'_, Held>> {
        self.held
            .lock()
            .map_err(|_| ServerError::Storage("memory ledger lock poisoned".to_owned()))
    }

    /// Forget one account (erase).
    pub fn erase(&self, scope: &Scope) -> Result<()> {
        let mut held = self.lock()?;
        held.files.retain(|_, f| !owned(scope, f));
        held.backfilled
            .remove(&(scope.app().to_owned(), scope.account().to_owned()));
        Ok(())
    }
}

#[async_trait(?Send)]
impl FileLedger for MemoryFileLedger {
    async fn is_backfilled(&self, scope: &Scope) -> Result<bool> {
        let account = (scope.app().to_owned(), scope.account().to_owned());
        Ok(self.lock()?.backfilled.contains(&account))
    }

    async fn backfill(&self, scope: &Scope, files: &[LedgerFile], done: bool) -> Result<()> {
        let mut held = self.lock()?;
        for file in files {
            held.files.entry(key(file)).or_insert_with(|| file.clone());
        }
        if done {
            held.backfilled
                .insert((scope.app().to_owned(), scope.account().to_owned()));
        }
        Ok(())
    }

    async fn reserve(&self, file: &LedgerFile, caps: FileCaps) -> Result<bool> {
        let mut held = self.lock()?;
        let (mut count, mut bytes) = (0u64, 0u64);
        for other in held
            .files
            .values()
            .filter(|f| f.app == file.app && f.account == file.account)
        {
            count = count.saturating_add(1);
            bytes = bytes.saturating_add(other.size);
        }
        let old = held.files.get(&key(file)).map(|f| f.size);
        let size = file.size.max(old.unwrap_or(0));
        if bytes.saturating_add(size - old.unwrap_or(0)) > caps.bytes
            || (old.is_none() && count >= caps.files)
        {
            return Ok(false);
        }
        if held.files.get(&key(file)).is_some_and(|row| row.committed) {
            return Ok(true);
        }
        let row = LedgerFile {
            size,
            committed: false,
            expires_at: None,
            ..file.clone()
        };
        held.files.insert(key(file), row);
        Ok(true)
    }

    async fn commit(&self, file: &LedgerFile) -> Result<bool> {
        let mut held = self.lock()?;
        let Some(row) = held.files.get_mut(&key(file)) else {
            return Ok(false);
        };
        if !row.committed {
            *row = LedgerFile {
                committed: true,
                ..file.clone()
            };
        }
        Ok(true)
    }

    async fn release(&self, file: &LedgerFile) -> Result<()> {
        let mut held = self.lock()?;
        if held
            .files
            .get(&key(file))
            .is_some_and(|row| !row.committed && row.sha256 == file.sha256)
        {
            held.files.remove(&key(file));
        }
        Ok(())
    }

    async fn remove(&self, scope: &Scope, ids: &[String]) -> Result<()> {
        let mut held = self.lock()?;
        for id in ids {
            held.files.remove(&(
                scope.app().to_owned(),
                scope.account().to_owned(),
                id.clone(),
            ));
        }
        Ok(())
    }

    async fn find(&self, scope: &Scope, id: &str) -> Result<Option<LedgerFile>> {
        let at = (
            scope.app().to_owned(),
            scope.account().to_owned(),
            id.to_owned(),
        );
        Ok(self.lock()?.files.get(&at).cloned())
    }

    async fn page(
        &self,
        scope: &Scope,
        after: &str,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<LedgerFile>> {
        Ok(self
            .lock()?
            .files
            .values()
            .filter(|f| owned(scope, f) && f.committed && f.id.as_str() > after)
            .filter(|f| f.expires_at.is_none_or(|at| at > now_ms))
            .take(limit)
            .cloned()
            .collect())
    }

    async fn due(&self, stale_before: i64, now_ms: i64, limit: usize) -> Result<Vec<LedgerFile>> {
        Ok(self
            .lock()?
            .files
            .values()
            .filter(|f| {
                (!f.committed && f.at < stale_before) || f.expires_at.is_some_and(|at| at <= now_ms)
            })
            .take(limit)
            .cloned()
            .collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::service::block_on;

    pub(crate) fn assert_reserving_keeps_a_committed_file(ledger: &dyn FileLedger) -> Result<()> {
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let caps = FileCaps {
            bytes: 100,
            files: 2,
        };
        let file = |id: &str, size: u64, sha256: &str| LedgerFile {
            app: "ward".to_owned(),
            account: "alice".to_owned(),
            id: id.to_owned(),
            size,
            sha256: Some(sha256.to_owned()),
            committed: true,
            at: 1_000,
            expires_at: None,
        };
        let stored = file("a", 60, "one");
        assert!(block_on(ledger.reserve(&stored, caps))?);
        assert!(block_on(ledger.commit(&stored))?);
        // A second upload of the same id whose `head` ran before the first one stored.
        for late in [file("a", 60, "one"), file("a", 80, "two")] {
            assert!(block_on(ledger.reserve(&late, caps))?);
            assert_eq!(block_on(ledger.find(&scope, "a"))?, Some(stored.clone()));
            block_on(ledger.release(&late))?;
            assert_eq!(
                block_on(ledger.page(&scope, "", 2_000, 10))?,
                vec![stored.clone()]
            );
        }
        assert!(block_on(ledger.reserve(&stored, caps))?);
        assert!(block_on(ledger.commit(&stored))?);
        // The 60 bytes are counted once: 40 still fit and 41 do not.
        assert!(!block_on(ledger.reserve(&file("b", 41, "b"), caps))?);
        assert!(block_on(ledger.reserve(&file("b", 40, "b"), caps))?);
        Ok(())
    }

    #[test]
    fn reserving_again_keeps_a_committed_file_in_memory() -> Result<()> {
        assert_reserving_keeps_a_committed_file(&MemoryFileLedger::default())
    }
}
