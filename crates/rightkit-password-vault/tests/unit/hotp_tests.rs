use rightkit_password_vault::hotp::*;
use rightkit_password_vault::totp::Algorithm;
use rightkit_password_vault::{
    Error, ItemDraft, ItemKind, ItemPatch, KdfParams, Result, SecretString, Vault,
};
use std::collections::BTreeMap;

/// The RFC 4226 Appendix D seed, "12345678901234567890", in base32.
const RFC_SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

/// RFC 4226 Appendix D, counters 0 to 9.
const RFC4226_CODES: [&str; 10] = [
    "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871",
    "520489",
];

fn item_with(seed: &str, counter: Option<&str>) -> Result<(Vault, String, u64)> {
    let mut vault = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
    let collection = vault.collections()?.remove(0).id;
    let mut fields = BTreeMap::new();
    if let Some(value) = counter {
        fields.insert(COUNTER_FIELD.to_string(), value.to_string());
    }
    let mut secrets = BTreeMap::new();
    secrets.insert(SEED_FIELD.to_string(), SecretString::new(seed.to_string()));
    let saved = vault.save(
        ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Password,
            title: "Token".into(),
            username: None,
            origins: Vec::new(),
            fields,
            secrets,
            meta: None,
            keep_history: true,
        },
        1,
    )?;
    Ok((vault, saved.id, saved.revision))
}

fn stored_counter(vault: &Vault, id: &str) -> Result<Option<String>> {
    Ok(vault.get(id)?.fields.get(COUNTER_FIELD).cloned())
}

#[test]
fn rfc4226_appendix_d_vectors() -> Result<()> {
    let (mut vault, id, mut revision) = item_with(RFC_SEED, None)?;
    for (counter, expected) in RFC4226_CODES.iter().enumerate() {
        let made = next(&mut vault, &id, revision, 100)?;
        assert_eq!(made.counter, counter as u64);
        assert_eq!(made.code, *expected);
        revision = made.revision;
    }
    assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some("10"));
    Ok(())
}

#[test]
fn a_stale_revision_gets_no_code_and_moves_nothing() -> Result<()> {
    let (mut vault, id, revision) = item_with(RFC_SEED, None)?;
    let first = next(&mut vault, &id, revision, 100)?;
    assert_eq!(first.code, "755224");
    assert!(matches!(
        next(&mut vault, &id, revision, 101),
        Err(Error::Conflict)
    ));
    assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some("1"));
    Ok(())
}

#[test]
fn each_call_takes_a_new_counter_and_never_repeats_one() -> Result<()> {
    let (mut vault, id, revision) = item_with(RFC_SEED, Some("3"))?;
    let first = next(&mut vault, &id, revision, 100)?;
    let second = next(&mut vault, &id, first.revision, 101)?;
    assert_eq!((first.counter, second.counter), (3, 4));
    assert_eq!(first.code, "969429");
    assert_eq!(second.code, "338314");
    Ok(())
}

#[test]
fn an_exhausted_counter_refuses_and_is_left_alone() -> Result<()> {
    let max = u64::MAX.to_string();
    let (mut vault, id, revision) = item_with(RFC_SEED, Some(max.as_str()))?;
    assert!(matches!(
        next(&mut vault, &id, revision, 100),
        Err(Error::Invalid { .. })
    ));
    assert_eq!(stored_counter(&vault, &id)?.as_deref(), Some(max.as_str()));
    assert_eq!(vault.get(&id)?.revision, revision);
    Ok(())
}

#[test]
fn a_malformed_counter_refuses_and_is_left_alone() -> Result<()> {
    for text in ["-1", "1x", "", "18446744073709551616"] {
        let (mut vault, id, revision) = item_with(RFC_SEED, Some(text))?;
        assert!(next(&mut vault, &id, revision, 100).is_err(), "{text}");
        assert_eq!(vault.get(&id)?.revision, revision);
    }
    Ok(())
}

#[test]
fn an_hotp_uri_seed_starts_at_its_counter_when_the_item_has_none() -> Result<()> {
    let uri = "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&counter=5";
    let (mut vault, id, revision) = item_with(uri, None)?;
    let made = next(&mut vault, &id, revision, 100)?;
    assert_eq!((made.counter, made.code.as_str()), (5, "254676"));
    Ok(())
}

#[test]
fn an_hotp_uri_without_a_counter_is_refused_at_intake_and_use() -> Result<()> {
    let uri = "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    assert!(totp::describe(uri).is_err());
    let (mut vault, id, revision) = item_with(uri, None)?;
    assert!(matches!(
        next(&mut vault, &id, revision, 100),
        Err(Error::Invalid { .. })
    ));
    assert_eq!(vault.get(&id)?.revision, revision);
    Ok(())
}

#[test]
fn a_seed_that_is_not_hotp_is_refused() -> Result<()> {
    for seed in [
        "0189",
        "otpauth://totp/Acme:bob?secret=GEZDGNBVGY3TQOJQ",
        "otpauth://hotp/Acme:bob?secret=GEZDGNBVGY3TQOJQ&digits=5",
    ] {
        let (mut vault, id, revision) = item_with(seed, None)?;
        assert!(next(&mut vault, &id, revision, 100).is_err(), "{seed}");
        assert_eq!(vault.get(&id)?.revision, revision);
    }
    Ok(())
}
