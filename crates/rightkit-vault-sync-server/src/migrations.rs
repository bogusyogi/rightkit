//! Transactional SQL migration runner shared between the Cloudflare Workers D1 host
//! (`rightkit-vault-sync-worker`) and native SQLite concurrency tests (`rightkit-vault-sync-server`).
//!
//! Each migration runs as ONE atomic batch/transaction whose first statement inserts its `id` into
//! `_rk_migrations (id PRIMARY KEY)`. Under simultaneous cold starts, the winning isolate commits the
//! row and DDL together; the losing isolate fails on the primary key constraint without executing any
//! DDL twice, re-reads `_rk_migrations`, and continues.

use std::collections::BTreeSet;

use async_trait::async_trait;

use crate::error::Result;

/// DDL creating the migration tracking table idempotently on first start.
pub const CREATE_MIGRATIONS_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS _rk_migrations (\
  id TEXT NOT NULL PRIMARY KEY, \
  applied_at INTEGER NOT NULL\
)";

/// Storage backend hook for [`run_migrations_once`].
///
/// Implemented by `D1SyncStore` (via `D1Database::batch`) and by SQLite tests (via an `IMMEDIATE`
/// transaction) so both exercise the exact same migration loop.
#[async_trait(?Send)]
pub trait MigrationBatchExecutor {
    /// Ensure `_rk_migrations` exists.
    async fn ensure_tracking_table(&self) -> Result<()>;

    /// If the database was previously migrated by Wrangler (`d1_migrations`), copy its applied
    /// migration filenames into `_rk_migrations` (`INSERT OR IGNORE`) so they are never re-run.
    async fn adopt_wrangler_migrations(&self, now_ms: i64) -> Result<()>;

    /// Load every migration ID currently recorded in `_rk_migrations`.
    async fn applied_migrations(&self) -> Result<BTreeSet<String>>;

    /// Atomically execute `INSERT INTO _rk_migrations (id, applied_at) VALUES (?1, ?2)` followed by
    /// all `statements` in ONE transaction/batch.
    ///
    /// Returns `Ok(true)` if this caller applied the migration, or `Ok(false)` if another concurrent
    /// cold start won the `_rk_migrations` primary key (in which case the batch rolled back cleanly
    /// and changed nothing).
    async fn apply_migration_batch(
        &self,
        id: &str,
        statements: &[String],
        now_ms: i64,
    ) -> Result<bool>;
}

/// Returns `true` when a SQLite/D1 error string indicates a primary-key / unique-constraint conflict
/// from a concurrent cold start inserting the same `_rk_migrations.id`.
pub fn is_unique_constraint_error(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    lower.contains("unique constraint failed") || lower.contains("primary key constraint failed")
}

/// Apply all pending `migrations` in order so each migration runs at most once even under
/// simultaneous cold starts. Returns the number of migrations actually applied by this caller.
pub async fn run_migrations_once<E: MigrationBatchExecutor>(
    exec: &E,
    migrations: &[(&str, &str)],
    now_ms: i64,
) -> Result<usize> {
    exec.ensure_tracking_table().await?;
    exec.adopt_wrangler_migrations(now_ms).await?;

    let mut applied = exec.applied_migrations().await?;
    let mut newly_applied = 0usize;

    for &(id, sql) in migrations {
        if applied.contains(id) {
            continue;
        }
        let statements = split_sql_statements(sql);
        if exec.apply_migration_batch(id, &statements, now_ms).await? {
            newly_applied = newly_applied.saturating_add(1);
            applied.insert(id.to_owned());
        } else {
            // Lost the race on `_rk_migrations` PK: batch rolled back cleanly; re-read applied set.
            applied = exec.applied_migrations().await?;
            if !applied.contains(id) {
                // Retry once if the conflicting row disappeared unexpectedly.
                if exec.apply_migration_batch(id, &statements, now_ms).await? {
                    newly_applied = newly_applied.saturating_add(1);
                    applied.insert(id.to_owned());
                } else {
                    applied = exec.applied_migrations().await?;
                }
            }
        }
    }

    Ok(newly_applied)
}

/// Split a SQL migration file into individual executable statements while preserving
/// `CREATE TRIGGER ... BEGIN ... END;` blocks, `--` line comments, and `'...'` string literals.
pub fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut in_single_quote = false;
    let mut in_line_comment = false;
    let mut trigger_depth: usize = 0;

    let bytes = sql.as_bytes();
    let mut i = 0usize;

    while let Some(&b) = bytes.get(i) {
        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
                current.push('\n');
            }
            i = i.saturating_add(1);
            continue;
        }

        if in_single_quote {
            if let Some(ch) = sql.get(i..).and_then(|s| s.chars().next()) {
                current.push(ch);
                i = i.saturating_add(ch.len_utf8());
                if ch == '\'' {
                    if bytes.get(i) == Some(&b'\'') {
                        current.push('\'');
                        i = i.saturating_add(1);
                    } else {
                        in_single_quote = false;
                    }
                }
            } else {
                break;
            }
            continue;
        }

        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            in_line_comment = true;
            i = i.saturating_add(2);
            continue;
        }

        if b == b'\'' {
            in_single_quote = true;
            current.push('\'');
            i = i.saturating_add(1);
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while let Some(&c) = bytes.get(i) {
                if c.is_ascii_alphanumeric() || c == b'_' {
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            if let Some(word) = sql.get(start..i) {
                current.push_str(word);
                if word.eq_ignore_ascii_case("BEGIN") {
                    trigger_depth = trigger_depth.saturating_add(1);
                } else if word.eq_ignore_ascii_case("END") && trigger_depth > 0 {
                    trigger_depth = trigger_depth.saturating_sub(1);
                }
            }
            continue;
        }

        if b == b';' && trigger_depth == 0 {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                statements.push(trimmed.to_owned());
            }
            current.clear();
            i = i.saturating_add(1);
            continue;
        }

        if let Some(ch) = sql.get(i..).and_then(|s| s.chars().next()) {
            current.push(ch);
            i = i.saturating_add(ch.len_utf8());
        } else {
            break;
        }
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        statements.push(trimmed.to_owned());
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_triggers_and_comments_cleanly() {
        let sql = "
            -- comment with ; semicolon
            CREATE TABLE foo (id TEXT PRIMARY KEY);
            CREATE INDEX idx_foo ON foo (id);
            CREATE TRIGGER trg_foo AFTER INSERT ON foo
            BEGIN
              INSERT OR IGNORE INTO bar VALUES (NEW.id, 'semi;colon');
              UPDATE bar SET n = n + 1 WHERE id = NEW.id;
            END;
        ";
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 3);
        assert!(stmts
            .first()
            .is_some_and(|s| s.starts_with("CREATE TABLE foo")));
        assert!(stmts
            .get(1)
            .is_some_and(|s| s.starts_with("CREATE INDEX idx_foo")));
        assert!(stmts
            .get(2)
            .is_some_and(|s| s.starts_with("CREATE TRIGGER trg_foo") && s.contains("END")));
    }

    #[test]
    fn detects_unique_constraint_errors() {
        assert!(is_unique_constraint_error(
            "UNIQUE constraint failed: _rk_migrations.id"
        ));
        assert!(!is_unique_constraint_error("no such table: zones"));
    }
}
