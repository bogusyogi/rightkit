//! FIDO Credential Exchange Format (CXF), JSON form, version 1.x: `{version, accounts: [{items, collections}]}` with
//! credentials of type `basic-auth`, `totp`, `note`, `credit-card`, `passkey`, `ssh-key`, `api-key` and
//! `custom-fields`. Any other credential type, and any key this reader does not know, is listed as unmapped.
//!
//! PARTIAL: the specification is still a working draft and the field names here follow its published JSON examples.
//! A file this reader cannot place fails with a named record or lists the unplaced keys; it never guesses.
//! Passkeys carry their private key (that is the point of the format); it is stored as the secret `private_key`.

use rightkit_password_vault::ItemKind;
use serde_json::Value;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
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
