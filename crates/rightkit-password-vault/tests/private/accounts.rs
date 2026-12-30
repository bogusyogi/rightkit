use super::*;
use crate::{ItemDraft, KdfParams, SecretString};
use std::collections::BTreeMap;

const PASSWORD: &str = "correct horse";

fn scratch(name: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "rk-accounts-{name}-{}",
        crate::secret::random_id("")?
    ));
    std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
    Ok(dir)
}

fn clear(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            std::fs::remove_file(entry.path()).ok();
        }
    }
    std::fs::remove_dir(dir).ok();
}

fn item(collection: &str, kind: ItemKind) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind,
        title: "Item".into(),
        username: None,
        origins: Vec::new(),
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([("note".to_string(), SecretString::new("synthetic".into()))]),
        meta: None,
        keep_history: true,
    }
}

#[test]
fn an_empty_folder_has_no_accounts() -> Result<()> {
    let dir = scratch("empty")?;
    let accounts = open(&dir)?;
    assert!(accounts.list().is_empty());
    assert!(accounts.default_id().is_none());
    clear(&dir);
    Ok(())
}

#[test]
fn a_vault_file_is_listed_once_as_personal_and_keeps_its_id() -> Result<()> {
    let dir = scratch("first")?;
    Vault::create(
        &dir.join(FIRST_VAULT_FILE),
        PASSWORD,
        "Personal",
        KdfParams::minimum(),
    )?;
    let first = open(&dir)?;
    assert_eq!(first.list().len(), 1);
    let account = &first.list()[0];
    assert_eq!(account.name, "Personal");
    assert_eq!(account.file, FIRST_VAULT_FILE);
    assert_eq!(first.default_id(), Some(account.id.as_str()));
    let again = open(&dir)?;
    assert_eq!(again.list(), first.list());
    clear(&dir);
    Ok(())
}

#[test]
fn add_rename_default_and_forget_persist_and_refuse_what_they_should() -> Result<()> {
    let dir = scratch("edit")?;
    let mut accounts = open(&dir)?;
    let work = accounts.add("Work", 5)?;
    assert_eq!(accounts.default_id(), Some(work.id.as_str()));
    assert!(accounts.add("  work ", 6).is_err());
    let home = accounts.add("Home", 7)?;
    assert_ne!(work.file, home.file);
    assert!(work.file.ends_with(VAULT_EXTENSION));
    assert!(accounts.forget(&work.id).is_err());
    accounts.set_default(&home.id)?;
    accounts.forget(&work.id)?;
    accounts.rename(&home.id, "Main")?;
    let reopened = open(&dir)?;
    assert_eq!(reopened.list().len(), 1);
    assert_eq!(reopened.list()[0].name, "Main");
    assert_eq!(reopened.default_id(), Some(home.id.as_str()));
    assert_eq!(reopened.path(&home.id)?, dir.join(&home.file));
    assert!(reopened.path("acct_missing").is_err());
    clear(&dir);
    Ok(())
}

#[test]
fn forgetting_an_account_never_deletes_its_vault_file() -> Result<()> {
    let dir = scratch("forget")?;
    Vault::create(
        &dir.join(FIRST_VAULT_FILE),
        PASSWORD,
        "Personal",
        KdfParams::minimum(),
    )?;
    let mut accounts = open(&dir)?;
    let personal = accounts.list()[0].id.clone();
    let other = accounts.add("Other", 1)?;
    accounts.set_default(&other.id)?;
    accounts.forget(&personal)?;
    assert!(dir.join(FIRST_VAULT_FILE).is_file());
    assert_eq!(open(&dir)?.list().len(), 1);
    clear(&dir);
    Ok(())
}

#[test]
fn a_listing_with_a_path_or_another_version_is_refused() -> Result<()> {
    let dir = scratch("bad")?;
    let path = dir.join(FILE_NAME);
    let escape = r#"{"version":1,"default":"acct_1","accounts":[{"id":"acct_1","name":"x","file":"../evil.rkpv","created_at":1}]}"#;
    std::fs::write(&path, escape).map_err(|e| Error::Io(e.to_string()))?;
    assert!(open(&dir).is_err());
    let newer = r#"{"version":2,"accounts":[]}"#;
    std::fs::write(&path, newer).map_err(|e| Error::Io(e.to_string()))?;
    assert!(open(&dir).is_err());
    clear(&dir);
    Ok(())
}

#[test]
fn the_thirty_third_account_is_refused() -> Result<()> {
    let dir = scratch("limit")?;
    let mut accounts = open(&dir)?;
    for n in 0..MAX_ACCOUNTS {
        accounts.add(&format!("Account {n}"), 1)?;
    }
    assert!(accounts.add("One more", 1).is_err());
    assert_eq!(accounts.list().len(), MAX_ACCOUNTS);
    clear(&dir);
    Ok(())
}

#[test]
fn defaults_must_name_existing_items_of_the_right_kind() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let note = vault.save(item(&collection, ItemKind::Note), 1)?.id;
    let card = vault.save(item(&collection, ItemKind::Card), 2)?.id;
    assert_eq!(defaults(&vault)?, Defaults::default());
    let wrong_kind = Defaults {
        card: Some(note.clone()),
        ..Defaults::default()
    };
    assert!(set_defaults(&mut vault, &wrong_kind).is_err());
    let missing = Defaults {
        collection: Some("col_missing".into()),
        ..Defaults::default()
    };
    assert!(set_defaults(&mut vault, &missing).is_err());
    let chosen = Defaults {
        collection: Some(collection.clone()),
        card: Some(card.clone()),
        identity: None,
    };
    set_defaults(&mut vault, &chosen)?;
    assert_eq!(defaults(&vault)?, chosen);
    Ok(())
}
