//! One program for the tests that change nothing shared by their process, so the crate links once for them all.
mod checkpoint_job;
mod cipher_providers;
mod encrypted_lifecycle;
mod encrypted_rebuild;
mod failed_open_keeps_wal;
mod history_key_recovery;
mod integrity_recovery;
mod membrane;
mod migrate_gaps;
mod open_or_degrade;
mod quarantine_options;
mod quarantine_resume;
mod read_pool;
mod restore;
mod unreadable_recovery;
mod version_table;
mod write_txn_unchecked;
