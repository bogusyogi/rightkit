use super::*;
use crate::{ItemDraft, ItemKind, KdfParams, SecretString};

const PASSWORD: &str = "correct horse battery staple";
const NEW: &str = "violet anchor pudding 41";

fn note(vault: &mut Vault, title: &str) -> Result<String> {
    let collection = vault.collections()?.remove(0).id;
    let draft = ItemDraft {
        id: None,
        collection,
        kind: ItemKind::Note,
        title: title.into(),
        username: None,
        origins: Vec::new(),
        fields: Default::default(),
        secrets: [("note".to_string(), SecretString::new("synthetic".into()))].into(),
        meta: None,
        keep_history: true,
    };
    Ok(vault.save(draft, 1)?.id)
}

fn root_of(vault: &Vault) -> Result<[u8; 32]> {
    Ok(*vault.keys()?.root.expose())
}

#[test]
fn a_second_copy_takes_a_new_password_and_a_new_root() -> Result<()> {
    let mut first = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let id = note(&mut first, "Kept")?;
    let mut second = Vault::open_from_bytes(&first.to_bytes()?)?;
    second.unlock(PASSWORD)?;
    second.set_local_record("settings", Some(b"mine"))?;

    first.change_password(PASSWORD, NEW)?;
    second.adopt_header(&first.skeleton_bytes()?, &root_of(&first)?)?;
    first.rotate_root()?;
    second.adopt_header(&first.skeleton_bytes()?, &root_of(&first)?)?;

    let mut reopened = Vault::open_from_bytes(&second.to_bytes()?)?;
    assert!(reopened.unlock(PASSWORD).is_err());
    reopened.unlock(NEW)?;
    assert_eq!(root_of(&reopened)?, root_of(&first)?);
    assert_eq!(reopened.reveal(&id, "note")?.expose(), "synthetic");
    assert_eq!(
        reopened
            .local_record("settings")?
            .as_deref()
            .map(Vec::as_slice),
        Some(&b"mine"[..])
    );
    Ok(())
}

#[test]
fn a_header_that_does_not_match_its_root_or_account_changes_nothing() -> Result<()> {
    let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let other = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
    let before = vault.to_bytes()?;
    assert!(vault
        .adopt_header(&other.skeleton_bytes()?, &root_of(&other)?)
        .is_err());
    assert!(vault
        .adopt_header(&vault.skeleton_bytes()?, &[1; 32])
        .is_err());
    assert_eq!(vault.to_bytes()?, before);
    Ok(())
}
