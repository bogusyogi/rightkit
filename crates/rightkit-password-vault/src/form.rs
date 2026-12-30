//! The editor of each item type as data. A surface draws a [`Form`] and supplies every word; which fields there are,
//! how each is entered, what is concealed, required or generated is decided here. `field.name` is the key of the
//! wording and the key the value is saved under (`secrets` when `secret`, `fields` otherwise).

use std::collections::BTreeSet;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::names::APP_BINDINGS_FIELD;
use crate::revealable::{is_revealable, PASSKEY_RECORD_FIELD};
use crate::template::{template_of, templates, FieldSpec, Template, MANAGED_FIELDS};
use crate::vault::{CustomField, FieldKind, ItemKind, ItemMeta, ItemSummary};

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

/// The form of a stored item: [`form_of`], then every value it holds that the form does not name, so that nothing kept is
/// out of its owner's sight. What the vault keeps for itself is left out: [`kept_out_of_form`] names it.
pub fn form_of_item(item: &ItemSummary) -> Form {
    let mut form = form_of(item.kind, &item.meta);
    if form.editable {
        for (name, secret) in unnamed(item, &form).filter(|(name, secret)| !own(name, *secret)) {
            form.fields.push(FormField {
                name: name.clone(),
                label: None,
                input: if secret { Input::Secret } else { Input::Text },
                secret,
                required: false,
                generate: None,
            });
        }
    }
    form
}

/// The stored values [`form_of_item`] does not show, as names and whether each is a secret. A save made from the form must
/// keep them.
pub fn kept_out_of_form(item: &ItemSummary) -> Vec<(String, bool)> {
    let form = form_of_item(item);
    unnamed(item, &form)
        .map(|(name, secret)| (name.clone(), secret))
        .collect()
}

fn unnamed<'a>(
    item: &'a ItemSummary,
    form: &Form,
) -> impl Iterator<Item = (&'a String, bool)> + use<'a> {
    let named: BTreeSet<String> = form.fields.iter().map(|f| f.name.clone()).collect();
    let addresses = form.addresses;
    let plain = item.fields.keys().map(|name| (name, false));
    let secret = item.secret_fields.iter().map(|name| (name, true));
    plain.chain(secret).filter(move |(name, _)| {
        !named.contains(*name) && !(addresses && crate::template::is_address(name))
    })
}

/// Whether the vault, not the owner, writes this value.
fn own(name: &str, secret: bool) -> bool {
    HIDDEN.contains(&name)
        || MANAGED_FIELDS.contains(&name)
        || name == APP_BINDINGS_FIELD
        || (secret && !is_revealable(name))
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
