//! The owner's commands on files attached to an item. The sealed files are in a private folder beside the vault file, each
//! named by its attachment's random id; what opens one is a secret field of the item.
//!
//! The owner's file is read and written directly. No other copy of its content is made.
use std::collections::BTreeSet;
use std::fs::File;
use std::io::BufReader;

use super::*;
use crate::attachment::{Attachment, FIELD_PREFIX, MAX_ATTACHMENTS};
use crate::vault::ItemPatch;

pub(super) const METHODS: &[&str] = &[
    "vault.attachments",
    "vault.attachment.add",
    "vault.attachment.save",
    "vault.attachment.remove",
];

/// Commands that can end an item's, or an earlier version's, hold on an attachment.
const RELEASING: &[&str] = &[
    "vault.save",
    "vault.edit",
    "vault.delete",
    "vault.resolve",
    "vault.version.restore",
    "vault.versions.clear",
    "vault.trash.purge",
    "vault.attachment.add",
    "vault.attachment.remove",
];

/// The folder of a vault file's sealed attachments.
pub fn attachment_dir(vault: &Path) -> PathBuf {
    let mut name = vault.file_name().unwrap_or_default().to_os_string();
    name.push(".attachments");
    vault.with_file_name(name)
}

fn file_error(what: &str, error: &std::io::Error) -> JobError {
    refuse("file", format!("{what}: {}", error.kind()))
}

/// The attachments `method` may release, as they are before it runs.
pub(super) fn held(vault: &Vault, method: &str, params: &Value) -> BTreeSet<String> {
    if !RELEASING.contains(&method) || !vault.is_unlocked() {
        return BTreeSet::new();
    }
    let id = params.get("id").and_then(Value::as_str);
    let found = match (method, id) {
        ("vault.trash.purge", _) => vault.attachment_ids(None),
        (_, Some(id)) => vault.attachment_ids(Some(id)),
        (_, None) => return BTreeSet::new(),
    };
    // Unreadable means nothing is released: a sealed file left behind is harmless, a lost one is not.
    found.unwrap_or_default()
}

/// Deletes the sealed files of `before` that nothing in the vault refers to any more.
pub(super) fn release(vault: &Vault, path: &Path, before: &BTreeSet<String>) {
    if before.is_empty() {
        return;
    }
    let Ok(still) = vault.attachment_ids(None) else {
        return;
    };
    for id in before.difference(&still).filter(|id| is_id(id)) {
        std::fs::remove_file(attachment_dir(path).join(id)).ok();
    }
}

fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn owner_path(params: &Value) -> JobResult<PathBuf> {
    let path = PathBuf::from(text(params, "path")?);
    path.is_absolute()
        .then_some(path)
        .ok_or_else(|| refuse("invalid", "`path` must be a full path"))
}

fn read(vault: &Vault, item: &str, attachment: &str) -> JobResult<Attachment> {
    let secret = vault
        .reveal(item, &format!("{FIELD_PREFIX}{attachment}"))
        .map_err(vault_error)?;
    Attachment::from_secret(&secret).map_err(vault_error)
}

fn attachment_json(attachment: &Attachment, dir: &Path) -> Value {
    json!({
        "id": attachment.id(),
        "name": attachment.name(),
        "size": attachment.size(),
        // Another device's attachment is listed before its file arrives.
        "stored": dir.join(attachment.id()).is_file(),
    })
}

pub(super) fn call(
    vault: &mut Vault,
    vault_path: &Path,
    method: &str,
    params: &Value,
) -> JobResult<Value> {
    let id = text(params, "id")?;
    if in_agent_collection(vault, id)? {
        return Err(reserved_item());
    }
    let dir = attachment_dir(vault_path);
    match method {
        "vault.attachments" => {
            let item = vault.get(id).map_err(vault_error)?;
            let list = item
                .secret_fields
                .iter()
                .filter_map(|field| field.strip_prefix(FIELD_PREFIX))
                .map(|found| Ok(attachment_json(&read(vault, id, found)?, &dir)))
                .collect::<JobResult<Vec<_>>>()?;
            Ok(json!({ "attachments": list }))
        }
        "vault.attachment.add" => add(vault, id, &dir, params),
        "vault.attachment.save" => save(vault, id, &dir, params),
        "vault.attachment.remove" => {
            let patch = ItemPatch {
                remove_secrets: vec![format!("{FIELD_PREFIX}{}", text(params, "attachment")?)],
                ..ItemPatch::default()
            };
            let expected = records::expected_revision(params)?;
            let saved = vault
                .edit(id, expected, patch, now())
                .map_err(vault_error)?;
            Ok(summary_json(&saved))
        }
        other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
    }
}

fn add(vault: &mut Vault, id: &str, dir: &Path, params: &Value) -> JobResult<Value> {
    let expected = records::expected_revision(params)?;
    let from = owner_path(params)?;
    let item = vault.get(id).map_err(vault_error)?;
    if item.revision != expected {
        return Err(vault_error(Error::Conflict));
    }
    let count = item
        .secret_fields
        .iter()
        .filter(|field| field.starts_with(FIELD_PREFIX))
        .count();
    if count >= MAX_ATTACHMENTS {
        return Err(refuse("invalid", "the item has too many attachments"));
    }
    let name = from
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| refuse("invalid", "the file name is not valid"))?;
    let is_file = std::fs::metadata(&from)
        .map_err(|e| file_error("the file cannot be read", &e))?
        .is_file();
    if !is_file {
        return Err(refuse("invalid", "`path` is not a file"));
    }
    let source = File::open(&from).map_err(|e| file_error("the file cannot be read", &e))?;
    rightkit_fs::ensure_private_dir(dir)
        .map_err(|e| refuse("file", format!("the vault's folder: {e}")))?;
    // One vault lock is held for the whole call, so one name is enough. A crash leaves sealed bytes nothing can open.
    let part = dir.join("incoming.part");
    let sealed = seal_into(name, source, &part).and_then(|made| {
        std::fs::rename(&part, dir.join(made.id()))
            .map(|()| made)
            .map_err(|e| file_error("the sealed file", &e))
    });
    let made = sealed.inspect_err(|_| {
        std::fs::remove_file(&part).ok();
    })?;
    let patch = made
        .to_secret()
        .map_err(vault_error)
        .map(|secret| ItemPatch {
            set_secrets: BTreeMap::from([(made.field(), secret)]),
            ..ItemPatch::default()
        });
    let saved = patch
        .and_then(|patch| vault.edit(id, expected, patch, now()).map_err(vault_error))
        .inspect_err(|_| {
            std::fs::remove_file(dir.join(made.id())).ok();
        })?;
    Ok(json!({ "item": summary_json(&saved), "attachment": attachment_json(&made, dir) }))
}

fn seal_into(name: &str, source: File, part: &Path) -> JobResult<Attachment> {
    let target = File::create(part).map_err(|e| file_error("the sealed file", &e))?;
    let made = Attachment::seal(name, BufReader::new(source), &target).map_err(vault_error)?;
    target
        .sync_all()
        .map_err(|e| file_error("the sealed file", &e))?;
    Ok(made)
}

/// Writes the file where the owner chose. The sealed file is checked whole first, so a damaged one writes nothing.
fn save(vault: &Vault, id: &str, dir: &Path, params: &Value) -> JobResult<Value> {
    let attachment = read(vault, id, text(params, "attachment")?)?;
    let to = owner_path(params)?;
    let sealed = dir.join(attachment.id());
    let open = || {
        File::open(&sealed)
            .map(BufReader::new)
            .map_err(|_| refuse("attachment_missing", "the file is not on this device yet"))
    };
    attachment.verify(open()?).map_err(vault_error)?;
    let replace = params.get("replace").and_then(Value::as_bool) == Some(true);
    let target = File::options()
        .write(true)
        .truncate(replace)
        .create(replace)
        .create_new(!replace)
        .open(&to)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                refuse("already_exists", "a file with that name is already there")
            }
            _ => file_error("the file cannot be written", &e),
        })?;
    let written = attachment
        .open(open()?, &target)
        .map_err(vault_error)
        .and_then(|()| {
            target
                .sync_all()
                .map_err(|e| file_error("the file cannot be written", &e))
        });
    if written.is_err() {
        std::fs::remove_file(&to).ok();
    }
    written.map(|()| json!({ "saved": true }))
}
