//! The one-time import of an earlier release's flat data folder into the app root, before any
//! store opens. The old folder is only read and stays where it is, so an older build still works.
//!
//! A launch is never refused for a reason that a later launch cannot clear:
//! `AppRoot::migrate_at_launch` holds the rules for the copy, and a damaged database is left to the
//! store, which sets it aside and starts a fresh one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_app_settings::Document;
use rightkit_db::rusqlite::{self, Connection, ErrorCode, OpenFlags, TransactionBehavior};
use rightkit_roots::{AppRoot, MigrationOutcome};
use serde_json::{Map, Value};

use crate::settings::{import_missing_document, SETTINGS_KEY};

pub type LegacyImportError = Box<dyn std::error::Error>;

/// The version the settings and explorer documents are stored under.
const DOCUMENT_VERSION: u32 = 1;

/// What names the earlier release's data.
pub struct LegacyImport<'a> {
    /// The database file name, in the old folder and in the app root.
    pub database: &'a str,
    /// The table that records, in the copied database, that the import ran. Letters, digits and
    /// `_` only.
    pub marker_table: &'a str,
    /// The namespace of the settings documents.
    pub namespace: &'a str,
    /// How long a launch waits for another launch that is doing the import.
    pub wait: Duration,
}

/// The per-user data folder the earlier releases kept their folders in. On macOS it comes from the
/// account, never from `HOME`: a launch with another `HOME` would otherwise find nothing, start an
/// empty root and hide the old data for good.
#[cfg(target_os = "macos")]
pub fn released_data_folder() -> Result<PathBuf, LegacyImportError> {
    Ok(rightkit_fs::app_dirs::account_home()?.join("Library/Application Support"))
}

/// The per-user data folder the earlier releases kept their folders in.
#[cfg(not(target_os = "macos"))]
pub fn released_data_folder() -> Result<PathBuf, LegacyImportError> {
    Ok(dirs::data_dir().ok_or("Cannot locate the previous profile")?)
}

/// Copy `source` into `root` once, then move the older settings out of the copied database into
/// `settings.json` and `explorer.json`, only where those documents do not exist yet. Safe to call
/// on every launch and to repeat after a crash.
pub fn import_released_data(
    root: &AppRoot,
    source: &Path,
    import: &LegacyImport<'_>,
) -> Result<(), LegacyImportError> {
    let marker = import.marker_table;
    if marker.is_empty()
        || !marker
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("the import marker is not a plain table name".into());
    }
    let db = root.path(import.database)?;
    if root.migrate_at_launch(source, import.database, import.wait)?
        == MigrationOutcome::NothingToMigrate
        || !db.try_exists()?
        || is_imported(&db, marker)?
    {
        return Ok(());
    }
    let _lock = root.lock_writer_within(import.wait)?;
    match write_import(root, &db, import) {
        Err(error) if is_damage(&error) => Ok(()),
        outcome => outcome,
    }
}

fn is_damage(error: &LegacyImportError) -> bool {
    matches!(
        error
            .downcast_ref::<rusqlite::Error>()
            .and_then(rusqlite::Error::sqlite_error_code),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn is_imported(db: &Path, marker: &str) -> Result<bool, LegacyImportError> {
    let look = || -> Result<bool, LegacyImportError> {
        let db = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Ok(db.table_exists(None, marker)?)
    };
    match look() {
        Err(error) if is_damage(&error) => Ok(true),
        outcome => outcome,
    }
}

/// The transaction and the missing-only document imports make a repeat after a crash safe.
fn write_import(
    root: &AppRoot,
    db: &Path,
    import: &LegacyImport<'_>,
) -> Result<(), LegacyImportError> {
    let marker = import.marker_table;
    let mut db = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.table_exists(None, marker)? {
        return Ok(());
    }
    let check: String = tx.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Ok(());
    }
    // The store's one-step initialization does not add this column to an older table.
    if tx.table_exists(None, "pinned_files")? && !tx.column_exists(None, "pinned_files", "kind")? {
        tx.execute_batch("ALTER TABLE pinned_files ADD COLUMN kind TEXT NOT NULL DEFAULT 'file'")?;
    }
    if tx.table_exists(None, "settings_kv")? {
        let mut explorer = Map::new();
        let mut settings = None;
        {
            let mut query = tx.prepare("SELECT key, value FROM settings_kv")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let value: String = row.get(1)?;
                if key == SETTINGS_KEY {
                    settings = serde_json::from_str::<Map<String, Value>>(&value).ok();
                } else {
                    explorer.insert(key, Value::String(value));
                }
            }
        }
        for (file, fields) in [
            ("settings.json", settings),
            ("explorer.json", Some(explorer)),
        ] {
            if let Some(fields) = fields.filter(|v| !v.is_empty()) {
                let document = Document::open_path(root.path(file)?, import.namespace)?;
                import_missing_document(&document, DOCUMENT_VERSION, Some(fields))?;
            }
        }
    }
    tx.execute_batch(&format!(
        "CREATE TABLE {marker} (version INTEGER PRIMARY KEY); INSERT INTO {marker} VALUES (1)"
    ))?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_roots::Suite;
    use serde_json::json;

    const IMPORT: LegacyImport<'static> = LegacyImport {
        database: "app.db",
        marker_table: "_imported",
        namespace: "app",
        wait: Duration::from_secs(5),
    };

    struct Fixture {
        _tmp: tempfile::TempDir,
        source: PathBuf,
        root: AppRoot,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let source = base.join("old");
        std::fs::create_dir(&source).unwrap();
        let root = Suite::at(base.join("suite"))
            .unwrap()
            .app_root("App")
            .unwrap();
        Fixture {
            _tmp: tmp,
            source,
            root,
        }
    }

    fn old_database(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            r#"CREATE TABLE pinned_files (path TEXT);
               INSERT INTO pinned_files VALUES ('/a');
               CREATE TABLE settings_kv (key TEXT PRIMARY KEY, value TEXT);
               INSERT INTO settings_kv VALUES ('vr.settings.v1', '{"theme":"dark"}');
               INSERT INTO settings_kv VALUES ('tree', 'open');"#,
        )
        .unwrap();
    }

    fn value(root: &AppRoot, file: &str) -> Value {
        Document::open_path(root.path(file).unwrap(), "app")
            .unwrap()
            .get()
            .unwrap()
            .unwrap()
            .value
    }

    #[test]
    fn old_data_is_imported_once_and_the_old_database_is_untouched() {
        let f = fixture();
        old_database(&f.source.join("app.db"));
        let before = std::fs::read(f.source.join("app.db")).unwrap();

        import_released_data(&f.root, &f.source, &IMPORT).unwrap();
        assert_eq!(value(&f.root, "settings.json"), json!({ "theme": "dark" }));
        assert_eq!(value(&f.root, "explorer.json"), json!({ "tree": "open" }));
        let db = Connection::open(f.root.path("app.db").unwrap()).unwrap();
        let kind: String = db
            .query_row("SELECT kind FROM pinned_files", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kind, "file");
        drop(db);

        std::fs::remove_file(f.root.path("explorer.json").unwrap()).unwrap();
        import_released_data(&f.root, &f.source, &IMPORT).unwrap();
        assert!(!f.root.path("explorer.json").unwrap().exists());
        assert_eq!(std::fs::read(f.source.join("app.db")).unwrap(), before);
    }

    #[test]
    fn a_document_that_exists_is_not_overwritten() {
        let f = fixture();
        old_database(&f.source.join("app.db"));
        let existing = Document::open_path(f.source.join("settings.json"), "app").unwrap();
        import_missing_document(
            &existing,
            DOCUMENT_VERSION,
            Some(Map::from_iter([("theme".to_string(), json!("light"))])),
        )
        .unwrap();

        import_released_data(&f.root, &f.source, &IMPORT).unwrap();
        assert_eq!(value(&f.root, "settings.json"), json!({ "theme": "light" }));
    }

    #[test]
    fn no_old_data_and_a_damaged_database_do_not_stop_a_launch() {
        let f = fixture();
        import_released_data(&f.root, &f.source.join("missing"), &IMPORT).unwrap();
        assert!(!f.root.path("app.db").unwrap().exists());

        let f = fixture();
        std::fs::write(f.source.join("app.db"), [7u8; 4096]).unwrap();
        import_released_data(&f.root, &f.source, &IMPORT).unwrap();
        assert!(!f.root.path("settings.json").unwrap().exists());
    }

    #[test]
    fn a_marker_that_is_not_a_table_name_is_refused_before_anything_is_copied() {
        let f = fixture();
        old_database(&f.source.join("app.db"));
        let import = LegacyImport {
            marker_table: "not a name",
            ..IMPORT
        };
        assert!(import_released_data(&f.root, &f.source, &import).is_err());
        assert!(!f.root.path("app.db").unwrap().exists());
    }
}
