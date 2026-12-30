//! Collections kept off this device while travelling. `leave` writes each chosen collection to its own file in a
//! folder outside the vault's folder and then removes it from the vault; `come_back` attaches those files again.
//!
//! The limits: an earlier backup, another device that synced before the removal and disk blocks freed by the removal
//! may still hold the data. Removing a collection is not a secure erase, so the owner can be asked to bring it back
//! from those copies.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::{Collection, Error, Result, Vault, MAX_VAULT_BYTES};

/// The extension of the file `leave` writes for each collection.
const AWAY_EXTENSION: &str = ".rkaway";
/// Most away files `come_back` reads from one folder.
const MAX_AWAY_FILES: usize = 256;

/// A collection that left the vault for a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    /// The collection's id in the vault.
    pub collection: String,
    /// The file's bare name inside the folder.
    pub file: String,
}

/// Takes each collection in `ids` out of the vault and writes it to `folder` as `<id>.rkaway`, which is never
/// overwritten. Each copy is read back and compared before its collection is removed from the vault. `folder` must
/// exist and must not be the vault's folder `vault_dir` or inside it.
///
/// A failure stops the work: the collection that failed stays in the vault, and the ones already written stay in
/// `folder` where `come_back` can attach them. A copy whose collection could not be removed stays too, because the vault
/// file may already have changed; the same call can be made again and accepts a copy that is byte for byte the same. The limits are those of the module: earlier backups, other devices and
/// freed disk blocks may still hold the data, and the owner can be asked to bring it back.
pub fn leave(
    vault: &mut Vault,
    vault_dir: &Path,
    ids: &[String],
    folder: &Path,
) -> Result<Vec<Away>> {
    let folder = canonical_dir(folder, "folder")?;
    let vault_dir = canonical_dir(vault_dir, "vault folder")?;
    if folder.starts_with(&vault_dir) {
        return Err(Error::Invalid {
            what: "folder",
            reason: "is the vault's folder or inside it",
        });
    }
    let mut seen = BTreeSet::new();
    for id in ids {
        if !is_safe_id(id) || !seen.insert(id.as_str()) {
            return Err(Error::Invalid {
                what: "collection id",
                reason: "is not a plain id or is listed twice",
            });
        }
    }
    if ids.len() >= vault.collections()?.len() {
        return Err(Error::Invalid {
            what: "collections",
            reason: "at least one must stay in the vault",
        });
    }
    let mut away = Vec::with_capacity(ids.len());
    for id in ids {
        let copy = vault.detached_copy(id)?;
        let file = format!("{id}{AWAY_EXTENSION}");
        write_new(&folder.join(&file), &copy)?;
        // The file's name must survive a power cut too, before the vault lets go of the collection.
        rightkit_fs::atomic::try_sync_dir(&folder).map_err(|e| Error::Io(e.to_string()))?;
        vault.remove_collection(id, &copy)?;
        away.push(Away {
            collection: id.clone(),
            file,
        });
    }
    Ok(away)
}

/// Attaches every `.rkaway` file in `folder` to the vault and returns the collections that came back. A file whose
/// collection is already in the vault is skipped. Links and other files are ignored, each file is read at most
/// `MAX_VAULT_BYTES`, and a folder with more than 256 away files is refused. The files are left in place.
pub fn come_back(vault: &mut Vault, folder: &Path) -> Result<Vec<Collection>> {
    let entries = std::fs::read_dir(folder).map_err(|e| Error::Io(e.to_string()))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::Io(e.to_string()))?;
        let is_away = matches!(entry.file_type(), Ok(kind) if kind.is_file())
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(AWAY_EXTENSION));
        if !is_away {
            continue;
        }
        if paths.len() >= MAX_AWAY_FILES {
            return Err(Error::Invalid {
                what: "folder",
                reason: "holds more away files than the limit",
            });
        }
        paths.push(entry.path());
    }
    paths.sort();
    let mut back = Vec::new();
    for path in paths {
        let copy = read_file(&path)?;
        match vault.attach_collection(&copy) {
            Ok(collection) => back.push(collection),
            Err(Error::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(back)
}

fn canonical_dir(path: &Path, what: &'static str) -> Result<PathBuf> {
    let real = path.canonicalize().map_err(|_| Error::Invalid {
        what,
        reason: "does not exist",
    })?;
    if !real.is_dir() {
        return Err(Error::Invalid {
            what,
            reason: "is not a folder",
        });
    }
    Ok(real)
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Creates `path` exclusively, writes `bytes`, reads them back and compares. The file is removed again if any step
/// fails after it was created, and never if it already existed.
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = match rightkit_fs::create_private_new(path) {
        Ok(file) => file,
        // Left by an earlier try that could not finish: good only if it is exactly this copy.
        Err(_) if read_file(path).is_ok_and(|found| found == bytes) => return Ok(()),
        Err(e) => return Err(Error::Io(e.to_string())),
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let outcome = match written {
        Ok(()) => check_back(path, bytes),
        Err(e) => Err(Error::Io(e.to_string())),
    };
    if outcome.is_err() {
        std::fs::remove_file(path).ok();
    }
    outcome
}

fn check_back(path: &Path, bytes: &[u8]) -> Result<()> {
    if read_file(path)? == bytes {
        Ok(())
    } else {
        Err(Error::Io(
            "the written copy does not read back the same".into(),
        ))
    }
}

/// Reads a file that must not be a link, at most `MAX_VAULT_BYTES`.
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = rightkit_fs::open_read_nofollow(path, &rightkit_fs::ReadOptions::default())
        .map_err(|e| Error::Io(e.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_VAULT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Io(e.to_string()))?;
    if bytes.len() > MAX_VAULT_BYTES {
        return Err(Error::Format("detached collection too large"));
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "../tests/private/travel.rs"]
mod tests;
