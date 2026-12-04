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
use rightkit_password_vault::{ItemKind, KdfParams, SecretString, Vault};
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
}

/// Read every item out of an unlocked vault, secrets included (one `reveal` per secret field). Fails with the vault's
/// own error when it is locked.
pub fn collect_from_vault(vault: &Vault) -> Result<Vec<ExportItem>> {
    let names: HashMap<String, String> = vault
        .collections()?
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect();
    let mut out = Vec::new();
    for summary in vault.list()? {
        let mut secrets = BTreeMap::new();
        for field in &summary.secret_fields {
            secrets.insert(field.clone(), vault.reveal(&summary.id, field)?);
        }
        out.push(ExportItem {
            collection: names.get(&summary.collection).cloned().unwrap_or_default(),
            kind: summary.kind,
            title: summary.title,
            username: summary.username,
            origins: summary.origins,
            fields: summary.fields,
            secrets,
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
    serde_json::to_vec_pretty(&header).map_err(|_| Error::Crypto("serialising header"))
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
            "not a RightPass export header",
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
