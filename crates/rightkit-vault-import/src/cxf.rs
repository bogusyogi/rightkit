//! FIDO Credential Exchange Format (CXF), JSON form, version 1.x: `{version, accounts: [{items, collections}]}` with
//! credentials of type `basic-auth`, `totp`, `note`, `credit-card`, `passkey`, `ssh-key`, `api-key` and
//! `custom-fields`. Any other credential type, and any key this reader does not know, is listed as unmapped.
//!
//! PARTIAL: the specification is still a working draft and the field names here follow its published JSON examples.
//! A file this reader cannot place fails with a named record or lists the unplaced keys; it never guesses.
//! Passkeys carry their private key (that is the point of the format); it is stored as the secret `private_key`.

use std::collections::BTreeMap;

use rightkit_password_vault::ItemKind;
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::assemble::{kind_key, source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::export::{json_exact, ExportItem, ExportReport, NotCarried, PlaintextAck};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::walk::{parse_json, Walk};

const MAX_COLLECTION_DEPTH: usize = 8;

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let json = parse_json(bytes, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("line 1", "the top level is not a JSON object"))?;
    let major = root
        .obj("version")
        .and_then(Walk::new)
        .and_then(|mut v| {
            v.skip(&["minor"]);
            v.scalar("major")
        })
        .ok_or_else(|| Error::format("line 1", "there is no `version` with a `major` number"))?;
    if major != "1" {
        return Err(Error::Unsupported(
            "only FIDO Credential Exchange version 1.x is read",
        ));
    }
    root.skip(&["exporterRpId", "exporterDisplayName", "timestamp"]);
    let accounts = root
        .arr("accounts")
        .ok_or_else(|| Error::format("line 1", "there is no `accounts` list"))?;
    let mut c = Collector::new(SourceFormat::CredentialExchangeJson, *limits);
    for left in root.leftover("top-level key ") {
        c.note(format!("{left} is not read"));
    }
    for (ai, account) in accounts.iter().enumerate() {
        let Some(mut aw) = Walk::new(account) else {
            c.note(format!(
                "account {} is not a JSON object and was not read",
                ai + 1
            ));
            continue;
        };
        aw.skip(&["id", "username", "email", "fullName"]);
        let items = aw.arr("items");
        let collections = aw.arr("collections");
        for left in aw.leftover("account key ") {
            c.note(format!("account {} {left} is not read", ai + 1));
        }
        if let Some(items) = items {
            for (n, item) in items.iter().enumerate() {
                let record = format!("account {} item {}", ai + 1, n + 1);
                item_cxf(&mut c, item, &record, None)?;
            }
        }
        if let Some(collections) = collections {
            collection_cxf(&mut c, collections, &format!("account {}", ai + 1), "", 0)?;
        }
    }
    c.note("CXF account details (name, email) are not stored in any item.");
    Ok(c.finish())
}

fn collection_cxf(
    c: &mut Collector,
    collections: &[Value],
    record: &str,
    parent_path: &str,
    depth: usize,
) -> Result<()> {
    if depth > MAX_COLLECTION_DEPTH {
        c.note("collections nested more than 8 deep were not read.");
        return Ok(());
    }
    for (ci, coll) in collections.iter().enumerate() {
        let Some(mut w) = Walk::new(coll) else {
            c.note(format!(
                "{record} collection {} is not a JSON object and was not read",
                ci + 1
            ));
            continue;
        };
        let title = w.text("title").unwrap_or("").trim().to_string();
        let path = match (parent_path.is_empty(), title.is_empty()) {
            (true, _) => title.clone(),
            (false, true) => parent_path.to_string(),
            (false, false) => format!("{parent_path}/{title}"),
        };
        w.skip(&[
            "id",
            "subtitle",
            "logo",
            "creationAt",
            "modifiedAt",
            "hints",
        ]);
        let items = w.arr("items");
        let subs = w.arr("collections");
        for left in w.leftover("collection key ") {
            c.note(format!("{record} collection {} {left} is not read", ci + 1));
        }
        let mut references = 0usize;
        if let Some(items) = items {
            for (n, item) in items.iter().enumerate() {
                let embedded = Walk::new(item).is_some_and(|i| i.has_data("credentials"));
                if embedded {
                    let rec = format!("{record} collection {} item {}", ci + 1, n + 1);
                    let folder = if path.is_empty() {
                        None
                    } else {
                        Some(path.as_str())
                    };
                    item_cxf(c, item, &rec, folder)?;
                } else {
                    references += 1;
                }
            }
        }
        if references > 0 {
            c.note(format!(
                "{references} collection entries in {record} collection {} are references, not items; their folder membership is not applied.",
                ci + 1
            ));
        }
        if let Some(subs) = subs {
            collection_cxf(
                c,
                subs,
                &format!("{record} collection {}", ci + 1),
                &path,
                depth + 1,
            )?;
        }
    }
    Ok(())
}

/// An editable field: a bare string, or an object `{value, label?, fieldType?, id?}`.
struct Ef {
    value: String,
    label: String,
    secret: bool,
}

fn read_ef(v: &Value, work: &mut Work, prefix: &str) -> Option<Ef> {
    match v {
        Value::String(s) => Some(Ef {
            value: s.clone(),
            label: String::new(),
            secret: false,
        }),
        Value::Object(_) => {
            let mut w = Walk::new(v)?;
            w.skip(&["id"]);
            let value = w.scalar("value");
            let label = w.text("label").unwrap_or("").to_string();
            let field_type = w.text("fieldType").unwrap_or("").to_string();
            for left in w.leftover(&format!("{prefix}.")) {
                work.unmapped(left);
            }
            Some(Ef {
                value: value?,
                label,
                secret: matches!(
                    field_type.as_str(),
                    "concealed-string" | "password" | "secret"
                ),
            })
        }
        Value::Null => None,
        _ => {
            work.unmapped(prefix.to_string());
            None
        }
    }
}

fn item_cxf(c: &mut Collector, item: &Value, record: &str, folder: Option<&str>) -> Result<()> {
    let Some(mut w) = Walk::new(item) else {
        return c.reject(
            "unknown",
            source_ref(record, ""),
            "the item is not a JSON object",
        );
    };
    let title = w.text("title").unwrap_or("").to_string();
    let id = w.text("id").map(str::to_string);
    let subtitle = w.text("subtitle").map(str::to_string);
    let favorite = w.scalar("favorite");
    let created = w.scalar("creationAt");
    let modified = w.scalar("modifiedAt");

    let mut common_unmapped: Vec<String> = Vec::new();
    let mut scope_urls: Vec<String> = Vec::new();
    if let Some(mut scope) = w.obj("scope").and_then(Walk::new) {
        if let Some(urls) = scope.arr("urls") {
            for u in urls {
                match u.as_str() {
                    Some(text) => scope_urls.push(text.to_string()),
                    None => common_unmapped.push("scope.urls (non-text entry)".to_string()),
                }
            }
        }
        if scope.has_data("androidApps") {
            common_unmapped.push("scope.androidApps".to_string());
        }
        scope.skip(&["androidApps"]);
        common_unmapped.extend(scope.leftover("scope."));
    }
    let mut tags: Vec<String> = Vec::new();
    if let Some(list) = w.arr("tags") {
        for t in list {
            match t.as_str() {
                Some(text) => tags.push(text.to_string()),
                None => common_unmapped.push("tags (non-text entry)".to_string()),
            }
        }
    }
    if w.has_data("extensions") {
        common_unmapped.push("extensions".to_string());
    }
    w.skip(&["extensions"]);
    let credentials = w.arr("credentials");
    common_unmapped.extend(w.leftover(""));

    let dress = |work: &mut Work| {
        work.folder = folder.map(str::to_string);
        if let Some(i) = &id {
            work.field("source_id", i);
        }
        if let Some(s) = &subtitle {
            work.field("subtitle", s);
        }
        if favorite.as_deref() == Some("true") {
            work.field("favorite", "true");
        }
        if let Some(t) = &created {
            work.field("source_created", t);
        }
        if let Some(t) = &modified {
            work.field("source_updated", t);
        }
        if !tags.is_empty() {
            work.field("tags", &tags.join(", "));
        }
    };

    let mut main: Option<Work> = None;
    let mut others: Vec<Work> = Vec::new();
    let mut unknown_types: Vec<String> = Vec::new();
    let credentials: &[Value] = credentials.map(Vec::as_slice).unwrap_or(&[]);
    for (n, cred) in credentials.iter().enumerate() {
        let prefix = format!("credentials[{}]", n + 1);
        let Some(mut cw) = Walk::new(cred) else {
            unknown_types.push(prefix);
            continue;
        };
        let ty = cw.text("type").unwrap_or("").to_string();
        match ty.as_str() {
            "basic-auth" | "totp" | "note" | "custom-fields" => {
                let work = main.get_or_insert_with(|| {
                    let mut m = Work::new(record, &title, ItemKind::Login);
                    dress(&mut m);
                    m
                });
                match ty.as_str() {
                    "basic-auth" => {
                        if let Some(v) = cw.raw("username") {
                            if let Some(ef) = read_ef(v, work, &format!("{prefix}.username")) {
                                work.username = Some(ef.value);
                            }
                        }
                        if let Some(v) = cw.raw("password") {
                            if let Some(ef) = read_ef(v, work, &format!("{prefix}.password")) {
                                work.secret("password", &ef.value);
                            }
                        }
                    }
                    "totp" => {
                        if let Some(v) = cw.raw("secret") {
                            if let Some(ef) = read_ef(v, work, &format!("{prefix}.secret")) {
                                work.secret("totp_seed", &ef.value);
                            }
                        }
                        for (key, name) in [
                            ("period", "totp_period"),
                            ("digits", "totp_digits"),
                            ("algorithm", "totp_algorithm"),
                            ("issuer", "totp_issuer"),
                            ("username", "totp_username"),
                        ] {
                            if let Some(text) = cw.scalar(key) {
                                work.field(name, &text);
                            }
                        }
                    }
                    "note" => {
                        if let Some(v) = cw.raw("content") {
                            if let Some(ef) = read_ef(v, work, &format!("{prefix}.content")) {
                                work.secret("note", &ef.value);
                            }
                        }
                    }
                    _ => {
                        if let Some(list) = cw.arr("fields") {
                            for (fi, fv) in list.iter().enumerate() {
                                if let Some(ef) =
                                    read_ef(fv, work, &format!("{prefix}.fields[{}]", fi + 1))
                                {
                                    let label = if ef.label.is_empty() {
                                        "field"
                                    } else {
                                        ef.label.as_str()
                                    };
                                    if ef.secret {
                                        work.custom_secret(label, &ef.value);
                                    } else {
                                        work.custom_field(label, &ef.value);
                                    }
                                }
                            }
                        }
                    }
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
            }
            "credit-card" => {
                let mut work = Work::new(&format!("{record} card"), &title, ItemKind::Card);
                dress(&mut work);
                let pairs: [(&str, &str, bool); 5] = [
                    ("number", "number", true),
                    ("verificationNumber", "cvc", true),
                    ("pin", "pin", true),
                    ("fullName", "cardholder", false),
                    ("cardType", "card_type", false),
                ];
                for (key, name, secret) in pairs {
                    if let Some(v) = cw.raw(key) {
                        if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.{key}")) {
                            if secret {
                                work.secret(name, &ef.value);
                            } else {
                                work.field(name, &ef.value);
                            }
                        }
                    }
                }
                for (key, name) in [("expiryDate", "expiry"), ("validFrom", "valid_from")] {
                    if let Some(v) = cw.raw(key) {
                        if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.{key}")) {
                            work.field(name, &ef.value);
                        }
                    }
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
                others.push(work);
            }
            "passkey" => {
                let rp_id = cw.text("rpId").unwrap_or("").to_string();
                let ptitle = if !title.is_empty() {
                    title.clone()
                } else {
                    rp_id.clone()
                };
                let mut work = Work::new(&format!("{record} passkey"), &ptitle, ItemKind::Passkey);
                dress(&mut work);
                work.field("rp_id", &rp_id);
                if !rp_id.is_empty() {
                    work.url(&format!("https://{rp_id}"));
                }
                if let Some(v) = cw.text("credentialId") {
                    work.field("credential_id", v);
                }
                if let Some(v) = cw.text("userHandle") {
                    work.field("user_handle", v);
                }
                if let Some(v) = cw.text("userName") {
                    work.field("user_name", v);
                    work.username = Some(v.to_string());
                }
                if let Some(v) = cw.text("userDisplayName") {
                    work.field("user_display_name", v);
                }
                if let Some(v) = cw.text("key") {
                    work.secret("private_key", v);
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
                others.push(work);
            }
            "ssh-key" => {
                let mut work = Work::new(&format!("{record} ssh key"), &title, ItemKind::SshKey);
                dress(&mut work);
                if let Some(v) = cw.raw("privateKey") {
                    if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.privateKey")) {
                        work.secret("private_key", &ef.value);
                    }
                }
                if let Some(v) = cw.text("keyComment") {
                    work.field("comment", v);
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
                others.push(work);
            }
            "api-key" => {
                let mut work = Work::new(
                    &format!("{record} api key"),
                    &title,
                    ItemKind::ApiCredential,
                );
                dress(&mut work);
                if let Some(v) = cw.raw("key") {
                    if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.key")) {
                        work.secret("token", &ef.value);
                    }
                }
                if let Some(v) = cw.text("url") {
                    work.url(v);
                }
                for (key, name) in [
                    ("username", "username"),
                    ("keyType", "key_type"),
                    ("expiryDate", "expiry"),
                    ("validFrom", "valid_from"),
                ] {
                    if let Some(text) = cw.scalar(key) {
                        work.field(name, &text);
                    }
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
                others.push(work);
            }
            other => {
                let shown: String = other
                    .chars()
                    .filter(|ch| ch.is_ascii_graphic())
                    .take(40)
                    .collect();
                unknown_types.push(format!("{prefix} (credential type `{shown}`)"));
            }
        }
    }

    let mut works: Vec<Work> = Vec::new();
    if let Some(m) = main {
        works.push(m);
    }
    works.extend(others);
    if works.is_empty() {
        return c.reject(
            "unknown",
            source_ref(record, &title),
            "the item holds no credential type this importer reads",
        );
    }
    let mut extra = common_unmapped;
    extra.extend(unknown_types);
    if !scope_urls.is_empty() {
        let wants_urls = works.first().is_some_and(|w| w.kind == ItemKind::Login);
        if wants_urls {
            if let Some(first) = works.first_mut() {
                for u in &scope_urls {
                    first.url(u);
                }
            }
        } else {
            extra.push("scope.urls".to_string());
        }
    }
    if let Some(first) = works.first_mut() {
        first.unmapped_all(extra);
    }
    for work in works {
        c.accept(work)?;
    }
    Ok(())
}

// ---- export ----

/// One value: plain text, or a concealed string for a secret. The reader takes `value` and ignores the rest.
#[derive(Serialize)]
struct Field<'a> {
    value: &'a str,
    #[serde(rename = "fieldType")]
    field_type: &'static str,
}

fn field(value: &str, secret: bool) -> Field<'_> {
    Field {
        value,
        field_type: if secret { "concealed-string" } else { "text" },
    }
}

/// A labelled field of a `custom-fields` credential.
#[derive(Serialize)]
struct Custom<'a> {
    label: &'a str,
    value: &'a str,
    #[serde(rename = "fieldType")]
    field_type: &'static str,
}

/// One credential. The type names and keys are the ones the reader above takes.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Cred<'a> {
    BasicAuth {
        #[serde(skip_serializing_if = "Option::is_none")]
        username: Option<Field<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        password: Option<Field<'a>>,
    },
    Totp {
        secret: Field<'a>,
    },
    Note {
        content: Field<'a>,
    },
    CreditCard {
        #[serde(skip_serializing_if = "Option::is_none")]
        number: Option<Field<'a>>,
        #[serde(rename = "verificationNumber", skip_serializing_if = "Option::is_none")]
        verification_number: Option<Field<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pin: Option<Field<'a>>,
        #[serde(rename = "fullName", skip_serializing_if = "Option::is_none")]
        full_name: Option<Field<'a>>,
        #[serde(rename = "cardType", skip_serializing_if = "Option::is_none")]
        card_type: Option<Field<'a>>,
        #[serde(rename = "expiryDate", skip_serializing_if = "Option::is_none")]
        expiry_date: Option<Field<'a>>,
        #[serde(rename = "validFrom", skip_serializing_if = "Option::is_none")]
        valid_from: Option<Field<'a>>,
    },
    Passkey {
        #[serde(rename = "rpId")]
        rp_id: &'a str,
        #[serde(rename = "credentialId", skip_serializing_if = "Option::is_none")]
        credential_id: Option<&'a str>,
        #[serde(rename = "userHandle", skip_serializing_if = "Option::is_none")]
        user_handle: Option<&'a str>,
        #[serde(rename = "userName", skip_serializing_if = "Option::is_none")]
        user_name: Option<&'a str>,
        #[serde(rename = "userDisplayName", skip_serializing_if = "Option::is_none")]
        user_display_name: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<&'a str>,
    },
    SshKey {
        #[serde(rename = "privateKey", skip_serializing_if = "Option::is_none")]
        private_key: Option<Field<'a>>,
        #[serde(rename = "keyComment", skip_serializing_if = "Option::is_none")]
        key_comment: Option<&'a str>,
    },
    ApiKey {
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<Field<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        username: Option<&'a str>,
        #[serde(rename = "keyType", skip_serializing_if = "Option::is_none")]
        key_type: Option<&'a str>,
        #[serde(rename = "expiryDate", skip_serializing_if = "Option::is_none")]
        expiry_date: Option<&'a str>,
        #[serde(rename = "validFrom", skip_serializing_if = "Option::is_none")]
        valid_from: Option<&'a str>,
    },
    CustomFields {
        fields: Vec<Custom<'a>>,
    },
}

#[derive(Serialize)]
struct CxfDoc<'a> {
    version: CxfVersion,
    #[serde(rename = "exporterDisplayName")]
    exporter: &'a str,
    accounts: Vec<CxfAccount<'a>>,
}

#[derive(Serialize)]
struct CxfVersion {
    major: u8,
    minor: u8,
}

#[derive(Serialize)]
struct CxfAccount<'a> {
    items: Vec<CxfItem<'a>>,
    collections: Vec<CxfCollection<'a>>,
}

#[derive(Serialize)]
struct CxfCollection<'a> {
    title: &'a str,
    items: Vec<CxfItem<'a>>,
}

#[derive(Serialize)]
struct CxfItem<'a> {
    id: String,
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    favorite: Option<bool>,
    scope: CxfScope<'a>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<&'a str>,
    credentials: Vec<Cred<'a>>,
}

#[derive(Serialize)]
struct CxfScope<'a> {
    urls: Vec<&'a str>,
}

/// Writes `items` as a FIDO Credential Exchange document (version 1.0) in a buffer of exactly its size. Each credential
/// holds the values of its kind. Other fields are labelled custom fields where the format can attach them; where it
/// cannot, they, the folder and attached files are listed in the report. `exporter` is the app's name, written into the
/// document. The bytes are plaintext: the caller owns where they go.
pub fn to_cxf(
    items: &[ExportItem],
    exporter: &str,
    _acknowledged: PlaintextAck,
) -> Result<(Zeroizing<Vec<u8>>, ExportReport)> {
    let mut report = ExportReport {
        items: items.len(),
        versions_left_out: items.iter().map(|i| i.versions_left_out).sum(),
        not_carried: items.iter().flat_map(ExportItem::lost_files).collect(),
    };
    let mut loose = Vec::new();
    let mut grouped: BTreeMap<&str, Vec<CxfItem<'_>>> = BTreeMap::new();
    for (n, item) in items.iter().enumerate() {
        let written = write_item(item, n, &mut report.not_carried);
        if item.collection.is_empty() {
            loose.push(written);
        } else {
            grouped
                .entry(item.collection.as_str())
                .or_default()
                .push(written);
        }
    }
    let collections = grouped
        .into_iter()
        .map(|(title, members)| CxfCollection {
            title,
            items: members,
        })
        .collect();
    let doc = CxfDoc {
        version: CxfVersion { major: 1, minor: 0 },
        exporter,
        accounts: vec![CxfAccount {
            items: loose,
            collections,
        }],
    };
    let bytes = json_exact(&doc)?;
    Ok((bytes, report))
}

fn not_carried(item: &ExportItem, name: &str) -> NotCarried {
    NotCarried {
        item: item.title.clone(),
        field: name.to_string(),
    }
}

/// Removes and returns a value, so what is left at the end is what no slot took.
fn take<'a>(map: &mut BTreeMap<&'a str, &'a str>, key: &str) -> Option<&'a str> {
    map.remove(key)
}

/// The label a leftover key is written under: the section label of a custom field, else the key without `custom.`.
fn custom_label<'a>(key: &'a str, labels: &BTreeMap<String, &'a str>) -> &'a str {
    if let Some(&label) = labels.get(key) {
        return label;
    }
    match key.strip_prefix("custom.") {
        Some(bare) if !bare.is_empty() => bare,
        _ => key,
    }
}

fn write_item<'a>(item: &'a ExportItem, n: usize, dropped: &mut Vec<NotCarried>) -> CxfItem<'a> {
    let meta = &item.meta;
    let mut fields: BTreeMap<&'a str, &'a str> = item
        .fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut secrets: BTreeMap<&'a str, &'a str> = item
        .secrets
        .iter()
        .map(|(k, v)| (k.as_str(), v.expose()))
        .collect();
    let mut username = item.username.as_deref();
    let mut credentials: Vec<Cred<'a>> = Vec::new();
    // The reader gives these kinds back as themselves; any other kind comes back as a login.
    let kind_kept = match item.kind {
        ItemKind::Login | ItemKind::ApiCredential | ItemKind::SshKey | ItemKind::Card => true,
        ItemKind::Passkey => item.fields.contains_key("rp_id"),
        ItemKind::Password | ItemKind::Note | ItemKind::Identity | ItemKind::Record => false,
    };
    match item.kind {
        ItemKind::Login | ItemKind::Password => {
            let user = username.take();
            let pass = take(&mut secrets, "password");
            if user.is_some() || pass.is_some() {
                credentials.push(Cred::BasicAuth {
                    username: user.map(|u| field(u, false)),
                    password: pass.map(|p| field(p, true)),
                });
            }
            if let Some(seed) = take(&mut secrets, "totp_seed") {
                credentials.push(Cred::Totp {
                    secret: field(seed, true),
                });
            }
            if let Some(text) = take(&mut secrets, "note") {
                credentials.push(Cred::Note {
                    content: field(text, true),
                });
            }
        }
        ItemKind::Note => {
            if let Some(text) = take(&mut secrets, "note") {
                credentials.push(Cred::Note {
                    content: field(text, true),
                });
            }
        }
        ItemKind::Card => credentials.push(Cred::CreditCard {
            number: take(&mut secrets, "number").map(|v| field(v, true)),
            verification_number: take(&mut secrets, "cvc").map(|v| field(v, true)),
            pin: take(&mut secrets, "pin").map(|v| field(v, true)),
            full_name: take(&mut fields, "cardholder").map(|v| field(v, false)),
            card_type: take(&mut fields, "card_type").map(|v| field(v, false)),
            expiry_date: take(&mut fields, "expiry").map(|v| field(v, false)),
            valid_from: take(&mut fields, "valid_from").map(|v| field(v, false)),
        }),
        ItemKind::Passkey if fields.contains_key("rp_id") => credentials.push(Cred::Passkey {
            rp_id: take(&mut fields, "rp_id").unwrap_or_default(),
            credential_id: take(&mut fields, "credential_id"),
            user_handle: take(&mut fields, "user_handle"),
            user_name: take(&mut fields, "user_name"),
            user_display_name: take(&mut fields, "user_display_name"),
            key: take(&mut secrets, "private_key"),
        }),
        ItemKind::SshKey => credentials.push(Cred::SshKey {
            private_key: take(&mut secrets, "private_key").map(|v| field(v, true)),
            key_comment: take(&mut fields, "comment"),
        }),
        ItemKind::ApiCredential => credentials.push(Cred::ApiKey {
            key: take(&mut secrets, "token").map(|v| field(v, true)),
            username: username.take(),
            key_type: take(&mut fields, "key_type"),
            expiry_date: take(&mut fields, "expiry"),
            valid_from: take(&mut fields, "valid_from"),
        }),
        ItemKind::Identity | ItemKind::Record | ItemKind::Passkey => {}
    }
    if !kind_kept {
        dropped.push(not_carried(item, &format!("kind {}", kind_key(item.kind))));
    }

    let labels: BTreeMap<String, &'a str> = meta
        .sections
        .iter()
        .flat_map(|s| s.fields.iter())
        .map(|f| (f.value_key(), f.label.as_str()))
        .collect();
    let mut custom: Vec<Custom<'a>> = Vec::new();
    if let Some(user) = username {
        custom.push(Custom {
            label: "username",
            value: user,
            field_type: "text",
        });
    }
    for (key, value) in fields {
        custom.push(Custom {
            label: custom_label(key, &labels),
            value,
            field_type: "text",
        });
    }
    for (key, value) in secrets {
        custom.push(Custom {
            label: custom_label(key, &labels),
            value,
            field_type: "concealed-string",
        });
    }
    // The reader attaches custom fields only to the login-type work of an item. Next to a typed credential they
    // would become a second item, so they are listed in the report instead.
    let typed = credentials.iter().any(|c| {
        matches!(
            c,
            Cred::CreditCard { .. }
                | Cred::Passkey { .. }
                | Cred::SshKey { .. }
                | Cred::ApiKey { .. }
        )
    });
    if typed {
        dropped.extend(custom.iter().map(|c| not_carried(item, c.label)));
    } else if !custom.is_empty() || credentials.is_empty() {
        credentials.push(Cred::CustomFields { fields: custom });
    }

    if meta.folder.is_some() {
        dropped.push(not_carried(item, "folder"));
    }
    if meta.template.is_some() {
        dropped.push(not_carried(item, "template"));
    }
    for section in meta.sections.iter().filter(|s| !s.title.trim().is_empty()) {
        dropped.push(not_carried(
            item,
            &format!("section `{}`", section.title.trim()),
        ));
    }
    for key in meta.other.keys() {
        dropped.push(not_carried(item, &format!("meta.{key}")));
    }

    CxfItem {
        id: format!("item-{}", n + 1),
        title: item.title.as_str(),
        favorite: meta.favorite.then_some(true),
        scope: CxfScope {
            urls: item.origins.iter().map(String::as_str).collect(),
        },
        tags: meta.tags.iter().map(String::as_str).collect(),
        credentials,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::{ItemMeta, SecretString};

    fn item(kind: ItemKind, title: &str) -> ExportItem {
        ExportItem {
            collection: String::new(),
            kind,
            title: title.to_string(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::new(),
            meta: ItemMeta::default(),
            versions_left_out: 0,
            attachments_left_out: Vec::new(),
        }
    }

    fn write(items: &[ExportItem]) -> Result<(Zeroizing<Vec<u8>>, ExportReport)> {
        to_cxf(
            items,
            "Test exporter",
            PlaintextAck::i_understand_this_writes_every_secret_unencrypted(),
        )
    }

    #[test]
    fn a_login_comes_back_through_the_reader() -> Result<()> {
        let mut login = item(ItemKind::Login, "Example");
        login.username = Some("ada".to_string());
        login.origins = vec!["https://example.com".to_string()];
        login.secrets.insert(
            "password".to_string(),
            SecretString::new("pw-one-7".to_string()),
        );
        login
            .secrets
            .insert("note".to_string(), SecretString::new("a note".to_string()));
        login
            .fields
            .insert("custom.pin_hint".to_string(), "first pet".to_string());
        login.meta.tags = vec!["work".to_string()];
        login.versions_left_out = 2;
        let (bytes, report) = write(&[login])?;
        assert_eq!(report.items, 1);
        assert_eq!(report.versions_left_out, 2);
        assert!(report.not_carried.is_empty());

        let batch = crate::import(
            SourceFormat::CredentialExchangeJson,
            &bytes,
            &Limits::default(),
        )?;
        assert_eq!(batch.items.len(), 1);
        let back = &batch.items[0];
        assert_eq!(back.title, "Example");
        assert_eq!(back.username.as_deref(), Some("ada"));
        assert_eq!(back.origins, vec!["https://example.com".to_string()]);
        assert_eq!(
            back.secrets.get("password").map(|s| s.expose()),
            Some("pw-one-7")
        );
        assert_eq!(back.secrets.get("note").map(|s| s.expose()), Some("a note"));
        assert_eq!(
            back.fields.get("custom.pin_hint").map(String::as_str),
            Some("first pet")
        );
        assert_eq!(back.fields.get("tags").map(String::as_str), Some("work"));
        Ok(())
    }

    #[test]
    fn a_card_keeps_its_number_and_names_what_it_cannot_carry() -> Result<()> {
        let mut card = item(ItemKind::Card, "Visa");
        card.secrets.insert(
            "number".to_string(),
            SecretString::new("4111 1111 1111 1111".to_string()),
        );
        card.secrets.insert(
            "note".to_string(),
            SecretString::new("kept at home".to_string()),
        );
        card.fields
            .insert("cardholder".to_string(), "ADA".to_string());
        card.meta.folder = Some("Travel".to_string());
        let (bytes, report) = write(&[card])?;
        assert!(report.not_carried.contains(&NotCarried {
            item: "Visa".to_string(),
            field: "note".to_string(),
        }));
        assert!(report.not_carried.contains(&NotCarried {
            item: "Visa".to_string(),
            field: "folder".to_string(),
        }));

        let batch = crate::import(
            SourceFormat::CredentialExchangeJson,
            &bytes,
            &Limits::default(),
        )?;
        let back = batch.items.iter().find(|i| i.kind == ItemKind::Card);
        assert_eq!(
            back.and_then(|c| c.secrets.get("number"))
                .map(|s| s.expose()),
            Some("4111 1111 1111 1111")
        );
        assert_eq!(
            back.and_then(|c| c.fields.get("cardholder"))
                .map(String::as_str),
            Some("ADA")
        );
        Ok(())
    }

    #[test]
    fn an_identity_with_only_custom_fields_is_written_as_a_readable_item() -> Result<()> {
        let mut identity = item(ItemKind::Identity, "Passport");
        identity
            .fields
            .insert("custom.number_hint".to_string(), "blue cover".to_string());
        let (bytes, report) = write(&[identity])?;
        assert_eq!(
            report.not_carried,
            vec![NotCarried {
                item: "Passport".to_string(),
                field: "kind identity".to_string(),
            }]
        );
        let batch = crate::import(
            SourceFormat::CredentialExchangeJson,
            &bytes,
            &Limits::default(),
        )?;
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].title, "Passport");
        Ok(())
    }
}
