//! Proton Pass JSON export, either the JSON file or the one JSON file inside the export zip. Vault names become folders.
//! Logins, notes, payment cards and identities are imported; email aliases are rejected by name. A PGP-encrypted export
//! is refused by name and is never decrypted here. Every key an item holds is mapped or listed as unmapped.

use std::io::{Cursor, Read};

use rightkit_password_vault::ItemKind;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::assemble::{source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::walk::{parse_json, refuse_same_names, Walk};

const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const PGP_ARMOR: &[u8] = b"-----BEGIN PGP MESSAGE-----";
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The JSON bytes of the export: the input itself, or the one `.json` entry of the zip.
fn json_bytes(bytes: &[u8], limits: &Limits) -> Result<Zeroizing<Vec<u8>>> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let body = bytes.get(start..).unwrap_or(&[]);
    let body = body.strip_prefix(UTF8_BOM).unwrap_or(body);
    if bytes.starts_with(ZIP_MAGIC) {
        return zip_json(bytes, limits);
    }
    // Armored PGP starts with its header; a binary OpenPGP packet starts with a high-bit tag byte,
    // which JSON and zip never do.
    let binary_packet = body.first().is_some_and(|b| *b & 0x80 != 0);
    if body.starts_with(PGP_ARMOR) || binary_packet {
        return Err(Error::Unsupported(
            "this Proton Pass export is PGP-encrypted; export it again without encryption",
        ));
    }
    Ok(Zeroizing::new(bytes.to_vec()))
}

fn zip_json(bytes: &[u8], limits: &Limits) -> Result<Zeroizing<Vec<u8>>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| Error::format("archive", "not a readable zip file"))?;
    refuse_same_names(&archive)?;
    if archive.len() > limits.max_archive_entries {
        return Err(Error::TooManyItems {
            limit: limits.max_archive_entries,
            at: "archive entries".to_string(),
        });
    }
    let mut names: Vec<String> = Vec::new();
    for name in archive.file_names() {
        let name = name.map_err(|_| Error::format("archive", "an entry name could not be read"))?;
        names.push(name.into_owned());
    }
    // Attached files go to `Proton Pass/files/` under their own names, which may end in any of the endings below.
    names.retain(|n| !n.split('/').rev().skip(1).any(|part| part == "files"));
    let encrypted = names.iter().any(|n| {
        let lower = n.to_ascii_lowercase();
        lower.ends_with(".pgp") || lower.ends_with(".asc") || lower.ends_with(".gpg")
    });
    if encrypted {
        return Err(Error::Unsupported(
            "this Proton Pass export is PGP-encrypted; export it again without encryption",
        ));
    }
    let json: Vec<&String> = names
        .iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".json"))
        .collect();
    let name = match json.as_slice() {
        [only] => only.to_string(),
        [] => return Err(Error::format("archive", "the archive has no JSON export")),
        _ => {
            return Err(Error::format(
                "archive",
                "the archive holds more than one JSON file",
            ))
        }
    };
    let file = archive
        .by_name(&name)
        .map_err(|_| Error::format("archive", "the JSON entry could not be opened"))?;
    let declared = usize::try_from(file.size()).unwrap_or(usize::MAX);
    if declared > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let mut buf = Zeroizing::new(Vec::<u8>::with_capacity(declared));
    file.take(limits.max_bytes as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Error::format("archive", "the JSON entry could not be inflated"))?;
    if buf.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    Ok(buf)
}

pub(crate) fn import(bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let data = json_bytes(bytes, limits)?;
    let json = parse_json(&data, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("line 1", "the top level is not a JSON object"))?;
    if matches!(root.raw("encrypted"), Some(Value::Bool(true))) {
        return Err(Error::Unsupported(
            "this Proton Pass JSON is encrypted; export it again without encryption",
        ));
    }
    let vaults = root
        .obj("vaults")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::format("line 1", "there is no `vaults` object"))?;
    let mut c = Collector::new(SourceFormat::ProtonPassJson, *limits);
    for key in root.leftover("") {
        c.note(format!("top-level key `{key}` is not read"));
    }
    for (vi, (_, vault)) in vaults.iter().enumerate() {
        let Some(mut vw) = Walk::new(vault) else {
            c.note(format!(
                "vault {} is not a JSON object and was not read",
                vi + 1
            ));
            continue;
        };
        let name = vw.text("name").unwrap_or("").trim().to_string();
        let items = vw.arr("items");
        for key in vw.leftover("vault.") {
            c.note(format!("vault {} key `{key}` is not read", vi + 1));
        }
        let Some(items) = items else {
            continue;
        };
        for (ii, item) in items.iter().enumerate() {
            let record = format!("vault {} item {}", vi + 1, ii + 1);
            item_proton(&mut c, item, &record, &name)?;
        }
    }
    c.note("Passkeys are not imported from this export: a site that used a Proton Pass passkey must be registered again.");
    Ok(c.finish())
}

fn item_proton(c: &mut Collector, item: &Value, record: &str, vault: &str) -> Result<()> {
    let Some(mut iw) = Walk::new(item) else {
        return c.reject(
            "unknown",
            source_ref(record, ""),
            "the item is not a JSON object",
        );
    };
    let item_id = iw.text("itemId").unwrap_or("").to_string();
    let state = iw.scalar("state").unwrap_or_default();
    let created = iw.scalar("createTime").unwrap_or_default();
    let modified = iw.scalar("modifyTime").unwrap_or_default();
    iw.skip(&["shareId"]);
    let mut dw = match iw.obj("data").and_then(Walk::new) {
        Some(d) => d,
        None => {
            return c.reject(
                "unknown",
                source_ref(record, ""),
                "the item has no data object",
            )
        }
    };
    let ty = dw.text("type").unwrap_or("").to_string();
    let mut meta = dw.obj("metadata").and_then(Walk::new);
    let mut content = dw.obj("content").and_then(Walk::new);
    let extra = dw.arr("extraFields");
    let title = meta
        .as_mut()
        .and_then(|m| m.text("name"))
        .unwrap_or("")
        .trim()
        .to_string();
    let kind = match ty.as_str() {
        "login" => ItemKind::Login,
        "note" => ItemKind::Note,
        "creditCard" => ItemKind::Card,
        "identity" => ItemKind::Identity,
        "alias" => {
            return c.reject(
                "unknown",
                source_ref(record, &title),
                "an email alias is not imported",
            )
        }
        other => {
            let shown: String = other
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .take(20)
                .collect();
            return c.reject(
                "unknown",
                source_ref(record, &title),
                format!("item type `{shown}` is not supported"),
            );
        }
    };

    let mut w = Work::new(record, &title, kind);
    w.folder = Some(vault.to_string());
    w.field("source_id", &item_id);
    w.field("source_created", &created);
    w.field("source_updated", &modified);
    if state == "2" {
        w.field("deleted_in_source", "true");
        w.flag("deleted_in_source");
    }
    if let Some(m) = meta.as_mut() {
        if let Some(note) = m.text("note") {
            w.secret("note", note);
        }
        if let Some(uuid) = m.text("itemUuid") {
            w.field("source_uuid", uuid);
        }
    }
    if let Some(m) = meta.as_ref() {
        for left in m.leftover("metadata.") {
            w.unmapped(left);
        }
    }
    if let Some(cw) = content.as_mut() {
        match ty.as_str() {
            "login" => map_login(&mut w, cw),
            "creditCard" => map_card(&mut w, cw),
            "identity" => map_identity(&mut w, cw),
            _ => {}
        }
        for left in cw.leftover("content.") {
            w.unmapped(left);
        }
    }
    if let Some(entries) = extra {
        for (n, entry) in entries.iter().enumerate() {
            let prefix = format!("extraFields[{}].", n + 1);
            let Some(mut f) = Walk::new(entry) else {
                w.unmapped(format!("extraFields[{}]", n + 1));
                continue;
            };
            let label = f.text("fieldName").unwrap_or("").trim().to_string();
            let kind_name = f.text("type").unwrap_or("").to_string();
            let mut value = String::new();
            if let Some(mut d) = f.obj("data").and_then(Walk::new) {
                let key = if kind_name == "totp" {
                    "totpUri"
                } else {
                    "content"
                };
                if let Some(text) = d.text(key) {
                    value = text.to_string();
                }
                for left in d.leftover(&format!("{prefix}data.")) {
                    w.unmapped(left);
                }
            }
            let label = if label.is_empty() {
                format!("field {}", n + 1)
            } else {
                label
            };
            match kind_name.as_str() {
                "text" | "timestamp" => w.custom_field(&label, &value),
                "totp" if !w.secrets.contains_key("totp_seed") => w.secret("totp_seed", &value),
                _ => w.custom_secret(&label, &value),
            }
            for left in f.leftover(&prefix) {
                w.unmapped(left);
            }
        }
    }
    for left in dw.leftover("data.") {
        w.unmapped(left);
    }
    for left in iw.leftover("item.") {
        w.unmapped(left);
    }
    c.accept(w)
}

fn map_login(w: &mut Work, cw: &mut Walk<'_>) {
    let user = cw.text("itemUsername").unwrap_or("").trim().to_string();
    let email = cw.text("itemEmail").unwrap_or("").trim().to_string();
    let (username, other_email) = if user.is_empty() {
        (email, String::new())
    } else {
        (user, email)
    };
    w.username = Some(username);
    if !other_email.is_empty() {
        w.custom_field("email", &other_email);
    }
    if let Some(password) = cw.text("password") {
        w.secret("password", password);
    }
    if let Some(totp) = cw.text("totpUri") {
        w.secret("totp_seed", totp);
    }
    if let Some(urls) = cw.arr("urls") {
        for (n, entry) in urls.iter().enumerate() {
            match entry.as_str() {
                Some(url) => w.url(url),
                None => w.unmapped(format!("content.urls[{}]", n + 1)),
            }
        }
    }
}

fn map_card(w: &mut Work, cw: &mut Walk<'_>) {
    if let Some(v) = cw.text("cardholderName") {
        w.field("cardholder", v);
    }
    if let Some(v) = cw.text("type") {
        w.field("card_type", v);
    }
    if let Some(v) = cw.text("number") {
        w.secret("number", v);
    }
    if let Some(v) = cw.text("verificationNumber") {
        w.secret("cvc", v);
    }
    if let Some(v) = cw.text("expirationDate") {
        w.field("expiry", v);
    }
    if let Some(v) = cw.text("pin") {
        w.secret("pin", v);
    }
}

fn map_identity(w: &mut Work, cw: &mut Walk<'_>) {
    let fields: [(&str, &str); 8] = [
        ("fullName", "full_name"),
        ("email", "email"),
        ("phoneNumber", "phone_number"),
        ("streetAddress", "address1"),
        ("zipOrPostalCode", "zipcode"),
        ("city", "city"),
        ("stateOrProvince", "state"),
        ("countryOrRegion", "country"),
    ];
    for (source, target) in fields {
        if let Some(v) = cw.text(source) {
            w.field(target, v);
        }
    }
    if let Some(v) = cw.text("socialSecurityNumber") {
        w.secret("ssn", v);
    }
    if let Some(v) = cw.text("passportNumber") {
        w.secret("passport_number", v);
    }
    if let Some(v) = cw.text("licenseNumber") {
        w.secret("license_number", v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;

    fn sample() -> String {
        serde_json::json!({
            "version": "1.0.0",
            "vaults": {
                "share-1": {
                    "name": "Personal",
                    "items": [
                        {
                            "itemId": "i1",
                            "shareId": "share-1",
                            "state": 1,
                            "createTime": 1700000000,
                            "modifyTime": 1700000100,
                            "data": {
                                "type": "login",
                                "metadata": {"name": "Example", "note": "recovery words", "itemUuid": "u1"},
                                "content": {
                                    "itemUsername": "ada",
                                    "itemEmail": "",
                                    "password": "correct-horse-42",
                                    "urls": ["https://example.com/login", "https://example.org"],
                                    "totpUri": "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP"
                                },
                                "extraFields": [
                                    {"fieldName": "PIN", "type": "hidden", "data": {"content": "4321"}}
                                ]
                            }
                        },
                        {
                            "itemId": "i2",
                            "state": 2,
                            "data": {
                                "type": "creditCard",
                                "metadata": {"name": "Travel card"},
                                "content": {
                                    "cardholderName": "Ada Lovelace",
                                    "number": "4000000000000002",
                                    "verificationNumber": "123",
                                    "expirationDate": "2030-12"
                                }
                            }
                        },
                        {
                            "itemId": "i3",
                            "data": {"type": "alias", "metadata": {"name": "Alias"}, "content": {}}
                        }
                    ]
                }
            }
        })
        .to_string()
    }

    fn limits() -> Limits {
        Limits::default()
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    /// A one-entry zip with the entry stored, not compressed.
    fn stored_zip(name: &str, data: &[u8]) -> Vec<u8> {
        let crc = crc32(data);
        let name = name.as_bytes();
        let size = data.len() as u32;
        let date: u16 = 20513;
        let mut out = Vec::new();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&date.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(data);
        let cd_offset = out.len() as u32;
        let mut cd = Vec::new();
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&date.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(name);
        let cd_len = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_len.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn a_json_export_imports_logins_and_cards_and_rejects_aliases() -> Result<()> {
        let batch = import(sample().as_bytes(), &limits())?;
        assert_eq!(batch.report.format, "proton_pass_json");
        assert_eq!(batch.items.len(), 2);
        assert_eq!(batch.report.rejected.len(), 1);
        assert!(batch.report.totals_reconcile);
        let login = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(login.kind, ItemKind::Login);
        assert_eq!(login.username.as_deref(), Some("ada"));
        assert_eq!(login.folder.as_deref(), Some("Personal"));
        assert_eq!(
            login.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        assert!(login.secrets.contains_key("totp_seed"));
        assert_eq!(
            login.secrets.get("custom.PIN").map(|s| s.expose()),
            Some("4321")
        );
        assert!(login.fields.contains_key("source_url_1"));
        assert!(batch
            .report
            .flagged
            .iter()
            .any(|f| f.item.title == "Example" && f.flags.iter().any(|x| x == "multiple_urls")));
        let card = titled(&batch, "Travel card").ok_or(Error::Invalid {
            what: "test item",
            reason: "Travel card is missing",
        })?;
        assert_eq!(card.kind, ItemKind::Card);
        assert!(batch
            .report
            .flagged
            .iter()
            .any(|f| f.item.title == "Travel card"
                && f.flags.iter().any(|x| x == "deleted_in_source")));
        Ok(())
    }

    #[test]
    fn the_export_zip_is_read_through_its_one_json_entry() -> Result<()> {
        let zipped = stored_zip("ProtonPass.json", sample().as_bytes());
        let batch = import(&zipped, &limits())?;
        assert_eq!(batch.items.len(), 2);
        Ok(())
    }

    #[test]
    fn a_pgp_encrypted_export_is_refused_by_name() -> Result<()> {
        let armored = b"-----BEGIN PGP MESSAGE-----\n\nwcBMA0\n-----END PGP MESSAGE-----\n";
        let refused = import(armored, &limits());
        assert!(matches!(refused, Err(Error::Unsupported(_))));
        let zipped = stored_zip("ProtonPass.pgp", b"not read");
        let refused = import(&zipped, &limits());
        assert!(matches!(refused, Err(Error::Unsupported(_))));
        Ok(())
    }

    #[test]
    fn an_archive_with_two_entries_of_one_name_is_refused() {
        let zipped = crate::walk::zip_with_two_entries_of_one_name("ProtonPass.json");
        let refused = import(&zipped, &limits());
        assert!(
            matches!(&refused, Err(Error::Format { reason, .. }) if reason.contains("same name"))
        );
    }

    fn zip_of(entries: &[(&str, &str)]) -> Result<Vec<u8>> {
        use std::io::Write;
        let failed = |_| Error::Crypto("writing the test zip");
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .map_err(failed)?;
            writer
                .write_all(data.as_bytes())
                .map_err(|_| Error::Crypto("writing the test zip"))?;
        }
        Ok(writer.finish().map_err(failed)?.into_inner())
    }

    #[test]
    fn attached_files_are_not_taken_for_the_export() -> Result<()> {
        let data = sample();
        let zipped = zip_of(&[
            ("Proton Pass/data.json", data.as_str()),
            ("Proton Pass/files/made-up.json", "{}"),
            ("Proton Pass/files/made-up.asc", "made up"),
            ("Proton Pass/files/made-up.pgp", "made up"),
        ])?;
        assert_eq!(import(&zipped, &limits())?.items.len(), 2);
        Ok(())
    }

    #[test]
    fn an_extra_one_time_code_field_keeps_its_seed() -> Result<()> {
        let text = serde_json::json!({ "vaults": { "s": { "name": "V", "items": [ { "data": {
            "type": "login",
            "metadata": { "name": "Made up" },
            "content": {},
            "extraFields": [
                { "fieldName": "Code", "type": "totp", "data": { "totpUri": "otpauth://totp/a?secret=AAAA" } },
                { "fieldName": "Other", "type": "totp", "data": { "totpUri": "otpauth://totp/b?secret=BBBB" } }
            ]
        } } ] } } })
        .to_string();
        let batch = import(text.as_bytes(), &limits())?;
        let kept = |name: &str| batch.items[0].secrets.get(name).map(|s| s.expose());
        assert_eq!(kept("totp_seed"), Some("otpauth://totp/a?secret=AAAA"));
        assert_eq!(kept("custom.Other"), Some("otpauth://totp/b?secret=BBBB"));
        assert!(batch.report.unmapped.is_empty());
        Ok(())
    }

    #[test]
    fn malformed_input_is_refused_with_a_line_and_no_content() -> Result<()> {
        let not_json = import(b"{\"vaults\": ", &limits());
        assert!(matches!(not_json, Err(Error::Format { .. })));
        let no_vaults = import(b"{\"version\": \"1\"}", &limits());
        assert!(matches!(no_vaults, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let small = Limits {
            max_bytes: 64,
            ..Limits::default()
        };
        let refused = import(sample().as_bytes(), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
