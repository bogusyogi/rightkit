use rightkit_password_vault::recovery_codes::*;
use rightkit_password_vault::{
    Error, ItemDraft, ItemKind, ItemPatch, KdfParams, Result, SecretString, Vault,
};
use std::collections::BTreeMap;
const MAX_TEXT_BYTES: usize = 64 * 1024;

fn texts(codes: &[SecretString]) -> Vec<&str> {
    codes.iter().map(SecretString::expose).collect()
}

fn item() -> Result<(Vault, String, u64)> {
    let mut vault = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let saved = vault.save(
        ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Note,
            title: "Recovery".into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::new(),
            meta: None,
            keep_history: true,
        },
        1,
    )?;
    Ok((vault, saved.id, saved.revision))
}

/// An item whose used list is written as given, with codes "AAAA" and "BBBB".
fn item_with_used(used: &str) -> Result<(Vault, String, u64)> {
    let (mut vault, id, revision) = item()?;
    let patch = ItemPatch {
        fields: Some(BTreeMap::from([(USED_FIELD.to_string(), used.to_string())])),
        set_secrets: BTreeMap::from([(
            SECRET_FIELD.to_string(),
            SecretString::new("AAAA\nBBBB".to_string()),
        )]),
        ..ItemPatch::default()
    };
    let saved = vault.edit(&id, revision, patch, 2)?;
    Ok((vault, id, saved.revision))
}

#[test]
fn parse_splits_lines_and_runs_of_spaces_and_drops_numbering() -> Result<()> {
    let codes = parse("1. ABCD-EFGH\n2. IJKL-MNOP\n\n  QRST  UVWX  \n3.  YZ12\n1234 5678\n")?;
    assert_eq!(
        texts(&codes),
        [
            "ABCD-EFGH",
            "IJKL-MNOP",
            "QRST",
            "UVWX",
            "YZ12",
            "1234 5678"
        ]
    );
    Ok(())
}

#[test]
fn parse_refuses_what_it_cannot_store() {
    let long = "A".repeat(MAX_CODE_BYTES + 1);
    let many = (0..=MAX_CODES)
        .map(|n| format!("CODE{n:04}"))
        .collect::<Vec<_>>()
        .join("\n");
    let huge = "A".repeat(MAX_TEXT_BYTES + 1);
    for text in [
        "",
        "  \n \n",
        "ABCD\nABCD",
        "AB\u{7}CD",
        long.as_str(),
        many.as_str(),
        huge.as_str(),
    ] {
        assert!(parse(text).is_err(), "{text:?}");
    }
}

#[test]
fn parse_accepts_the_limits() -> Result<()> {
    let most = (0..MAX_CODES)
        .map(|n| format!("CODE{n:04}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(parse(&most)?.len(), MAX_CODES);
    let longest = "B".repeat(MAX_CODE_BYTES);
    assert_eq!(parse(&longest)?.len(), 1);
    Ok(())
}

#[test]
fn codes_are_spent_once_in_order_and_stay_spent_when_pasted_again() -> Result<()> {
    let (mut vault, id, revision) = item()?;
    let filled = replace(&mut vault, &id, revision, "1. AAAA\n2. BBBB\n", 2)?;
    assert_eq!(filled, Status { total: 2, left: 2 });

    let revision = vault.get(&id)?.revision;
    let first = take_next(&mut vault, &id, revision, 3)?;
    assert_eq!(first.expose(), "AAAA");
    assert_eq!(status(&vault, &id)?, Status { total: 2, left: 1 });

    let revision = vault.get(&id)?.revision;
    let second = take_next(&mut vault, &id, revision, 4)?;
    assert_eq!(second.expose(), "BBBB");
    assert_eq!(status(&vault, &id)?, Status { total: 2, left: 0 });

    let revision = vault.get(&id)?.revision;
    assert!(matches!(
        take_next(&mut vault, &id, revision, 5),
        Err(Error::Invalid { .. })
    ));
    assert_eq!(vault.get(&id)?.revision, revision);

    let refilled = replace(&mut vault, &id, revision, "CCCC", 6)?;
    assert_eq!(refilled, Status { total: 1, left: 1 });
    assert_eq!(vault.get(&id)?.fields.get(USED_FIELD), None);

    let revision = vault.get(&id)?.revision;
    let pasted = replace(&mut vault, &id, revision, "CCCC\nBBBB\nDDDD", 7)?;
    assert_eq!(pasted, Status { total: 3, left: 2 });
    let revision = vault.get(&id)?.revision;
    assert_eq!(take_next(&mut vault, &id, revision, 8)?.expose(), "CCCC");
    let revision = vault.get(&id)?.revision;
    let extended = replace(&mut vault, &id, revision, "CCCC\nBBBB\nDDDD\nEEEE", 9)?;
    assert_eq!(extended, Status { total: 4, left: 2 });
    Ok(())
}

#[test]
fn a_code_that_begins_with_numbering_is_returned_as_entered() -> Result<()> {
    let (mut vault, id, revision) = item()?;
    replace(&mut vault, &id, revision, "1. 2. XY-1\n3. ZW-2", 2)?;
    let revision = vault.get(&id)?.revision;
    let first = take_next(&mut vault, &id, revision, 3)?;
    assert_eq!(first.expose(), "2. XY-1");
    assert_eq!(status(&vault, &id)?, Status { total: 2, left: 1 });
    let revision = vault.get(&id)?.revision;
    let second = take_next(&mut vault, &id, revision, 4)?;
    assert_eq!(second.expose(), "ZW-2");
    assert_eq!(status(&vault, &id)?, Status { total: 2, left: 0 });
    Ok(())
}

#[test]
fn a_stale_revision_spends_nothing_and_replaces_nothing() -> Result<()> {
    let (mut vault, id, revision) = item()?;
    replace(&mut vault, &id, revision, "AAAA\nBBBB", 2)?;
    assert!(matches!(
        take_next(&mut vault, &id, revision, 3),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        replace(&mut vault, &id, revision, "CCCC", 4),
        Err(Error::Conflict)
    ));
    assert_eq!(status(&vault, &id)?, Status { total: 2, left: 2 });
    Ok(())
}

#[test]
fn a_malformed_used_list_refuses_instead_of_guessing() -> Result<()> {
    for used in ["x", "-1", "0,9", "0,0"] {
        let (mut vault, id, revision) = item_with_used(used)?;
        assert!(status(&vault, &id).is_err(), "{used}");
        assert!(take_next(&mut vault, &id, revision, 3).is_err(), "{used}");
        assert_eq!(vault.get(&id)?.revision, revision, "{used}");
    }
    Ok(())
}
