use rightkit_password_vault::template::*;
use rightkit_password_vault::{CustomField, Error, FieldKind, ItemKind, ItemMeta, Result, Section};
use std::collections::BTreeMap;

fn plain(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn secret(pairs: &[(&str, &str)]) -> BTreeMap<String, rightkit_password_vault::SecretString> {
    pairs
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                rightkit_password_vault::SecretString::new(v.to_string()),
            )
        })
        .collect()
}

fn check(
    kind: ItemKind,
    meta: &ItemMeta,
    fields: &[(&str, &str)],
    secrets: &[(&str, &str)],
) -> Result<()> {
    validate(kind, meta, &plain(fields), &secret(secrets))
}

fn with_template(id: &str) -> ItemMeta {
    ItemMeta {
        template: Some(id.to_string()),
        ..ItemMeta::default()
    }
}

#[test]
fn template_ids_are_unique_and_found() -> Result<()> {
    for t in templates() {
        assert_eq!(template(t.id), Some(t));
        assert_eq!(templates().iter().filter(|x| x.id == t.id).count(), 1);
    }
    Ok(())
}

#[test]
fn every_kind_has_a_template_and_records_are_record_kind() -> Result<()> {
    for kind in [
        ItemKind::Login,
        ItemKind::Passkey,
        ItemKind::ApiCredential,
        ItemKind::SshKey,
        ItemKind::Card,
        ItemKind::Note,
        ItemKind::Identity,
        ItemKind::Password,
    ] {
        assert!(template_of(kind, &ItemMeta::default()).is_some());
    }
    for id in [
        "bank_account",
        "passport",
        "driving_licence",
        "software_licence",
        "wifi",
        "membership",
        "insurance",
        "recovery_codes",
        "server",
        "database",
        "certificate",
        "federated_sign_in",
    ] {
        let t = template(id).ok_or(Error::Unknown("template"))?;
        assert_eq!(t.kind, ItemKind::Record);
    }
    Ok(())
}

#[test]
fn a_card_passes_and_its_refusals_do_not() -> Result<()> {
    let meta = ItemMeta::default();
    check(
        ItemKind::Card,
        &meta,
        &[("cardholder", "A Tester"), ("expiry", "12/30")],
        &[("number", "4111 1111 1111 1111"), ("cvc", "123")],
    )?;
    check(
        ItemKind::Card,
        &meta,
        &[("cardholder", "A Tester"), ("expiry", "12/2030")],
        &[("number", "4111-1111-1111-1111"), ("pin", "1234")],
    )?;
    let holder = [("cardholder", "A Tester"), ("expiry", "12/30")];
    let refused_numbers = [
        "4111 1111 1111 1112",
        "4111 1111 111",
        "4111 1111 1111 111x",
    ];
    for number in refused_numbers {
        assert!(check(ItemKind::Card, &meta, &holder, &[("number", number)]).is_err());
    }
    assert!(check(ItemKind::Card, &meta, &holder, &[]).is_err());
    assert!(check(
        ItemKind::Card,
        &meta,
        &[("cardholder", "A Tester"), ("expiry", "13/30")],
        &[("number", "4111 1111 1111 1111")],
    )
    .is_err());
    assert!(check(
        ItemKind::Card,
        &meta,
        &[("cardholder", "A Tester"), ("expiry", "12/300")],
        &[("number", "4111 1111 1111 1111")],
    )
    .is_err());
    assert!(check(
        ItemKind::Card,
        &meta,
        &holder,
        &[("number", "4111 1111 1111 1111"), ("cvc", "12")],
    )
    .is_err());
    assert!(check(
        ItemKind::Card,
        &meta,
        &holder,
        &[("number", "4111 1111 1111 1111"), ("pin", "12a4")],
    )
    .is_err());
    Ok(())
}

#[test]
fn an_unknown_template_is_accepted_and_a_known_one_must_match_its_kind() -> Result<()> {
    check(
        ItemKind::Record,
        &with_template("future_form"),
        &[("anything", "x")],
        &[],
    )?;
    assert!(check(ItemKind::Login, &with_template("card"), &[], &[]).is_err());
    Ok(())
}

#[test]
fn values_must_fit_their_kind() -> Result<()> {
    let meta = ItemMeta::default();
    check(
        ItemKind::Identity,
        &meta,
        &[
            ("full_name", "Ada Tester"),
            ("email", "ada@example.com"),
            ("date_of_birth", "2024-02-29"),
        ],
        &[],
    )?;
    assert!(check(
        ItemKind::Identity,
        &meta,
        &[("full_name", "Ada"), ("email", "ada example")],
        &[],
    )
    .is_err());
    assert!(check(
        ItemKind::Identity,
        &meta,
        &[("full_name", "Ada"), ("date_of_birth", "2023-02-29")],
        &[],
    )
    .is_err());
    assert!(check(
        ItemKind::Identity,
        &meta,
        &[("full_name", "Ada"), ("phone_number", "call me")],
        &[],
    )
    .is_err());
    assert!(check(ItemKind::Identity, &meta, &[], &[]).is_err());
    check(
        ItemKind::ApiCredential,
        &meta,
        &[("endpoint", "https://api.example.com/v1")],
        &[("token", "synthetic-token")],
    )?;
    assert!(check(
        ItemKind::ApiCredential,
        &meta,
        &[("endpoint", "ftp://example.com")],
        &[("token", "synthetic-token")],
    )
    .is_err());
    assert!(check(
        ItemKind::ApiCredential,
        &meta,
        &[("endpoint", "https://")],
        &[("token", "synthetic-token")],
    )
    .is_err());
    assert!(check(ItemKind::ApiCredential, &meta, &[], &[]).is_err());
    Ok(())
}

#[test]
fn custom_fields_are_checked_against_their_kind() -> Result<()> {
    let meta = ItemMeta {
        sections: vec![Section {
            title: "Dates".to_string(),
            fields: vec![CustomField {
                id: "start_date".to_string(),
                label: "Start".to_string(),
                kind: FieldKind::Date,
                sensitive: false,
            }],
        }],
        ..ItemMeta::default()
    };
    check(
        ItemKind::Note,
        &meta,
        &[("x.start_date", "2026-12-01")],
        &[("note", "synthetic note")],
    )?;
    assert!(check(
        ItemKind::Note,
        &meta,
        &[("x.start_date", "2026-13-01")],
        &[("note", "synthetic note")],
    )
    .is_err());
    Ok(())
}

#[test]
fn addresses_round_trip_and_removal_clears_a_default() -> Result<()> {
    let mut fields = BTreeMap::new();
    let home = Address {
        id: "home".to_string(),
        line1: "1 Main St".to_string(),
        city: "Springfield".to_string(),
        region: "IL".to_string(),
        postal_code: "62704".to_string(),
        country: "US".to_string(),
        ..Address::default()
    };
    set_address(&mut fields, &home)?;
    fields.insert("default_shipping".to_string(), "home".to_string());
    assert_eq!(addresses(&fields), vec![home]);
    remove_address(&mut fields, "home")?;
    assert!(addresses(&fields).is_empty());
    assert!(!fields.contains_key("default_shipping"));
    assert!(remove_address(&mut fields, "Home!").is_err());
    Ok(())
}

#[test]
fn address_refusals_and_dangling_defaults() -> Result<()> {
    let mut fields = BTreeMap::new();
    let usa = Address {
        id: "home".to_string(),
        line1: "1 Main St".to_string(),
        country: "USA".to_string(),
        ..Address::default()
    };
    assert!(set_address(&mut fields, &usa).is_err());
    let empty = Address {
        id: "home".to_string(),
        ..Address::default()
    };
    assert!(set_address(&mut fields, &empty).is_err());
    let bad_id = Address {
        id: "Home!".to_string(),
        line1: "1 Main St".to_string(),
        ..Address::default()
    };
    assert!(set_address(&mut fields, &bad_id).is_err());
    assert!(fields.is_empty());

    fields.insert("full_name".to_string(), "Ada Tester".to_string());
    fields.insert("address.home.city".to_string(), "Springfield".to_string());
    fields.insert("default_billing".to_string(), "work".to_string());
    let secrets = BTreeMap::new();
    assert!(validate(ItemKind::Identity, &ItemMeta::default(), &fields, &secrets).is_err());
    fields.insert("default_billing".to_string(), "home".to_string());
    validate(ItemKind::Identity, &ItemMeta::default(), &fields, &secrets)?;
    Ok(())
}

#[test]
fn address_lines_follow_the_country() {
    let make = |country: &str, line1: &str, city: &str, region: &str, postal: &str| Address {
        id: "home".to_string(),
        line1: line1.to_string(),
        city: city.to_string(),
        region: region.to_string(),
        postal_code: postal.to_string(),
        country: country.to_string(),
        ..Address::default()
    };
    assert_eq!(
        address_lines(&make("US", "1 Main St", "Springfield", "IL", "62704")),
        ["1 Main St", "Springfield IL 62704", "US"]
    );
    assert_eq!(
        address_lines(&make("GB", "10 Downing St", "London", "", "SW1A 1AA")),
        ["10 Downing St", "London", "SW1A 1AA", "GB"]
    );
    assert_eq!(
        address_lines(&make("JP", "1-1", "Chiyoda", "Tokyo", "100-0001")),
        ["100-0001", "Tokyo Chiyoda", "1-1", "JP"]
    );
    assert_eq!(
        address_lines(&make("DE", "Unter den Linden 1", "Berlin", "", "10115")),
        ["Unter den Linden 1", "10115 Berlin", "DE"]
    );
    assert_eq!(
        address_lines(&make("IN", "MG Road", "Pune", "Maharashtra", "411001")),
        ["MG Road", "Pune 411001", "Maharashtra", "IN"]
    );
}

/// A key, a note or a list of codes has line breaks that belong to it: an editor learns so from the field's kind.
#[test]
fn a_secret_of_several_lines_says_so() {
    let made_only_by_its_ceremony = "passkey";
    for t in templates()
        .iter()
        .filter(|t| t.id != made_only_by_its_ceremony)
    {
        for field in t.fields.iter().filter(|f| {
            f.secret
                && matches!(
                    f.name,
                    "private_key" | "note" | "recovery_codes" | "recovery_phrase"
                )
        }) {
            assert_eq!(field.kind, FieldKind::Multiline, "{}.{}", t.id, field.name);
        }
    }
}
