use crate::Degraded;
use serde::Serialize;
use tauri::State;

/// What the open of the local database had to do (`Degraded`, managed as the `Option<Degraded>`
/// returned by `Db::open`). `None` is a normal open.
///
/// `degraded` is true whenever recovery acted at all. The only recovery the store allows is
/// quarantine: the unreadable file is kept, its bytes and sidecars intact, at `quarantined_to`,
/// and a fresh persistent database replaced it, so recents, pins and the session restored from the
/// old file are gone from the UI but not from disk. There is no in-memory fallback: a database
/// that cannot be opened ends startup instead (`Db::open` returns the error).
#[derive(Serialize)]
pub struct PersistenceStatus {
    pub degraded: bool,
    /// Where the unreadable database was moved. Present whenever `degraded` is true.
    pub quarantined_to: Option<String>,
}

#[tauri::command]
pub fn persistence_status(state: State<'_, Option<Degraded>>) -> PersistenceStatus {
    status_of(state.as_ref())
}

fn status_of(degraded: Option<&Degraded>) -> PersistenceStatus {
    PersistenceStatus {
        degraded: degraded.is_some(),
        quarantined_to: degraded
            .and_then(|d| d.quarantined.as_ref())
            .map(|path| path.to_string_lossy().into_owned()),
    }
}
