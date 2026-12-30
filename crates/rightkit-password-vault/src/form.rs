//! The editor of each item type as data. A surface draws a [`Form`] and supplies every word; which fields there are,
//! how each is entered, what is concealed, required or generated is decided here. `field.name` is the key of the
//! wording and the key the value is saved under (`secrets` when `secret`, `fields` otherwise).

use serde::Serialize;

use crate::error::{Error, Result};
use crate::revealable::PASSKEY_RECORD_FIELD;
use crate::template::{template_of, templates, FieldSpec, Template};
use crate::vault::{CustomField, FieldKind, ItemKind, ItemMeta};

/// The template id of an item that defines a type of the owner's own. Its sections are the fields.
pub const TYPE_DEFINITION: &str = "type_definition";
/// Starts the template id of an item made from a definition.
pub const USER_TEMPLATE_PREFIX: &str = "user.";

/// How a value is entered and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Text,
    Multiline,
    Date,
    Month,
    Url,
    Email,
    Phone,
    Number,
    Country,
    Reference,
    Secret,
    /// A card number: 12 to 19 digits, shown masked.
    CardNumber,
    /// `MM/YY` or `MM/YYYY`.
    CardExpiry,
    /// 4 to 12 digits.
    Pin,
    /// A base32 seed or an `otpauth://` URI.
    OneTimeSeed,
}

/// What the Generate control of a field makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Generate {
    Password,
    Pin,
    Username,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormField {
    pub name: String,
    /// The owner's own label, for a field the owner added; `None` for a template field, which the surface words.
    pub label: Option<String>,
    pub input: Input,
    /// Saved in `secrets` and concealed until asked for.
    pub secret: bool,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate: Option<Generate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Form {
    pub template: String,
    pub kind: ItemKind,
    /// The item has a username of its own beside the title.
    pub username: bool,
    /// The item is matched to web sites.
    pub websites: bool,
    /// The item holds any number of addresses (`template::set_address`).
    pub addresses: bool,
    /// The owner may add sections and fields.
    pub custom_fields: bool,
    /// `false` for an item only its ceremony writes: it is shown, renamed and filed, not edited.
    pub editable: bool,
    pub fields: Vec<FormField>,
}

/// Template fields no editor shows: written by the engine or derived on save.
const HIDDEN: [&str; 3] = ["last_four", PASSKEY_RECORD_FIELD, "password_rules"];

fn input(template: &Template, spec: &FieldSpec) -> Input {
    match (template.id, spec.name) {
        ("card", "number") => Input::CardNumber,
        ("card", "expiry") => Input::CardExpiry,
        (_, "pin") => Input::Pin,
        (_, "totp_seed") => Input::OneTimeSeed,
        _ => from_kind(spec.kind, spec.secret),
    }
}

fn from_kind(kind: FieldKind, secret: bool) -> Input {
    match kind {
        FieldKind::Secret => Input::Secret,
        FieldKind::Multiline => Input::Multiline,
        FieldKind::Date => Input::Date,
        FieldKind::Month => Input::Month,
        FieldKind::Url => Input::Url,
        FieldKind::Email => Input::Email,
        FieldKind::Phone => Input::Phone,
        FieldKind::Number => Input::Number,
        FieldKind::Country => Input::Country,
        FieldKind::Reference => Input::Reference,
        FieldKind::Otp if secret => Input::OneTimeSeed,
        FieldKind::Text | FieldKind::Otp => Input::Text,
    }
}

fn form_for(template: &Template) -> Form {
    let passkey = template.id == "passkey";
    let shown = |spec: &&FieldSpec| {
        !HIDDEN.contains(&spec.name)
            && !(passkey && !matches!(spec.name, "rp_id" | "user_name" | "user_display_name"))
    };
    Form {
        template: template.id.to_string(),
        kind: template.kind,
        username: matches!(template.kind, ItemKind::Login | ItemKind::ApiCredential),
        websites: template.kind == ItemKind::Login,
        addresses: template.kind == ItemKind::Identity,
        custom_fields: !passkey,
        editable: !passkey,
        fields: template
            .fields
            .iter()
            .filter(shown)
            .map(|spec| FormField {
                name: spec.name.to_string(),
                label: None,
                input: input(template, spec),
                secret: spec.secret,
                required: spec.required,
                generate: crate::template::generates(spec).then_some(Generate::Password),
            })
            .collect(),
    }
}

/// The form of every built-in template, in the order an editor offers them.
pub fn forms() -> Vec<Form> {
    templates()
        .iter()
        .filter(|t| t.id != TYPE_DEFINITION)
        .map(form_for)
        .collect()
}

fn custom(field: &CustomField) -> FormField {
    FormField {
        name: field.value_key(),
        label: Some(field.label.clone()),
        input: from_kind(field.kind, field.sensitive),
        secret: field.sensitive,
        required: false,
        generate: None,
    }
}

/// The form of one item: its template's fields, then the fields the owner added. An item of a type this build does not
/// know (an owner's own type included) has the added fields only.
pub fn form_of(kind: ItemKind, meta: &ItemMeta) -> Form {
    let known = template_of(kind, meta)
        .filter(|t| t.kind == kind && !(kind == ItemKind::Record && meta.template.is_none()));
    let mut form = known.map(form_for).unwrap_or_else(|| Form {
        template: meta.template.clone().unwrap_or_default(),
        kind,
        username: false,
        websites: false,
        addresses: false,
        custom_fields: true,
        editable: true,
        fields: Vec::new(),
    });
    form.fields.extend(
        meta.sections
            .iter()
            .flat_map(|s| s.fields.iter())
            .map(custom),
    );
    form
}

/// The details a new item of an owner's own type starts with: the definition's sections, under the template id
/// `user.<definition item id>`, so renaming the type does not orphan its items.
pub fn from_definition(definition_id: &str, definition: &ItemMeta) -> Result<ItemMeta> {
    if definition.template.as_deref() != Some(TYPE_DEFINITION) || definition.sections.is_empty() {
        return Err(Error::Invalid {
            what: "item type",
            reason: "that item does not define a type",
        });
    }
    Ok(ItemMeta {
        template: Some(format!("{USER_TEMPLATE_PREFIX}{definition_id}")),
        sections: definition.sections.clone(),
        ..ItemMeta::default()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::vault::Section;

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
        assert!(
            crate::template::validate(ItemKind::Record, &made, &bad, &BTreeMap::new()).is_err()
        );
        assert!(from_definition("item-2", &made).is_err());
        Ok(())
    }
}
