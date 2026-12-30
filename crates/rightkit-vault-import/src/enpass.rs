//! Enpass JSON export: `{ "folders": [{ "uuid", "title", ... }], "items": [{ "title", "category", "note",
//! "subtitle", "favorite", "archived", "trashed", "folders": [uuid], "fields": [{ "label", "type", "value",
//! "sensitive" }] }] }`.

use std::collections::HashMap;

use rightkit_password_vault::ItemKind;
use serde_json::Value;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::walk::{is_empty_value, parse_json, Walk};

fn category_kind(category: &str) -> ItemKind {
    match category.trim().to_ascii_lowercase().as_str() {
        "login" | "computer" | "password" => ItemKind::Login,
        "creditcard" | "finance" => ItemKind::Card,
        "note" => ItemKind::Note,
        "identity" | "license" | "travel" => ItemKind::Identity,
        _ => ItemKind::Login,
    }
}

fn is_true(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|x| x != 0),
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
        _ => false,
    }
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let json = parse_json(bytes, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("enpass", "the top level is not a JSON object"))?;
    let mut folder_names: HashMap<String, String> = HashMap::new();
    if let Some(folders) = root.arr("folders") {
        for folder in folders {
            if let Some(mut fw) = Walk::new(folder) {
                if let (Some(uuid), Some(title)) = (fw.scalar("uuid"), fw.text("title")) {
                    let title = title.trim();
                    if !uuid.is_empty() && !title.is_empty() {
                        folder_names.insert(uuid, title.to_string());
                    }
                }
            }
        }
    }
    let items = root
        .arr("items")
        .ok_or_else(|| Error::format("enpass", "there is no `items` list"))?;
    let mut c = Collector::new(SourceFormat::EnpassJson, *limits);
    for key in root.leftover("enpass.") {
        c.note(format!("top-level key `{key}` is not read"));
    }
    for (idx, item) in items.iter().enumerate() {
        let record = format!("item {}", idx + 1);
        let Some(mut iw) = Walk::new(item) else {
            c.reject(
                "unknown",
                source_ref(&record, ""),
                "the item is not a JSON object",
            )?;
            continue;
        };
        let title = iw.text("title").unwrap_or("").to_string();
        let category = iw.text("category").unwrap_or("login").to_string();
        let kind = category_kind(&category);
        let mut work = Work::new(&record, &title, kind);
        if let Some(uuid) = iw.scalar("uuid") {
            work.field("source_id", &uuid);
        }
        if let Some(note) = iw.text("note") {
            work.secret("note", note);
        }
        if is_true(iw.raw("favorite")) {
            work.field("favorite", "true");
            work.meta.favorite = true;
        }
        if is_true(iw.raw("archived")) {
            work.field("archived", "true");
            work.meta.tags.push("archived".to_string());
            work.flag("archived_in_source");
        }
        if is_true(iw.raw("trashed")) {
            work.field("deleted_in_source", "true");
            work.flag("deleted_in_source");
        }
        if let Some(folders) = iw.arr("folders") {
            for f in folders {
                if let Some(uuid) = f.as_str() {
                    if let Some(name) = folder_names.get(uuid) {
                        if work.folder.is_none() {
                            work.folder = Some(name.clone());
                        } else if !work.meta.tags.contains(name) {
                            work.meta.tags.push(name.clone());
                        }
                    }
                }
            }
        }
        if let Some(fields) = iw.arr("fields") {
            for (fi, entry) in fields.iter().enumerate() {
                let Some(mut fw) = Walk::new(entry) else {
                    work.unmapped(format!("fields[{}]", fi + 1));
                    continue;
                };
                if is_true(fw.raw("deleted")) {
                    continue;
                }
                let ftype = fw.text("type").unwrap_or("").to_ascii_lowercase();
                let label = fw.text("label").unwrap_or("").trim().to_string();
                let sensitive = is_true(fw.raw("sensitive"));
                let value = fw.scalar("value").unwrap_or_default();
                if value.is_empty() {
                    continue;
                }
                match (kind, ftype.as_str()) {
                    (_, "username") => {
                        if work.username.is_none() {
                            work.username = Some(value);
                        } else {
                            work.custom_field(
                                if label.is_empty() { "username" } else { &label },
                                &value,
                            );
                        }
                    }
                    (_, "email") if kind == ItemKind::Login && work.username.is_none() => {
                        work.username = Some(value);
                    }
                    (_, "password") => {
                        if !work.secrets.contains_key("password") {
                            work.secret("password", &value);
                        } else {
                            work.custom_secret(
                                if label.is_empty() { "password" } else { &label },
                                &value,
                            );
                        }
                    }
                    (_, "totp") => {
                        if !work.secrets.contains_key("totp_seed") {
                            work.secret("totp_seed", &value);
                        } else {
                            work.custom_secret(
                                if label.is_empty() { "totp" } else { &label },
                                &value,
                            );
                        }
                    }
                    (_, "url") => work.url(&value),
                    (ItemKind::Card, "ccnumber") => work.secret("number", &value),
                    (ItemKind::Card, "cccvc") => work.secret("cvc", &value),
                    (ItemKind::Card, "ccpin") | (_, "pin") => work.secret("pin", &value),
                    (ItemKind::Card, "ccname") => work.field("cardholder", &value),
                    (ItemKind::Card, "ccexpiry") => work.field("expiry", &value),
                    _ => {
                        let key = if !label.is_empty() {
                            label
                        } else if !ftype.is_empty() {
                            ftype
                        } else {
                            format!("field_{}", fi + 1)
                        };
                        if sensitive {
                            work.custom_secret(&key, &value);
                        } else {
                            work.custom_field(&key, &value);
                        }
                    }
                }
                fw.skip(&[
                    "uid",
                    "order",
                    "updated_at",
                    "history",
                    "deleted",
                    "sensitive",
                    "type",
                    "label",
                    "value",
                ]);
                for left in fw.leftover(&format!("fields[{}].", fi + 1)) {
                    work.unmapped(left);
                }
            }
        }
        iw.skip(&[
            "subtitle",
            "template_type",
            "icon",
            "createdAt",
            "updated_at",
            "auto_submit",
            "favorite",
            "archived",
            "trashed",
        ]);
        for left in iw.leftover("") {
            if !is_empty_value(&item[&left]) {
                work.unmapped(left);
            }
        }
        c.accept(work)?;
    }
    Ok(c.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enpass_json_imports_logins_cards_notes_and_folders() -> Result<()> {
        let doc = json!({
            "folders": [{ "uuid": "f1", "title": "Work" }],
            "items": [
                {
                    "uuid": "i1",
                    "title": "Example Mail",
                    "category": "login",
                    "favorite": 1,
                    "folders": ["f1"],
                    "note": "recovery hint",
                    "fields": [
                        { "label": "Username", "type": "username", "value": "ada@example.com", "sensitive": 0 },
                        { "label": "Password", "type": "password", "value": "correct horse battery staple", "sensitive": 1 },
                        { "label": "Website", "type": "url", "value": "https://mail.example.com/login", "sensitive": 0 },
                        { "label": "One-time code", "type": "totp", "value": "JBSWY3DPEHPK3PXP", "sensitive": 1 },
                        { "label": "Secret PIN", "type": "pin", "value": "7305", "sensitive": 1 }
                    ]
                },
                {
                    "uuid": "i2",
                    "title": "Corporate Card",
                    "category": "creditcard",
                    "fields": [
                        { "label": "Cardholder", "type": "ccname", "value": "Ada", "sensitive": 0 },
                        { "label": "Number", "type": "ccnumber", "value": "4111111111111111", "sensitive": 1 },
                        { "label": "CVC", "type": "cccvc", "value": "123", "sensitive": 1 },
                        { "label": "Expiry", "type": "ccexpiry", "value": "12/29", "sensitive": 0 }
                    ]
                },
                {
                    "uuid": "i3",
                    "title": "Safe Note",
                    "category": "note",
                    "note": "private note body",
                    "fields": []
                }
            ]
        });
        let batch = crate::import(
            SourceFormat::EnpassJson,
            doc.to_string().as_bytes(),
            &Limits::default(),
        )?;
        assert!(batch.report.totals_reconcile);
        assert_eq!(batch.items.len(), 3);
        let login = batch.items.first().ok_or(Error::Crypto("missing"))?;
        assert_eq!(login.kind, ItemKind::Login);
        assert_eq!(login.username.as_deref(), Some("ada@example.com"));
        assert_eq!(login.origins, vec!["https://mail.example.com"]);
        assert_eq!(login.folder.as_deref(), Some("Work"));
        assert!(login.meta.favorite);
        assert_eq!(
            login.secrets.get("password").map(|s| s.expose()),
            Some("correct horse battery staple")
        );
        assert_eq!(
            login.secrets.get("totp_seed").map(|s| s.expose()),
            Some("JBSWY3DPEHPK3PXP")
        );
        assert_eq!(login.secrets.get("pin").map(|s| s.expose()), Some("7305"));
        let card = batch.items.get(1).ok_or(Error::Crypto("missing"))?;
        assert_eq!(card.kind, ItemKind::Card);
        assert_eq!(
            card.secrets.get("number").map(|s| s.expose()),
            Some("4111111111111111")
        );
        assert_eq!(card.secrets.get("cvc").map(|s| s.expose()), Some("123"));
        let note = batch.items.get(2).ok_or(Error::Crypto("missing"))?;
        assert_eq!(note.kind, ItemKind::Note);
        assert_eq!(
            note.secrets.get("note").map(|s| s.expose()),
            Some("private note body")
        );
        Ok(())
    }
}
