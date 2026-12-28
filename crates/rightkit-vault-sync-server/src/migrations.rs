//! Idempotent SQL migration parsing and normalization shared between the Cloudflare Workers
//! D1 self-migrator (`rightkit-vault-sync-worker`) and native SQLite concurrency tests.

/// DDL creating the migration tracking table idempotently on first start.
pub const CREATE_MIGRATIONS_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS _rk_migrations (\
  id TEXT NOT NULL PRIMARY KEY, \
  applied_at INTEGER NOT NULL\
)";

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

/// Rewrite bare `CREATE TABLE` / `CREATE [UNIQUE] INDEX` / `CREATE TRIGGER` statements into
/// idempotent `IF NOT EXISTS` forms so concurrent first-start migrations never fail with
/// `already exists`.
pub fn make_ddl_idempotent(stmt: &str) -> String {
    let trimmed = stmt.trim();
    let upper = trimmed.to_ascii_uppercase();
    for prefix in [
        "CREATE TABLE ",
        "CREATE UNIQUE INDEX ",
        "CREATE INDEX ",
        "CREATE TRIGGER ",
    ] {
        if upper.starts_with(prefix) {
            let rest = trimmed.get(prefix.len()..).unwrap_or("");
            if rest.trim_start().to_ascii_uppercase().starts_with("IF NOT EXISTS ") {
                return trimmed.to_owned();
            }
            return format!("{prefix}IF NOT EXISTS {rest}");
        }
    }
    trimmed.to_owned()
}

/// Returns `true` when a SQLite/D1 error string indicates an idempotent `ALTER TABLE ... ADD COLUMN`
/// column that was already added by a concurrent or earlier migration.
pub fn is_duplicate_column_error(err_msg: &str) -> bool {
    err_msg.to_ascii_lowercase().contains("duplicate column name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_triggers_and_makes_ddl_idempotent() {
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
        assert!(make_ddl_idempotent(stmts.first().map(String::as_str).unwrap_or(""))
            .starts_with("CREATE TABLE IF NOT EXISTS foo"));
        assert!(make_ddl_idempotent(stmts.get(1).map(String::as_str).unwrap_or(""))
            .starts_with("CREATE INDEX IF NOT EXISTS idx_foo"));
        let trg = make_ddl_idempotent(stmts.get(2).map(String::as_str).unwrap_or(""));
        assert!(trg.starts_with("CREATE TRIGGER IF NOT EXISTS trg_foo"));
        assert!(trg.contains("END"));
    }

    #[test]
    fn detects_duplicate_column_errors() {
        assert!(is_duplicate_column_error("SQLITE_ERROR: duplicate column name: floor_seq"));
        assert!(!is_duplicate_column_error("SQLITE_ERROR: no such table: zones"));
    }
}
