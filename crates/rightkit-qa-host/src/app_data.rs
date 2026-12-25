//! The usual answers to [`QaApp`](crate::QaApp)'s data questions. Every path and name comes from the
//! app.

use rightkit_fs::app_dirs::{AppDirs, AppId, Options};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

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

/// [`data_roots_with_webview`] plus `roaming_folder` in the Windows Roaming profile, for an app
/// that also keeps data there. Elsewhere the same as [`data_roots_with_webview`].
pub fn data_roots_with_roaming(
    data: PathBuf,
    bundle_id: &str,
    roaming_folder: &str,
) -> Vec<PathBuf> {
    let mut roots = data_roots_with_webview(data, bundle_id);
    if cfg!(windows) {
        roots.extend(
            std::env::var_os("APPDATA").map(|roaming| Path::new(&roaming).join(roaming_folder)),
        );
    }
    roots
}

/// The webview's own folder for `bundle_id`, wherever the data root is: `~/Library/WebKit/<bundle_id>`
/// on macOS, else `<bundle_id>` in the local data folder (on Windows Local, not Roaming, AppData).
pub fn webview_root(bundle_id: &'static str) -> Result<PathBuf, String> {
    let dirs = AppDirs::resolve_with_options(AppId::new(bundle_id, None), &Options::current())
        .map_err(|error| error.to_string())?;
    Ok(if cfg!(target_os = "macos") {
        dirs.home.join("Library/WebKit").join(bundle_id)
    } else {
        dirs.local
    })
}

/// `roots`, each created when it is missing: a first session on a computer without the app's data is
/// then also undone.
pub fn created(roots: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    for root in &roots {
        std::fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
    }
    Ok(roots)
}

/// [`QaApp::newest_work`](crate::QaApp::newest_work) for an app that keeps its work in files: the
/// newest change, in milliseconds since 1970, among the entries of `folders` and among `files`.
/// `None` when none of them exists.
pub fn newest_change(folders: &[PathBuf], files: &[PathBuf]) -> Option<i64> {
    let entries = folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    entries
        .chain(files.iter().cloned())
        .filter_map(|path| {
            let changed = path.metadata().ok()?.modified().ok()?;
            let since = changed.duration_since(UNIX_EPOCH).ok()?;
            i64::try_from(since.as_millis()).ok()
        })
        .max()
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
    fn the_webview_folder_is_outside_the_roaming_data() {
        let web = webview_root("app.sample").unwrap();
        assert!(web.is_absolute());
        let expected = if cfg!(target_os = "macos") {
            "Library/WebKit/app.sample"
        } else if cfg!(windows) {
            "Local/app.sample"
        } else {
            "app.sample"
        };
        assert!(web.ends_with(expected), "{}", web.display());
    }

    #[test]
    fn missing_roots_are_created_and_an_unusable_one_is_named() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("a/data");
        assert_eq!(created(vec![data.clone()]), Ok(vec![data.clone()]));
        assert!(data.is_dir());
        let file = root.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(created(vec![file]).unwrap_err().contains("file"));
    }

    #[test]
    fn the_newest_change_is_found_in_folders_and_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("work");
        std::fs::create_dir(&folder).unwrap();
        let queue = root.path().join("queue.json");
        let folders = [folder.clone(), root.path().join("absent")];
        let files = [queue.clone()];
        assert_eq!(newest_change(&folders, &files), None);
        let write_at = |path: &Path, ms: u64| {
            let file = std::fs::File::create(path).unwrap();
            file.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(ms))
                .unwrap();
        };
        write_at(&queue, 5_000);
        assert_eq!(newest_change(&folders, &files), Some(5_000));
        write_at(&folder.join("a.md"), 9_000);
        write_at(&folder.join("b.md"), 7_000);
        assert_eq!(newest_change(&folders, &files), Some(9_000));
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
