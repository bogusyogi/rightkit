use std::collections::BTreeMap;

use rightkit_password_vault::form::*;
use rightkit_password_vault::template::templates;
use rightkit_password_vault::{CustomField, FieldKind, ItemKind, ItemMeta, Result, Section};

fn named(form: &Form, name: &str) -> Option<FormField> {
    form.fields.iter().find(|f| f.name == name).cloned()
}

fn all(template: &str) -> Option<Form> {
    forms().into_iter().find(|f| f.template == template)
}

#[test]
fn every_template_but_the_definition_has_a_form() {
    let ids: Vec<String> = forms().into_iter().map(|f| f.template).collect();
    let templates: Vec<&str> = templates()
        .iter()
        .map(|t| t.id)
        .filter(|id| *id != TYPE_DEFINITION)
        .collect();
    assert_eq!(ids, templates);
    for wanted in ["crypto_wallet", "medical_record", "card", "identity"] {
        assert!(all(wanted).is_some(), "{wanted}");
    }
}

#[test]
fn a_card_and_a_login_say_how_each_field_is_entered() {
    let card = all("card").and_then(|f| named(&f, "number"));
    assert_eq!(
        card.map(|f| (f.input, f.secret, f.required)),
        Some((Input::CardNumber, true, true))
    );
    assert_eq!(all("card").and_then(|f| named(&f, "last_four")), None);
    let password = all("login").and_then(|f| named(&f, "password"));
    assert_eq!(password.and_then(|f| f.generate), Some(Generate::Password));
    assert!(all("identity").is_some_and(|f| f.addresses));
}

#[test]
fn a_passkey_shows_no_key_material_and_is_not_edited() {
    let form = all("passkey");
    assert!(form.as_ref().is_some_and(|f| !f.editable));
    assert!(form.is_some_and(|f| f.fields.iter().all(|field| !field.secret)));
}

#[test]
fn an_owner_type_gets_its_definitions_fields_and_its_values_are_checked() -> Result<()> {
    let definition = ItemMeta {
        template: Some(TYPE_DEFINITION.to_string()),
        sections: vec![Section {
            title: "Bike".to_string(),
            fields: vec![CustomField {
                id: "bought".to_string(),
                label: "Bought on".to_string(),
                kind: FieldKind::Date,
                sensitive: false,
            }],
        }],
        ..ItemMeta::default()
    };
    let made = from_definition("item-1", &definition)?;
    assert_eq!(made.template.as_deref(), Some("user.item-1"));
    let form = form_of(ItemKind::Record, &made);
    assert_eq!(
        form.fields
            .iter()
            .map(|f| (f.name.as_str(), f.input, f.label.as_deref()))
            .collect::<Vec<_>>(),
        [("x.bought", Input::Date, Some("Bought on"))]
    );
    let bad = BTreeMap::from([("x.bought".to_string(), "yesterday".to_string())]);
    assert!(rightkit_password_vault::template::validate(
        ItemKind::Record,
        &made,
        &bad,
        &BTreeMap::new()
    )
    .is_err());
    assert!(from_definition("item-2", &made).is_err());
    Ok(())
}
