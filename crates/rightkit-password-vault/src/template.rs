//! Record templates: which fields each kind of item has, which of them are secret, and the checks an editor needs.

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::vault::{FieldKind, ItemKind, ItemMeta};

/// One field of a template. A secret field's value goes in the item's `secrets`, any other in `fields`, under `name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: &'static str,
    pub kind: FieldKind,
    pub secret: bool,
    pub required: bool,
}

/// A record template: its id, the item kind it belongs to and the fields it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    pub id: &'static str,
    pub kind: ItemKind,
    pub fields: &'static [FieldSpec],
}

const MAX_LINE: usize = 4096;
const MAX_BLOCK: usize = 64 * 1024;
const MAX_URL: usize = 2048;
const DEFAULT_SHIPPING: &str = "default_shipping";
const DEFAULT_BILLING: &str = "default_billing";
const ADDRESS_PREFIX: &str = "address.";
const ADDRESS_PARTS: [&str; 6] = ["line1", "line2", "city", "region", "postal_code", "country"];
/// Countries whose addresses put the postal code before the city.
const POSTAL_FIRST: &[&str] = &[
    "AT", "BE", "BG", "CH", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE",
    "IS", "IT", "LI", "LT", "LU", "LV", "MT", "NL", "NO", "PL", "PT", "RO", "SE", "SI", "SK",
];
const BULLET: &str = "\u{2022}";

const fn field(name: &'static str, kind: FieldKind, secret: bool, required: bool) -> FieldSpec {
    FieldSpec {
        name,
        kind,
        secret,
        required,
    }
}

const fn req(name: &'static str, kind: FieldKind) -> FieldSpec {
    field(name, kind, false, true)
}

const fn opt(name: &'static str, kind: FieldKind) -> FieldSpec {
    field(name, kind, false, false)
}

const fn secret_req(name: &'static str, kind: FieldKind) -> FieldSpec {
    field(name, kind, true, true)
}

const fn secret_opt(name: &'static str, kind: FieldKind) -> FieldSpec {
    field(name, kind, true, false)
}

const LOGIN_FIELDS: &[FieldSpec] = &[
    secret_opt("password", FieldKind::Secret),
    secret_opt("totp_seed", FieldKind::Secret),
    // The site's `passwordrules`, for the next generated password.
    opt("password_rules", FieldKind::Text),
];

const PASSKEY_FIELDS: &[FieldSpec] = &[
    req("rp_id", FieldKind::Text),
    opt("rp_name", FieldKind::Text),
    opt("credential_id", FieldKind::Text),
    opt("user_handle", FieldKind::Text),
    opt("user_name", FieldKind::Text),
    opt("user_display_name", FieldKind::Text),
    opt("key_algorithm", FieldKind::Text),
    opt("key_curve", FieldKind::Text),
    opt("key_type", FieldKind::Text),
    opt("cose_algorithm", FieldKind::Number),
    opt("sign_count", FieldKind::Number),
    opt("discoverable", FieldKind::Text),
    opt("created", FieldKind::Text),
    // A passkey the vault signs with holds its record; one imported before records holds the bare key.
    secret_opt("passkey_record", FieldKind::Secret),
    secret_opt("private_key", FieldKind::Secret),
];

const API_CREDENTIAL_FIELDS: &[FieldSpec] = &[
    secret_req("token", FieldKind::Secret),
    opt("endpoint", FieldKind::Url),
    opt("expires", FieldKind::Date),
];

const SSH_KEY_FIELDS: &[FieldSpec] = &[
    secret_req("private_key", FieldKind::Secret),
    // The passphrase that unlocks the key.
    secret_opt("password", FieldKind::Secret),
    opt("public_key", FieldKind::Multiline),
    opt("fingerprint", FieldKind::Text),
];

const CARD_FIELDS: &[FieldSpec] = &[
    req("cardholder", FieldKind::Text),
    secret_req("number", FieldKind::Secret),
    req("expiry", FieldKind::Text),
    secret_opt("cvc", FieldKind::Secret),
    secret_opt("pin", FieldKind::Secret),
    opt("card_type", FieldKind::Text),
    opt("zipcode", FieldKind::Text),
    opt("last_four", FieldKind::Text),
];

const NOTE_FIELDS: &[FieldSpec] = &[secret_req("note", FieldKind::Multiline)];

const IDENTITY_FIELDS: &[FieldSpec] = &[
    req("full_name", FieldKind::Text),
    opt("date_of_birth", FieldKind::Date),
    opt("email", FieldKind::Email),
    opt("phone_number", FieldKind::Phone),
];

const PASSWORD_FIELDS: &[FieldSpec] = &[secret_req("password", FieldKind::Secret)];

const BANK_ACCOUNT_FIELDS: &[FieldSpec] = &[
    req("bank_name", FieldKind::Text),
    opt("account_holder", FieldKind::Text),
    secret_req("number", FieldKind::Secret),
    opt("sort_code", FieldKind::Text),
    secret_opt("password", FieldKind::Secret),
];

const PASSPORT_FIELDS: &[FieldSpec] = &[
    req("full_name", FieldKind::Text),
    secret_req("number", FieldKind::Secret),
    req("country", FieldKind::Country),
    opt("date_of_birth", FieldKind::Date),
    opt("issued", FieldKind::Date),
    opt("expires", FieldKind::Date),
];

const DRIVING_LICENCE_FIELDS: &[FieldSpec] = &[
    req("full_name", FieldKind::Text),
    secret_req("number", FieldKind::Secret),
    opt("country", FieldKind::Country),
    opt("categories", FieldKind::Text),
    opt("issued", FieldKind::Date),
    opt("expires", FieldKind::Date),
];

const SOFTWARE_LICENCE_FIELDS: &[FieldSpec] = &[
    secret_req("number", FieldKind::Secret),
    opt("licensed_to", FieldKind::Text),
    opt("seats", FieldKind::Number),
    opt("purchased", FieldKind::Date),
    opt("expires", FieldKind::Date),
];

const WIFI_FIELDS: &[FieldSpec] = &[
    req("network", FieldKind::Text),
    secret_req("password", FieldKind::Secret),
    opt("security", FieldKind::Text),
];

const MEMBERSHIP_FIELDS: &[FieldSpec] = &[
    req("organisation", FieldKind::Text),
    opt("tier", FieldKind::Text),
    secret_opt("number", FieldKind::Secret),
    opt("expires", FieldKind::Date),
];

const INSURANCE_FIELDS: &[FieldSpec] = &[
    req("insurer", FieldKind::Text),
    secret_req("number", FieldKind::Secret),
    opt("policy_holder", FieldKind::Text),
    opt("phone_number", FieldKind::Phone),
    opt("expires", FieldKind::Date),
];

const RECOVERY_CODES_FIELDS: &[FieldSpec] = &[secret_req("recovery_codes", FieldKind::Multiline)];

const SERVER_FIELDS: &[FieldSpec] = &[
    req("host", FieldKind::Text),
    opt("port", FieldKind::Number),
    secret_opt("password", FieldKind::Secret),
    secret_opt("private_key", FieldKind::Secret),
];

const DATABASE_FIELDS: &[FieldSpec] = &[
    req("host", FieldKind::Text),
    opt("port", FieldKind::Number),
    opt("database_name", FieldKind::Text),
    opt("engine", FieldKind::Text),
    secret_opt("password", FieldKind::Secret),
];

const CERTIFICATE_FIELDS: &[FieldSpec] = &[
    req("domain", FieldKind::Text),
    opt("issuer", FieldKind::Text),
    opt("expires", FieldKind::Date),
    secret_opt("private_key", FieldKind::Secret),
];

const FEDERATED_SIGN_IN_FIELDS: &[FieldSpec] = &[
    req("provider", FieldKind::Text),
    opt("account", FieldKind::Text),
    opt("reminder_date", FieldKind::Date),
];

const CRYPTO_WALLET_FIELDS: &[FieldSpec] = &[
    secret_opt("recovery_phrase", FieldKind::Multiline),
    secret_opt("private_key", FieldKind::Secret),
    secret_opt("password", FieldKind::Secret),
    secret_opt("pin", FieldKind::Secret),
    opt("address", FieldKind::Text),
    opt("network", FieldKind::Text),
];

const MEDICAL_RECORD_FIELDS: &[FieldSpec] = &[
    req("full_name", FieldKind::Text),
    secret_opt("number", FieldKind::Secret),
    opt("date_of_birth", FieldKind::Date),
    opt("provider", FieldKind::Text),
    opt("phone_number", FieldKind::Phone),
    opt("blood_type", FieldKind::Text),
    secret_opt("allergies", FieldKind::Multiline),
    secret_opt("medications", FieldKind::Multiline),
    secret_opt("conditions", FieldKind::Multiline),
];

const TEMPLATES: &[Template] = &[
    Template {
        id: "login",
        kind: ItemKind::Login,
        fields: LOGIN_FIELDS,
    },
    Template {
        id: "passkey",
        kind: ItemKind::Passkey,
        fields: PASSKEY_FIELDS,
    },
    Template {
        id: "api_credential",
        kind: ItemKind::ApiCredential,
        fields: API_CREDENTIAL_FIELDS,
    },
    Template {
        id: "ssh_key",
        kind: ItemKind::SshKey,
        fields: SSH_KEY_FIELDS,
    },
    Template {
        id: "card",
        kind: ItemKind::Card,
        fields: CARD_FIELDS,
    },
    Template {
        id: "note",
        kind: ItemKind::Note,
        fields: NOTE_FIELDS,
    },
    Template {
        id: "identity",
        kind: ItemKind::Identity,
        fields: IDENTITY_FIELDS,
    },
    Template {
        id: "password",
        kind: ItemKind::Password,
        fields: PASSWORD_FIELDS,
    },
    Template {
        id: "bank_account",
        kind: ItemKind::Record,
        fields: BANK_ACCOUNT_FIELDS,
    },
    Template {
        id: "passport",
        kind: ItemKind::Record,
        fields: PASSPORT_FIELDS,
    },
    Template {
        id: "driving_licence",
        kind: ItemKind::Record,
        fields: DRIVING_LICENCE_FIELDS,
    },
    Template {
        id: "software_licence",
        kind: ItemKind::Record,
        fields: SOFTWARE_LICENCE_FIELDS,
    },
    Template {
        id: "wifi",
        kind: ItemKind::Record,
        fields: WIFI_FIELDS,
    },
    Template {
        id: "membership",
        kind: ItemKind::Record,
        fields: MEMBERSHIP_FIELDS,
    },
    Template {
        id: "insurance",
        kind: ItemKind::Record,
        fields: INSURANCE_FIELDS,
    },
    Template {
        id: "recovery_codes",
        kind: ItemKind::Record,
        fields: RECOVERY_CODES_FIELDS,
    },
    Template {
        id: "server",
        kind: ItemKind::Record,
        fields: SERVER_FIELDS,
    },
    Template {
        id: "database",
        kind: ItemKind::Record,
        fields: DATABASE_FIELDS,
    },
    Template {
        id: "certificate",
        kind: ItemKind::Record,
        fields: CERTIFICATE_FIELDS,
    },
    Template {
        id: "federated_sign_in",
        kind: ItemKind::Record,
        fields: FEDERATED_SIGN_IN_FIELDS,
    },
    Template {
        id: "crypto_wallet",
        kind: ItemKind::Record,
        fields: CRYPTO_WALLET_FIELDS,
    },
    Template {
        id: "medical_record",
        kind: ItemKind::Record,
        fields: MEDICAL_RECORD_FIELDS,
    },
    Template {
        id: "type_definition",
        kind: ItemKind::Record,
        fields: &[],
    },
];

/// Every known template, in the order an editor offers them.
pub fn templates() -> &'static [Template] {
    TEMPLATES
}

/// The template with this id, or `None` when this version does not know it.
pub fn template(id: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// The template an item follows: the one its details name, or its kind's own.
pub fn template_of(kind: ItemKind, meta: &ItemMeta) -> Option<&'static Template> {
    match &meta.template {
        Some(id) => template(id),
        None => TEMPLATES.iter().find(|t| t.kind == kind),
    }
}

/// A chosen address: its id and the six parts a `address.<id>.<part>` field holds. Empty parts are not stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Address {
    pub id: String,
    pub line1: String,
    pub line2: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
}

impl Address {
    fn parts(&self) -> [(&'static str, &str); 6] {
        [
            ("line1", self.line1.as_str()),
            ("line2", self.line2.as_str()),
            ("city", self.city.as_str()),
            ("region", self.region.as_str()),
            ("postal_code", self.postal_code.as_str()),
            ("country", self.country.as_str()),
        ]
    }

    fn set_part(&mut self, part: &str, value: String) {
        match part {
            "line1" => self.line1 = value,
            "line2" => self.line2 = value,
            "city" => self.city = value,
            "region" => self.region = value,
            "postal_code" => self.postal_code = value,
            "country" => self.country = value,
            _ => {}
        }
    }
}

/// Plain fields only the engine writes: an HOTP counter and the used mark of recovery codes. Every item may carry
/// them, so every template lists them. A caller may not change them.
pub const MANAGED_FIELDS: [&str; 2] = [
    crate::hotp::COUNTER_FIELD,
    crate::recovery_codes::USED_FIELD,
];

/// Whether an editor offers Generate for this field. Only a password is one a generator can make; a card number,
/// a PIN or a token comes from its issuer.
pub fn generates(field: &FieldSpec) -> bool {
    field.secret && field.name == "password"
}

/// Checks what an editor is about to save. Imports do not call this: a value that fails here is still kept there.
pub fn validate(
    kind: ItemKind,
    meta: &ItemMeta,
    fields: &BTreeMap<String, String>,
    secrets: &BTreeMap<String, crate::SecretString>,
) -> Result<()> {
    validate_with_stored(kind, meta, fields, secrets, &[])
}

/// As [`validate`], where `stored` names the secrets the item already holds. A stored secret that is not given again
/// is kept, so a required one among them is present.
pub(crate) fn validate_with_stored(
    kind: ItemKind,
    meta: &ItemMeta,
    fields: &BTreeMap<String, String>,
    secrets: &BTreeMap<String, crate::SecretString>,
    stored: &[String],
) -> Result<()> {
    if let Some(template) = active_template(kind, meta)? {
        for spec in template.fields {
            let value = if spec.secret {
                secrets.get(spec.name).map(crate::SecretString::expose)
            } else {
                fields.get(spec.name).map(String::as_str)
            };
            if spec.secret
                && value.is_none()
                && stored.iter().any(|name| name.as_str() == spec.name)
            {
                continue;
            }
            match present(value) {
                Some(value) => check_kind(spec.kind, value)?,
                None if spec.required => return Err(refuse("a required field is missing")),
                None => {}
            }
        }
        if template.id == "card" {
            card_rules(fields, secrets)?;
        }
    }
    for section in &meta.sections {
        for custom in &section.fields {
            let key = custom.value_key();
            let value = if custom.sensitive {
                secrets.get(&key).map(crate::SecretString::expose)
            } else {
                fields.get(&key).map(String::as_str)
            };
            if let Some(value) = present(value) {
                check_kind(custom.kind, value)?;
            }
        }
    }
    check_addresses(fields)
}

/// Sets the non-secret fields that are computed from secrets (a card's `last_four`). Called on every save.
pub(crate) fn derive(
    kind: ItemKind,
    fields: &mut BTreeMap<String, String>,
    secrets: &BTreeMap<String, String>,
) {
    if kind != ItemKind::Card {
        return;
    }
    let number = secrets.get("number").map_or("", String::as_str);
    if number.chars().filter(|c| c.is_ascii_digit()).count() < 8 {
        fields.remove("last_four");
        return;
    }
    let mut tail: Vec<char> = number
        .chars()
        .rev()
        .filter(|c| c.is_ascii_digit())
        .take(4)
        .collect();
    tail.reverse();
    fields.insert("last_four".to_string(), tail.into_iter().collect());
}

/// Every address in the fields, ordered by id. A field name that is not an address part is skipped.
pub fn addresses(fields: &BTreeMap<String, String>) -> Vec<Address> {
    let mut found: BTreeMap<String, Address> = BTreeMap::new();
    for (key, value) in fields {
        let Some((id, part)) = key
            .strip_prefix(ADDRESS_PREFIX)
            .and_then(|rest| rest.split_once('.'))
        else {
            continue;
        };
        if !is_slug(id) || !ADDRESS_PARTS.contains(&part) {
            continue;
        }
        let address = found.entry(id.to_string()).or_insert_with(|| Address {
            id: id.to_string(),
            ..Address::default()
        });
        address.set_part(part, value.clone());
    }
    found.into_values().collect()
}

/// Stores the address under its id, replacing what that id held. Refuses an address with no part or a part that does not fit.
pub fn set_address(fields: &mut BTreeMap<String, String>, address: &Address) -> Result<()> {
    if !is_slug(&address.id) {
        return Err(refuse("an address id is 1 to 40 of a-z, 0-9 and _"));
    }
    let mut any = false;
    for (part, value) in address.parts() {
        check_part(part, value.trim())?;
        any |= !value.trim().is_empty();
    }
    if !any {
        return Err(refuse("an address needs at least one part"));
    }
    let prefix = address_prefix(&address.id);
    fields.retain(|key, _| !key.starts_with(prefix.as_str()));
    for (part, value) in address.parts() {
        let value = value.trim();
        if !value.is_empty() {
            fields.insert(format!("{prefix}{part}"), value.to_string());
        }
    }
    Ok(())
}

/// Removes the address and every part of it, and clears a default that named it.
pub fn remove_address(fields: &mut BTreeMap<String, String>, id: &str) -> Result<()> {
    if !is_slug(id) {
        return Err(refuse("an address id is 1 to 40 of a-z, 0-9 and _"));
    }
    let prefix = address_prefix(id);
    fields.retain(|key, _| !key.starts_with(prefix.as_str()));
    for key in [DEFAULT_SHIPPING, DEFAULT_BILLING] {
        if fields.get(key).map(String::as_str) == Some(id) {
            fields.remove(key);
        }
    }
    Ok(())
}

/// The address as printed lines, in the order its country writes them, with the country code last.
pub fn address_lines(address: &Address) -> Vec<String> {
    let line1 = address.line1.trim();
    let line2 = address.line2.trim();
    let city = address.city.trim();
    let region = address.region.trim();
    let postal = address.postal_code.trim();
    let country = address.country.trim().to_ascii_uppercase();
    let mut lines: Vec<String> = match country.as_str() {
        "US" | "CA" | "AU" => vec![
            line1.to_string(),
            line2.to_string(),
            join(&[city, region, postal], " "),
        ],
        "GB" => vec![
            line1.to_string(),
            line2.to_string(),
            join(&[city, region], " "),
            postal.to_string(),
        ],
        "JP" => vec![
            postal.to_string(),
            join(&[region, city], " "),
            line1.to_string(),
            line2.to_string(),
        ],
        "IN" => vec![
            line1.to_string(),
            line2.to_string(),
            join(&[city, postal], " "),
            region.to_string(),
        ],
        other if POSTAL_FIRST.contains(&other) => vec![
            line1.to_string(),
            line2.to_string(),
            join(&[postal, city], " "),
        ],
        _ => vec![
            line1.to_string(),
            line2.to_string(),
            join(&[city, region, postal], " "),
        ],
    };
    lines.retain(|line| !line.is_empty());
    if !country.is_empty() {
        lines.push(country);
    }
    lines
}

/// Hides all but the last four characters behind a fixed run of bullets, so the length does not show.
pub fn masked(value: &str) -> String {
    let mut out = BULLET.repeat(8);
    if value.chars().count() > 4 {
        let tail: Vec<char> = value.chars().rev().take(4).collect();
        out.extend(tail.iter().rev());
    }
    out
}

fn refuse(reason: &'static str) -> Error {
    Error::Invalid {
        what: "item",
        reason,
    }
}

/// The template an item is checked against. `None` for a template id this version does not know, and for a record
/// that names none.
fn active_template(kind: ItemKind, meta: &ItemMeta) -> Result<Option<&'static Template>> {
    match meta.template.as_deref() {
        Some(id) => match template(id) {
            Some(template) if template.kind == kind => Ok(Some(template)),
            Some(_) => Err(refuse("the template does not match the item's kind")),
            None => Ok(None),
        },
        None if kind == ItemKind::Record => Ok(None),
        None => Ok(template_of(kind, meta)),
    }
}

/// A value that is not blank. A blank value counts as absent.
fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.trim().is_empty())
}

fn check_kind(kind: FieldKind, value: &str) -> Result<()> {
    let ok = match kind {
        FieldKind::Text => value.len() <= MAX_LINE && !value.chars().any(char::is_control),
        FieldKind::Secret | FieldKind::Multiline => is_block(value),
        FieldKind::Date => is_date(value),
        FieldKind::Month => is_month(value),
        FieldKind::Url => is_url(value),
        FieldKind::Email => is_email(value),
        FieldKind::Phone => is_phone(value),
        FieldKind::Otp => {
            (4..=16).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric())
        }
        FieldKind::Number => is_number(value),
        FieldKind::Country => is_country(value),
        FieldKind::Reference => is_reference(value),
    };
    if ok {
        Ok(())
    } else {
        Err(refuse("a value does not fit its field"))
    }
}

fn card_rules(
    fields: &BTreeMap<String, String>,
    secrets: &BTreeMap<String, crate::SecretString>,
) -> Result<()> {
    if present(secrets.get("number").map(crate::SecretString::expose))
        .is_some_and(|number| !is_card_number(number))
    {
        return Err(refuse(
            "a card number is 12 to 19 digits and passes the Luhn check",
        ));
    }
    if present(fields.get("expiry").map(String::as_str)).is_some_and(|e| !is_expiry(e)) {
        return Err(refuse("an expiry is MM/YY or MM/YYYY"));
    }
    if present(secrets.get("cvc").map(crate::SecretString::expose))
        .is_some_and(|cvc| !digits_between(cvc, 3, 4))
    {
        return Err(refuse("a card security code is 3 or 4 digits"));
    }
    if present(secrets.get("pin").map(crate::SecretString::expose))
        .is_some_and(|pin| !digits_between(pin, 4, 12))
    {
        return Err(refuse("a PIN is 4 to 12 digits"));
    }
    Ok(())
}

/// Address keys must parse, their known parts must fit, and a default must name an address that is there.
fn check_addresses(fields: &BTreeMap<String, String>) -> Result<()> {
    for (key, value) in fields {
        let Some(rest) = key.strip_prefix(ADDRESS_PREFIX) else {
            continue;
        };
        let Some((id, part)) = rest.split_once('.') else {
            return Err(refuse("an address field name is malformed"));
        };
        if !is_slug(id) {
            return Err(refuse("an address id is malformed"));
        }
        if ADDRESS_PARTS.contains(&part) {
            check_part(part, value)?;
        }
    }
    for key in [DEFAULT_SHIPPING, DEFAULT_BILLING] {
        if let Some(id) = fields.get(key) {
            if !has_address(fields, id) {
                return Err(refuse("a default names an address that is not there"));
            }
        }
    }
    Ok(())
}

fn check_part(part: &str, value: &str) -> Result<()> {
    let ok = match part {
        "country" => value.is_empty() || is_country(value),
        "postal_code" => {
            value.len() <= 20
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
        }
        _ => value.len() <= MAX_LINE && !value.chars().any(char::is_control),
    };
    if ok {
        Ok(())
    } else {
        Err(refuse("an address part does not fit"))
    }
}

fn address_prefix(id: &str) -> String {
    format!("{ADDRESS_PREFIX}{id}.")
}

fn has_address(fields: &BTreeMap<String, String>, id: &str) -> bool {
    let prefix = address_prefix(id);
    fields.keys().any(|key| key.starts_with(prefix.as_str()))
}

fn join(parts: &[&str], sep: &str) -> String {
    parts
        .iter()
        .copied()
        .filter(|p| !p.is_empty())
        .collect::<Vec<&str>>()
        .join(sep)
}

/// Ids of custom fields and addresses: 1 to 40 of `a-z`, `0-9`, `_`.
fn is_slug(value: &str) -> bool {
    (1..=40).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Ids of other items: 1 to 128 ASCII letters, digits and `_ - . :`.
fn is_reference(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn is_block(value: &str) -> bool {
    value.len() <= MAX_BLOCK
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn digits_value(part: &str) -> Option<u32> {
    if part.bytes().all(|b| b.is_ascii_digit()) {
        part.parse::<u32>().ok()
    } else {
        None
    }
}

fn digits_between(value: &str, low: usize, high: usize) -> bool {
    (low..=high).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

fn leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// `YYYY-MM-DD`, a real calendar day.
fn is_date(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    match parts.as_slice() {
        [year, month, day] => {
            digits_between(year, 4, 4)
                && digits_between(month, 2, 2)
                && digits_between(day, 2, 2)
                && match (digits_value(year), digits_value(month), digits_value(day)) {
                    (Some(y), Some(m), Some(d)) => {
                        (1..=12).contains(&m) && (1..=days_in(y, m)).contains(&d)
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

/// `YYYY-MM`.
fn is_month(value: &str) -> bool {
    let Some((year, month)) = value.split_once('-') else {
        return false;
    };
    digits_between(year, 4, 4)
        && digits_between(month, 2, 2)
        && matches!(month.parse::<u8>(), Ok(1..=12))
}

/// A card expiry, `MM/YY` or `MM/YYYY`.
fn is_expiry(value: &str) -> bool {
    let Some((month, year)) = value.split_once('/') else {
        return false;
    };
    let month_ok = digits_between(month, 2, 2) && matches!(month.parse::<u8>(), Ok(1..=12));
    let year_ok = digits_between(year, 2, 2) || digits_between(year, 4, 4);
    month_ok && year_ok
}

fn strip_scheme<'a>(value: &'a str, scheme: &str) -> Option<&'a str> {
    let head = value.get(..scheme.len())?;
    if head.eq_ignore_ascii_case(scheme) {
        value.get(scheme.len()..)
    } else {
        None
    }
}

/// An absolute `http` or `https` URL with a host.
fn is_url(value: &str) -> bool {
    if value.len() > MAX_URL || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    strip_scheme(value, "https://")
        .or_else(|| strip_scheme(value, "http://"))
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .is_some_and(|host| !host.is_empty())
}

fn is_email(value: &str) -> bool {
    if value.len() > 254 || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    match value.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && domain.contains('.')
                && !domain.contains('@')
                && !domain.contains("..")
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        }
        None => false,
    }
}

fn is_phone(value: &str) -> bool {
    value.len() <= 32
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '+' | '-' | '(' | ')' | '.'))
        && value.chars().filter(char::is_ascii_digit).count() >= 3
}

/// An integer, optionally negative.
fn is_number(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    !digits.is_empty() && digits.len() <= 32 && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Two ASCII letters.
fn is_country(value: &str) -> bool {
    value.len() == 2 && value.bytes().all(|b| b.is_ascii_alphabetic())
}

/// 12 to 19 digits once spaces and hyphens are dropped, and the Luhn check passes.
fn is_card_number(value: &str) -> bool {
    if value.len() > 64 {
        return false;
    }
    let mut count = 0usize;
    let mut sum = 0u32;
    let mut double = false;
    for c in value.chars().rev() {
        if c == ' ' || c == '-' {
            continue;
        }
        let Some(mut digit) = c.to_digit(10) else {
            return false;
        };
        count += 1;
        if double {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
        double = !double;
    }
    (12..=19).contains(&count) && sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{CustomField, Section};

    fn plain(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn secret(pairs: &[(&str, &str)]) -> BTreeMap<String, crate::SecretString> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), crate::SecretString::new(v.to_string())))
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

    #[test]
    fn last_four_is_derived_from_the_number_or_removed() -> Result<()> {
        let mut fields = BTreeMap::new();
        let mut secrets: BTreeMap<String, String> = BTreeMap::new();
        secrets.insert("number".to_string(), "4111 1111 1111 1111".to_string());
        derive(ItemKind::Card, &mut fields, &secrets);
        assert_eq!(fields.get("last_four").map(String::as_str), Some("1111"));

        secrets.insert("number".to_string(), "1234567".to_string());
        derive(ItemKind::Card, &mut fields, &secrets);
        assert!(!fields.contains_key("last_four"));

        fields.insert("last_four".to_string(), "9999".to_string());
        secrets.remove("number");
        derive(ItemKind::Card, &mut fields, &secrets);
        assert!(!fields.contains_key("last_four"));
        Ok(())
    }

    #[test]
    fn masked_shows_only_the_last_four() {
        assert_eq!(
            masked("4111111111111111"),
            format!("{}1111", BULLET.repeat(8))
        );
        assert_eq!(masked("12"), BULLET.repeat(8));
    }

    #[test]
    fn dates_must_be_real_calendar_days() {
        assert!(is_date("2024-02-29"));
        assert!(!is_date("2023-02-29"));
        assert!(!is_date("2024-2-29"));
        assert!(!is_date("2024-02-29T00"));
        assert!(!is_date("2024-13-01"));
    }
}
