//! Tests of `src/travel.rs`, which includes this file as its test module.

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
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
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
    std::fs::write(folder.join("junk.rkaway"), b"junk").map_err(|e| Error::Io(e.to_string()))?;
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
