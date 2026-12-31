use rightkit_password_vault::*;
use std::collections::BTreeMap;

fn login(collection: &str, title: &str, password: &str) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: title.into(),
        username: Some("ada".into()),
        origins: vec!["https://example.com".into()],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([("password".to_string(), SecretString::new(password.into()))]),
        meta: None,
        keep_history: true,
    }
}

#[test]
fn a_conflict_names_what_differs_and_gives_no_secret_value() -> Result<()> {
    let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = here.collections()?.remove(0).id;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let item = here
        .save(login(&collection, "Shared", "made-up-one"), 1)?
        .id;
    let shared = here.primary_revision(&item)?;
    there.import_revision(&here.export_revision(&item, &shared)?, 2)?;
    for (vault, at, title, password) in [
        (&mut here, 3, "Here", "made-up-two"),
        (&mut there, 4, "There", "made-up-three"),
    ] {
        let mut draft = login(&collection, title, password);
        draft.id = Some(item.clone());
        vault.save(draft, at)?;
    }
    let head = there.primary_revision(&item)?;
    here.import_revision(&there.export_revision(&item, &head)?, 5)?;
    assert_eq!(here.conflicts()?.len(), 1);

    let fields = here.compare_heads(&item)?;
    let named = |name: &str| fields.iter().find(|f| f.name == name);
    let title = named("title").expect("title");
    assert!(title.changed && !title.secret);
    assert_eq!(title.values.as_ref().map(Vec::len), Some(2));
    assert!(!named("username").expect("username").changed);
    let password = named("password").expect("password");
    assert!(password.secret && password.changed);
    assert!(password.values.is_none());
    assert!(!format!("{fields:?}").contains("made-up"));

    here.lock();
    assert!(matches!(here.compare_heads(&item), Err(Error::Locked)));
    Ok(())
}

#[test]
fn a_secret_kept_among_plain_fields_and_a_trashed_version_are_told() -> Result<()> {
    let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = here.collections()?.remove(0).id;
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let misplaced = |id: Option<String>, value: &str| {
        let mut draft = login(&collection, "Shared", "made-up-one");
        draft.id = id;
        draft.secrets.clear();
        draft.fields = BTreeMap::from([("password".to_string(), value.to_string())]);
        draft.meta = Some(ItemMeta {
            template: Some("of_a_newer_version".into()),
            ..ItemMeta::default()
        });
        draft
    };
    let item = here.save(misplaced(None, "made-up-one"), 1)?.id;
    let shared = here.primary_revision(&item)?;
    there.import_revision(&here.export_revision(&item, &shared)?, 2)?;
    here.save(misplaced(Some(item.clone()), "made-up-two"), 3)?;
    there.trash(&item, 4)?;
    let head = there.primary_revision(&item)?;
    here.import_revision(&there.export_revision(&item, &head)?, 5)?;
    let fields = here.compare_heads(&item)?;
    let named = |name: &str| fields.iter().find(|f| f.name == name);
    let password = named("password").expect("password");
    assert!(password.secret && password.changed && password.values.is_none());
    assert!(named("trashed").expect("trashed").changed);
    assert!(!format!("{fields:?}").contains("made-up"));
    Ok(())
}
