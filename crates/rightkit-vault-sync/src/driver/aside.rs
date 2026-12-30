//! `vault.sync.set_aside {}` -> `{folder, unsent}`: the vault of this device, moved out of the way so that the device
//! can sign in again. For a device that was removed from the account, or a vault restored from a backup file.
//!
//! Nothing is deleted from disk. The files go into a new folder `set-aside-<UTC date>[-n]` beside the vault file, with a
//! backup file of the vault (`<vault>.rkbackup`, attached files beside it) that `vault.backup.restore` reads. The
//! device's sync keys and sync token leave the credential store and the sync server is forgotten; a failure to remove
//! the keys that only open the old vault here is noticed, not fatal. `unsent`: the server may not have everything this
//! vault has.
//!
//! The order, with `<vault file>.set-aside` naming the folder:
//! 1. folder, backup file, marker: nothing of the vault has moved. A restart removes them.
//! 2. the vault file is renamed into the folder. This is the commit.
//! 3. the rest is moved, the keys and the sync server are forgotten, the marker is removed. A restart repeats this.
//!
//! The install marker of a join or restore cannot serve: it is cleared by the next unlock and undoes by deleting.
//!
//! Lock order, outermost first: `recovery::TURN`, `join` / `signing_in`, `moving`, the file lock
//! `<vault file>.set-aside.lock` (other processes), `backup::RUNNING`, the actor's `turn`, the vault lock, then `ctl`
//! and the status and settings. A join that finishes takes `moving` while it holds `join`, so a move, which holds
//! `moving`, only ever tries `join` and `signing_in` and never waits for them.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use rightkit_fs::lock::{FileLock, LockKind, LockOptions};
use rightkit_password_vault::engine::{attachment_dir, forget_device_unlock, EngineUse};
use rightkit_password_vault::{chooser_index_path, Vault};
use serde_json::{json, Value};

use super::{
    backup, device_keys, files, now_secs, off_status, recovery, refuse, travel, JobError,
    JobResult, SyncHost, DEVICE_KEY_ACCOUNT, TOKEN_ACCOUNT,
};
use crate::mirror::load_state;
use crate::DeviceKeys;

const FORMAT: &str = "rightkit-set-aside/1";
const FOLDER_PREFIX: &str = "set-aside-";
/// More moves than this on one day are refused.
const MAX_PER_DAY: u32 = 100;

struct Plan {
    folder: PathBuf,
    account: String,
    unsent: bool,
}

/// No sync run starts while this is held.
struct Leaving<'a>(&'a AtomicBool);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn state(what: &str, error: impl std::fmt::Display) -> JobError {
    refuse("state", format!("{what}: {error}"))
}

/// `path` with `suffix` after its whole name.
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn marker_path(host: &SyncHost) -> PathBuf {
    suffixed(&host.vault_path, ".set-aside")
}

/// Where `path` goes inside `folder`.
fn within(folder: &Path, path: &Path) -> JobResult<PathBuf> {
    path.file_name()
        .map(|name| folder.join(name))
        .ok_or_else(|| refuse("state", "the vault file has no name"))
}

fn backup_file(host: &SyncHost, folder: &Path) -> JobResult<PathBuf> {
    within(folder, &host.vault_path.with_extension("rkbackup"))
}

fn there(path: &Path) -> JobResult<bool> {
    path.try_exists()
        .map_err(|e| state("a file of the vault could not be checked", e))
}

/// Held by the one process that moves the vault or finishes a move, so that no other takes a live one back.
fn claim(host: &SyncHost) -> JobResult<FileLock> {
    let path = suffixed(&host.vault_path, ".set-aside.lock");
    FileLock::acquire_kind(&path, LockKind::Flock, &LockOptions::default())
        .map_err(|e| refuse("busy", format!("the vault is being moved: {e}")))
}

/// Whether a join or sign-in is open. One that is being worked on counts, and is not waited for.
fn under_way<T>(slot: &Mutex<Option<T>>, open: impl FnOnce(&T) -> bool) -> JobResult<bool> {
    match slot.try_lock() {
        Ok(held) => Ok(held.as_ref().is_some_and(open)),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Poisoned(_)) => Err(refuse("error", "the sign-in state is unavailable")),
    }
}

pub(super) fn set_aside(
    host: &Arc<SyncHost>,
    lock_everything: impl FnOnce() -> JobResult<()>,
) -> JobResult<Value> {
    let done = move_aside(host, lock_everything);
    // Also after a failure that came past the commit.
    if let (Ok(false), Some(gone)) = (host.vault_path.try_exists(), host.gone.get()) {
        gone();
    }
    done
}

fn move_aside(
    host: &Arc<SyncHost>,
    lock_everything: impl FnOnce() -> JobResult<()>,
) -> JobResult<Value> {
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("error", "the vault is unavailable"))?;
    if handle.asked_by_extension() {
        return Err(refuse(
            "forbidden",
            "only the window may set the vault aside",
        ));
    }
    // Held by a restore, an export and a recovery code change while they write. Taken before `moving`, as a restore
    // takes them.
    let _turn = recovery::TURN
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _moving = host.moving.lock().unwrap_or_else(PoisonError::into_inner);
    let nothing = || refuse("no_vault", "there is no vault on this device");
    if !there(&marker_path(host))? && !there(&host.vault_path)? {
        return Err(nothing());
    }
    let _claim = claim(host)?;
    // An earlier move that was cut short is this one.
    if let Some(done) = finish_marked(host)? {
        return Ok(done);
    }
    if !there(&host.vault_path)? {
        return Err(nothing());
    }
    if travel::is_away(host) {
        return Err(refuse(
            "travel_away",
            "bring the collections that are away back first",
        ));
    }
    let joining = under_way(&host.join, super::join::Join::open)?;
    if joining || under_way(&host.signing_in, |_| true)? {
        return Err(refuse("join_open", "a join or sign-in is under way"));
    }
    handle.as_engine(EngineUse::Sync, || {
        handle.access().with(|vault| settled(vault))
    })?;

    host.leaving.store(true, Ordering::SeqCst);
    let _leaving = Leaving(&host.leaving);
    lock_everything()?;
    host.stop_and_wait()?;
    // A scheduled backup writes its record beside the vault until it ends.
    let _backup = backup::RUNNING
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    handle.retire(
        |vault| prepare(host, vault),
        |plan| {
            let moved = within(&plan.folder, &host.vault_path).and_then(|target| {
                std::fs::rename(&host.vault_path, target)
                    .map_err(|e| state("the vault file could not be moved", e))
            });
            if let Err(error) = moved {
                abandon(host, &plan.folder)?;
                return Err(error);
            }
            finish(host, &plan)
        },
    )
}

fn settled(vault: &Vault) -> JobResult<()> {
    if vault.password_change_pending() {
        return Err(super::change_unsettled("unlock and finish it first"));
    }
    Ok(())
}

/// [`unsent_in`] for this host's vault.
fn unsent(host: &SyncHost, vault: &Vault) -> bool {
    let state = std::fs::read(&host.snapshot_path).ok();
    // Asked for only where there is a state to read: asking can make keys.
    let keys = state.as_ref().and_then(|_| device_keys(&host.store).ok());
    unsent_in(
        &host.vault_path,
        vault,
        state.as_deref(),
        &host.state_format(),
        keys,
    )
}

/// Whether the server may lack something: a change still queued, an attached file it is not known to have, or a head in
/// the vault that it has not accepted (saved or deleted while sync was not running). A delete that came from the server
/// left a head of its own here, so a delete counts as sent when the server's item is deleted, or when it never had the
/// item. `state` is the saved sync
/// state written under `format`, `keys` this device's. A vault with no readable sync state cannot say, so it may.
/// Decrypts nothing of the vault, so it works locked. The caller keeps writers of the vault out while it asks and acts.
pub fn unsent_in(
    vault_path: &Path,
    vault: &Vault,
    state: Option<&[u8]>,
    format: &str,
    keys: Option<DeviceKeys>,
) -> bool {
    if files::unsent(vault_path) {
        return true;
    }
    let heads = vault.head_marks();
    let client = state
        .zip(keys)
        .and_then(|(bytes, keys)| load_state(bytes, format, vault.account(), keys).ok());
    let Some((client, ..)) = client else {
        return !heads.is_empty();
    };
    if !client.pending_ops().is_empty() {
        return true;
    }
    let refused: BTreeSet<String> = client.refused().into_iter().map(|(op, _)| op).collect();
    let sent: BTreeSet<String> = client
        .revision_map()
        .links()
        .into_iter()
        .filter(|link| !refused.contains(&link.op_id))
        .map(|link| link.vault_revision)
        .collect();
    heads.iter().any(|(collection, item, revision, deleted)| {
        if !*deleted {
            return !sent.contains(revision);
        }
        // The server never knew an item made and deleted here before any pass: there is nothing to send.
        client.item(collection, item).is_some_and(|view| {
            !view.is_deleted() || view.heads.iter().any(|h| refused.contains(&h.op_id))
        })
    })
}

/// A new folder that no earlier move has.
fn new_folder(host: &SyncHost) -> JobResult<PathBuf> {
    let beside = host
        .vault_path
        .parent()
        .ok_or_else(|| refuse("state", "the vault has no folder"))?;
    let day = date(now_secs());
    for n in 1..=MAX_PER_DAY {
        let folder = beside.join(match n {
            1 => format!("{FOLDER_PREFIX}{day}"),
            _ => format!("{FOLDER_PREFIX}{day}-{n}"),
        });
        match std::fs::create_dir(&folder) {
            Ok(()) => {
                rightkit_fs::ensure_private_dir(&folder)
                    .map_err(|e| state("the folder could not be made private", e))?;
                return Ok(folder);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(state("the folder could not be made", e)),
        }
    }
    Err(refuse("state", "too many vaults were set aside today"))
}

/// `YYYY-MM-DD` of `secs` after 1970, in UTC.
fn date(secs: u64) -> String {
    let z = secs / 86_400 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Step 1.
fn prepare(host: &SyncHost, vault: &Vault) -> JobResult<Plan> {
    settled(vault)?;
    let (account, bytes) = recovery::backup_of(host, vault)?;
    let unsent = unsent(host, vault);
    let folder = new_folder(host)?;
    let written = (|| {
        let copy = backup_file(host, &folder)?;
        rightkit_fs::atomic::atomic_write_private(&copy, &bytes)
            .map_err(|e| state("the backup could not be written", e))?;
        if std::fs::read(&copy).map_err(|e| state("the backup does not read back", e))? != bytes {
            return Err(refuse("state", "the backup does not read back the same"));
        }
        let name = folder.file_name().and_then(|n| n.to_str());
        let marker =
            json!({ "format": FORMAT, "folder": name, "account": account, "unsent": unsent });
        rightkit_fs::atomic::atomic_write_private(&marker_path(host), marker.to_string().as_bytes())
            .map_err(|e| state("the move could not be recorded", e))
    })();
    if let Err(error) = written {
        abandon(host, &folder)?;
        return Err(error);
    }
    Ok(Plan {
        folder,
        account,
        unsent,
    })
}

/// The vault file did not move: take back step 1.
fn abandon(host: &SyncHost, folder: &Path) -> JobResult<()> {
    if !there(&within(folder, &host.vault_path)?)? {
        // Both may be absent already; a folder that holds anything else stays.
        let _removed = std::fs::remove_file(backup_file(host, folder)?);
        let _removed = std::fs::remove_dir(folder);
    }
    travel::remove(&marker_path(host)).map_err(|e| state("the move record could not be removed", e))
}

/// Finishes or takes back a move that was cut short.
pub(super) fn finish_pending(host: &SyncHost) -> JobResult<()> {
    let _moving = host.moving.lock().unwrap_or_else(PoisonError::into_inner);
    if !there(&marker_path(host))? {
        return Ok(());
    }
    let _claim = claim(host)?;
    finish_marked(host).map(|_| ())
}

/// The answer of the move the marker names, once finished. `None` when there is none, or it was taken back.
fn finish_marked(host: &SyncHost) -> JobResult<Option<Value>> {
    let bytes = match std::fs::read(marker_path(host)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(state("the move record could not be read", e)),
    };
    let damaged = || refuse("state", "the record of the vault set aside is damaged");
    let marker: Value = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
    let text = |name: &str| marker.get(name).and_then(Value::as_str);
    let name = text("folder")
        .filter(|n| n.starts_with(FOLDER_PREFIX) && !n.contains(['/', '\\']))
        .filter(|_| text("format") == Some(FORMAT))
        .ok_or_else(damaged)?;
    let plan = Plan {
        folder: host.vault_path.with_file_name(name),
        account: text("account").ok_or_else(damaged)?.to_string(),
        unsent: marker.get("unsent").and_then(Value::as_bool) != Some(false),
    };
    if there(&host.vault_path)? {
        abandon(host, &plan.folder)?;
        return Ok(None);
    }
    finish(host, &plan).map(Some)
}

/// Whether anything, a link too, is at `path`. An error that is not "nothing there" stops the move.
fn occupied(path: &Path) -> JobResult<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(state("a file of the old vault could not be checked", e)),
    }
}

/// Moves `from` to `to` when it is there. Nothing at `to` is overwritten.
fn take(from: &Path, to: PathBuf) -> JobResult<()> {
    if !occupied(from)? {
        return Ok(());
    }
    let to = if occupied(&to)? {
        suffixed(&to, &format!("-{}", now_secs()))
    } else {
        to
    };
    std::fs::rename(from, to).map_err(|e| state("a file of the old vault could not be moved", e))
}

/// Step 3. Safe to run again.
fn finish(host: &SyncHost, plan: &Plan) -> JobResult<Value> {
    let vault = &host.vault_path;
    let folder = &plan.folder;
    let mut own = vec![
        // A journal of the record store belongs to its file.
        suffixed(vault, "-journal"),
        host.snapshot_path.clone(),
        vault.with_extension("rkpv.recovery"),
        vault.with_extension("rkpv.files"),
        files::stored_path(vault),
        vault.with_extension("rkpv.backup"),
        suffixed(vault, ".device"),
        chooser_index_path(vault),
        suffixed(&chooser_index_path(vault), "-journal"),
        host.pending_install_path(),
    ];
    // Sync states an earlier restore or interrupted install put aside.
    let earlier = vault.with_extension("rkpv.sync-before-");
    if let (Some(beside), Some(prefix)) = (vault.parent(), earlier.file_name()) {
        let unreadable = |e: std::io::Error| state("the vault folder could not be read", e);
        for entry in std::fs::read_dir(beside).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let name = entry.file_name();
            if name
                .as_encoded_bytes()
                .starts_with(prefix.as_encoded_bytes())
            {
                own.push(entry.path());
            }
        }
    }
    for path in own {
        take(&path, within(folder, &path)?)?;
    }
    // Named as `vault.backup.restore` looks for them beside the backup file.
    take(
        &attachment_dir(vault),
        backup::files_folder(folder, &plan.account),
    )?;

    // Either of these left behind would be offered to the next server.
    for account in [DEVICE_KEY_ACCOUNT, TOKEN_ACCOUNT] {
        host.store
            .delete(account)
            .map_err(|e| refuse("key_store", e.to_string()))?;
    }
    // These open only the old vault on this machine: a system that will not remove them must not stop the sign-in.
    let index = host.device_key.clear();
    let unlock = forget_device_unlock(host.device_key.as_ref(), vault, &plan.account);
    if index.is_err() || unlock.is_err() {
        (host.notice)("a key of the old vault could not be removed from this device");
    }
    host.apply_host(None)?;
    host.boot_failed.store(false, Ordering::SeqCst);
    host.publish(off_status(
        false,
        "not_configured",
        "sync is off since the vault was set aside",
    ));
    travel::remove(&marker_path(host))
        .map_err(|e| state("the move record could not be removed", e))?;
    Ok(json!({ "folder": folder, "unsent": plan.unsent }))
}
