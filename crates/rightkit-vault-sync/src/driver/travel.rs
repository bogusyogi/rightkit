//! Travel while the account syncs. `rightkit_password_vault::travel` moves the chosen collections into files; the sync
//! state file still holds their sealed revisions and the key wraps this device can open, so it goes to the same folder
//! and sync stays off until the collections are back.
//!
//! ```text
//! vault.travel.status                          -> {away, collections}
//! vault.travel.leave  {folder, collections}    -> {away: [{collection, file}], sync_state}
//! vault.travel.return {folder}                 -> {returned: [id], away}
//! ```
//!
//! `<vault file>.away` (`{"format": "<app>-away/1", "collections": [id]}`) is written before anything leaves. While it
//! is there no sync starts: with the state file gone a new client would forget every device and every pin. The limits
//! of the travel module hold, and the marker, the sync host and the bearer token stay on this device.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rightkit_password_vault::travel;
use serde_json::{json, Value};

use super::{off_status, refuse, text, with_vault, Fail, JobResult, SyncHost};

pub const AWAY_MESSAGE: &str = "sync is off while collections are away from this device";
/// The sync state's name in the folder the collections went to.
const STATE_FILE: &str = "sync-state.rkaway-sync";
const MAX_COLLECTIONS: usize = 256;

fn marker_path(host: &SyncHost) -> PathBuf {
    host.vault_path.with_extension("rkpv.away")
}

fn marker_format(host: &SyncHost) -> String {
    format!("{}-away/1", host.format_prefix)
}

/// A marker that cannot be read still keeps sync off.
pub fn is_away(host: &SyncHost) -> bool {
    marker_path(host).symlink_metadata().is_ok()
}

fn away_ids(host: &SyncHost) -> JobResult<Vec<String>> {
    let bytes = match std::fs::read(marker_path(host)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(refuse(
                "state",
                format!("the travel record could not be read: {e}"),
            ))
        }
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|doc| doc.get("format").and_then(Value::as_str) == Some(&marker_format(host)))
        .and_then(|doc| ids_of(doc.get("collections")?))
        .ok_or_else(|| refuse("state", "the travel record is damaged"))
}

fn ids_of(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array().filter(|l| l.len() <= MAX_COLLECTIONS)?;
    list.iter()
        .map(|id| id.as_str().map(str::to_string))
        .collect()
}

fn write_marker(host: &SyncHost, ids: &[String]) -> JobResult<()> {
    let bytes = json!({ "format": marker_format(host), "collections": ids }).to_string();
    rightkit_fs::atomic::atomic_write_private(&marker_path(host), bytes.as_bytes()).map_err(|e| {
        refuse(
            "state",
            format!("the travel record could not be written: {e}"),
        )
    })
}

pub(super) fn clear_marker(host: &SyncHost) -> JobResult<()> {
    remove(&marker_path(host)).map_err(|e| {
        refuse(
            "state",
            format!("the travel record could not be removed: {e}"),
        )
    })
}

pub(super) fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn folder_of(params: &Value) -> JobResult<PathBuf> {
    let folder = PathBuf::from(text(params, "folder")?.trim());
    if folder.is_absolute() && folder.is_dir() {
        Ok(folder)
    } else {
        Err(refuse("invalid", "choose an existing folder"))
    }
}

/// The ids of `ids` the vault does not hold.
fn missing(host: &SyncHost, ids: &[String]) -> JobResult<Vec<String>> {
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let held = with_vault(&handle, |v| Ok(v.collections()?)).map_err(Fail::into_job)?;
    Ok(ids
        .iter()
        .filter(|id| !held.iter().any(|c| &c.id == *id))
        .cloned()
        .collect())
}

pub fn status(host: &SyncHost) -> Value {
    json!({
        "away": is_away(host),
        "collections": away_ids(host).unwrap_or_default(),
    })
}

/// Moves the sync state into `folder`. A copy already there is replaced only by the state it came from: the local file
/// is removed after the copy reads back the same.
fn move_state_out(host: &SyncHost, folder: &Path) -> Result<bool, String> {
    let bytes = match std::fs::read(&host.snapshot_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let target = folder.join(STATE_FILE);
    rightkit_fs::atomic::atomic_write_private(&target, &bytes).map_err(|e| e.to_string())?;
    if std::fs::read(&target).map_err(|e| e.to_string())? != bytes {
        return Err("the copy does not read back the same".to_string());
    }
    remove(&host.snapshot_path).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn leave(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let folder = folder_of(params)?;
    let ids = params
        .get("collections")
        .and_then(ids_of)
        .filter(|ids| !ids.is_empty())
        .ok_or_else(|| refuse("invalid", "name the collections to take away"))?;
    let before = away_ids(host)?;
    let vault_dir = host
        .vault_path
        .parent()
        .ok_or_else(|| refuse("error", "the vault has no folder"))?;
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;

    let mut all = before.clone();
    all.extend(ids.iter().filter(|id| !before.contains(id)).cloned());
    write_marker(host, &all)?;
    host.stop_and_wait()?;
    let left = with_vault(&handle, |v| Ok(travel::leave(v, vault_dir, &ids, &folder)?));
    // A failure can come after some of them left: the record keeps exactly the ones that are gone.
    let gone = missing(host, &all)?;
    if gone.is_empty() {
        clear_marker(host)?;
        SyncHost::ensure_started(host);
    } else if gone != all {
        write_marker(host, &gone)?;
    }
    let state = if gone.is_empty() {
        Ok(false)
    } else {
        host.publish(off_status(true, "travel", AWAY_MESSAGE));
        move_state_out(host, &folder)
    };
    let left = left.map_err(Fail::into_job)?;
    let moved = state.map_err(|e| {
        refuse(
            "sync_state_left",
            format!(
                "the collections are away, but this device's sync state still holds sealed copies of them: {e}. \
                 Run it again with the same folder"
            ),
        )
    })?;
    let left: Vec<Value> = left
        .iter()
        .map(|a| json!({ "collection": a.collection, "file": a.file }))
        .collect();
    Ok(json!({ "away": left, "sync_state": moved }))
}

pub fn come_back(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let folder = folder_of(params)?;
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let back =
        with_vault(&handle, |v| Ok(travel::come_back(v, &folder)?)).map_err(Fail::into_job)?;
    let away = away_ids(host)?;
    let gone = missing(host, &away)?;
    if is_away(host) {
        put_state_back(host, &folder)?;
        if gone.is_empty() {
            clear_marker(host)?;
        } else {
            write_marker(host, &gone)?;
        }
    }
    host.boot_failed.store(false, Ordering::SeqCst);
    SyncHost::ensure_started(host);
    Ok(json!({
        "returned": back.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        "away": gone,
    }))
}

/// The state comes back with the first folder that holds it. Sync must not start without it once this device synced.
fn put_state_back(host: &SyncHost, folder: &Path) -> JobResult<()> {
    let synced = host.server_host().is_some();
    if host.snapshot_path.exists() || !synced {
        return Ok(());
    }
    let failed = |e: String| {
        refuse(
            "sync_state_missing",
            format!("the collections are back, but not this device's sync state, so sync stays off: {e}"),
        )
    };
    let bytes = std::fs::read(folder.join(STATE_FILE)).map_err(|e| failed(e.to_string()))?;
    rightkit_fs::atomic::atomic_write_private(&host.snapshot_path, &bytes)
        .map_err(|e| failed(e.to_string()))
}
