//! The public vault header an enrollment bundle carries, and small byte helpers. The bundle itself is [`crate::enroll`].
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

/// The XChaCha20-Poly1305 nonce length of a wrapped key envelope (`n` in the vault header).
const NONCE_LEN: usize = 24;
/// The vault file format the header carries (`VAULT_FORMAT` in `rightkit-vault-wasm`).
const VAULT_FORMAT: &str = "rightkit-password-vault/2";
/// The longest sealed bundle either side accepts (`MAX_BUNDLE_BYTES`).
pub const MAX_BUNDLE_BYTES: usize = 64 * 1024;
/// The longest offer either side accepts (`MAX_OFFER_BYTES`).
pub const MAX_OFFER_BYTES: usize = 4096;
/// The most roster entries a bundle may carry (`MAX_ROSTER_ENTRIES`).
pub const MAX_ROSTER_ENTRIES: usize = 4096;
/// A wrapped 32-byte key: the key and the 16-byte tag.
const WRAPPED_KEY_BYTES: usize = 48;
const SALT_BYTES: usize = 16;

// ---- small byte helpers -----------------------------------------------------------------------------------------

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
    out
}

/// Lower-case hex only: `from_str_radix` alone would also take upper case and a leading `+`.
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let lower = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !lower || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect()
}

pub fn hex_array<const N: usize>(text: &str) -> Option<[u8; N]> {
    hex_decode(text).and_then(|bytes| <[u8; N]>::try_from(bytes).ok())
}

/// Comparison that does not stop at the first differing byte. Lengths are public.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn random_array<const N: usize>() -> Result<[u8; N], &'static str> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| "the system random source failed")?;
    Ok(out)
}

/// A 16-byte pairing nonce: lower-case hex (the web form) or an array of sixteen numbers (what the crate writes).
pub fn nonce16(value: &Value) -> Option<[u8; 16]> {
    match value {
        Value::String(hex) => hex_array(hex),
        Value::Array(items) => {
            let bytes: Vec<u8> = items
                .iter()
                .map(|n| n.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect::<Option<Vec<u8>>>()?;
            <[u8; 16]>::try_from(bytes).ok()
        }
        _ => None,
    }
}

/// Whether a device encryption key can take part in the key agreement: a low-order point gives an all-zero shared
/// secret for any private key, and `seal_bundle` refuses it. Asked before a device is enrolled, so the bundle that
/// follows cannot fail for this reason.
pub fn usable_enc_key(key: &[u8; 32]) -> bool {
    StaticSecret::from([1u8; 32])
        .diffie_hellman(&PublicKey::from(*key))
        .was_contributory()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

// ---- the vault header ---------------------------------------------------------------------------------------------

/// The public part of a vault file: everything the new device needs, with the root key still wrapped under the
/// password and Secret Key. `HeaderWire` in `rightkit-vault-wasm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub vault_id: String,
    memory_kib: u32,
    iterations: u32,
    lanes: u32,
    salt_hex: String,
    root_n: String,
    root_c: String,
}

/// An object with exactly these keys (the wasm wire types deny unknown fields).
fn exactly<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Map<String, Value>> {
    let map = value.as_object()?;
    (map.len() == keys.len() && keys.iter().all(|k| map.contains_key(*k))).then_some(map)
}

fn text_of(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number_of(map: &Map<String, Value>, key: &str) -> Option<u32> {
    map.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
}

impl Header {
    /// The header of a vault file's bytes (`Vault::to_bytes`): the same fields the wasm skeleton file reads.
    pub fn from_file(bytes: &[u8]) -> Option<Header> {
        let file: Value = serde_json::from_slice(bytes).ok()?;
        let kdf = file.get("kdf")?.as_object()?;
        let root = file.get("root_key")?.as_object()?;
        (file.get("format")?.as_str()? == VAULT_FORMAT).then_some(())?;
        Some(Header {
            vault_id: file.get("account")?.as_str()?.to_string(),
            memory_kib: number_of(kdf, "memory_kib")?,
            iterations: number_of(kdf, "iterations")?,
            lanes: number_of(kdf, "lanes")?,
            salt_hex: file.get("salt")?.as_str()?.to_string(),
            root_n: text_of(root, "n")?,
            root_c: text_of(root, "c")?,
        })
    }

    /// The bundle's JSON form (camelCase, exactly these keys).
    pub fn to_value(&self) -> Value {
        json!({
            "format": VAULT_FORMAT,
            "vaultId": self.vault_id,
            "kdf": {
                "memoryKib": self.memory_kib,
                "iterations": self.iterations,
                "lanes": self.lanes,
            },
            "saltHex": self.salt_hex,
            "rootKey": { "n": self.root_n, "c": self.root_c },
        })
    }

    /// Read the bundle's JSON form. Any key that is missing or extra refuses the whole header.
    pub fn from_value(value: &Value) -> Option<Header> {
        let top = exactly(value, &["format", "vaultId", "kdf", "saltHex", "rootKey"])?;
        let kdf = exactly(top.get("kdf")?, &["memoryKib", "iterations", "lanes"])?;
        let root = exactly(top.get("rootKey")?, &["n", "c"])?;
        (text_of(top, "format")? == VAULT_FORMAT).then_some(())?;
        Some(Header {
            vault_id: text_of(top, "vaultId")?,
            memory_kib: number_of(kdf, "memoryKib")?,
            iterations: number_of(kdf, "iterations")?,
            lanes: number_of(kdf, "lanes")?,
            salt_hex: text_of(top, "saltHex")?,
            root_n: text_of(root, "n")?,
            root_c: text_of(root, "c")?,
        })
    }

    /// The vault file with this header and no collections or items (`FileSkeleton` in `rightkit-vault-wasm`): the vault
    /// opens it, and the collections arrive by sync.
    pub fn to_file(&self) -> Vec<u8> {
        let file = json!({
            "format": VAULT_FORMAT,
            "account": self.vault_id,
            "kdf": {
                "memory_kib": self.memory_kib,
                "iterations": self.iterations,
                "lanes": self.lanes,
            },
            "salt": self.salt_hex,
            "root_key": { "n": self.root_n, "c": self.root_c },
            "collections": [],
            "items": [],
        });
        file.to_string().into_bytes()
    }

    /// This account's header, with a wrapped root key of the right shape. The key derivation cost is checked by the
    /// vault when it opens the file.
    pub fn check(&self, account: &str) -> bool {
        self.vault_id == account
            && hex_decode(&self.salt_hex).is_some_and(|s| s.len() == SALT_BYTES)
            && hex_decode(&self.root_n).is_some_and(|n| n.len() == NONCE_LEN)
            && hex_decode(&self.root_c).is_some_and(|c| c.len() == WRAPPED_KEY_BYTES)
    }

    pub fn kdf_value(&self) -> Value {
        json!({ "memory_kib": self.memory_kib, "iterations": self.iterations, "lanes": self.lanes })
    }
}
