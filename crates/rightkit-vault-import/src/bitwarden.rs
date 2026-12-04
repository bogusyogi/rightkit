//! Bitwarden: the unencrypted JSON export (logins, notes, cards, identities, SSH keys, custom fields, FIDO2
//! credentials) and the CSV export (logins and notes). An encrypted or password-protected JSON export is refused
//! by name rather than guessed at.
//!
//! Bitwarden URI match rules (host, starts-with, regex, never) would loosen the vault's exact-origin rule, so they are
//! not carried over: the item is flagged `match_rule_dropped` and the rule is listed as unmapped.

use std::collections::HashMap;

use rightkit_password_vault::ItemKind;
use serde_json::Value;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::table::{cell, parse, Header};
use crate::walk::{is_empty_value, parse_json, Walk};

fn truthy(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "true" | "1" | "yes" | "y"
    )
}

// ---------------------------------------------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------------------------------------------

pub(crate) fn import_csv(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let rows = parse(bytes, limits)?;
    let mut rows = rows.iter();
    let head = rows
        .next()
        .ok_or_else(|| Error::format("line 1", "the file is empty"))?;
    let mut h = Header::new(head);
    let name_col = h
        .find(&["name"])
        .ok_or_else(|| Error::format("line 1", "the header has no `name` column"))?;
    let folder = h.find(&["folder"]);
    let favorite = h.find(&["favorite"]);
    let kind_col = h.find(&["type"]);
    let notes = h.find(&["notes"]);
    let fields = h.find(&["fields"]);
    let reprompt = h.find(&["reprompt"]);
    let uri = h.find(&["login_uri"]);
    let user = h.find(&["login_username"]);
    let pass = h.find(&["login_password"]);
    let totp = h.find(&["login_totp"]);

    let mut c = Collector::new(SourceFormat::BitwardenCsv, *limits);
    for row in rows {
        let record = row.record();
        let title = cell(row, Some(name_col));
        if row.cells.len() != h.len() {
            c.reject(
                "unknown",
                source_ref(&record, title),
                format!("expected {} columns, found {}", h.len(), row.cells.len()),
            )?;
            continue;
        }
        let g = |idx: Option<usize>| cell(row, idx);
        let kind = match g(kind_col).trim().to_lowercase().as_str() {
            "login" | "" => ItemKind::Login,
            "note" | "securenote" => ItemKind::Note,
            other => {
                let shown: String = other
                    .chars()
                    .filter(|ch| ch.is_ascii_alphanumeric())
                    .take(20)
                    .collect();
                c.reject(
                    "unknown",
                    source_ref(&record, title),
                    format!("type `{shown}` is not in a Bitwarden CSV; export JSON instead"),
                )?;
                continue;
            }
        };
        let mut w = Work::new(&record, title, kind);
        w.username = Some(g(user).to_string());
        for line in g(uri).lines() {
            w.url(line);
        }
        w.secret("password", g(pass));
        w.secret("totp_seed", g(totp));
        w.secret("note", g(notes));
        if truthy(g(favorite)) {
            w.field("favorite", "true");
        }
        if truthy(g(reprompt)) {
            w.field("reprompt", "true");
        }
        w.folder = Some(g(folder).trim().to_string());
        // `name: value` per line. A CSV cannot say which custom fields were hidden, so all are kept as secrets.
        let custom = g(fields);
        if !custom.is_empty() {
            let mut parsed = Vec::new();
            let mut clean = true;
            for line in custom.lines().filter(|l| !l.trim().is_empty()) {
                match line.split_once(": ") {
                    Some((k, v)) if !k.trim().is_empty() => {
                        parsed.push((k.to_string(), v.to_string()))
                    }
                    _ => {
                        clean = false;
                        break;
                    }
                }
            }
            if clean {
                for (k, v) in &parsed {
                    w.custom_secret(k, v);
                }
            } else {
                w.custom_secret("fields_raw", custom);
            }
        }
        w.unmapped_all(h.unmapped_in(row));
        c.accept(w)?;
    }
    c.note("Bitwarden CSV holds logins and notes only; cards, identities and passkeys need the JSON export.");
    Ok(c.finish())
}

// ---------------------------------------------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------------------------------------------

pub(crate) fn import_json(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let json = parse_json(bytes, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("line 1", "the top level is not a JSON object"))?;
    if matches!(root.raw("encrypted"), Some(Value::Bool(true))) {
        return Err(Error::Unsupported(
            "this Bitwarden JSON is encrypted; export it again as unencrypted .json",
        ));
    }
    if root.has_data("encKeyValidation_DO_NOT_EDIT") || root.has_data("passwordProtected") {
        return Err(Error::Unsupported(
            "this Bitwarden JSON is password protected; export it again as unencrypted .json",
        ));
    }
    let mut c = Collector::new(SourceFormat::BitwardenJson, *limits);
    let mut folder_names: HashMap<String, String> = HashMap::new();
    if let Some(folders) = root.arr("folders") {
        for (n, entry) in folders.iter().enumerate() {
            match Walk::new(entry) {
                Some(mut f) => {
                    if let (Some(id), Some(name)) = (f.text("id"), f.text("name")) {
                        folder_names.insert(id.to_string(), name.trim().to_string());
                    }
                    for left in f.leftover("") {
                        c.note(format!("folder {} key `{left}` is not read", n + 1));
                    }
                }
                None => c.note(format!(
                    "folder {} is not a JSON object and was not read",
                    n + 1
                )),
            }
        }
    }
    if root.has_data("collections") {
        c.note("organisation collections are not read; items keep no collection membership.");
    }
    root.skip(&["collections"]);
    let items = root
        .arr("items")
        .ok_or_else(|| Error::format("line 1", "there is no `items` list"))?;
    for left in root.leftover("top-level key ") {
        c.note(format!("{left} is not read"));
    }
    for (n, item) in items.iter().enumerate() {
        let record = format!("item {}", n + 1);
        item_json(&mut c, item, &record, &folder_names)?;
    }
    c.note("Passkeys that Bitwarden exported are imported as passkey items using the 02_Architecture E.1 field names; the passkey store must read them from there.");
    Ok(c.finish())
}

fn item_json(
    c: &mut Collector,
    item: &Value,
    record: &str,
    folder_names: &HashMap<String, String>,
) -> Result<()> {
    let Some(mut w) = Walk::new(item) else {
        return c.reject(
            "unknown",
            source_ref(record, ""),
            "the item is not a JSON object",
        );
    };
    let title = w.text("name").unwrap_or("").to_string();
    let ty = w.scalar("type").unwrap_or_default();
    let kind = match ty.as_str() {
        "1" => ItemKind::Login,
        "2" => ItemKind::Note,
        "3" => ItemKind::Card,
        "4" => ItemKind::Identity,
        "5" => ItemKind::SshKey,
        other => {
            let shown: String = other
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .take(12)
                .collect();
            return c.reject(
                "unknown",
                source_ref(record, &title),
                format!("item type `{shown}` is not supported"),
            );
        }
    };
    let mut work = Work::new(record, &title, kind);
    w.skip(&["object"]);
    if let Some(id) = w.text("id") {
        work.field("source_id", id);
    }
    if let Some(note) = w.text("notes") {
        work.secret("note", note);
    }
    if let Some(f) = w.scalar("favorite") {
        if f == "true" || f == "1" {
            work.field("favorite", "true");
        }
    }
    if let Some(r) = w.scalar("reprompt") {
        if r != "0" && r != "false" {
            work.field("reprompt", "true");
        }
    }
    if let Some(folder_id) = w.text("folderId") {
        match folder_names.get(folder_id) {
            Some(name) => work.folder = Some(name.clone()),
            None => work.unmapped("folderId (no such folder in the export)"),
        }
    }
    if let Some(d) = w.text("creationDate") {
        work.field("source_created", d);
    }
    if let Some(d) = w.text("revisionDate") {
        work.field("source_updated", d);
    }
    if let Some(d) = w.text("deletedDate") {
        work.field("deleted_in_source", d);
        work.flag("deleted_in_source");
    }
    if w.has_data("organizationId") {
        work.unmapped("organizationId");
    }
    if w.has_data("collectionIds") {
        work.unmapped("collectionIds");
    }
    if w.has_data("passwordHistory") {
        work.unmapped("passwordHistory");
    }
    w.skip(&["organizationId", "collectionIds", "passwordHistory"]);

    if let Some(fields) = w.arr("fields") {
        for (n, entry) in fields.iter().enumerate() {
            let prefix = format!("fields[{}].", n + 1);
            let Some(mut f) = Walk::new(entry) else {
                work.unmapped(format!("fields[{}]", n + 1));
                continue;
            };
            let name = f.text("name").unwrap_or("").to_string();
            let value = f.scalar("value").unwrap_or_default();
            let kind_code = f.scalar("type").unwrap_or_else(|| "0".to_string());
            let linked = f.scalar("linkedId");
            for left in f.leftover(&prefix) {
                work.unmapped(left);
            }
            let label = if name.is_empty() {
                "field"
            } else {
                name.as_str()
            };
            match kind_code.as_str() {
                "0" | "2" => work.custom_field(label, &value),
                "1" => work.custom_secret(label, &value),
                "3" => work.unmapped(format!(
                    "fields[{}] (linked field `{}`)",
                    n + 1,
                    linked
                        .unwrap_or_default()
                        .chars()
                        .take(40)
                        .collect::<String>()
                )),
                _ => work.unmapped(format!(
                    "fields[{}] (type {})",
                    n + 1,
                    kind_code.chars().take(8).collect::<String>()
                )),
            }
        }
    }

    let mut passkeys: Vec<Work> = Vec::new();
    if let Some(mut l) = w.obj("login").and_then(Walk::new) {
        if let Some(u) = l.text("username") {
            work.username = Some(u.to_string());
        }
        if let Some(p) = l.text("password") {
            work.secret("password", p);
        }
        if let Some(t) = l.text("totp") {
            work.secret("totp_seed", t);
        }
        if let Some(d) = l.text("passwordRevisionDate") {
            work.field("source_password_changed", d);
        }
        if let Some(uris) = l.arr("uris") {
            for (n, entry) in uris.iter().enumerate() {
                let Some(mut u) = Walk::new(entry) else {
                    work.unmapped(format!("login.uris[{}]", n + 1));
                    continue;
                };
                if let Some(url) = u.text("uri") {
                    work.url(url);
                }
                if let Some(m) = u.raw("match") {
                    if !is_empty_value(m) {
                        work.unmapped(format!("login.uris[{}].match", n + 1));
                        work.flag("match_rule_dropped");
                    }
                }
                for left in u.leftover(&format!("login.uris[{}].", n + 1)) {
                    work.unmapped(left);
                }
            }
        }
        if let Some(creds) = l.arr("fido2Credentials") {
            for (n, entry) in creds.iter().enumerate() {
                let prefix = format!("login.fido2Credentials[{}].", n + 1);
                let Some(mut p) = Walk::new(entry) else {
                    work.unmapped(format!("login.fido2Credentials[{}]", n + 1));
                    continue;
                };
                let rp_id = p.text("rpId").unwrap_or("").to_string();
                let rp_name = p.text("rpName").unwrap_or("").to_string();
                let ptitle = if !rp_name.is_empty() {
                    rp_name.clone()
                } else if !rp_id.is_empty() {
                    rp_id.clone()
                } else {
                    title.clone()
                };
                let mut pw = Work::new(
                    &format!("{record} passkey {}", n + 1),
                    &ptitle,
                    ItemKind::Passkey,
                );
                pw.folder = work.folder.clone();
                pw.field("rp_id", &rp_id);
                pw.field("rp_name", &rp_name);
                if !rp_id.is_empty() {
                    pw.url(&format!("https://{rp_id}"));
                }
                if let Some(v) = p.text("credentialId") {
                    pw.field("credential_id", v);
                }
                if let Some(v) = p.text("userHandle") {
                    pw.field("user_handle", v);
                }
                if let Some(v) = p.text("userName") {
                    pw.field("user_name", v);
                    pw.username = Some(v.to_string());
                }
                if let Some(v) = p.text("userDisplayName") {
                    pw.field("user_display_name", v);
                }
                let alg = p.text("keyAlgorithm").unwrap_or("").to_string();
                let curve = p.text("keyCurve").unwrap_or("").to_string();
                let key_type = p.text("keyType").unwrap_or("").to_string();
                pw.field("key_algorithm", &alg);
                pw.field("key_curve", &curve);
                pw.field("key_type", &key_type);
                if alg.eq_ignore_ascii_case("ECDSA") && curve.eq_ignore_ascii_case("P-256") {
                    pw.field("cose_algorithm", "-7");
                } else {
                    pw.flag("passkey_unrecognised_algorithm");
                }
                if let Some(v) = p.scalar("counter") {
                    pw.field("sign_count", &v);
                }
                if let Some(v) = p.scalar("discoverable") {
                    pw.field("discoverable", &v);
                }
                if let Some(v) = p.text("creationDate") {
                    pw.field("created", v);
                }
                if let Some(v) = p.text("keyValue") {
                    pw.secret("private_key", v);
                }
                for left in p.leftover(&prefix) {
                    pw.unmapped(left);
                }
                passkeys.push(pw);
            }
        }
        for left in l.leftover("login.") {
            work.unmapped(left);
        }
    }

    if let Some(mut card) = w.obj("card").and_then(Walk::new) {
        if let Some(v) = card.text("cardholderName") {
            work.field("cardholder", v);
        }
        if let Some(v) = card.text("brand") {
            work.field("card_type", v);
        }
        if let Some(v) = card.text("number") {
            work.secret("number", v);
        }
        if let Some(v) = card.text("code") {
            work.secret("cvc", v);
        }
        let month = card.scalar("expMonth").unwrap_or_default();
        let year = card.scalar("expYear").unwrap_or_default();
        match (month.is_empty(), year.is_empty()) {
            (false, false) => work.field("expiry", &format!("{month}/{year}")),
            (false, true) => work.field("expiry_month", &month),
            (true, false) => work.field("expiry_year", &year),
            (true, true) => {}
        }
        for left in card.leftover("card.") {
            work.unmapped(left);
        }
    }

    if let Some(mut identity) = w.obj("identity").and_then(Walk::new) {
        for key in identity.keys() {
            if let Some(text) = identity.scalar(&key) {
                match key.as_str() {
                    "ssn" => work.secret("ssn", &text),
                    "passportNumber" => work.secret("passport_number", &text),
                    "licenseNumber" => work.secret("license_number", &text),
                    _ => work.field(&format!("identity.{key}"), &text),
                }
            }
        }
        for left in identity.leftover("identity.") {
            work.unmapped(left);
        }
    }

    if let Some(mut ssh) = w.obj("sshKey").and_then(Walk::new) {
        if let Some(v) = ssh.text("privateKey") {
            work.secret("private_key", v);
        }
        if let Some(v) = ssh.text("publicKey") {
            work.field("public_key", v);
        }
        if let Some(v) = ssh.text("keyFingerprint") {
            work.field("fingerprint", v);
        }
        for left in ssh.leftover("sshKey.") {
            work.unmapped(left);
        }
    }

    if let Some(mut note) = w.obj("secureNote").and_then(Walk::new) {
        note.skip(&["type"]);
        for left in note.leftover("secureNote.") {
            work.unmapped(left);
        }
    }

    for left in w.leftover("") {
        work.unmapped(left);
    }
    c.accept(work)?;
    for pw in passkeys {
        c.accept(pw)?;
    }
    Ok(())
}
