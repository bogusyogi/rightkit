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

/// Two copies of one item, each changed by its own hand, met again in the first. `there_edit` gives its new revision.
fn met(
    first: impl Fn() -> ItemDraft,
    here_edit: impl FnOnce(&mut ItemDraft),
    there_edit: impl FnOnce(&mut Vault, &str, ItemDraft) -> Result<String>,
) -> Result<Vec<FieldComparison>> {
    let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = here.collections()?.remove(0).id;
    let draft = |id: Option<String>| ItemDraft {
        id,
        collection: collection.clone(),
        ..first()
    };
    let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
    there.unlock("correct horse")?;
    let item = here.save(draft(None), 1)?.id;
    let shared = here.primary_revision(&item)?;
    there.import_revision(&here.export_revision(&item, &shared)?, 2)?;
    let mut edited = draft(Some(item.clone()));
    here_edit(&mut edited);
    here.save(edited, 3)?;
    let head = there_edit(&mut there, &item, draft(Some(item.clone())))?;
    here.import_revision(&there.export_revision(&item, &head)?, 5)?;
    here.compare_heads(&item)
}

/// The deletion is the head's own mark. It has no content, so no field is said to differ from it.
#[test]
fn a_deleted_version_has_no_values_and_differs_in_no_field() -> Result<()> {
    let fields = met(
        || login("", "Shared", "made-up-one"),
        |draft| draft.title = "Here".into(),
        |there, item, _| there.delete_at(item, 4),
    )?;
    assert!(fields.iter().all(|f| !f.changed), "{fields:?}");
    let title = fields.iter().find(|f| f.name == "title").expect("title");
    let values = title.values.as_ref().expect("values");
    assert_eq!(values.len(), 2);
    assert!(values.contains(&serde_json::json!("Here")));
    assert!(values.contains(&serde_json::Value::Null));
    Ok(())
}

#[test]
fn filing_and_a_field_only_one_version_has_are_told() -> Result<()> {
    let filed = |tag: &str, folder: &str, favorite: bool| {
        Some(ItemMeta {
            tags: vec![tag.into()],
            folder: Some(folder.into()),
            favorite,
            ..ItemMeta::default()
        })
    };
    let fields = met(
        || ItemDraft {
            meta: filed("home", "one", false),
            ..login("", "Shared", "made-up-one")
        },
        |draft| draft.meta = filed("work", "two", true),
        |there, item, mut draft| {
            draft.fields = BTreeMap::from([("memo".to_string(), "a line".to_string())]);
            there.save(draft, 4)?;
            there.primary_revision(item)
        },
    )?;
    for name in ["tags", "folder", "favorite", "memo"] {
        let field = fields.iter().find(|f| f.name == name).expect(name);
        assert!(field.changed && !field.secret, "{name}");
    }
    let memo = fields.iter().find(|f| f.name == "memo").expect("memo");
    assert!(memo
        .values
        .as_ref()
        .expect("values")
        .contains(&serde_json::Value::Null));
    Ok(())
}
