//! The usual answers to [`QaApp`](crate::QaApp)'s data questions. Every path and name comes from the
//! app.

use std::path::{Path, PathBuf};

/// The data root and the webview's folder for `bundle_id`: `Library/WebKit/<bundle_id>` on macOS
/// for a root under `Library/Application Support`, else `<bundle_id>` beside the root.
pub fn data_roots_with_webview(data: PathBuf, bundle_id: &str) -> Vec<PathBuf> {
    let web = if cfg!(target_os = "macos") {
        data.parent()
            .and_then(Path::parent)
            .map(|library| library.join("WebKit").join(bundle_id))
    } else {
        data.parent().map(|local| local.join(bundle_id))
    };
    std::iter::once(data).chain(web).collect()
}

/// [`QaApp::data_key`](crate::QaApp::data_key) over the app's credential read.
pub fn stored_data_key(key: Result<Option<String>, String>) -> Result<String, String> {
    key?.ok_or_else(|| "the database key is not in the credential store".to_string())
}

/// The newest delivery time of a transcript history, `0` for an empty one, or `None` when there is
/// no database, no key or it cannot be read. The key is only asked for when the database exists.
/// The app picks the SQLCipher provider on `rightkit-db`.
#[cfg(feature = "history")]
pub fn newest_delivery(
    database: &Path,
    key: impl FnOnce() -> Result<Option<String>, String>,
) -> Option<i64> {
    if !database.is_file() {
        return None;
    }
    let key = key().ok()??;
    let history = rightkit_db::DbOptions::new(database)
        .with_passphrase(key)
        .open_read_only()
        .ok()?;
    let newest = "SELECT coalesce(max(delivered_at_ms), 0) FROM delivery_history";
    history.query_row(newest, [], |row| row.get(0)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_webview_folder_follows_the_data_root() {
        let data = PathBuf::from("Library/Application Support/SampleData");
        let web = if cfg!(target_os = "macos") {
            "Library/WebKit/app.sample"
        } else {
            "Library/Application Support/app.sample"
        };
        assert_eq!(
            data_roots_with_webview(data.clone(), "app.sample"),
            [data, PathBuf::from(web)]
        );
    }

    #[test]
    fn a_missing_key_is_refused() {
        assert_eq!(stored_data_key(Ok(Some("k".into()))), Ok("k".into()));
        assert!(stored_data_key(Ok(None)).is_err());
        assert_eq!(stored_data_key(Err("denied".into())), Err("denied".into()));
    }

    #[cfg(feature = "history")]
    #[test]
    fn a_missing_database_is_not_asked_for_its_key() {
        let root = tempfile::tempdir().unwrap();
        let absent = root.path().join("absent.sqlite");
        assert_eq!(newest_delivery(&absent, || panic!("key read")), None);
    }

    #[cfg(feature = "history")]
    #[test]
    fn the_newest_delivery_is_read_with_the_key() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("history.sqlite");
        let writer = rightkit_db::DbOptions::new(&database)
            .with_passphrase("k")
            .open_writer()
            .unwrap();
        writer
            .execute_batch(
                "CREATE TABLE delivery_history (delivered_at_ms INTEGER);
                 INSERT INTO delivery_history VALUES (3), (9), (5);",
            )
            .unwrap();
        drop(writer);
        assert_eq!(newest_delivery(&database, || Ok(Some("k".into()))), Some(9));
        assert_eq!(newest_delivery(&database, || Ok(None)), None);
    }
}
