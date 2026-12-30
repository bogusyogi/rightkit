//! 1Password 1PUX: a zip archive whose `export.data` is JSON (accounts, vaults, items, sections, fields) plus
//! optional `files/` attachments. Attached files referenced by `documentAttributes` or section `file` fields are
//! read within the archive byte cap and carried on the item for sealed storage; unreferenced archive entries are
//! noted. Every key an item holds is either mapped here or named in the item's `unmapped` list.

use std::io::{Cursor, Read};

use rightkit_password_vault::attachment::MAX_ATTACHMENT_BYTES;
use rightkit_password_vault::ItemKind;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, ImportedAttachment, Limits, SourceFormat};
use crate::walk::{is_empty_value, parse_json, refuse_same_names, scalar_text, Walk};

/// Display hints on a field: how 1Password draws it, not data.
const FIELD_PRESENTATION: [&str; 6] = [
    "guarded",
    "multiline",
    "dontGenerate",
    "inputTraits",
    "placeholder",
    "clipboardFilter",
];
/// Metadata 1Password derives from the item (display subtitle, strength, icons). Not stored; named once in a note.
const DERIVED: [&str; 5] = ["ainfo", "pbi", "pgrp", "ps", "icons"];
/// The flag and field that mark a login that came without a password.
const PASSWORD_MARK: &str = "password_not_found";
/// Kept on such an item. The published format (<https://support.1password.com/1pux-format/>) puts a password in
/// `details.loginFields` or a section field; `details.password` is read too, though the page does not name it.
const PASSWORD_NOT_FOUND: &str = "No password was found for this item in the 1PUX export. If 1Password shows one, copy it before deleting the item there.";

type ZipBuf<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;
type OpenedArchive<'a> = (ZipBuf<'a>, Zeroizing<Vec<u8>>);

struct ArchiveCtx<'a, 'b> {
    archive: &'b mut ZipBuf<'a>,
    limits: &'b Limits,
}

fn open_archive<'a>(bytes: &'a [u8], limits: &Limits) -> Result<OpenedArchive<'a>> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| Error::format("archive", "not a readable zip file"))?;
    refuse_same_names(&archive)?;
    if archive.len() > limits.max_archive_entries {
        return Err(Error::TooManyItems {
            limit: limits.max_archive_entries,
            at: "archive entries".to_string(),
        });
    }
    let data = {
        let file = archive
            .by_name("export.data")
            .map_err(|_| Error::format("archive", "the archive has no export.data entry"))?;
        let declared = usize::try_from(file.size()).unwrap_or(usize::MAX);
        if declared > limits.max_bytes {
            return Err(Error::TooLarge {
                limit: limits.max_bytes,
            });
        }
        let mut buf = Zeroizing::new(Vec::<u8>::with_capacity(declared));
        let cap = limits.max_bytes as u64 + 1;
        file.take(cap)
            .read_to_end(&mut buf)
            .map_err(|_| Error::format("archive", "export.data could not be inflated"))?;
        if buf.len() > limits.max_bytes {
            return Err(Error::TooLarge {
                limit: limits.max_bytes,
            });
        }
        buf
    };
    Ok((archive, data))
}

fn clean_attachment_name(raw: &str) -> Option<String> {
    let base = raw.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." || base.len() > 200 {
        return None;
    }
    if base
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    {
        return None;
    }
    Some(base.to_string())
}

fn read_attachment_from_archive(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    value: &Value,
    limits: &Limits,
) -> Option<ImportedAttachment> {
    let obj = value.as_object()?;
    let doc_id = obj
        .get("documentId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let raw_name = obj
        .get("fileName")
        .or_else(|| obj.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let name = clean_attachment_name(raw_name)?;
    let exact = (!doc_id.is_empty()).then(|| format!("files/{doc_id}__{name}"));
    let prefix = (!doc_id.is_empty()).then(|| format!("files/{doc_id}"));
    let mut matched_index = None;
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let Ok(entry_name) = entry.name() else {
            continue;
        };
        let entry_name = entry_name.as_ref();
        if exact.as_deref() == Some(entry_name)
            || prefix
                .as_deref()
                .is_some_and(|p| entry_name == p || entry_name.starts_with(&format!("{p}__")))
        {
            matched_index = Some(i);
            break;
        }
    }
    let idx = matched_index?;
    let entry = archive.by_index(idx).ok()?;
    let max = (limits.max_bytes as u64).min(MAX_ATTACHMENT_BYTES);
    if entry.size() > max {
        return None;
    }
    let mut buf = Zeroizing::new(Vec::new());
    entry.take(max + 1).read_to_end(&mut buf).ok()?;
    if (buf.len() as u64) > max {
        return None;
    }
    Some(ImportedAttachment { name, bytes: buf })
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let (mut archive, data) = open_archive(bytes, limits)?;
    let json = parse_json(&data, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("export.data", "the top level is not a JSON object"))?;
    let accounts = root
        .arr("accounts")
        .ok_or_else(|| Error::format("export.data", "there is no `accounts` list"))?;
    let mut c = Collector::new(SourceFormat::OnePasswordPux, *limits);
    let mut preserved_attachments = 0usize;
    for key in root.leftover("export.data.") {
        c.note(format!("top-level key `{key}` is not read"));
    }
    let multiple_accounts = accounts.len() > 1;
    for (ai, account) in accounts.iter().enumerate() {
        let Some(mut aw) = Walk::new(account) else {
            c.note(format!(
                "account {} is not a JSON object and was not read",
                ai + 1
            ));
            continue;
        };
        aw.skip(&["attrs"]);
        let vaults = aw.arr("vaults");
        for key in aw.leftover("account.") {
            c.note(format!("account {} key `{key}` is not read", ai + 1));
        }
        let Some(vaults) = vaults else {
            continue;
        };
        for (vi, vault) in vaults.iter().enumerate() {
            let Some(mut vw) = Walk::new(vault) else {
                c.note(format!(
                    "vault {} is not a JSON object and was not read",
                    vi + 1
                ));
                continue;
            };
            let name = vw
                .obj("attrs")
                .and_then(Walk::new)
                .and_then(|mut a| a.text("name"))
                .unwrap_or("")
                .trim()
                .to_string();
            let items = vw.arr("items");
            for key in vw.leftover("vault.") {
                c.note(format!("vault {} key `{key}` is not read", vi + 1));
            }
            let Some(items) = items else {
                continue;
            };
            for (ii, item) in items.iter().enumerate() {
                let record = if multiple_accounts {
                    format!("account {} vault {} item {}", ai + 1, vi + 1, ii + 1)
                } else {
                    format!("vault {} item {}", vi + 1, ii + 1)
                };
                preserved_attachments +=
                    process_item(&mut c, &mut archive, limits, item, &record, &name)?;
            }
        }
    }
    c.note(format!(
        "1PUX derived display metadata ({}) is not stored.",
        DERIVED.join(", ")
    ));
    let entries = archive.len();
    let unread = entries.saturating_sub(1 + preserved_attachments);
    if unread > 0 {
        c.note(format!(
            "the archive holds {entries} entries ({preserved_attachments} attachments read; {unread} unreferenced entries skipped)."
        ));
    }
    c.note("1Password passkeys are not carried by 1PUX as importable keys: any site that used one must be registered again.");
    let mut batch = c.finish();
    // Counted after exact duplicates are folded, so the number is of the items the user gets.
    let without = batch
        .items
        .iter()
        .filter(|item| item.fields.contains_key(PASSWORD_MARK))
        .count();
    if without > 0 {
        let noun = if without == 1 { "item" } else { "items" };
        let text = format!("{without} {noun} came without a password.");
        batch.report.notes.insert(0, text);
    }
    Ok(batch)
}

fn category_kind(category: &str) -> Option<ItemKind> {
    match category {
        "001" | "005" => Some(ItemKind::Login),
        "002" => Some(ItemKind::Card),
        "003" | "006" => Some(ItemKind::Note),
        "004" => Some(ItemKind::Identity),
        "112" => Some(ItemKind::ApiCredential),
        "114" => Some(ItemKind::SshKey),
        _ => None,
    }
}

/// An attachment as the archive names it: its file name and size in bytes. The bytes are never read.
fn attachment_text(value: &Value) -> String {
    let (name, size) = match value.as_object() {
        Some(o) => (
            o.get("fileName")
                .or_else(|| o.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(""),
            o.get("decryptedSize")
                .or_else(|| o.get("size"))
                .and_then(Value::as_u64),
        ),
        None => ("", None),
    };
    let name: String = name.trim().chars().take(120).collect();
    let name = if name.is_empty() {
        "unnamed".to_string()
    } else {
        name
    };
    match size {
        Some(bytes) => format!("`{name}`, {bytes} bytes"),
        None => format!("`{name}`, size not given"),
    }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#', ':']).next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn process_item(
    c: &mut Collector,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    limits: &Limits,
    item: &Value,
    record: &str,
    vault_name: &str,
) -> Result<usize> {
    let Some(mut w) = Walk::new(item) else {
        c.reject(
            "unknown",
            source_ref(record, ""),
            "the item is not a JSON object",
        )?;
        return Ok(0);
    };
    let uuid = w.scalar("uuid");
    let fav = w.scalar("favIndex");
    let created = w.scalar("createdAt");
    let updated = w.scalar("updatedAt");
    let state = w.text("state").unwrap_or("").to_string();
    let category = w.text("categoryUuid").unwrap_or("").to_string();
    let mut ov = w.obj("overview").and_then(Walk::new);
    let mut details = w.obj("details").and_then(Walk::new);
    let title = ov
        .as_mut()
        .and_then(|o| o.text("title"))
        .unwrap_or("")
        .to_string();
    let Some(kind) = category_kind(&category) else {
        let shown: String = category
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .take(12)
            .collect();
        c.reject(
            "unknown",
            source_ref(record, &title),
            format!(
                "category `{shown}` is not supported by this importer; recreate the item by hand"
            ),
        )?;
        return Ok(0);
    };

    let mut work = Work::new(record, &title, kind);
    if !vault_name.is_empty() {
        work.folder = Some(vault_name.to_string());
    }
    if let Some(u) = &uuid {
        work.field("source_id", u);
    }
    if let Some(f) = &fav {
        if f != "0" {
            work.field("favorite", "true");
        }
    }
    if let Some(t) = &created {
        work.field("source_created", t);
    }
    if let Some(t) = &updated {
        work.field("source_updated", t);
    }
    match state.as_str() {
        "" | "active" => {}
        "archived" => {
            work.field("archived", "true");
            work.meta.tags.push("archived".to_string());
            work.flag("archived_in_source");
        }
        "trashed" | "deleted" => {
            work.field("deleted_in_source", "true");
            work.flag("deleted_in_source");
        }
        _ => work.unmapped("state"),
    }

    let mut saw_passkey = false;
    let mut first_url: Option<String> = None;

    if let Some(o) = ov.as_mut() {
        if let Some(url) = o.text("url") {
            work.url(url);
            first_url = Some(url.to_string());
        }
        if let Some(urls) = o.arr("urls") {
            for (n, entry) in urls.iter().enumerate() {
                match Walk::new(entry) {
                    Some(mut e) => {
                        e.skip(&["label"]);
                        if let Some(url) = e.text("url") {
                            work.url(url);
                            if first_url.is_none() {
                                first_url = Some(url.to_string());
                            }
                        }
                        for name in e.leftover(&format!("overview.urls[{}].", n + 1)) {
                            work.unmapped(name);
                        }
                    }
                    None => work.unmapped(format!("overview.urls[{}]", n + 1)),
                }
            }
        }
        if let Some(tags) = o.arr("tags") {
            let joined: Vec<&str> = tags.iter().filter_map(Value::as_str).collect();
            if joined.len() != tags.len() {
                work.unmapped("overview.tags (non-text entries)");
            }
            work.field("tags", &joined.join(", "));
        }
        o.skip(&DERIVED);
        for name in o.leftover("overview.") {
            work.unmapped(name);
        }
    }

    if let Some(d) = details.as_mut() {
        if let Some(note) = d.text("notesPlain") {
            work.secret("note", note);
        }
        if d.has_data("passwordHistory") {
            work.unmapped("details.passwordHistory");
        }
        if let Some(document) = d.raw("documentAttributes") {
            if !is_empty_value(document) {
                if let Some(att) = read_attachment_from_archive(archive, document, limits) {
                    work.attachments.push(att);
                } else {
                    work.unmapped(format!(
                        "details.documentAttributes (attachment {})",
                        attachment_text(document)
                    ));
                }
            }
        }
        d.skip(&["passwordHistory"]);
        // The current password, in order: `details.password`, the login field designated `password`, else a
        // concealed section field that says password. `passwordHistory` is never read for it.
        let detail_password = d.scalar("password").filter(|p| !p.is_empty());
        if let Some(password) = &detail_password {
            work.secret("password", password);
        }
        if let Some(fields) = d.arr("loginFields") {
            for (n, entry) in fields.iter().enumerate() {
                let Some(mut f) = Walk::new(entry) else {
                    work.unmapped(format!("details.loginFields[{}]", n + 1));
                    continue;
                };
                let value = f.scalar("value");
                let designation = f.text("designation").unwrap_or("").to_string();
                let name = f.text("name").unwrap_or("").to_string();
                let id = f.text("id").unwrap_or("").to_string();
                let field_type = f.text("fieldType").unwrap_or("").to_string();
                let short_type = f.text("type").unwrap_or("").to_string();
                for left in f.leftover(&format!("details.loginFields[{}].", n + 1)) {
                    work.unmapped(left);
                }
                let Some(value) = value else {
                    continue;
                };
                if value.is_empty() {
                    continue;
                }
                match designation.as_str() {
                    "username" if work.username.is_none() => work.username = Some(value),
                    // The same value as `details.password` is one password, not two.
                    "password" if detail_password.as_deref() == Some(value.as_str()) => {}
                    "password" => work.secret("password", &value),
                    _ => {
                        let label = if !name.is_empty() {
                            name.as_str()
                        } else {
                            id.as_str()
                        };
                        let label = if label.is_empty() {
                            "login field"
                        } else {
                            label
                        };
                        if field_type == "P" || short_type == "P" {
                            work.custom_secret(label, &value);
                        } else {
                            work.custom_field(label, &value);
                        }
                    }
                }
            }
        }
        if let Some(sections) = d.arr("sections") {
            let fallback = if work.secrets.contains_key("password") {
                None
            } else {
                password_field(sections)
            };
            for (sn, entry) in sections.iter().enumerate() {
                let Some(mut s) = Walk::new(entry) else {
                    work.unmapped(format!("details.sections[{}]", sn + 1));
                    continue;
                };
                let stitle = s.text("title").unwrap_or("").trim().to_string();
                s.skip(&["name", "hideAddAnother"]);
                if let Some(fields) = s.arr("fields") {
                    for (fnum, fentry) in fields.iter().enumerate() {
                        let prefix = format!("details.sections[{}].fields[{}]", sn + 1, fnum + 1);
                        match Walk::new(fentry) {
                            Some(mut f) => {
                                let is_password = fallback == Some((sn, fnum));
                                if map_field(
                                    &mut work,
                                    &mut ArchiveCtx { archive, limits },
                                    kind,
                                    &stitle,
                                    &mut f,
                                    &prefix,
                                    is_password,
                                ) {
                                    saw_passkey = true;
                                }
                            }
                            None => work.unmapped(prefix),
                        }
                    }
                }
                for left in s.leftover(&format!("details.sections[{}].", sn + 1)) {
                    work.unmapped(left);
                }
            }
        }
        for left in d.leftover("details.") {
            if left.to_lowercase().contains("passkey") {
                saw_passkey = true;
            } else {
                work.unmapped(left);
            }
        }
    }
    for left in w.leftover("") {
        if left.to_lowercase().contains("passkey") {
            saw_passkey = true;
        } else {
            work.unmapped(left);
        }
    }

    // Every category that signs something in is expected to have its secret: a login or Password item its
    // password, an API credential its token, an SSH key its private key, or a password in either place. A
    // note, card or identity has none by nature.
    let expected: &[&str] = match kind {
        ItemKind::Login => &["password"],
        ItemKind::ApiCredential => &["token", "password"],
        ItemKind::SshKey => &["private_key", "password"],
        _ => &[],
    };
    if !expected.is_empty() && !expected.iter().any(|name| work.secrets.contains_key(*name)) {
        work.flag(PASSWORD_MARK);
        work.field(PASSWORD_MARK, PASSWORD_NOT_FOUND);
    }

    if saw_passkey {
        let host = first_url.as_deref().and_then(host_of);
        c.register_again(
            source_ref(record, &title),
            host,
            "1Password does not export passkeys in 1PUX; register a new passkey with RightPass for this site",
        )?;
    }
    let attachments = work.attachments.len();
    c.accept(work)?;
    Ok(attachments)
}

fn names_a_former_one(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with("oldpass")
        || name
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| matches!(word, "old" | "previous" | "former"))
}

/// The (section, field) index of the concealed value that stands for the password: the field whose id is
/// `password`, else the first whose title or id says password.
fn password_field(sections: &[Value]) -> Option<(usize, usize)> {
    let mut says_password = None;
    for (sn, section) in sections.iter().enumerate() {
        let fields = section.get("fields").and_then(Value::as_array);
        for (fnum, field) in fields.into_iter().flatten().enumerate() {
            let concealed = field.pointer("/value/concealed").is_some_and(|v| {
                matches!(v, Value::String(_) | Value::Number(_)) && !is_empty_value(v)
            });
            if !concealed {
                continue;
            }
            let id = field.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let title = field.get("title").and_then(Value::as_str).unwrap_or("");
            // A former password is never the current one.
            if names_a_former_one(id) || names_a_former_one(title) {
                continue;
            }
            if id.eq_ignore_ascii_case("password") {
                return Some((sn, fnum));
            }
            let says = |name: &str| name.to_lowercase().contains("password");
            if says_password.is_none() && (says(id) || says(title)) {
                says_password = Some((sn, fnum));
            }
        }
    }
    says_password
}

/// Map one section field. Returns true when the field stands for a passkey: its value is of a passkey type (never
/// mapped: it cannot be exported), or it is named just `passkey`. A field that only mentions passkeys, such as a
/// backup code, is data and is mapped like any other. `is_password` puts the value in the password slot.
fn map_field(
    work: &mut Work,
    ctx: &mut ArchiveCtx<'_, '_>,
    kind: ItemKind,
    section: &str,
    f: &mut Walk,
    prefix: &str,
    is_password: bool,
) -> bool {
    let title = f.text("title").unwrap_or("").trim().to_string();
    let id = f.text("id").unwrap_or("").to_string();
    let mut passkey = [title.as_str(), id.trim()]
        .iter()
        .any(|name| name.eq_ignore_ascii_case("passkey"));
    f.skip(&FIELD_PRESENTATION);
    let value = f.obj("value");
    for left in f.leftover(&format!("{prefix}.")) {
        work.unmapped(left);
    }
    let Some(value) = value.and_then(Value::as_object) else {
        return passkey;
    };
    let label = {
        let base = if !title.is_empty() {
            title.as_str()
        } else {
            id.as_str()
        };
        let base = if base.is_empty() { "field" } else { base };
        if section.is_empty() {
            base.to_string()
        } else {
            format!("{section}.{base}")
        }
    };
    // Where this field lands when 1Password's own field id says what it is.
    let slot: Option<(&str, bool)> = match (kind, id.as_str()) {
        _ if is_password => Some(("password", true)),
        (ItemKind::Card, "ccnum") => Some(("number", true)),
        (ItemKind::Card, "cvv") => Some(("cvc", true)),
        (ItemKind::Card, "pin") => Some(("pin", true)),
        (ItemKind::Card, "expiry") => Some(("expiry", false)),
        (ItemKind::Card, "cardholder") => Some(("cardholder", false)),
        (ItemKind::Card, "type") => Some(("card_type", false)),
        (ItemKind::Card, "validFrom") => Some(("valid_from", false)),
        (ItemKind::Login, "password") => Some(("password", true)),
        (ItemKind::ApiCredential, "credential") => Some(("token", true)),
        _ => None,
    };
    let put_text = |work: &mut Work, text: &str| match slot {
        Some((name, true)) => work.secret(name, text),
        Some((name, false)) => work.field(name, text),
        None => work.custom_field(&label, text),
    };
    let put_secret = |work: &mut Work, text: &str| match slot {
        Some((name, _)) => work.secret(name, text),
        None => work.custom_secret(&label, text),
    };
    for (key, v) in value {
        if is_empty_value(v) {
            continue;
        }
        if key.to_lowercase().contains("passkey") {
            passkey = true;
            continue;
        }
        let name = format!("{prefix}.value.{key}");
        match key.as_str() {
            "string" | "url" | "phone" | "menu" | "gender" | "reference" | "creditCardType"
            | "cardType" | "date" => match scalar_text(v) {
                Some(text) => put_text(work, &text),
                None => work.unmapped(name),
            },
            "concealed" | "creditCardNumber" => match scalar_text(v) {
                Some(text) => put_secret(work, &text),
                None => work.unmapped(name),
            },
            "totp" => match scalar_text(v) {
                Some(text) => {
                    if work.secrets.contains_key("totp_seed") {
                        work.custom_secret(&label, &text);
                    } else {
                        work.secret("totp_seed", &text);
                    }
                }
                None => work.unmapped(name),
            },
            "monthYear" => match v.as_u64() {
                Some(n) => put_text(work, &format!("{:04}-{:02}", n / 100, n % 100)),
                None => match scalar_text(v) {
                    Some(text) => put_text(work, &text),
                    None => work.unmapped(name),
                },
            },
            "email" => match v {
                Value::Object(_) => {
                    if let Some(mut e) = Walk::new(v) {
                        if let Some(addr) = e.text("email_address") {
                            put_text(work, addr);
                        }
                        for left in e.leftover(&format!("{name}.")) {
                            work.unmapped(left);
                        }
                    }
                }
                _ => match scalar_text(v) {
                    Some(text) => put_text(work, &text),
                    None => work.unmapped(name),
                },
            },
            "address" => match Walk::new(v) {
                Some(mut a) => {
                    for k in a.keys() {
                        if let Some(text) = a.scalar(&k) {
                            work.custom_field(&format!("{label}.{k}"), &text);
                        }
                    }
                    for left in a.leftover(&format!("{name}.")) {
                        work.unmapped(left);
                    }
                }
                None => work.unmapped(name),
            },
            "sshKey" => match Walk::new(v) {
                Some(mut k) => {
                    if let Some(private) = k.text("privateKey") {
                        work.secret("private_key", private);
                    }
                    if let Some(mut meta) = k.obj("metadata").and_then(Walk::new) {
                        for (mk, mv) in meta_pairs(&mut meta) {
                            work.field(&format!("ssh.{mk}"), &mv);
                        }
                        for left in meta.leftover(&format!("{name}.metadata.")) {
                            work.unmapped(left);
                        }
                    }
                    for left in k.leftover(&format!("{name}.")) {
                        work.unmapped(left);
                    }
                }
                None => work.unmapped(name),
            },
            "file" => {
                if let Some(att) = read_attachment_from_archive(ctx.archive, v, ctx.limits) {
                    work.attachments.push(att);
                } else {
                    work.unmapped(format!("{prefix} (attachment {})", attachment_text(v)));
                }
            }
            _ => work.unmapped(name),
        }
    }
    passkey
}

/// Every scalar entry of an object, marking them consumed.
fn meta_pairs(w: &mut Walk) -> Vec<(String, String)> {
    let keys = w.keys();
    let mut out = Vec::new();
    for k in keys {
        if let Some(text) = w.scalar(&k) {
            out.push((k, text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_archive_with_two_entries_of_one_name_is_refused() {
        let zipped = crate::walk::zip_with_two_entries_of_one_name("export.data");
        let refused = import(&zipped, &Limits::default());
        assert!(
            matches!(&refused, Err(Error::Format { reason, .. }) if reason.contains("same name"))
        );
    }

    /// One made-up item of `category` with `details`, imported from a 1PUX built in memory.
    fn one_item(category: &str, details: Value) -> crate::error::Result<ImportBatch> {
        items_of(vec![(category, details)])
    }

    /// Made-up items, each of a category with its details and a title of its own.
    fn items_of(given: Vec<(&str, Value)>) -> crate::error::Result<ImportBatch> {
        use std::io::Write;
        let items: Vec<Value> = given
            .into_iter()
            .enumerate()
            .map(|(n, (category, details))| {
                json!({
                    "categoryUuid": category,
                    "overview": { "title": format!("Made up {n}") },
                    "details": details,
                })
            })
            .collect();
        let data = json!({ "accounts": [{ "vaults": [{ "items": items }] }] });
        let failed = |_| Error::Crypto("writing the test zip");
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("export.data", zip::write::SimpleFileOptions::default())
            .map_err(failed)?;
        writer
            .write_all(data.to_string().as_bytes())
            .map_err(|_| Error::Crypto("writing the test zip"))?;
        let bytes = writer.finish().map_err(failed)?.into_inner();
        import(&bytes, &Limits::default())
    }

    fn flagged(batch: &ImportBatch, flag: &str) -> bool {
        batch
            .report
            .flagged
            .iter()
            .any(|f| f.flags.iter().any(|x| x == flag))
    }

    #[test]
    fn a_password_item_without_a_readable_password_says_so() -> crate::error::Result<()> {
        let batch = one_item("005", json!({ "unknownKey": "made-up-value" }))?;
        let item = &batch.items[0];
        assert!(!item.secrets.contains_key("password"));
        assert_eq!(
            item.fields.get("password_not_found").map(String::as_str),
            Some(PASSWORD_NOT_FOUND)
        );
        assert!(flagged(&batch, "password_not_found"));
        assert!(batch.report.unmapped[0]
            .fields
            .iter()
            .any(|f| f == "details.unknownKey"));
        Ok(())
    }

    fn secret<'a>(batch: &'a ImportBatch, name: &str) -> Option<&'a str> {
        batch.items[0].secrets.get(name).map(|s| s.expose())
    }

    fn marked(batch: &ImportBatch) -> bool {
        batch.items[0].fields.contains_key(PASSWORD_MARK) || flagged(batch, PASSWORD_MARK)
    }

    fn says_without_password(batch: &ImportBatch) -> bool {
        batch
            .report
            .notes
            .iter()
            .any(|n| n.contains("without a password"))
    }

    /// The categories this importer reads.
    const CATEGORIES: [&str; 7] = ["001", "002", "003", "004", "005", "112", "114"];

    #[test]
    fn details_password_is_the_password_of_every_category() -> crate::error::Result<()> {
        for category in CATEGORIES {
            let batch = one_item(
                category,
                json!({
                    "password": "made-up-current",
                    "passwordHistory": [{ "value": "made-up-earlier", "time": 1 }],
                    "loginFields": [{ "value": "made-up-other", "designation": "password" }],
                }),
            )?;
            assert_eq!(secret(&batch, "password"), Some("made-up-current"));
            assert_eq!(secret(&batch, "password#2"), Some("made-up-other"));
            assert!(!marked(&batch) && !says_without_password(&batch));
        }
        Ok(())
    }

    #[test]
    fn the_designated_login_field_is_the_password_of_every_category() -> crate::error::Result<()> {
        for category in CATEGORIES {
            for type_key in ["type", "fieldType"] {
                let mut entry = json!({ "value": "made-up-pw", "designation": "password" });
                entry[type_key] = json!("P");
                let mut other = json!({ "value": "made-up-hidden", "name": "extra" });
                other[type_key] = json!("P");
                let batch = one_item(category, json!({ "loginFields": [entry, other] }))?;
                assert_eq!(secret(&batch, "password"), Some("made-up-pw"));
                assert_eq!(secret(&batch, "custom.extra"), Some("made-up-hidden"));
                assert!(!marked(&batch) && batch.report.unmapped.is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn a_concealed_section_field_that_says_password_is_the_last_resort() -> crate::error::Result<()>
    {
        for category in CATEGORIES {
            for (title, id) in [("Admin Password", "a"), ("Secret", "password")] {
                let batch = one_item(
                    category,
                    json!({ "sections": [{ "fields": [
                        { "title": "Code", "id": "b", "value": { "concealed": "made-up-code" } },
                        { "title": title, "id": id, "value": { "concealed": "made-up-pw" } },
                    ] }] }),
                )?;
                assert_eq!(secret(&batch, "password"), Some("made-up-pw"));
                assert_eq!(secret(&batch, "custom.Code"), Some("made-up-code"));
                assert!(!marked(&batch) && !says_without_password(&batch));
            }
        }
        Ok(())
    }

    #[test]
    fn items_that_came_without_their_password_are_marked_and_counted() -> crate::error::Result<()> {
        let history = json!({ "passwordHistory": [{ "value": "made-up-earlier", "time": 1 }] });
        let shown = json!({ "sections": [{ "fields": [
            { "title": "Password", "id": "a", "value": { "string": "made-up-not-concealed" } }
        ] }] });
        let batch = items_of(vec![("001", history), ("005", shown), ("001", json!({}))])?;
        for item in &batch.items {
            assert!(!item.secrets.contains_key("password"));
            assert!(item.fields.contains_key(PASSWORD_MARK));
        }
        assert_eq!(batch.report.notes[0], "3 items came without a password.");
        let one = one_item("001", json!({}))?;
        assert_eq!(one.report.notes[0], "1 item came without a password.");
        Ok(())
    }

    #[test]
    fn an_item_that_has_no_password_by_nature_is_not_counted() -> crate::error::Result<()> {
        for category in ["002", "003", "004"] {
            let batch = one_item(category, json!({}))?;
            assert!(!marked(&batch) && !says_without_password(&batch));
        }
        Ok(())
    }

    #[test]
    fn an_api_credential_or_ssh_key_without_its_secret_is_counted() -> crate::error::Result<()> {
        let batch = items_of(vec![("112", json!({})), ("114", json!({}))])?;
        assert!(batch
            .items
            .iter()
            .all(|item| item.fields.contains_key(PASSWORD_MARK)));
        assert_eq!(batch.report.notes[0], "2 items came without a password.");

        let token = json!({ "sections": [{ "fields": [
            { "title": "credential", "id": "credential", "value": { "concealed": "made-up-token" } }
        ] }] });
        let key = json!({ "sections": [{ "fields": [
            { "title": "private key", "id": "a", "value": { "sshKey": { "privateKey": "made-up-key" } } }
        ] }] });
        for (category, details) in [("112", token), ("114", key)] {
            let batch = one_item(category, details)?;
            assert!(!marked(&batch) && !says_without_password(&batch));
        }
        Ok(())
    }

    #[test]
    fn a_field_that_mentions_passkeys_keeps_its_value() -> crate::error::Result<()> {
        let batch = one_item(
            "001",
            json!({ "sections": [{ "title": "Security", "fields": [
                { "title": "Passkey backup code", "id": "a", "value": { "concealed": "made-up-code" } }
            ] }] }),
        )?;
        assert_eq!(
            batch.items[0]
                .secrets
                .get("custom.Security.Passkey backup code")
                .map(|s| s.expose()),
            Some("made-up-code")
        );
        assert!(batch.report.must_register_again.is_empty());
        Ok(())
    }

    #[test]
    fn a_passkey_value_is_not_imported_and_is_to_be_registered_again() -> crate::error::Result<()> {
        let batch = one_item(
            "001",
            json!({ "sections": [{ "fields": [
                { "title": "Sign in", "id": "a", "value": { "passkey": { "made": "up" } } }
            ] }] }),
        )?;
        assert!(batch.items[0].secrets.is_empty());
        assert!(!batch.items[0]
            .fields
            .keys()
            .any(|k| k.starts_with("custom.")));
        assert_eq!(batch.report.must_register_again.len(), 1);
        Ok(())
    }

    #[test]
    fn an_attachment_is_named_with_its_size() -> crate::error::Result<()> {
        let value = json!({ "fileName": "  passport.pdf  ", "decryptedSize": 2048 });
        assert_eq!(attachment_text(&value), "`passport.pdf`, 2048 bytes");
        Ok(())
    }

    #[test]
    fn an_attachment_without_a_size_or_name_says_so() -> crate::error::Result<()> {
        assert_eq!(
            attachment_text(&json!({ "fileName": "scan.png" })),
            "`scan.png`, size not given"
        );
        assert_eq!(attachment_text(&json!({ "size": 7 })), "`unnamed`, 7 bytes");
        assert_eq!(
            attachment_text(&json!("not an object")),
            "`unnamed`, size not given"
        );
        Ok(())
    }

    #[test]
    fn a_long_attachment_name_is_cut_to_120_characters() -> crate::error::Result<()> {
        let long = "n".repeat(300);
        let text = attachment_text(&json!({ "fileName": long, "size": 1 }));
        assert_eq!(text, format!("`{}`, 1 bytes", "n".repeat(120)));
        Ok(())
    }

    #[test]
    fn onepux_attachments_are_preserved_and_sealed_on_commit(
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::io::Write;
        let data = json!({
            "accounts": [{
                "vaults": [{
                    "attrs": { "name": "Personal" },
                    "items": [{
                        "categoryUuid": "006",
                        "overview": { "title": "Tax Receipt" },
                        "details": {
                            "notesPlain": "filed",
                            "documentAttributes": {
                                "fileName": "receipt.txt",
                                "documentId": "doc1",
                                "decryptedSize": 18
                            }
                        }
                    }]
                }]
            }]
        });
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("export.data", zip::write::SimpleFileOptions::default())?;
        writer.write_all(data.to_string().as_bytes())?;
        writer.start_file(
            "files/doc1__receipt.txt",
            zip::write::SimpleFileOptions::default(),
        )?;
        writer.write_all(b"synthetic-receipt!")?;
        let bytes = writer.finish()?.into_inner();

        let batch = import(&bytes, &Limits::default())?;
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].attachments.len(), 1);
        assert_eq!(batch.items[0].attachments[0].name, "receipt.txt");
        assert_eq!(
            batch.items[0].attachments[0].bytes.as_slice(),
            b"synthetic-receipt!"
        );

        let dir = std::env::temp_dir().join(format!("rk-1pux-att-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = rightkit_password_vault::Vault::create_in_memory(
            "correct horse battery staple",
            "Personal",
            rightkit_password_vault::KdfParams::minimum(),
        )?;
        let opts = crate::commit::CommitOptions {
            attachments_dir: Some(dir.clone()),
            ..crate::commit::CommitOptions::default()
        };
        let outcome = crate::commit::commit(&mut vault, batch, &opts, 1_800_000_000)?;
        assert_eq!(outcome.saved, 1);
        let saved = vault.list()?.remove(0);
        let att_field = saved
            .secret_fields
            .iter()
            .find(|f| f.starts_with(rightkit_password_vault::attachment::FIELD_PREFIX))
            .cloned()
            .ok_or("no attachment field")?;
        let att_secret = vault.reveal(&saved.id, &att_field)?;
        let att = rightkit_password_vault::attachment::Attachment::from_secret(&att_secret)?;
        assert_eq!(att.name(), "receipt.txt");
        let sealed = std::fs::read(dir.join(att.id()))?;
        let mut opened = Vec::new();
        att.open(Cursor::new(&sealed), &mut opened)?;
        assert_eq!(opened, b"synthetic-receipt!");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}

#[cfg(test)]
mod former_password_tests {
    use super::names_a_former_one;

    #[test]
    fn a_former_password_is_told_by_its_name() {
        for name in ["Old password", "oldPassword", "previous password"] {
            assert!(names_a_former_one(name), "{name}");
        }
        for name in ["password", "Golden gate password", "Household password"] {
            assert!(!names_a_former_one(name), "{name}");
        }
    }
}
