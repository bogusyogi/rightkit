//! FIDO Credential Exchange Format (CXF), JSON form, version 1.x: `{version, accounts: [{items, collections}]}` with
//! credentials of type `basic-auth`, `totp`, `note`, `credit-card`, `passkey`, `ssh-key`, `api-key` and
//! `custom-fields`. Any other credential type, and any key this reader does not know, is listed as unmapped.
//!
//! The names follow the Proposed Standard of 14 August 2025. A file this reader cannot place fails with a named record
//! or lists the unplaced keys; it never guesses. A passkey carries its private key (that is the point of the format)
//! and becomes a passkey item the vault can sign with; one that cannot is listed to be registered again. An SSH key is
//! written as the standard's unencrypted PKCS#8 and read back into OpenSSH text.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use base64ct::{Base64UrlUnpadded, Encoding};

use rightkit_passkeys::{ExchangedHmac, ExchangedLargeBlob, ExchangedPasskey, PasskeyCredential};
use rightkit_password_vault::revealable::PASSKEY_RECORD_FIELD;
use rightkit_password_vault::ItemKind;
use serde::{Serialize, Serializer};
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
        // Collections name their members by item id, so the folders are known before the items are read.
        let mut folders = BTreeMap::new();
        if let Some(collections) = collections {
            linked_folders(collections, "", 0, &mut folders);
        }
        if let Some(items) = items {
            for (n, item) in items.iter().enumerate() {
                let record = format!("account {} item {}", ai + 1, n + 1);
                let folder = item
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| folders.get(id));
                item_cxf(&mut c, item, &record, folder.map(String::as_str))?;
            }
        }
        if let Some(collections) = collections {
            collection_cxf(&mut c, collections, &format!("account {}", ai + 1), "", 0)?;
        }
    }
    c.note("CXF account details (name, email) are not stored in any item.");
    Ok(c.finish())
}

/// Item id to folder path, from the `{item, account?}` references of each collection.
fn linked_folders(
    collections: &[Value],
    parent_path: &str,
    depth: usize,
    folders: &mut BTreeMap<String, String>,
) {
    if depth > MAX_COLLECTION_DEPTH {
        return;
    }
    for coll in collections {
        let title = coll
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let path = match (parent_path.is_empty(), title.is_empty()) {
            (true, _) => title.to_string(),
            (false, true) => parent_path.to_string(),
            (false, false) => format!("{parent_path}/{title}"),
        };
        if !path.is_empty() {
            for link in coll
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(id) = link.get("item").and_then(Value::as_str) {
                    folders
                        .entry(id.to_string())
                        .or_insert_with(|| path.clone());
                }
            }
        }
        if let Some(subs) = coll.get("subCollections").and_then(Value::as_array) {
            linked_folders(subs, &path, depth + 1, folders);
        }
    }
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
        let subs = w.arr("collections").or_else(|| w.arr("subCollections"));
        w.skip(&["extensions"]);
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
                } else if item.get("item").is_none() {
                    references += 1;
                }
            }
        }
        if references > 0 {
            c.note(format!(
                "{references} collection entries in {record} collection {} are neither items nor references to one.",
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
    let mut refused = 0usize;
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
                        let period = cw.scalar("period").unwrap_or_else(|| "30".to_string());
                        let digits = cw.scalar("digits").unwrap_or_else(|| "6".to_string());
                        let algorithm = cw
                            .scalar("algorithm")
                            .unwrap_or_else(|| "sha1".to_string())
                            .to_ascii_uppercase();
                        if let Some(v) = cw.raw("secret") {
                            if let Some(ef) = read_ef(v, work, &format!("{prefix}.secret")) {
                                if (period.as_str(), digits.as_str(), algorithm.as_str())
                                    == ("30", "6", "SHA1")
                                    || ef.value.contains("://")
                                {
                                    work.secret("totp_seed", &ef.value);
                                } else {
                                    let uri = Zeroizing::new(format!(
                                        "otpauth://totp/imported?secret={}&period={period}&digits={digits}&algorithm={algorithm}",
                                        ef.value
                                    ));
                                    if rightkit_password_vault::totp::parse(&uri).is_ok() {
                                        work.secret("totp_seed", &uri);
                                    } else {
                                        work.secret("totp_seed", &ef.value);
                                        work.unmapped(format!(
                                            "{prefix} (period, digits or algorithm)"
                                        ));
                                    }
                                }
                            }
                        }
                        for (key, name) in
                            [("issuer", "totp_issuer"), ("username", "totp_username")]
                        {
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
                let mut text = |key: &str| cw.text(key).unwrap_or("").to_string();
                let rp_id = text("rpId");
                let legacy_name = text("userName");
                let mut source = ExchangedPasskey {
                    credential_id: text("credentialId"),
                    rp_id: rp_id.clone(),
                    user_handle: text("userHandle"),
                    user_name: text("username"),
                    user_display_name: text("userDisplayName"),
                    key: Zeroizing::new(text("key")),
                    hmac: None,
                    large_blob: None,
                };
                if source.user_name.is_empty() {
                    source.user_name = legacy_name;
                }
                let ptitle = if !title.is_empty() {
                    title.clone()
                } else {
                    rp_id.clone()
                };
                let mut work = Work::new(&format!("{record} passkey"), &ptitle, ItemKind::Passkey);
                dress(&mut work);
                if !rp_id.is_empty() {
                    work.url(&format!("https://{rp_id}"));
                }
                if let Some(mut ext) = cw.obj("fido2Extensions").and_then(Walk::new) {
                    passkey_extensions(&mut ext, &mut source, &mut work, &prefix);
                }
                cw.skip(&["type"]);
                for left in cw.leftover(&format!("{prefix}.")) {
                    work.unmapped(left);
                }
                let created_at = created.as_deref().and_then(|t| t.parse().ok()).unwrap_or(0);
                match crate::passkey::fill(&mut work, &source, created_at) {
                    Ok(()) => others.push(work),
                    Err(reason) => {
                        refused += 1;
                        c.register_again(
                            work.source,
                            (!rp_id.is_empty()).then_some(rp_id),
                            reason,
                        )?;
                    }
                }
            }
            "ssh-key" => {
                let mut work = Work::new(&format!("{record} ssh key"), &title, ItemKind::SshKey);
                dress(&mut work);
                let comment = cw.text("keyComment").unwrap_or("").to_string();
                let key_type = cw.text("keyType").unwrap_or("").to_string();
                if let Some(v) = cw.raw("privateKey") {
                    if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.privateKey")) {
                        ssh_secret(&mut work, &ef.value, &comment, &prefix);
                    }
                }
                work.field("comment", &comment);
                if !work.fields.contains_key("public_key") {
                    work.field("key_type", &key_type);
                }
                for key in ["creationDate", "expiryDate", "keyGenerationSource"] {
                    if let Some(v) = cw.raw(key) {
                        if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.{key}")) {
                            work.custom_field(key, &ef.value);
                        }
                    }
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
                if let Some(v) = cw.raw("url") {
                    if let Some(ef) = read_ef(v, &mut work, &format!("{prefix}.url")) {
                        work.url(&ef.value);
                    }
                }
                for (key, name) in [
                    ("username", "username"),
                    ("keyType", "key_type"),
                    ("expiryDate", "expiry"),
                    ("validFrom", "valid_from"),
                ] {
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
    if works.is_empty() && refused > 0 {
        return Ok(());
    }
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

/// The standard's PKCS#8 becomes the OpenSSH text the vault keeps. Text that is already a PEM or OpenSSH key is kept
/// as it is; anything else is kept and listed, never dropped.
fn ssh_secret(work: &mut Work, value: &str, comment: &str, prefix: &str) {
    if value.trim_start().starts_with("-----BEGIN") {
        work.secret("private_key", value);
        return;
    }
    match crate::ssh::from_exchange(value, comment) {
        Some(stored) => {
            work.secret("private_key", &stored.private_key);
            work.field("public_key", &stored.public_key);
        }
        None => {
            work.secret("private_key", value);
            work.unmapped(format!(
                "{prefix}.privateKey (not a key this vault can use)"
            ));
        }
    }
}

/// `fido2Extensions`: the PRF secrets and the largeBlob are carried; anything else is listed.
fn passkey_extensions(
    ext: &mut Walk<'_>,
    source: &mut ExchangedPasskey,
    work: &mut Work,
    prefix: &str,
) {
    if let Some(mut hmac) = ext.obj("hmacCredentials").and_then(Walk::new) {
        let algorithm = hmac.text("algorithm").unwrap_or("").to_string();
        let with_uv = Zeroizing::new(hmac.text("credWithUV").unwrap_or("").to_string());
        let without_uv = Zeroizing::new(hmac.text("credWithoutUV").unwrap_or("").to_string());
        // The standard says to ignore an algorithm an importer does not know.
        if algorithm.eq_ignore_ascii_case("hmac-sha256") {
            source.hmac = Some(ExchangedHmac {
                with_uv,
                without_uv,
            });
        } else {
            work.unmapped(format!("{prefix}.fido2Extensions.hmacCredentials"));
        }
    }
    if let Some(mut blob) = ext.obj("largeBlob").and_then(Walk::new) {
        let size = blob.scalar("uncompressedSize").and_then(|t| t.parse().ok());
        let data = blob.text("data").map(str::to_string);
        match (size, data) {
            (Some(uncompressed_size), Some(data)) => {
                source.large_blob = Some(ExchangedLargeBlob {
                    uncompressed_size,
                    data,
                });
            }
            _ => work.unmapped(format!("{prefix}.fido2Extensions.largeBlob")),
        }
    }
    for left in ext.leftover(&format!("{prefix}.fido2Extensions.")) {
        work.unmapped(left);
    }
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
        field_type: if secret { "concealed-string" } else { "string" },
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
        /// Base32, without padding.
        secret: Concealed,
        period: u64,
        digits: u32,
        algorithm: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        issuer: Option<String>,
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
    Passkey(Box<PasskeyWire>),
    SshKey {
        #[serde(rename = "keyType")]
        key_type: String,
        #[serde(rename = "privateKey")]
        private_key: Concealed,
        #[serde(rename = "keyComment", skip_serializing_if = "Option::is_none")]
        key_comment: Option<String>,
    },
    ApiKey {
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<Field<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        username: Option<Field<'a>>,
        #[serde(rename = "keyType", skip_serializing_if = "Option::is_none")]
        key_type: Option<Field<'a>>,
        #[serde(rename = "expiryDate", skip_serializing_if = "Option::is_none")]
        expiry_date: Option<Field<'a>>,
        #[serde(rename = "validFrom", skip_serializing_if = "Option::is_none")]
        valid_from: Option<Field<'a>>,
    },
    CustomFields {
        fields: Vec<Custom<'a>>,
    },
}

#[derive(Serialize)]
struct CxfDoc<'a> {
    version: CxfVersion,
    #[serde(rename = "exporterRpId")]
    exporter_rp_id: &'a str,
    #[serde(rename = "exporterDisplayName")]
    exporter: &'a str,
    /// Unix seconds.
    timestamp: u64,
    accounts: Vec<CxfAccount<'a>>,
}

#[derive(Serialize)]
struct CxfVersion {
    major: u8,
    minor: u8,
}

/// The vault is one account. The standard requires the name and address; a vault has neither.
#[derive(Serialize)]
struct CxfAccount<'a> {
    id: String,
    username: &'a str,
    email: &'a str,
    collections: Vec<CxfCollection<'a>>,
    items: Vec<CxfItem<'a>>,
}

#[derive(Serialize)]
struct CxfCollection<'a> {
    id: String,
    title: &'a str,
    items: Vec<CxfLink>,
}

#[derive(Serialize)]
struct CxfLink {
    item: String,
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
    #[serde(rename = "androidApps")]
    android_apps: [(); 0],
}

/// A string that is zeroed when it drops.
struct Concealed(Zeroizing<String>);

impl Serialize for Concealed {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[derive(Serialize)]
struct PasskeyWire {
    #[serde(rename = "credentialId")]
    credential_id: String,
    #[serde(rename = "rpId")]
    rp_id: String,
    username: String,
    #[serde(rename = "userDisplayName")]
    user_display_name: String,
    #[serde(rename = "userHandle")]
    user_handle: String,
    key: Concealed,
    #[serde(rename = "fido2Extensions", skip_serializing_if = "Option::is_none")]
    extensions: Option<ExtensionsWire>,
}

#[derive(Serialize)]
struct ExtensionsWire {
    #[serde(rename = "hmacCredentials", skip_serializing_if = "Option::is_none")]
    hmac: Option<HmacWire>,
    #[serde(rename = "largeBlob", skip_serializing_if = "Option::is_none")]
    large_blob: Option<LargeBlobWire>,
}

#[derive(Serialize)]
struct HmacWire {
    algorithm: &'static str,
    #[serde(rename = "credWithUV")]
    with_uv: Concealed,
    #[serde(rename = "credWithoutUV")]
    without_uv: Concealed,
}

#[derive(Serialize)]
struct LargeBlobWire {
    #[serde(rename = "uncompressedSize")]
    uncompressed_size: u64,
    data: String,
}

impl From<ExchangedPasskey> for PasskeyWire {
    fn from(p: ExchangedPasskey) -> PasskeyWire {
        let extensions = (p.hmac.is_some() || p.large_blob.is_some()).then(|| ExtensionsWire {
            hmac: p.hmac.map(|h| HmacWire {
                algorithm: "hmac-sha256",
                with_uv: Concealed(h.with_uv),
                without_uv: Concealed(h.without_uv),
            }),
            large_blob: p.large_blob.map(|b| LargeBlobWire {
                uncompressed_size: b.uncompressed_size,
                data: b.data,
            }),
        });
        PasskeyWire {
            credential_id: p.credential_id,
            rp_id: p.rp_id,
            username: p.user_name,
            user_display_name: p.user_display_name,
            user_handle: p.user_handle,
            key: Concealed(p.key),
            extensions,
        }
    }
}

/// The passkey in exchange form, from the record the passkey store keeps. `None` for one that must stay: a damaged
/// record, or a device-bound credential.
fn from_record(record: &str) -> Option<PasskeyWire> {
    let credential = PasskeyCredential::from_json_bytes(record.as_bytes()).ok()?;
    Some(credential.to_exchange().ok()?.into())
}

const LOOSE_PASSKEY_FIELDS: [&str; 5] = [
    "rp_id",
    "credential_id",
    "user_handle",
    "user_name",
    "user_display_name",
];

/// As [`from_record`], for a passkey kept as loose fields. `None` unless they make a whole, usable passkey: a file
/// with an empty key or a mis-spelled id would be refused, or worse accepted, by the other side.
fn from_loose(fields: &BTreeMap<&str, &str>, key: &str) -> Option<PasskeyWire> {
    let value = |name: &str| fields.get(name).copied().unwrap_or_default().to_string();
    let id = value("credential_id");
    // A Bitwarden import kept its UUID spelling, which also reads as (wrong) base64url.
    let credential_id = if id.len() == 36 || id.starts_with("b64.") {
        crate::bitwarden::credential_id(&id)?
    } else {
        id
    };
    let source = ExchangedPasskey {
        credential_id,
        rp_id: value("rp_id"),
        user_handle: value("user_handle"),
        user_name: value("user_name"),
        user_display_name: value("user_display_name"),
        key: Zeroizing::new(key.to_string()),
        hmac: None,
        large_blob: None,
    };
    let credential = PasskeyCredential::from_exchange(&source, 0).ok()?;
    Some(credential.to_exchange().ok()?.into())
}

/// The `totp` credential for a stored seed: base32, or an `otpauth://totp/` URI with its parameters. `None` for a
/// value the standard has no place for.
fn totp<'a>(seed: &str) -> Option<Cred<'a>> {
    rightkit_password_vault::totp::parse(seed).ok()?;
    let seed = seed.trim();
    let mut secret = seed;
    let (mut period, mut digits) = (30, 6);
    let mut algorithm = "sha1".to_string();
    let mut issuer = None;
    if let Some((_, query)) = seed.split_once('?') {
        for (name, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
            match name.to_ascii_lowercase().as_str() {
                "secret" => secret = value,
                "period" => period = value.parse().ok()?,
                "digits" => digits = value.parse().ok()?,
                "algorithm" => algorithm = value.to_ascii_lowercase(),
                "issuer" => issuer = Some(value.replace("%20", " ")),
                _ => {}
            }
        }
    }
    let secret = secret
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    Some(Cred::Totp {
        secret: Concealed(Zeroizing::new(secret)),
        period,
        digits,
        algorithm,
        issuer,
    })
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
    let mut all = Vec::with_capacity(items.len());
    let mut grouped: BTreeMap<&str, Vec<CxfLink>> = BTreeMap::new();
    for (n, item) in items.iter().enumerate() {
        let written = write_item(item, n, &mut report.not_carried);
        if !item.collection.is_empty() {
            grouped
                .entry(item.collection.as_str())
                .or_default()
                .push(CxfLink {
                    item: written.id.clone(),
                });
        }
        all.push(written);
    }
    let collections = grouped
        .into_iter()
        .enumerate()
        .map(|(n, (title, members))| CxfCollection {
            id: document_id("collection", n),
            title,
            items: members,
        })
        .collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let doc = CxfDoc {
        version: CxfVersion { major: 1, minor: 0 },
        // No relying party id is passed in; the app's name stands for the exporter.
        exporter_rp_id: exporter,
        exporter,
        timestamp: now,
        accounts: vec![CxfAccount {
            id: document_id("account", 0),
            username: "",
            email: "",
            collections,
            items: all,
        }],
    };
    let bytes = json_exact(&doc)?;
    Ok((bytes, report))
}

/// An id that is unique within one document, in the base64url the standard requires.
fn document_id(kind: &str, n: usize) -> String {
    Base64UrlUnpadded::encode_string(format!("{kind}-{}", n + 1).as_bytes())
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
            if let Some(&seed) = secrets.get("totp_seed") {
                if let Some(credential) = totp(seed) {
                    secrets.remove("totp_seed");
                    credentials.push(credential);
                }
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
        ItemKind::Passkey => {
            if let Some(record) = take(&mut secrets, PASSKEY_RECORD_FIELD) {
                match from_record(record) {
                    Some(passkey) => {
                        // The record holds these two; they are written from it.
                        fields.remove("rp_id");
                        fields.remove("credential_id");
                        username = None;
                        credentials.push(Cred::Passkey(Box::new(passkey)));
                    }
                    None => dropped.push(not_carried(item, "passkey")),
                }
            } else if fields.contains_key("rp_id") {
                // A passkey item imported before records were kept.
                let key = take(&mut secrets, "private_key").unwrap_or_default();
                match from_loose(&fields, key) {
                    Some(passkey) => {
                        for name in LOOSE_PASSKEY_FIELDS {
                            fields.remove(name);
                        }
                        username = None;
                        credentials.push(Cred::Passkey(Box::new(passkey)));
                    }
                    None => dropped.push(not_carried(item, "passkey")),
                }
            }
        }
        ItemKind::SshKey => {
            let exchanged = secrets
                .get("private_key")
                .and_then(|text| crate::ssh::to_exchange(text, secrets.get("password").copied()));
            // A key that cannot be written the standard way stays in the labelled fields, where nothing is lost.
            if let Some(key) = exchanged {
                secrets.remove("private_key");
                // The exchanged key is unprotected, and the public half is derived from it.
                secrets.remove("password");
                fields.remove("public_key");
                fields.remove("key_type");
                let comment = take(&mut fields, "comment")
                    .map(str::to_string)
                    .unwrap_or(key.comment);
                credentials.push(Cred::SshKey {
                    key_type: key.key_type,
                    private_key: Concealed(key.private_key),
                    key_comment: (!comment.is_empty()).then_some(comment),
                });
            }
        }
        ItemKind::ApiCredential => credentials.push(Cred::ApiKey {
            key: take(&mut secrets, "token").map(|v| field(v, true)),
            username: username.take().map(|v| field(v, false)),
            key_type: take(&mut fields, "key_type").map(|v| field(v, false)),
            expiry_date: take(&mut fields, "expiry").map(|v| field(v, false)),
            valid_from: take(&mut fields, "valid_from").map(|v| field(v, false)),
        }),
        ItemKind::Identity | ItemKind::Record => {}
    }
    let unwritten_ssh = item.kind == ItemKind::SshKey
        && !credentials.iter().any(|c| matches!(c, Cred::SshKey { .. }));
    // A passkey that stayed behind comes back as something else.
    if !kind_kept
        || unwritten_ssh
        || dropped
            .iter()
            .any(|d| d.item == item.title && d.field == "passkey")
    {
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
            field_type: "string",
        });
    }
    for (key, value) in fields {
        custom.push(Custom {
            label: custom_label(key, &labels),
            value,
            field_type: "string",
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
            Cred::CreditCard { .. } | Cred::Passkey(_) | Cred::SshKey { .. } | Cred::ApiKey { .. }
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
        id: document_id("item", n),
        title: item.title.as_str(),
        favorite: meta.favorite.then_some(true),
        scope: CxfScope {
            urls: item.origins.iter().map(String::as_str).collect(),
            android_apps: [],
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

    /// PKCS#8 for the P-256 scalar 1: a made-up key, small enough to write out.
    fn made_up_key() -> String {
        let mut der = vec![
            0x30, 0x41, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
            0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x27,
            0x30, 0x25, 0x02, 0x01, 0x01, 0x04, 0x20,
        ];
        der.extend_from_slice(&[0u8; 31]);
        der.push(1);
        Base64UrlUnpadded::encode_string(&der)
    }

    /// A document as another manager writes it: collections name their items by id.
    fn from_elsewhere(credential_id: &str, key: &str) -> Vec<u8> {
        let secret = Base64UrlUnpadded::encode_string(&[5u8; 32]);
        serde_json::json!({
            "version": { "major": 1, "minor": 0 },
            "exporterRpId": "other.example", "exporterDisplayName": "Other", "timestamp": 1,
            "accounts": [{
                "id": "YQ", "username": "", "email": "",
                "collections": [{ "id": "Yw", "title": "Work", "items": [{ "item": "aQ" }] }],
                "items": [{ "id": "aQ", "title": "Example", "credentials": [{
                    "type": "passkey", "credentialId": credential_id, "rpId": "example.com",
                    "username": "ada@example.com", "userDisplayName": "Ada", "userHandle": "AQID",
                    "key": key,
                    "fido2Extensions": { "hmacCredentials": {
                        "algorithm": "hmac-sha256", "credWithUV": secret, "credWithoutUV": secret
                    } }
                }] }]
            }]
        })
        .to_string()
        .into_bytes()
    }

    fn read(bytes: &[u8]) -> Result<ImportBatch> {
        crate::import(
            SourceFormat::CredentialExchangeJson,
            bytes,
            &Limits::default(),
        )
    }

    fn json(bytes: &[u8]) -> Result<Value> {
        serde_json::from_slice(bytes).map_err(|_| Error::format("line 1", "not JSON"))
    }

    #[test]
    fn a_passkey_from_elsewhere_is_saved_once_and_exported_with_its_key() -> Result<()> {
        use rightkit_password_vault::{KdfParams, Vault};

        use crate::commit::{commit, CommitOptions};

        let first = Base64UrlUnpadded::encode_string(&[1u8; 16]);
        let second = Base64UrlUnpadded::encode_string(&[2u8; 16]);
        let batch = read(&from_elsewhere(&first, &made_up_key()))?;
        let passkey = batch.items.first();
        assert_eq!(passkey.and_then(|p| p.folder.as_deref()), Some("Work"));
        assert_eq!(
            passkey.and_then(|p| p.username.as_deref()),
            Some("ada@example.com")
        );
        let record = passkey.and_then(|p| p.secrets.get(PASSKEY_RECORD_FIELD));
        let credential =
            record.and_then(|r| PasskeyCredential::from_json_bytes(r.expose().as_bytes()).ok());
        assert!(credential.is_some_and(|c| c.prf_enabled()));

        let mut vault = Vault::create_in_memory(
            "correct horse battery staple",
            "Personal",
            KdfParams::minimum(),
        )?;
        let options = CommitOptions::default();
        assert_eq!(commit(&mut vault, batch, &options, 1)?.saved, 1);
        let again = read(&from_elsewhere(&first, &made_up_key()))?;
        assert_eq!(commit(&mut vault, again, &options, 2)?.skipped_present, 1);
        // A second passkey for the same site and account is another passkey, not a conflicting copy.
        let other = read(&from_elsewhere(&second, &made_up_key()))?;
        assert_eq!(commit(&mut vault, other, &options, 3)?.saved, 1);

        let items = crate::collect_from_vault(&vault)?;
        let (bytes, report) = write(&items)?;
        assert!(report.not_carried.iter().all(|n| n.field != "passkey"));
        let doc = json(&bytes)?;
        let written = doc.pointer("/accounts/0/items/0/credentials/0");
        let member = |name: &str| {
            written
                .and_then(|w| w.pointer(name))
                .and_then(Value::as_str)
        };
        assert_eq!(member("/type"), Some("passkey"));
        assert_eq!(member("/username"), Some("ada@example.com"));
        assert_eq!(member("/userHandle"), Some("AQID"));
        assert_eq!(
            member("/fido2Extensions/hmacCredentials/algorithm"),
            Some("hmac-sha256")
        );
        let back = read(&bytes)?;
        assert_eq!(back.items.len(), 2);
        assert!(back.report.must_register_again.is_empty());
        Ok(())
    }

    #[test]
    fn a_passkey_of_another_algorithm_is_listed_to_register_again() -> Result<()> {
        let mut ed25519 = vec![
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        ed25519.extend_from_slice(&[9u8; 32]);
        let id = Base64UrlUnpadded::encode_string(&[1u8; 16]);
        let key = Base64UrlUnpadded::encode_string(&ed25519);
        let batch = read(&from_elsewhere(&id, &key))?;
        assert!(batch.items.is_empty());
        assert_eq!(
            batch
                .report
                .must_register_again
                .iter()
                .map(|r| r.rp_id.as_deref())
                .collect::<Vec<_>>(),
            [Some("example.com")]
        );
        Ok(())
    }

    #[test]
    fn a_one_time_code_is_written_as_the_standard_shapes_it() -> Result<()> {
        const URI: &str =
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=60&digits=8&algorithm=SHA256";
        let mut login = item(ItemKind::Login, "Example");
        login
            .secrets
            .insert("totp_seed".to_string(), SecretString::new(URI.to_string()));
        let (bytes, _) = write(&[login])?;
        let doc = json(&bytes)?;
        let written = doc.pointer("/accounts/0/items/0/credentials/0");
        assert_eq!(
            written.and_then(|w| w.get("secret")),
            Some(&Value::from("JBSWY3DPEHPK3PXP"))
        );
        assert_eq!(
            written.and_then(|w| w.get("period")),
            Some(&Value::from(60))
        );
        assert_eq!(written.and_then(|w| w.get("digits")), Some(&Value::from(8)));
        let back = read(&bytes)?;
        let code = |seed: &str| {
            rightkit_password_vault::totp::parse(seed)
                .and_then(|p| rightkit_password_vault::totp::code(&p, 59))
        };
        let seed = back.items.first().and_then(|i| i.secrets.get("totp_seed"));
        assert_eq!(code(seed.map_or("", |s| s.expose()))?, code(URI)?);
        Ok(())
    }

    #[test]
    fn a_padded_credential_id_is_stored_as_the_passkey_store_writes_it() -> Result<()> {
        let bare = Base64UrlUnpadded::encode_string(&[1u8; 16]);
        let batch = read(&from_elsewhere(&format!("{bare}=="), &made_up_key()))?;
        let stored = batch
            .items
            .first()
            .and_then(|i| i.fields.get("credential_id"));
        assert_eq!(stored, Some(&bare));
        Ok(())
    }

    #[test]
    fn a_loose_passkey_is_exported_whole_or_not_at_all() -> Result<()> {
        let loose = |title: &str, key: Option<String>| {
            let mut item = item(ItemKind::Passkey, title);
            for (name, value) in [
                ("rp_id", "example.com"),
                ("credential_id", "00112233-4455-6677-8899-aabbccddeeff"),
                ("user_handle", "AQID"),
            ] {
                item.fields.insert(name.to_string(), value.to_string());
            }
            if let Some(key) = key {
                item.secrets
                    .insert("private_key".to_string(), SecretString::new(key));
            }
            item
        };
        let (bytes, report) =
            write(&[loose("whole", Some(made_up_key())), loose("keyless", None)])?;
        let doc = json(&bytes)?;
        assert_eq!(
            doc.pointer("/accounts/0/items/0/credentials/0/credentialId"),
            Some(&Value::from("ABEiM0RVZneImaq7zN3u_w"))
        );
        assert!(report.not_carried.contains(&NotCarried {
            item: "keyless".to_string(),
            field: "passkey".to_string(),
        }));
        let back = read(&bytes)?;
        assert!(back.report.must_register_again.is_empty());
        Ok(())
    }

    #[test]
    fn a_device_bound_passkey_leaves_no_key_in_the_file() -> Result<()> {
        let key = made_up_key();
        let record = serde_json::json!({
            "v": 1, "credential_id": "AQEBAQEBAQEBAQEBAQEBAQ", "rp_id": "example.com",
            "user_handle": "AQID", "user_name": "ada", "user_display_name": "Ada", "algorithm": -7,
            "private_key": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE", "sign_count": 0,
            "sign_count_policy": "increment", "created_at": 1, "discoverable": true,
            "backup_eligible": false, "backup_state": false
        })
        .to_string();
        let mut bound = item(ItemKind::Passkey, "bound");
        bound
            .fields
            .insert("rp_id".to_string(), "example.com".to_string());
        bound
            .secrets
            .insert(PASSKEY_RECORD_FIELD.to_string(), SecretString::new(record));
        let (bytes, report) = write(&[bound])?;
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("private_key") && !text.contains(&key));
        assert!(!text.contains("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE"));
        assert!(report.not_carried.iter().any(|n| n.field == "passkey"));
        Ok(())
    }

    #[test]
    fn code_settings_the_vault_cannot_read_keep_the_seed_and_are_listed() -> Result<()> {
        let document = serde_json::json!({
            "version": { "major": 1, "minor": 0 },
            "accounts": [{ "items": [{ "title": "Odd", "credentials": [{
                "type": "totp", "secret": "JBSWY3DPEHPK3PXP", "period": 30, "digits": 6,
                "algorithm": "made-up"
            }] }] }]
        });
        let batch = read(document.to_string().as_bytes())?;
        let seed = batch.items.first().and_then(|i| i.secrets.get("totp_seed"));
        assert_eq!(seed.map(|s| s.expose()), Some("JBSWY3DPEHPK3PXP"));
        assert!(batch
            .report
            .unmapped
            .iter()
            .any(|u| u.fields.iter().any(|f| f.contains("algorithm"))));
        Ok(())
    }

    #[test]
    fn an_ssh_key_crosses_as_pkcs8_and_comes_back_the_same_key() -> Result<()> {
        use p256::elliptic_curve::sec1::ToSec1Point as _;
        use ssh_key::private::{EcdsaKeypair, Ed25519Keypair, KeypairData, PrivateKey};

        let p256 = p256::SecretKey::from_slice(&[7u8; 32]).map_err(|_| Error::Crypto("key"))?;
        let made = [
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[3u8; 32])),
            KeypairData::Ecdsa(EcdsaKeypair::NistP256 {
                public: p256.public_key().to_sec1_point(false),
                private: p256.into(),
            }),
        ];
        for data in made {
            let key = PrivateKey::new(data, "made-up").map_err(|_| Error::Crypto("key"))?;
            let text = key
                .to_openssh(ssh_key::LineEnding::LF)
                .map_err(|_| Error::Crypto("key"))?;
            let mut held = item(ItemKind::SshKey, "Server");
            held.secrets.insert(
                "private_key".to_string(),
                SecretString::new(text.to_string()),
            );
            let (bytes, report) = write(&[held])?;
            assert!(report.not_carried.is_empty(), "{:?}", report.not_carried);
            let doc = json(&bytes)?;
            let written = doc.pointer("/accounts/0/items/0/credentials/0");
            let member = |name: &str| written.and_then(|w| w.get(name)).and_then(Value::as_str);
            assert_eq!(member("keyType"), Some(key.algorithm().as_str()));
            let der = member("privateKey")
                .and_then(|v| Base64UrlUnpadded::decode_vec(v).ok())
                .unwrap_or_default();
            assert_eq!(der.first(), Some(&0x30), "a DER sequence");

            let back = read(&bytes)?;
            let stored = back
                .items
                .first()
                .and_then(|i| i.secrets.get("private_key"));
            let again = PrivateKey::from_openssh(stored.map_or("", |s| s.expose()))
                .map_err(|_| Error::Crypto("not OpenSSH"))?;
            assert_eq!(again.public_key().key_data(), key.public_key().key_data());
        }
        Ok(())
    }

    #[test]
    fn an_ssh_key_that_cannot_be_converted_is_kept_and_reported() -> Result<()> {
        let mut held = item(ItemKind::SshKey, "Server");
        held.secrets.insert(
            "private_key".to_string(),
            SecretString::new("not a key".to_string()),
        );
        let (bytes, report) = write(&[held])?;
        assert!(report.not_carried.iter().any(|n| n.field == "kind ssh_key"));
        assert!(String::from_utf8_lossy(&bytes).contains("not a key"));
        Ok(())
    }
}
