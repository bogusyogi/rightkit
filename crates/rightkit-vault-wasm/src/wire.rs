//! The JSON shapes of the boundary: camelCase keys, as `web/src/crypto/types.ts` names them. Nothing here holds a key.
//! The only secret-bearing type is `Secrets` (the draft's secret set), which zeroes its values on drop.
#![deny(unsafe_code)]

use std::collections::BTreeMap;

use data_encoding::BASE64;
use rightkit_password_vault::{ItemKind, SecretString};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroize;

/// A sealed value: hex nonce and hex ciphertext with tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvelopeWire {
    pub n: String,
    pub c: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KdfWire {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

/// The stored vault's header record. `file` is the whole sealed format 3 file (`Vault::to_bytes`): its suite id,
/// manifest and integrity value travel with it and are checked on every unlock. The other fields repeat what is public in
/// it, for the checks made before the file is parsed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetaWire {
    pub format: String,
    pub suite: u16,
    pub vault_id: String,
    pub kdf: KdfWire,
    pub salt_hex: String,
    pub device_id: String,
    pub file: Bytes,
    /// The root key wrapped for the printed recovery code (`Vault::recovery_wrap`), as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_wrap: Option<String>,
    /// The root key wrapped for the recovery passkey's PRF output, as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passkey_wrap: Option<String>,
}

/// Bytes inside JSON. Written as standard base64 text (about 1.33 times the size; a number array would be four times).
/// Read as base64 text or as an array of numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

/// The length of `bytes` bytes as padded base64. `BASE64.encode_len` panics on more than 8 MiB where `usize` has 32 bits.
pub(crate) const fn base64_len(bytes: usize) -> usize {
    bytes.div_ceil(3).saturating_mul(4)
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Piece by piece: `encode` panics on more than 8 MiB where `usize` has 32 bits, which is the browser.
        serializer.collect_str(&BASE64.encode_display(&self.0))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum BytesIn {
    Text(String),
    Seq(Vec<u8>),
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Bytes, D::Error> {
        match BytesIn::deserialize(deserializer)? {
            BytesIn::Text(text) => BASE64
                .decode(text.as_bytes())
                .map(Bytes)
                .map_err(|_| D::Error::custom("bytes are not base64")),
            BytesIn::Seq(seq) => Ok(Bytes(seq)),
        }
    }
}

/// The stored vault: the header record holds everything. The three lists are the browser store's older shape and are
/// always empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistedWire {
    pub meta: MetaWire,
    #[serde(default)]
    pub collections: Vec<serde_json::Value>,
    #[serde(default)]
    pub revisions: Vec<serde_json::Value>,
    #[serde(default)]
    pub queue: Vec<serde_json::Value>,
}

/// What a write changed, for one storage transaction: the header record, which is the whole vault. The empty lists
/// keep the store's write shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeltaWire {
    pub meta: MetaWire,
    pub put_collections: [(); 0],
    pub put_revisions: [(); 0],
    pub delete_revision_ids: [(); 0],
    pub enqueue: [(); 0],
    pub dequeue: [(); 0],
}

impl DeltaWire {
    pub fn replacing(meta: MetaWire) -> DeltaWire {
        DeltaWire {
            meta,
            put_collections: [],
            put_revisions: [],
            delete_revision_ids: [],
            enqueue: [],
            dequeue: [],
        }
    }
}

/// The non-secret view of an item. `revision` is the id of the head revision the item reads through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryWire {
    pub id: String,
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secret_fields: Vec<String>,
    /// The item can make a one-time code (`totp`). The names of the secrets behind it are the vault's own.
    pub has_code: bool,
    pub revision: String,
    pub updated_at: u64,
    /// The record type, when the item names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveResultWire {
    pub item: SummaryWire,
    pub delta: DeltaWire,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoveResultWire {
    pub delta: DeltaWire,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResultWire {
    pub outcome: &'static str,
    pub delta: DeltaWire,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollectionInfoWire {
    pub id: String,
    pub name: String,
    pub items: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotpWire {
    pub code: String,
    pub valid_for_seconds: u64,
    /// How long each code lasts, in seconds.
    pub period: u64,
}

/// The secret set of a draft. Values are zeroed when this is dropped, on every path including a refused draft.
#[derive(Deserialize)]
#[serde(transparent)]
pub struct Secrets(BTreeMap<String, String>);

impl Secrets {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn map(&self) -> &BTreeMap<String, String> {
        &self.0
    }

    /// Add a value the core read from the vault. It is zeroed with the rest.
    pub(crate) fn insert(&mut self, name: String, value: String) {
        self.0.insert(name, value);
    }

    /// Move the values into `SecretString`s (zeroed on drop). Nothing is copied.
    pub fn into_secret_strings(mut self) -> BTreeMap<String, SecretString> {
        std::mem::take(&mut self.0)
            .into_iter()
            .map(|(name, value)| (name, SecretString::new(value)))
            .collect()
    }
}

impl Drop for Secrets {
    fn drop(&mut self) {
        for value in self.0.values_mut() {
            value.zeroize();
        }
    }
}

/// An item as the UI sends it. Unknown keys are refused.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftWire {
    #[serde(default)]
    pub id: Option<String>,
    pub collection: String,
    pub kind: ItemKind,
    /// The record type of a new item. An item keeps its type, so an edit names none.
    #[serde(default)]
    pub template: Option<String>,
    pub title: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default = "no_secrets")]
    pub secrets: Secrets,
    /// Stored secrets of the item named by `id` to carry into the new revision. The core reads them itself.
    #[serde(default)]
    pub keep_secrets: Vec<String>,
}

fn no_secrets() -> Secrets {
    Secrets(BTreeMap::new())
}

/// Password generator options. A missing key keeps the generator's default (20 characters, every class).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionsWire {
    #[serde(default)]
    pub length: Option<u32>,
    #[serde(default)]
    pub lower: Option<bool>,
    #[serde(default)]
    pub upper: Option<bool>,
    #[serde(default)]
    pub digits: Option<bool>,
    #[serde(default)]
    pub symbols: Option<bool>,
}

// ---- the vault's own file, only as far as its public fields go ----------------------------------------------------

/// The vault file's Argon2id cost (snake_case, as the vault writes it).
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct FileKdf {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

/// What can be read of a sealed file without its key.
#[derive(Deserialize)]
pub struct FileProbe {
    pub format: String,
    pub suite: u16,
    pub account: String,
    pub kdf: FileKdf,
    pub salt: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_the_same_base64_at_every_length() -> Result<(), serde_json::Error> {
        // Around the encoder's own piece size, and past 8 MiB. The panic itself needs a 32-bit `usize`, so not here.
        for length in (0..=9).chain(760..=776).chain([8 * 1024 * 1024 + 1]) {
            let bytes: Vec<u8> = (0..=250).cycle().take(length).collect();
            let text = serde_json::to_string(&Bytes(bytes.clone()))?;
            assert!(text == format!("\"{}\"", BASE64.encode(&bytes)), "{length}");
            assert_eq!(base64_len(length) + 2, text.len());
            assert!(
                serde_json::from_str::<Bytes>(&text)? == Bytes(bytes),
                "{length}"
            );
        }
        Ok(())
    }
}
