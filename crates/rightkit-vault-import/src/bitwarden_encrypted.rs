//! Bitwarden's password-protected JSON export. Its `data` field is an AES-256-CBC and HMAC-SHA256 string (`2.iv|ct|mac`,
//! base64 parts). The password gives a key through PBKDF2-SHA256 or Argon2id, with bounded parameters; HKDF-expand
//! splits that key into an encryption key and a MAC key. The MAC is checked before any decryption, so a wrong password
//! and an altered file give the same refusal. An export restricted to one account has no salt or KDF and is refused by
//! name. The decrypted document is read by the unencrypted Bitwarden JSON reader.

use aes::Aes256;
use argon2::{Algorithm, Argon2, Params, Version};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use pbkdf2::pbkdf2_hmac;
use rightkit_password_vault::SecretString;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::bitwarden::import_json;
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};
use crate::walk::{parse_json, Walk};

const PBKDF2_MIN_ITERATIONS: u32 = 100_000;
const PBKDF2_MAX_ITERATIONS: u32 = 10_000_000;
const ARGON2_MIN_MEMORY_MIB: u32 = 15;
const ARGON2_MAX_MEMORY_MIB: u32 = 1024;
const ARGON2_MIN_ITERATIONS: u32 = 2;
const ARGON2_MAX_ITERATIONS: u32 = 10;
const ARGON2_MAX_PARALLELISM: u32 = 16;
const SALT_MAX_BYTES: usize = 1024;
const KEY_LEN: usize = 32;
const IV_LEN: usize = 16;
const TAG_LEN: usize = 32;

/// The key derivation an export names, with its parameters as the file gives them.
#[derive(Clone, Copy)]
enum Kdf {
    Pbkdf2 {
        iterations: u32,
    },
    Argon2id {
        memory_mib: u32,
        iterations: u32,
        parallelism: u32,
    },
}

/// The three parts of an AES-256-CBC HMAC-SHA256 string, decoded.
struct Sealed {
    iv: Vec<u8>,
    ciphertext: Vec<u8>,
    mac: Vec<u8>,
}

/// Read a password-protected Bitwarden JSON export with `password`.
pub(crate) fn import(
    bytes: &[u8],
    password: Option<&SecretString>,
    limits: &Limits,
) -> Result<ImportBatch> {
    let password = password.ok_or(Error::Invalid {
        what: "password",
        reason: "this Bitwarden export is password protected: a password is needed",
    })?;
    if password.is_empty() {
        return Err(Error::Invalid {
            what: "password",
            reason: "the password is empty",
        });
    }
    let json = parse_json(bytes, limits)?;
    let mut root = Walk::new(&json.0)
        .ok_or_else(|| Error::format("line 1", "the top level is not a JSON object"))?;
    if !matches!(root.raw("encrypted"), Some(Value::Bool(true))) {
        return Err(Error::format(
            "line 1",
            "this is not an encrypted Bitwarden export: import it as Bitwarden JSON",
        ));
    }
    let salt = root.text("salt").map(str::to_string);
    let kdf_type = root.scalar("kdfType");
    if salt.is_none() && kdf_type.is_none() {
        return Err(Error::Unsupported(
            "this Bitwarden export is restricted to one account; export it again with a password to import it",
        ));
    }
    let kdf = match kdf_type.as_deref() {
        Some("0") => Kdf::Pbkdf2 {
            iterations: number(root.scalar("kdfIterations"))?,
        },
        Some("1") => Kdf::Argon2id {
            memory_mib: number(root.scalar("kdfMemory"))?,
            iterations: number(root.scalar("kdfIterations"))?,
            parallelism: number(root.scalar("kdfParallelism"))?,
        },
        _ => {
            return Err(Error::format(
                "kdfType",
                "the key derivation is neither PBKDF2 nor Argon2id",
            ))
        }
    };
    let salt = salt.ok_or_else(|| Error::format("salt", "the salt is missing"))?;
    if salt.is_empty() || salt.len() > SALT_MAX_BYTES {
        return Err(Error::format(
            "salt",
            "the salt length is outside the accepted range",
        ));
    }
    let data = root
        .text("data")
        .ok_or_else(|| Error::format("data", "the encrypted data is missing"))?
        .to_string();
    let has_check = root.has_data("encKeyValidation_DO_NOT_EDIT");
    root.skip(&[
        "encrypted",
        "passwordProtected",
        "encKeyValidation_DO_NOT_EDIT",
    ]);

    let sealed = parse_sealed(&data, limits)?;
    check_kdf(kdf)?;
    let master = derive(password.expose(), salt.as_bytes(), kdf)?;
    let (enc_key, mac_key) = stretch(master.as_slice())?;
    verify_mac(mac_key.as_slice(), &sealed)?;
    let plain = decrypt(enc_key.as_slice(), &sealed, limits)?;

    let mut batch = import_json(&plain, limits)?;
    batch.report.format = SourceFormat::BitwardenEncryptedJson.as_str().to_string();
    if has_check {
        batch.report.notes.push(
            "The encKeyValidation field is not checked: the MAC over the data is.".to_string(),
        );
    }
    for key in root.leftover("") {
        batch
            .report
            .notes
            .push(format!("top-level key `{key}` is not read"));
    }
    Ok(batch)
}

/// A key-derivation value as a number. A missing or non-numeric parameter is refused.
fn number(value: Option<String>) -> Result<u32> {
    value
        .as_deref()
        .and_then(|text| text.parse::<u32>().ok())
        .ok_or_else(|| {
            Error::format(
                "key derivation",
                "a parameter is missing or is not a whole number",
            )
        })
}

/// The parameter ranges the reader accepts. Anything outside them is refused before any key is derived.
fn check_kdf(kdf: Kdf) -> Result<()> {
    let accepted = match kdf {
        Kdf::Pbkdf2 { iterations } => {
            (PBKDF2_MIN_ITERATIONS..=PBKDF2_MAX_ITERATIONS).contains(&iterations)
        }
        Kdf::Argon2id {
            memory_mib,
            iterations,
            parallelism,
        } => {
            (ARGON2_MIN_MEMORY_MIB..=ARGON2_MAX_MEMORY_MIB).contains(&memory_mib)
                && (ARGON2_MIN_ITERATIONS..=ARGON2_MAX_ITERATIONS).contains(&iterations)
                && (1..=ARGON2_MAX_PARALLELISM).contains(&parallelism)
        }
    };
    if accepted {
        Ok(())
    } else {
        Err(Error::Invalid {
            what: "key derivation",
            reason: "a parameter is outside the accepted range",
        })
    }
}

/// Split and decode `2.iv|ct|mac`. Lengths are checked: a 16-byte IV, a 32-byte MAC and a whole number of blocks.
fn parse_sealed(text: &str, limits: &Limits) -> Result<Sealed> {
    let body = text
        .strip_prefix("2.")
        .ok_or_else(|| Error::format("data", "not an AES-256-CBC HMAC-SHA256 string (type 2)"))?;
    let parts: Vec<&str> = body.split('|').collect();
    let [iv, ciphertext, mac] = parts.as_slice() else {
        return Err(Error::format(
            "data",
            "the string does not have three parts",
        ));
    };
    let iv = base64_decode(iv)
        .filter(|v| v.len() == IV_LEN)
        .ok_or_else(|| Error::format("data", "the IV is not 16 bytes of base64"))?;
    let ciphertext = base64_decode(ciphertext)
        .filter(|v| !v.is_empty() && v.len() % IV_LEN == 0 && v.len() <= limits.max_bytes)
        .ok_or_else(|| Error::format("data", "the ciphertext is not whole blocks of base64"))?;
    let mac = base64_decode(mac)
        .filter(|v| v.len() == TAG_LEN)
        .ok_or_else(|| Error::format("data", "the MAC is not 32 bytes of base64"))?;
    Ok(Sealed {
        iv,
        ciphertext,
        mac,
    })
}

/// The 32-byte master key from the password, the salt and the export's key derivation.
fn derive(password: &str, salt: &[u8], kdf: Kdf) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    match kdf {
        Kdf::Pbkdf2 { iterations } => {
            pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, key.as_mut_slice());
        }
        Kdf::Argon2id {
            memory_mib,
            iterations,
            parallelism,
        } => {
            let params = Params::new(memory_mib * 1024, iterations, parallelism, Some(KEY_LEN))
                .map_err(|_| Error::Invalid {
                    what: "key derivation",
                    reason: "the Argon2id parameters are not valid",
                })?;
            let salt_digest = Sha256::digest(salt);
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                .hash_password_into(password.as_bytes(), &salt_digest, key.as_mut_slice())
                .map_err(|_| Error::Crypto("argon2id key derivation"))?;
        }
    }
    Ok(key)
}

type HalfKey = Zeroizing<[u8; KEY_LEN]>;

/// HKDF-expand of the master key into the encryption key and the MAC key.
fn stretch(master: &[u8]) -> Result<(HalfKey, HalfKey)> {
    let hkdf = Hkdf::<Sha256>::from_prk(master).map_err(|_| Error::Crypto("key stretch"))?;
    let mut enc = Zeroizing::new([0u8; KEY_LEN]);
    let mut mac = Zeroizing::new([0u8; KEY_LEN]);
    hkdf.expand(b"enc", enc.as_mut_slice())
        .map_err(|_| Error::Crypto("key stretch"))?;
    hkdf.expand(b"mac", mac.as_mut_slice())
        .map_err(|_| Error::Crypto("key stretch"))?;
    Ok((enc, mac))
}

/// HMAC-SHA256 over the IV and the ciphertext, checked in constant time, before anything is decrypted.
fn verify_mac(mac_key: &[u8], sealed: &Sealed) -> Result<()> {
    let mut mac = Hmac::<Sha256>::new_from_slice(mac_key).map_err(|_| Error::Crypto("mac key"))?;
    mac.update(&sealed.iv);
    mac.update(&sealed.ciphertext);
    mac.verify_slice(&sealed.mac).map_err(|_| Error::Open)
}

/// AES-256-CBC decryption with PKCS#7 padding. The output is bounded by `limits.max_bytes`.
fn decrypt(enc_key: &[u8], sealed: &Sealed, limits: &Limits) -> Result<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(sealed.ciphertext.clone());
    let plain = {
        let decryptor = cbc::Decryptor::<Aes256>::new_from_slices(enc_key, &sealed.iv)
            .map_err(|_| Error::Crypto("cipher key"))?;
        let out = decryptor
            .decrypt_padded::<Pkcs7>(buf.as_mut_slice())
            .map_err(|_| Error::Open)?;
        Zeroizing::new(out.to_vec())
    };
    if plain.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    Ok(plain)
}

/// Standard base64 with optional padding. Any other character, or a length that cannot be base64, gives `None`.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let body = text.trim_end_matches('=');
    if text.len() - body.len() > 2 || body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4 + 1);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for byte in body.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ImportedItem;
    use cbc::cipher::BlockModeEncrypt;

    const PLAIN_JSON: &str = r#"{"encrypted":false,"folders":[{"id":"f1","name":"Work"}],"items":[{"id":"i1","folderId":"f1","type":1,"name":"Example","notes":null,"favorite":false,"login":{"username":"ada","password":"correct-horse-42","totp":null,"uris":[{"uri":"https://example.com","match":null}]}}]}"#;

    fn limits() -> Limits {
        Limits::default()
    }

    fn base64_encode(data: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let mut n: u32 = 0;
            for (i, byte) in chunk.iter().enumerate() {
                n |= u32::from(*byte) << (16 - 8 * i as u32);
            }
            for i in 0..4u32 {
                if i as usize <= chunk.len() {
                    let idx = ((n >> (18 - 6 * i)) & 63) as usize;
                    out.push(char::from(ALPHABET.get(idx).copied().unwrap_or(b'=')));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// Seal `plain` the way the export does, with the reader's own key derivation and stretch.
    fn seal(password: &str, plain: &[u8], salt: &str, kdf: Kdf) -> Result<String> {
        let iv = [7u8; IV_LEN];
        let master = derive(password, salt.as_bytes(), kdf)?;
        let (enc_key, mac_key) = stretch(master.as_slice())?;
        let mut buf = plain.to_vec();
        buf.resize(plain.len() + IV_LEN, 0);
        let ct_len = {
            let encryptor = cbc::Encryptor::<Aes256>::new_from_slices(enc_key.as_slice(), &iv)
                .map_err(|_| Error::Crypto("test cipher key"))?;
            encryptor
                .encrypt_padded::<Pkcs7>(&mut buf, plain.len())
                .map_err(|_| Error::Crypto("test padding"))?
                .len()
        };
        buf.truncate(ct_len);
        let mut mac = Hmac::<Sha256>::new_from_slice(mac_key.as_slice())
            .map_err(|_| Error::Crypto("test mac key"))?;
        mac.update(&iv);
        mac.update(&buf);
        let tag = mac.finalize().into_bytes();
        Ok(format!(
            "2.{}|{}|{}",
            base64_encode(&iv),
            base64_encode(&buf),
            base64_encode(&tag)
        ))
    }

    fn export_with(data: &str, kdf: Kdf, salt: &str) -> Vec<u8> {
        let (kdf_type, iterations, memory, parallelism) = match kdf {
            Kdf::Pbkdf2 { iterations } => (0, iterations, 0, 0),
            Kdf::Argon2id {
                memory_mib,
                iterations,
                parallelism,
            } => (1, iterations, memory_mib, parallelism),
        };
        serde_json::json!({
            "encrypted": true,
            "passwordProtected": true,
            "salt": salt,
            "kdfType": kdf_type,
            "kdfIterations": iterations,
            "kdfMemory": memory,
            "kdfParallelism": parallelism,
            "encKeyValidation_DO_NOT_EDIT": "2.AAAAAAAAAAAAAAAAAAAAAA==|AAAA|AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "data": data,
        })
        .to_string()
        .into_bytes()
    }

    fn export(password: &str, kdf: Kdf) -> Result<Vec<u8>> {
        let data = seal(password, PLAIN_JSON.as_bytes(), "user@example.com", kdf)?;
        Ok(export_with(&data, kdf, "user@example.com"))
    }

    fn titled<'a>(batch: &'a ImportBatch, title: &str) -> Option<&'a ImportedItem> {
        batch.items.iter().find(|i| i.title == title)
    }

    #[test]
    fn a_pbkdf2_export_opens_with_its_password() -> Result<()> {
        let bytes = export(
            "correct-horse",
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
        )?;
        let password = SecretString::new("correct-horse".to_string());
        let batch = import(&bytes, Some(&password), &limits())?;
        assert_eq!(batch.report.format, "bitwarden_encrypted_json");
        assert_eq!(batch.items.len(), 1);
        assert!(batch.report.totals_reconcile);
        let item = titled(&batch, "Example").ok_or(Error::Invalid {
            what: "test item",
            reason: "Example is missing",
        })?;
        assert_eq!(item.username.as_deref(), Some("ada"));
        assert_eq!(item.folder.as_deref(), Some("Work"));
        assert_eq!(
            item.secrets.get("password").map(|s| s.expose()),
            Some("correct-horse-42")
        );
        Ok(())
    }

    #[test]
    fn an_argon2id_export_opens_with_its_password() -> Result<()> {
        let kdf = Kdf::Argon2id {
            memory_mib: 15,
            iterations: 2,
            parallelism: 1,
        };
        let bytes = export("correct-horse", kdf)?;
        let password = SecretString::new("correct-horse".to_string());
        let batch = import(&bytes, Some(&password), &limits())?;
        assert_eq!(batch.items.len(), 1);
        Ok(())
    }

    #[test]
    fn a_wrong_password_is_refused_as_a_failed_open() -> Result<()> {
        let bytes = export(
            "correct-horse",
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
        )?;
        let wrong = SecretString::new("wrong-horse".to_string());
        let refused = import(&bytes, Some(&wrong), &limits());
        assert!(matches!(refused, Err(Error::Open)));
        Ok(())
    }

    #[test]
    fn an_altered_ciphertext_fails_the_mac_before_decryption() -> Result<()> {
        let data = seal(
            "correct-horse",
            PLAIN_JSON.as_bytes(),
            "user@example.com",
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
        )?;
        let altered = data.replacen("2.B", "2.C", 1);
        let bytes = export_with(
            &altered,
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
            "user@example.com",
        );
        let password = SecretString::new("correct-horse".to_string());
        let refused = import(&bytes, Some(&password), &limits());
        assert!(matches!(refused, Err(Error::Open)));
        Ok(())
    }

    #[test]
    fn a_data_string_that_is_not_a_type_2_seal_is_malformed() -> Result<()> {
        let password = SecretString::new("correct-horse".to_string());
        let kdf = Kdf::Pbkdf2 {
            iterations: 100_000,
        };
        let wrong_type = export_with("0.AAAA|AAAA|AAAA", kdf, "user@example.com");
        assert!(matches!(
            import(&wrong_type, Some(&password), &limits()),
            Err(Error::Format { .. })
        ));
        let two_parts = export_with("2.AAAAAAAAAAAAAAAAAAAAAA==|AAAA", kdf, "user@example.com");
        assert!(matches!(
            import(&two_parts, Some(&password), &limits()),
            Err(Error::Format { .. })
        ));
        assert!(matches!(
            import(b"{\"encrypted\": true, ", Some(&password), &limits()),
            Err(Error::Format { .. })
        ));
        Ok(())
    }

    #[test]
    fn an_export_without_an_encrypted_flag_is_not_read_as_encrypted() -> Result<()> {
        let password = SecretString::new("correct-horse".to_string());
        let refused = import(
            br#"{"encrypted": false, "items": []}"#,
            Some(&password),
            &limits(),
        );
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn an_account_restricted_export_is_refused_by_name() -> Result<()> {
        let text = r#"{"encrypted": true, "encKeyValidation_DO_NOT_EDIT": "2.AAAA|AAAA|AAAA", "data": "2.AAAA|AAAA|AAAA"}"#;
        let password = SecretString::new("correct-horse".to_string());
        let refused = import(text.as_bytes(), Some(&password), &limits());
        assert!(matches!(refused, Err(Error::Unsupported(_))));
        Ok(())
    }

    #[test]
    fn a_password_is_needed_and_must_not_be_empty() -> Result<()> {
        let bytes = export(
            "correct-horse",
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
        )?;
        assert!(matches!(
            import(&bytes, None, &limits()),
            Err(Error::Invalid { .. })
        ));
        let empty = SecretString::new(String::new());
        assert!(matches!(
            import(&bytes, Some(&empty), &limits()),
            Err(Error::Invalid { .. })
        ));
        Ok(())
    }

    #[test]
    fn a_key_derivation_outside_the_bounds_is_refused_before_any_key_is_derived() -> Result<()> {
        let kdf = Kdf::Pbkdf2 { iterations: 1000 };
        let data = seal(
            "correct-horse",
            PLAIN_JSON.as_bytes(),
            "user@example.com",
            kdf,
        )?;
        let bytes = export_with(&data, kdf, "user@example.com");
        let password = SecretString::new("correct-horse".to_string());
        let refused = import(&bytes, Some(&password), &limits());
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused() -> Result<()> {
        let bytes = export(
            "correct-horse",
            Kdf::Pbkdf2 {
                iterations: 100_000,
            },
        )?;
        let password = SecretString::new("correct-horse".to_string());
        let small = Limits {
            max_bytes: 64,
            ..Limits::default()
        };
        let refused = import(&bytes, Some(&password), &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
