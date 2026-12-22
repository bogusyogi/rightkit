//! Collections kept off this device while travelling. [`leave`] writes each chosen collection to its own file in a
//! folder outside the vault's folder and then removes it from the vault; [`come_back`] attaches those files again.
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
mod tests {
    use super::*;
    use crate::{ItemDraft, ItemKind, KdfParams, SecretString};
    use std::collections::BTreeMap;

    const PASSWORD: &str = "correct horse";

    fn scratch(name: &str) -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!(
            "rk-travel-{name}-{}",
            crate::secret::random_id("")?
        ));
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        Ok(dir)
    }

    /// Removes the files directly in `dir`, then `dir` itself if it is empty. Never deletes a tree.
    fn clear(dir: &Path) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                std::fs::remove_file(entry.path()).ok();
            }
        }
        std::fs::remove_dir(dir).ok();
    }

    fn note(collection: &str, text: &str) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind: ItemKind::Note,
            title: "Note".into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([("note".to_string(), SecretString::new(text.into()))]),
            meta: None,
            keep_history: true,
        }
    }

    fn vault_with_work() -> Result<(Vault, String, String)> {
        let (mut vault, _) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let work = vault.add_collection("Work")?.id;
        let item = vault.save(note(&work, "away"), 1)?.id;
        Ok((vault, work, item))
    }

    fn in_vault(vault: &Vault, id: &str) -> Result<bool> {
        Ok(vault.collections()?.iter().any(|c| c.id == id))
    }

    #[test]
    fn a_collection_goes_away_and_comes_back() -> Result<()> {
        let vault_dir = scratch("vault")?;
        let folder = scratch("away")?;
        let (mut vault, work, item) = vault_with_work()?;
        let away = leave(&mut vault, &vault_dir, std::slice::from_ref(&work), &folder)?;
        let file = format!("{work}{AWAY_EXTENSION}");
        assert_eq!(
            away,
            vec![Away {
                collection: work.clone(),
                file: file.clone(),
            }]
        );
        assert!(folder.join(&file).is_file());
        assert!(!in_vault(&vault, &work)?);
        assert!(vault.get(&item).is_err());
        let back = come_back(&mut vault, &folder)?;
        assert_eq!(back.len(), 1);
        assert_eq!(back.first().map(|c| c.id.as_str()), Some(work.as_str()));
        assert_eq!(vault.reveal(&item, "note")?.expose(), "away");
        assert!(folder.join(&file).is_file());
        assert!(come_back(&mut vault, &folder)?.is_empty());
        clear(&folder);
        clear(&vault_dir);
        Ok(())
    }

    #[test]
    fn a_folder_inside_the_vault_folder_or_missing_is_refused() -> Result<()> {
        let vault_dir = scratch("refuse")?;
        let inside = vault_dir.join("inside");
        std::fs::create_dir_all(&inside).map_err(|e| Error::Io(e.to_string()))?;
        let outside = scratch("outside")?;
        let (mut vault, work, _) = vault_with_work()?;
        let ids = std::slice::from_ref(&work);
        assert!(leave(&mut vault, &vault_dir, ids, &vault_dir).is_err());
        assert!(leave(&mut vault, &vault_dir, ids, &inside).is_err());
        assert!(leave(&mut vault, &vault_dir, ids, &vault_dir.join("missing")).is_err());
        let bad = vec!["../escape".to_string()];
        assert!(leave(&mut vault, &vault_dir, &bad, &outside).is_err());
        let twice = vec![work.clone(), work.clone()];
        assert!(leave(&mut vault, &vault_dir, &twice, &outside).is_err());
        assert!(in_vault(&vault, &work)?);
        let written = std::fs::read_dir(&outside)
            .map_err(|e| Error::Io(e.to_string()))?
            .count();
        assert_eq!(written, 0);
        clear(&inside);
        clear(&outside);
        clear(&vault_dir);
        Ok(())
    }

    #[test]
    fn an_existing_copy_is_never_overwritten_and_the_collection_stays() -> Result<()> {
        let vault_dir = scratch("exists-vault")?;
        let folder = scratch("exists")?;
        let (mut vault, work, _) = vault_with_work()?;
        let existing = folder.join(format!("{work}{AWAY_EXTENSION}"));
        std::fs::write(&existing, b"keep me").map_err(|e| Error::Io(e.to_string()))?;
        assert!(leave(&mut vault, &vault_dir, std::slice::from_ref(&work), &folder).is_err());
        assert!(in_vault(&vault, &work)?);
        let kept = std::fs::read(&existing).map_err(|e| Error::Io(e.to_string()))?;
        assert_eq!(kept, b"keep me");
        clear(&folder);
        clear(&vault_dir);
        Ok(())
    }

    #[test]
    fn a_second_try_accepts_its_own_copy_and_the_last_collection_never_leaves() -> Result<()> {
        let vault_dir = scratch("again-vault")?;
        let folder = scratch("again")?;
        let (mut vault, work, _) = vault_with_work()?;
        let copy = vault.detached_copy(&work)?;
        write_new(&folder.join(format!("{work}{AWAY_EXTENSION}")), &copy)?;
        let away = leave(&mut vault, &vault_dir, std::slice::from_ref(&work), &folder)?;
        assert_eq!(away.len(), 1);
        assert!(!in_vault(&vault, &work)?);
        let last: Vec<String> = vault.collections()?.into_iter().map(|c| c.id).collect();
        assert!(leave(&mut vault, &vault_dir, &last, &folder).is_err());
        let files = std::fs::read_dir(&folder)
            .map_err(|e| Error::Io(e.to_string()))?
            .count();
        assert_eq!(files, 1);
        clear(&folder);
        clear(&vault_dir);
        Ok(())
    }

    #[test]
    fn a_damaged_away_file_is_refused_and_other_files_are_ignored() -> Result<()> {
        let folder = scratch("damaged")?;
        let (mut vault, work, _) = vault_with_work()?;
        std::fs::write(folder.join("notes.txt"), b"not a copy")
            .map_err(|e| Error::Io(e.to_string()))?;
        assert!(come_back(&mut vault, &folder)?.is_empty());
        std::fs::write(folder.join("junk.rkaway"), b"junk")
            .map_err(|e| Error::Io(e.to_string()))?;
        assert!(come_back(&mut vault, &folder).is_err());
        assert!(in_vault(&vault, &work)?);
        clear(&folder);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_link_named_like_an_away_file_is_not_followed() -> Result<()> {
        let folder = scratch("link")?;
        let elsewhere = scratch("elsewhere")?;
        let (mut vault, work, _) = vault_with_work()?;
        let copy_path = elsewhere.join("copy.rkaway");
        let copy = vault.detached_copy(&work)?;
        std::fs::write(&copy_path, &copy).map_err(|e| Error::Io(e.to_string()))?;
        std::os::unix::fs::symlink(&copy_path, folder.join("linked.rkaway"))
            .map_err(|e| Error::Io(e.to_string()))?;
        assert!(come_back(&mut vault, &folder)?.is_empty());
        assert!(in_vault(&vault, &work)?);
        clear(&folder);
        clear(&elsewhere);
        Ok(())
    }
}
