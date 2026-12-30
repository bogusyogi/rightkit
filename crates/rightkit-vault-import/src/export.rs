//! Export. The default and only ordinary export is sealed: JSON of the items, encrypted with XChaCha20-Poly1305 under a key
//! from the owner's passphrase (Argon2id), with a versioned header that is authenticated along with the ciphertext.
//! The vault crate does not expose its own envelope, so this is a separate, small format (`rightkit-vault-export/1`);
//! like the vault format it has had no independent review.
//!
//! The one way to get plaintext out is `plaintext_csv_for_migration`, which needs an explicit acknowledgement value, returns
//! the bytes in a zeroizing buffer and never touches a file. The caller decides where the bytes go and must destroy them
//! (09_NordPass_Migration.md steps 2 and 8).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rightkit_password_vault::attachment::FIELD_PREFIX;
use rightkit_password_vault::{
    ItemKind, ItemMeta, KdfParams, SecretString, Vault, AGENT_COLLECTION,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::assemble::{kind_key, source_ref, Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::walk::{parse_json, Walk};

pub const EXPORT_FORMAT: &str = "rightkit-vault-export/1";
const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const MIN_PASSPHRASE_CHARS: usize = 12;
/// An export file asks the reader for this much Argon2 memory at most.
const MAX_IMPORT_MEMORY_KIB: u32 = 256 * 1024;

/// One item to export. Secrets are `SecretString`s.
pub struct ExportItem {
    /// The collection's name (not its id).
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretString>,
    /// The item's filing and layout: folder, tags, favourite and custom-field sections.
    pub meta: ItemMeta,
    /// Earlier versions the item holds. They are never exported; the count is reported.
    pub versions_left_out: usize,
    /// Attached files by field name. No export here carries a file, so its key is not exported either.
    pub attachments_left_out: Vec<String>,
}

impl ExportItem {
    pub(crate) fn lost_files(&self) -> impl Iterator<Item = NotCarried> + '_ {
        self.attachments_left_out.iter().map(|field| NotCarried {
            item: self.title.clone(),
            field: field.clone(),
        })
    }
}

/// What an export left out. Names are item titles and field names, never values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ExportReport {
    pub items: usize,
    /// Earlier versions, which no export here carries.
    pub versions_left_out: usize,
    /// Attached files, which no export here carries, and fields the format has no place for.
    pub not_carried: Vec<NotCarried>,
}

/// One field of one item that an export could not carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotCarried {
    pub item: String,
    pub field: String,
}

/// Read every item out of an unlocked vault, secrets included (one `reveal` per secret field). Earlier versions are
/// not read; their count goes to `versions_left_out`. Attached files are named, not read. What the reserved agent
/// collection holds is the app's own record, not the owner's items: it stays in the vault. Fails with the vault's own error when it is locked.
pub fn collect_from_vault(vault: &Vault) -> Result<Vec<ExportItem>> {
    let names: HashMap<String, String> = vault
        .collections()?
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect();
    let mut out = Vec::new();
    for summary in vault.list()? {
        let collection = names.get(&summary.collection).cloned().unwrap_or_default();
        if collection == AGENT_COLLECTION {
            continue;
        }
        let mut secrets = BTreeMap::new();
        let (files, fields): (Vec<String>, Vec<String>) = summary
            .secret_fields
            .iter()
            .cloned()
            .partition(|name| name.starts_with(FIELD_PREFIX));
        for field in &fields {
            secrets.insert(field.clone(), vault.reveal(&summary.id, field)?);
        }
        let versions_left_out = vault.versions(&summary.id)?.len();
        out.push(ExportItem {
            collection,
            kind: summary.kind,
            title: summary.title,
            username: summary.username,
            origins: summary.origins,
            fields: summary.fields,
            secrets,
            meta: summary.meta,
            versions_left_out,
            attachments_left_out: files,
        });
    }
    Ok(out)
}

#[derive(Serialize)]
struct WireItem<'a> {
    collection: &'a str,
    kind: ItemKind,
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    origins: &'a [String],
    fields: &'a BTreeMap<String, String>,
    secrets: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "meta_is_plain")]
    meta: &'a ItemMeta,
}

fn meta_is_plain(meta: &&ItemMeta) -> bool {
    **meta == ItemMeta::default()
}

#[derive(Serialize)]
struct WireBody<'a> {
    items: Vec<WireItem<'a>>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    kdf: KdfParams,
    salt: String,
    nonce: String,
    ciphertext: String,
}

struct Counter(usize);

impl Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Serialises `value` into a buffer of exactly its size, so no growth leaves a copy of the plaintext behind.
pub(crate) fn json_exact<T: Serialize>(value: &T) -> Result<Zeroizing<Vec<u8>>> {
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value).map_err(|_| Error::Crypto("serialising items"))?;
    let mut out = Zeroizing::new(Vec::<u8>::with_capacity(counter.0));
    serde_json::to_writer(&mut *out, value).map_err(|_| Error::Crypto("serialising items"))?;
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|p| u8::from_str_radix(p, 16).ok())
        })
        .collect()
}

fn derive(passphrase: &str, salt: &[u8], kdf: KdfParams) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let params = Params::new(kdf.memory_kib, kdf.iterations, kdf.lanes, Some(KEY_LEN))
        .map_err(|_| Error::Crypto("key derivation parameters"))?;
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key[..])
        .map_err(|_| Error::Crypto("key derivation"))?;
    Ok(key)
}

/// The authenticated data: the format, the cost parameters and the salt. Changing any of them fails the open.
fn aad(kdf: KdfParams, salt: &[u8]) -> Vec<u8> {
    let mut out = Vec::from(EXPORT_FORMAT.as_bytes());
    out.push(0);
    out.extend_from_slice(&kdf.memory_kib.to_be_bytes());
    out.extend_from_slice(&kdf.iterations.to_be_bytes());
    out.extend_from_slice(&kdf.lanes.to_be_bytes());
    out.extend_from_slice(salt);
    out
}

/// Seal `items` under `passphrase`. The result is a JSON document that holds no plaintext.
pub fn export_encrypted(items: &[ExportItem], passphrase: &str, kdf: KdfParams) -> Result<Vec<u8>> {
    export_encrypted_reported(items, passphrase, kdf).map(|(sealed, _)| sealed)
}

/// As [`export_encrypted`], with the report of what was left out (earlier versions, counted, and attached files, named).
pub fn export_encrypted_reported(
    items: &[ExportItem],
    passphrase: &str,
    kdf: KdfParams,
) -> Result<(Vec<u8>, ExportReport)> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(Error::Invalid {
            what: "passphrase",
            reason: "must be at least 12 characters",
        });
    }
    kdf.validate()?;
    let body = WireBody {
        items: items
            .iter()
            .map(|i| WireItem {
                collection: &i.collection,
                meta: &i.meta,
                kind: i.kind,
                title: &i.title,
                username: i.username.as_deref(),
                origins: &i.origins,
                fields: &i.fields,
                secrets: i
                    .secrets
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.expose()))
                    .collect(),
            })
            .collect(),
    };
    // Size first, then write into a buffer of exactly that size, so no growth leaves plaintext behind.
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, &body).map_err(|_| Error::Crypto("serialising items"))?;
    let mut plaintext = Zeroizing::new(Vec::<u8>::with_capacity(counter.0));
    serde_json::to_writer(&mut *plaintext, &body)
        .map_err(|_| Error::Crypto("serialising items"))?;

    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut salt).map_err(|_| Error::Crypto("random source"))?;
    getrandom::fill(&mut nonce).map_err(|_| Error::Crypto("random source"))?;
    let key = derive(passphrase, &salt, kdf)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| Error::Crypto("cipher key"))?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &plaintext,
                aad: &aad(kdf, &salt),
            },
        )
        .map_err(|_| Error::Crypto("sealing"))?;
    let header = Header {
        format: EXPORT_FORMAT.to_string(),
        kdf,
        salt: hex(&salt),
        nonce: hex(&nonce),
        ciphertext: hex(&sealed),
    };
    let sealed_json =
        serde_json::to_vec_pretty(&header).map_err(|_| Error::Crypto("serialising header"))?;
    let report = ExportReport {
        items: items.len(),
        versions_left_out: items.iter().map(|i| i.versions_left_out).sum(),
        not_carried: items.iter().flat_map(ExportItem::lost_files).collect(),
    };
    Ok((sealed_json, report))
}

/// Open an export made by `export_encrypted` and return its items as an `ImportBatch` (a restore, or a move to another vault).
pub fn import_encrypted_export(
    bytes: &[u8],
    passphrase: &str,
    limits: &Limits,
) -> Result<ImportBatch> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let header: Header = serde_json::from_slice(bytes).map_err(|e| {
        Error::format(
            format!("line {} column {}", e.line(), e.column()),
            "not a sealed vault export header",
        )
    })?;
    if header.format != EXPORT_FORMAT {
        return Err(Error::Unsupported(
            "an export format version this build does not read",
        ));
    }
    header.kdf.validate()?;
    if header.kdf.memory_kib > MAX_IMPORT_MEMORY_KIB {
        return Err(Error::Invalid {
            what: "export",
            reason: "asks for more key-derivation memory than an import allows",
        });
    }
    let salt = unhex(&header.salt)
        .filter(|s| s.len() == SALT_LEN)
        .ok_or_else(|| Error::format("header", "salt"))?;
    let nonce: [u8; NONCE_LEN] = unhex(&header.nonce)
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| Error::format("header", "nonce"))?;
    let sealed = unhex(&header.ciphertext).ok_or_else(|| Error::format("header", "ciphertext"))?;
    let key = derive(passphrase, &salt, header.kdf)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| Error::Open)?;
    let plaintext = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &sealed,
                aad: &aad(header.kdf, &salt),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Open)?;
    batch_from_plaintext(&plaintext, limits)
}

fn batch_from_plaintext(plaintext: &[u8], limits: &Limits) -> Result<ImportBatch> {
    let json = parse_json(plaintext, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("export body", "the body is not a JSON object"))?;
    let items = root
        .arr("items")
        .ok_or_else(|| Error::format("export body", "there is no `items` list"))?;
    let mut c = Collector::new(SourceFormat::RightPassExport, *limits);
    for left in root.leftover("body key ") {
        c.note(format!("{left} is not read"));
    }
    for (n, item) in items.iter().enumerate() {
        let record = format!("item {}", n + 1);
        let Some(mut w) = Walk::new(item) else {
            c.reject(
                "unknown",
                source_ref(&record, ""),
                "the item is not a JSON object",
            )?;
            continue;
        };
        let title = w.text("title").unwrap_or("").to_string();
        let kind = w
            .text("kind")
            .and_then(|k| serde_json::from_value::<ItemKind>(Value::String(k.to_string())).ok());
        let Some(kind) = kind else {
            c.reject(
                "unknown",
                source_ref(&record, &title),
                "the item kind is not one this build knows",
            )?;
            continue;
        };
        let mut work = Work::new(&record, &title, kind);
        work.folder = w.text("collection").map(str::to_string);
        work.username = w.text("username").map(str::to_string);
        if let Some(origins) = w.arr("origins") {
            for o in origins {
                match o.as_str() {
                    Some(text) => work.origins.push(text.to_string()),
                    None => work.unmapped("origins (non-text entry)"),
                }
            }
        }
        if let Some(fields) = w.obj("fields").and_then(Value::as_object) {
            for (k, v) in fields {
                match v.as_str() {
                    Some(text) => work.field(k, text),
                    None => work.unmapped(format!("fields.{k}")),
                }
            }
        }
        if let Some(secrets) = w.obj("secrets").and_then(Value::as_object) {
            for (k, v) in secrets {
                match v.as_str() {
                    Some(text) => work.secret(k, text),
                    None => work.unmapped(format!("secrets.{k}")),
                }
            }
        }
        if let Some(meta) = w.obj("meta") {
            match serde_json::from_value::<ItemMeta>(meta.clone()) {
                Ok(meta) => work.meta = meta,
                Err(_) => work.unmapped("meta"),
            }
        }
        work.unmapped_all(w.leftover(""));
        c.accept(work)?;
    }
    Ok(c.finish())
}

/// Proof, at the call site, that the caller means to produce plaintext. Its only constructor is named for what it does.
pub struct PlaintextAck(());

impl PlaintextAck {
    /// DANGEROUS. Constructing this and passing it to `plaintext_csv_for_migration` produces a file in which every
    /// password, card number and note of the vault is readable by anything that can read the file.
    pub fn i_understand_this_writes_every_secret_unencrypted() -> PlaintextAck {
        PlaintextAck(())
    }
}

const CSV_HEADER: &str =
    "title,type,collection,url,username,password,totp_seed,note,other_secrets_json,fields_json\n";

fn bytes_cell(text: &[u8]) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(text.to_vec())
}

/// The secrets that have no column of their own, as a JSON object. Written into an exactly sized buffer.
fn other_secrets_json(item: &ExportItem) -> Result<Zeroizing<Vec<u8>>> {
    const OWN: [&str; 3] = ["password", "totp_seed", "note"];
    let rest: Vec<(&String, &SecretString)> = item
        .secrets
        .iter()
        .filter(|(k, _)| !OWN.contains(&k.as_str()))
        .collect();
    if rest.is_empty() {
        return Ok(Zeroizing::new(Vec::new()));
    }
    // JSON escaping grows a byte by at most six (`\u00XX`), plus quotes, colon and comma.
    let cap = 2 + rest
        .iter()
        .map(|(k, v)| k.len() * 6 + v.len() * 6 + 6)
        .sum::<usize>();
    let mut out = Zeroizing::new(Vec::<u8>::with_capacity(cap));
    out.push(b'{');
    for (i, (k, v)) in rest.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        serde_json::to_writer(&mut *out, k.as_str()).map_err(|_| Error::Crypto("csv cell"))?;
        out.push(b':');
        serde_json::to_writer(&mut *out, v.expose()).map_err(|_| Error::Crypto("csv cell"))?;
    }
    out.push(b'}');
    Ok(out)
}

/// DANGEROUS: every secret of every item, in plaintext CSV, for moving to another password manager.
///
/// * Nothing here writes a file. The bytes are returned in a zeroizing buffer; the caller owns where they go, and
///   the migration procedure requires an encrypted, unsynced volume and destruction afterwards.
/// * Values are not altered for spreadsheets. A cell that begins with `=`, `+`, `-` or `@` is written as it is, so do not
///   open the file in a spreadsheet.
/// * Attached files are not carried: `ExportItem::attachments_left_out` names them.
/// * Columns: title, type, collection, url (the origins, space separated), username, password, totp_seed, note,
///   other_secrets_json (every other secret by name), fields_json (the non-secret fields).
pub fn plaintext_csv_for_migration(
    items: &[ExportItem],
    _acknowledged: PlaintextAck,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut rows: Vec<Vec<Zeroizing<Vec<u8>>>> = Vec::with_capacity(items.len());
    for item in items {
        let secret = |name: &str| -> Zeroizing<Vec<u8>> {
            item.secrets
                .get(name)
                .map(|s| bytes_cell(s.expose().as_bytes()))
                .unwrap_or_else(|| Zeroizing::new(Vec::new()))
        };
        let fields = if item.fields.is_empty() {
            Zeroizing::new(Vec::new())
        } else {
            Zeroizing::new(serde_json::to_vec(&item.fields).map_err(|_| Error::Crypto("csv cell"))?)
        };
        rows.push(vec![
            bytes_cell(item.title.as_bytes()),
            bytes_cell(kind_key(item.kind).as_bytes()),
            bytes_cell(item.collection.as_bytes()),
            bytes_cell(item.origins.join(" ").as_bytes()),
            bytes_cell(item.username.as_deref().unwrap_or("").as_bytes()),
            secret("password"),
            secret("totp_seed"),
            secret("note"),
            other_secrets_json(item)?,
            fields,
        ]);
    }
    let cap = CSV_HEADER.len()
        + rows
            .iter()
            .map(|r| r.iter().map(|c| c.len() * 2 + 3).sum::<usize>() + 1)
            .sum::<usize>();
    let mut out = Zeroizing::new(Vec::<u8>::with_capacity(cap));
    out.extend_from_slice(CSV_HEADER.as_bytes());
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.push(b'"');
            for &b in cell.iter() {
                if b == b'"' {
                    out.push(b'"');
                }
                out.push(b);
            }
            out.push(b'"');
        }
        out.push(b'\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::{CustomField, FieldKind, ItemDraft, Section};

    const PASSPHRASE: &str = "a passphrase of twelve or more";
    const KINDS: [ItemKind; 9] = [
        ItemKind::Login,
        ItemKind::Passkey,
        ItemKind::ApiCredential,
        ItemKind::SshKey,
        ItemKind::Card,
        ItemKind::Note,
        ItemKind::Identity,
        ItemKind::Password,
        ItemKind::Record,
    ];

    fn draft(collection: &str, kind: ItemKind, title: &str) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind,
            title: title.to_string(),
            username: Some("ada".to_string()),
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([(
                "password".to_string(),
                SecretString::new("pw-one-7".to_string()),
            )]),
            meta: None,
            keep_history: true,
        }
    }

    fn vault() -> Result<(Vault, String)> {
        let vault = Vault::create_in_memory(
            "correct horse battery staple",
            "Personal",
            KdfParams::minimum(),
        )?;
        let collection = vault.collections()?.remove(0).id;
        Ok((vault, collection))
    }

    #[test]
    fn every_kind_custom_field_and_meta_survive_the_sealed_export() -> Result<()> {
        let (mut vault, collection) = vault()?;
        for kind in KINDS {
            vault.save(draft(&collection, kind, &format!("{kind:?}")), 10)?;
        }
        let mut bank = draft(&collection, ItemKind::Login, "Bank");
        bank.secrets.insert(
            "x.pin_code".to_string(),
            SecretString::new("4321-custom".to_string()),
        );
        bank.meta = Some(ItemMeta {
            folder: Some("Finance".to_string()),
            tags: vec!["money".to_string()],
            sections: vec![Section {
                title: "Extra".to_string(),
                fields: vec![CustomField {
                    id: "pin_code".to_string(),
                    label: "PIN".to_string(),
                    kind: FieldKind::Secret,
                    sensitive: true,
                }],
            }],
            ..ItemMeta::default()
        });
        vault.save(bank, 10)?;
        let first = vault.save(draft(&collection, ItemKind::Note, "Edited"), 10)?;
        let mut second = draft(&collection, ItemKind::Note, "Edited");
        second.id = Some(first.id);
        for value in second.secrets.values_mut() {
            *value = SecretString::new("edited".to_string());
        }
        vault.save(second, 20)?;

        let mut filed = draft(&collection, ItemKind::Note, "Filed");
        let key = SecretString::new("file-key-9".to_string());
        filed.secrets.insert("attachment.f1".to_string(), key);
        vault.save(filed, 10)?;

        let items = collect_from_vault(&vault)?;
        let ack = PlaintextAck::i_understand_this_writes_every_secret_unencrypted();
        let csv = plaintext_csv_for_migration(&items, ack)?;
        assert!(!csv.windows(10).any(|w| w == b"file-key-9"));
        let (sealed, report) = export_encrypted_reported(&items, PASSPHRASE, KdfParams::minimum())?;
        assert_eq!(report.items, KINDS.len() + 3);
        assert_eq!(report.versions_left_out, 1);
        assert_eq!(report.not_carried.len(), 1);
        assert_eq!(
            report.not_carried.first().map(|n| n.field.as_str()),
            Some("attachment.f1")
        );

        let back = import_encrypted_export(&sealed, PASSPHRASE, &Limits::default())?;
        assert_eq!(back.items.len(), KINDS.len() + 3);
        for kind in KINDS {
            assert!(
                back.items.iter().any(|item| item.kind == kind),
                "{kind:?} did not come back"
            );
        }
        let bank = back.items.iter().find(|item| item.title == "Bank");
        assert_eq!(
            bank.and_then(|b| b.secrets.get("x.pin_code"))
                .map(|s| s.expose()),
            Some("4321-custom")
        );
        assert_eq!(bank.and_then(|b| b.meta.folder.as_deref()), Some("Finance"));
        assert_eq!(
            bank.map(|b| b.meta.tags.clone()),
            Some(vec!["money".to_string()])
        );
        let section = bank.and_then(|b| b.meta.sections.first());
        assert_eq!(section.map(|s| s.title.as_str()), Some("Extra"));
        let pin = section.and_then(|s| s.fields.first());
        assert_eq!(pin.map(|f| f.id.as_str()), Some("pin_code"));
        assert_eq!(pin.map(|f| f.label.as_str()), Some("PIN"));
        assert_eq!(pin.map(|f| f.sensitive), Some(true));
        Ok(())
    }

    #[test]
    fn the_agent_collection_neither_leaves_nor_comes_back() -> Result<()> {
        let (mut vault, collection) = vault()?;
        let hidden = vault.add_collection(AGENT_COLLECTION)?.id;
        vault.save(draft(&collection, ItemKind::Login, "Mine"), 10)?;
        vault.save(draft(&hidden, ItemKind::Note, "Agent record"), 10)?;
        let mut items = collect_from_vault(&vault)?;
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Mine"]);
        // An older export carried them: they are left in the file.
        for item in &mut items {
            item.collection = AGENT_COLLECTION.to_string();
        }
        let (sealed, _) = export_encrypted_reported(&items, PASSPHRASE, KdfParams::minimum())?;
        let ack = PlaintextAck::i_understand_this_writes_every_secret_unencrypted();
        let (cxf, _) = crate::to_cxf(&items, "ward.example", ack)?;
        for back in [
            import_encrypted_export(&sealed, PASSPHRASE, &Limits::default())?,
            crate::import(
                SourceFormat::CredentialExchangeJson,
                &cxf,
                &Limits::default(),
            )?,
        ] {
            assert!(back.items.is_empty());
            assert!(back.report.totals_reconcile);
            let told = |note: &String| note.contains("agent records");
            assert_eq!(back.report.notes.iter().filter(|n| told(n)).count(), 1);
        }
        Ok(())
    }

    #[test]
    fn a_short_passphrase_and_a_wrong_one_are_refused() -> Result<()> {
        let (mut vault, collection) = vault()?;
        vault.save(draft(&collection, ItemKind::Login, "Example"), 10)?;
        let items = collect_from_vault(&vault)?;
        assert!(matches!(
            export_encrypted(&items, "too short", KdfParams::minimum()),
            Err(Error::Invalid { .. })
        ));
        let sealed = export_encrypted(&items, PASSPHRASE, KdfParams::minimum())?;
        assert!(matches!(
            import_encrypted_export(&sealed, "another passphrase, wrong", &Limits::default()),
            Err(Error::Open)
        ));
        Ok(())
    }
}
