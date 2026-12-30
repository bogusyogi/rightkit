//! Backups that make themselves. The owner picks a folder, how often and how many to keep; a backup is made while the
//! vault is unlocked and due, read back, and opened with the vault's own key before an older one is removed.
//!
//! ```text
//! vault.backup.configure {folder, every_hours?, keep?}   an empty or absent folder turns it off
//! vault.backup.status                 -> {configured, folder, every_hours, keep, last_at, last_age_secs, last_error,
//!                                         last_drill_at, due}
//! vault.backup.run                    -> {file, items, attachments, attachments_missing}
//! vault.backup.drill {path, password} -> the same counts; a full restore in memory that writes nothing
//! ```
//!
//! In the folder: `rkbackup-<account tag>-<unix seconds>.rkbackup` (the file `vault.backup.export` writes) and
//! `rkbackup-<account tag>-files/`, the sealed attachments. Everything there is sealed; the names say that a vault exists and when it
//! was copied. Only files with exactly these names are ever removed. Sealed attachments are never removed: an older
//! backup may need them. A folder that is not there (a drive that is unplugged) is an error the status shows, and is
//! never created.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rightkit_password_vault::attachment::{Attachment, FIELD_PREFIX, MAX_ATTACHMENT_BYTES};
use rightkit_password_vault::engine::{attachment_dir, EngineUse};
use rightkit_password_vault::Vault;
use serde_json::{json, Value};

use super::header::{hex_encode, sha256};
use super::recovery::{
    backup_document, outside_vault_folder, parse_backup, read_vault, require_unlocked, Facts,
};
use super::{now_secs, refuse, with_vault, Fail, JobResult, SyncHost};

const SETTINGS_FILE: &str = "backup.json";
const EXTENSION: &str = ".rkbackup";
const DEFAULT_EVERY_HOURS: u64 = 24;
const MAX_EVERY_HOURS: u64 = 24 * 90;
const DEFAULT_KEEP: u64 = 14;
const MAX_KEEP: u64 = 365;
/// After a failure the next try waits this long.
const RETRY_SECS: u64 = 3600;
/// More than the 16-byte tag of each 64 KiB chunk can add to the largest attachment.
const MAX_SEALED_BYTES: u64 = MAX_ATTACHMENT_BYTES + 1024 * 1024;

#[derive(Clone)]
struct Plan {
    folder: PathBuf,
    every_hours: u64,
    keep: u64,
}

#[derive(Default)]
struct Record {
    last_at: Option<u64>,
    tried_at: Option<u64>,
    last_error: Option<String>,
    last_drill_at: Option<u64>,
}

/// What a backup was found to hold.
#[derive(Default)]
pub struct Contents {
    pub items: usize,
    pub attachments: usize,
    /// Listed by an item, but its sealed file is absent or altered.
    pub missing: usize,
}

impl Contents {
    fn value(&self) -> Value {
        json!({
            "items": self.items,
            "attachments": self.attachments,
            "attachments_missing": self.missing,
        })
    }
}

fn settings_path(host: &SyncHost) -> PathBuf {
    host.settings_path.with_file_name(SETTINGS_FILE)
}

fn record_path(host: &SyncHost) -> PathBuf {
    host.vault_path.with_extension("rkpv.backup")
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_json(path: &Path, value: &Value) -> JobResult<()> {
    let failed = |e: String| refuse("state", format!("the backup settings were not saved: {e}"));
    if let Some(dir) = path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|e| failed(e.to_string()))?;
    }
    rightkit_fs::atomic::atomic_write_private(path, value.to_string().as_bytes())
        .map_err(|e| failed(e.to_string()))
}

fn plan(host: &SyncHost) -> Option<Plan> {
    let doc = read_json(&settings_path(host))?;
    let number = |name: &str, most: u64| {
        doc.get(name)
            .and_then(Value::as_u64)
            .filter(|n| (1..=most).contains(n))
    };
    Some(Plan {
        folder: PathBuf::from(doc.get("folder")?.as_str()?),
        every_hours: number("every_hours", MAX_EVERY_HOURS)?,
        keep: number("keep", MAX_KEEP)?,
    })
}

fn record(host: &SyncHost) -> Record {
    let doc = read_json(&record_path(host)).unwrap_or_default();
    let number = |name: &str| doc.get(name).and_then(Value::as_u64);
    Record {
        last_at: number("last_at"),
        tried_at: number("tried_at"),
        last_error: doc
            .get("last_error")
            .and_then(Value::as_str)
            .map(str::to_string),
        last_drill_at: number("last_drill_at"),
    }
}

fn save_record(host: &SyncHost, record: &Record) -> JobResult<()> {
    write_json(
        &record_path(host),
        &json!({
            "last_at": record.last_at,
            "tried_at": record.tried_at,
            "last_error": record.last_error,
            "last_drill_at": record.last_drill_at,
        }),
    )
}

pub fn configure(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let folder = match params.get("folder") {
        None | Some(Value::Null) => "",
        Some(Value::String(folder)) => folder.trim(),
        Some(_) => return Err(refuse("invalid", "`folder` must be text")),
    };
    if folder.is_empty() {
        if let Err(e) = std::fs::remove_file(settings_path(host)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(refuse(
                    "settings",
                    format!("the backup settings could not be cleared: {e}"),
                ));
            }
        }
        return Ok(status(host));
    }
    let number = |name: &str, usual: u64, most: u64| match params.get(name) {
        None | Some(Value::Null) => Ok(usual),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=most).contains(n))
            .ok_or_else(|| refuse("invalid", format!("`{name}` must be from 1 to {most}"))),
    };
    let every_hours = number("every_hours", DEFAULT_EVERY_HOURS, MAX_EVERY_HOURS)?;
    let keep = number("keep", DEFAULT_KEEP, MAX_KEEP)?;
    let folder = PathBuf::from(folder);
    if !folder.is_absolute() {
        return Err(refuse("invalid", "the backup folder must be a full path"));
    }
    let folder = outside_vault_folder(host, &folder)?;
    write_json(
        &settings_path(host),
        &json!({ "folder": folder, "every_hours": every_hours, "keep": keep }),
    )?;
    Ok(status(host))
}

pub fn status(host: &SyncHost) -> Value {
    let plan = plan(host);
    let record = record(host);
    json!({
        "configured": plan.is_some(),
        "folder": plan.as_ref().map(|p| p.folder.clone()),
        "every_hours": plan.as_ref().map(|p| p.every_hours),
        "keep": plan.as_ref().map(|p| p.keep),
        "last_at": record.last_at,
        "last_age_secs": record.last_at.map(|at| now_secs().saturating_sub(at)),
        "last_error": record.last_error,
        "last_drill_at": record.last_drill_at,
        "due": plan.is_some_and(|p| is_due(&p, &record, now_secs())),
    })
}

fn is_due(plan: &Plan, record: &Record, now: u64) -> bool {
    // A clock that went back must not hold backups off.
    let passed = |at: Option<u64>, wait: u64| at.is_none_or(|at| at > now || now - at >= wait);
    passed(record.last_at, plan.every_hours * 3600)
        && (record.last_error.is_none() || passed(record.tried_at, RETRY_SECS))
}

/// Called when the window learns that the vault is unlocked. Makes the backup on a thread of its own when one is due.
pub fn start_if_due(host: &Arc<SyncHost>) {
    let due = plan(host).is_some_and(|p| is_due(&p, &record(host), now_secs()));
    if !due || host.backing_up.swap(true, Ordering::SeqCst) {
        return;
    }
    let owner = Arc::clone(host);
    let spawned = std::thread::Builder::new()
        .name("vault-backup".into())
        .spawn(move || {
            // A failure is in the record, which the status shows. A backup that has started goes on while either
            // surface holds the keys.
            let _recorded = match owner.vault_handle() {
                Some(handle) => handle.as_engine(EngineUse::Backup, || run(&owner)),
                None => run(&owner),
            };
            owner.backing_up.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        host.backing_up.store(false, Ordering::SeqCst);
    }
}

/// One backup at a time: two that overlap would each spare only their own file and delete the other's.
static RUNNING: Mutex<()> = Mutex::new(());

pub fn run(host: &Arc<SyncHost>) -> JobResult<Value> {
    let _alone = RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let plan =
        plan(host).ok_or_else(|| refuse("not_configured", "choose a backup folder first"))?;
    let facts = read_vault(host)?;
    require_unlocked(&facts)?;
    let mut kept = record(host);
    let now = now_secs();
    kept.tried_at = Some(now);
    let made = make(host, &plan, &facts, now);
    match &made {
        Ok(_) => {
            kept.last_at = Some(now);
            kept.last_error = None;
        }
        // The vault locked under it: not a failure of the backup.
        Err(e) if e.code == "locked" => {}
        Err(e) => kept.last_error = Some(e.message.clone()),
    }
    let saved = save_record(host, &kept);
    let value = made?;
    saved.map(|()| value)
}

fn failed(what: &str, e: impl std::fmt::Display) -> super::JobError {
    refuse("backup", format!("{what}: {e}"))
}

fn tag(account: &str) -> String {
    hex_encode(&sha256(account.as_bytes()))
        .chars()
        .take(12)
        .collect()
}

pub fn files_folder(folder: &Path, account: &str) -> PathBuf {
    folder.join(format!("rkbackup-{}-files", tag(account)))
}

fn make(host: &Arc<SyncHost>, plan: &Plan, facts: &Facts, now: u64) -> JobResult<Value> {
    if !plan.folder.is_dir() {
        return Err(refuse(
            "backup_folder",
            "the backup folder is not there; connect the drive or choose another folder",
        ));
    }
    let prefix = format!("rkbackup-{}-", tag(&facts.account));
    let files = files_folder(&plan.folder, &facts.account);
    copy_files(&attachment_dir(&host.vault_path), &files)
        .map_err(|e| failed("the attached files could not be copied", e))?;

    let name = format!("{prefix}{now:012}{EXTENSION}");
    let target = plan.folder.join(&name);
    let bytes = backup_document(host, facts, now)?;
    rightkit_fs::atomic::atomic_write_private(&target, &bytes)
        .map_err(|e| failed("the backup could not be written", e))?;

    // Read back from the folder and opened with the key the vault holds now: only then may an older one go.
    let copy = std::fs::read(&target).map_err(|e| failed("the backup does not read back", e))?;
    let backup = parse_backup(&copy, &super::recovery::backup_format(host))
        .ok_or_else(|| failed("the backup does not read back", "it is damaged"))?;
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let root = with_vault(&handle, |v| Ok(v.export_root_key()?)).map_err(Fail::into_job)?;
    let mut vault = Vault::open_from_bytes(&backup.file).map_err(|e| failed("the backup", e))?;
    vault
        .unlock_with_root_key(root)
        .map_err(|e| failed("the backup does not open", e))?;
    let contents = inspect(&vault, &files)?;
    prune(&plan.folder, &prefix, plan.keep, &target)
        .map_err(|e| failed("an old backup is stuck", e))?;
    let mut value = contents.value();
    if let Some(map) = value.as_object_mut() {
        map.insert("file".into(), json!(name));
    }
    Ok(value)
}

/// Opens every item and compares every attached file with what its item says about it.
pub fn inspect(vault: &Vault, files: &Path) -> JobResult<Contents> {
    let failed = |e: rightkit_password_vault::Error| failed("the backup is not readable", e);
    let trashed = vault.trashed().map_err(failed)?;
    let mut found = Contents {
        items: trashed.len(),
        ..Contents::default()
    };
    for item in vault.list().map_err(failed)? {
        found.items += 1;
        for field in &item.secret_fields {
            if !field.starts_with(FIELD_PREFIX) {
                continue;
            }
            found.attachments += 1;
            let secret = vault.reveal(&item.id, field).map_err(failed)?;
            let attachment = Attachment::from_secret(&secret).map_err(failed)?;
            let whole = std::fs::File::open(files.join(attachment.id()))
                .is_ok_and(|file| attachment.verify(std::io::BufReader::new(file)).is_ok());
            if !whole {
                found.missing += 1;
            }
        }
    }
    Ok(found)
}

fn is_sealed_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Copies the sealed files `to` lacks. A sealed file never changes under its name, so one of the same size is the same.
pub fn copy_files(from: &Path, to: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let meta = entry.metadata()?;
        let sealed = name.to_str().is_some_and(is_sealed_name)
            && meta.is_file()
            && meta.len() <= MAX_SEALED_BYTES;
        let target = to.join(&name);
        let there = std::fs::symlink_metadata(&target)
            .is_ok_and(|found| found.is_file() && found.len() == meta.len());
        if !sealed || there {
            continue;
        }
        rightkit_fs::ensure_private_dir(to).map_err(std::io::Error::other)?;
        rightkit_fs::atomic::atomic_write_private(&target, &std::fs::read(entry.path())?)
            .map_err(std::io::Error::other)?;
    }
    Ok(())
}

/// The backups of one account in the folder, oldest first: exactly the names `make` writes.
fn ours(folder: &Path, prefix: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let stamp = name
            .to_str()
            .and_then(|n| n.strip_prefix(prefix)?.strip_suffix(EXTENSION));
        let is_ours = stamp.is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_digit()));
        if is_ours && entry.file_type()?.is_file() {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Leaves `keep` backups, `newest` always among them: a file dated in the future (a clock that was wrong once) must not
/// push out the one just written.
fn prune(folder: &Path, prefix: &str, keep: u64, newest: &Path) -> std::io::Result<()> {
    let mut found = ours(folder, prefix)?;
    found.retain(|path| path != newest);
    let others = usize::try_from(keep.saturating_sub(1)).unwrap_or(usize::MAX);
    let extra = found.len().saturating_sub(others);
    for old in found.iter().take(extra) {
        match std::fs::remove_file(old) {
            // Somebody else removed it.
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The rehearsal passed: remember when.
pub fn drilled(host: &SyncHost, contents: &Contents) -> JobResult<Value> {
    let mut kept = record(host);
    kept.last_drill_at = Some(now_secs());
    save_record(host, &kept)?;
    Ok(contents.value())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_is_due_by_age_and_waits_after_a_failure() {
        let plan = Plan {
            folder: PathBuf::new(),
            every_hours: 1,
            keep: 1,
        };
        let mut record = Record::default();
        assert!(is_due(&plan, &record, 10_000));
        record.last_at = Some(10_000);
        assert!(!is_due(&plan, &record, 13_599));
        assert!(is_due(&plan, &record, 13_600));
        assert!(is_due(&plan, &record, 9_000));
        record.last_error = Some("no drive".into());
        record.tried_at = Some(13_600);
        assert!(!is_due(&plan, &record, 13_700));
        assert!(is_due(&plan, &record, 17_200));
    }
}
