//! Embedded D1 SQL migrations applied idempotently by the Worker on first start.
//!
//! No SQL is ever sent from the browser or setup relay; the Worker carries its own canonical schema.

pub const EMBEDDED_MIGRATIONS: &[(&str, &str)] = &[
    ("0001_init.sql", include_str!("../migrations/0001_init.sql")),
    (
        "0002_erase_and_compaction.sql",
        include_str!("../migrations/0002_erase_and_compaction.sql"),
    ),
    (
        "0003_account_log.sql",
        include_str!("../migrations/0003_account_log.sql"),
    ),
    (
        "0004_pair_and_recovery.sql",
        include_str!("../migrations/0004_pair_and_recovery.sql"),
    ),
    (
        "0005_single_owner_claim.sql",
        include_str!("../migrations/0005_single_owner_claim.sql"),
    ),
    (
        "0006_file_ledger.sql",
        include_str!("../migrations/0006_file_ledger.sql"),
    ),
    (
        "0007_deployment_secrets.sql",
        include_str!("../migrations/0007_deployment_secrets.sql"),
    ),
    (
        "0008_file_tombstones.sql",
        include_str!("../migrations/0008_file_tombstones.sql"),
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_vault_sync_server::split_sql_statements;

    #[test]
    fn all_embedded_migrations_split_cleanly_including_triggers() {
        assert_eq!(EMBEDDED_MIGRATIONS.len(), 8);
        for &(id, sql) in EMBEDDED_MIGRATIONS {
            let stmts = split_sql_statements(sql);
            assert!(!stmts.is_empty(), "migration {id} yielded zero statements");
            for stmt in &stmts {
                assert!(!stmt.trim().is_empty());
            }
            if id == "0006_file_ledger.sql" {
                let trigger_count = stmts
                    .iter()
                    .filter(|s| s.to_ascii_uppercase().starts_with("CREATE TRIGGER"))
                    .count();
                assert_eq!(
                    trigger_count, 3,
                    "0006_file_ledger.sql must yield 3 intact triggers"
                );
            }
        }
    }
}
