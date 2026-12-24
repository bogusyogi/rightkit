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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetaWire {
    pub format: String,
    pub vault_id: String,
    pub kdf: KdfWire,
    pub salt_hex: String,
    pub root_key: EnvelopeWire,
    pub device_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpochKeyWire {
    pub epoch: u64,
    pub key: EnvelopeWire,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CollectionWire {
    pub id: String,
    pub epoch: u64,
    pub key: EnvelopeWire,
    pub old_keys: Vec<EpochKeyWire>,
    pub name: EnvelopeWire,
}

/// A vault header as the sealed enrollment bundle carries it: `MetaWire` without the device id (the device that joins
/// adds its own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeaderWire {
    pub format: String,
    pub vault_id: String,
    pub kdf: KdfWire,
    pub salt_hex: String,
    pub root_key: EnvelopeWire,
}

/// Bytes inside JSON. Written as standard base64 text (about 1.33 times the size; a number array would be four times).
/// Read as base64 text or as an array of numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64.encode(&self.0))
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

/// One stored revision: the envelope bytes are `RevisionEnvelope::to_bytes`, ciphertext only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RevisionWire {
    pub revision_id: String,
    pub item_id: String,
    pub collection_id: String,
    pub epoch: u64,
    pub tombstone: bool,
    pub parents: Vec<String>,
    pub bytes: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistedWire {
    pub meta: MetaWire,
    pub collections: Vec<CollectionWire>,
    pub revisions: Vec<RevisionWire>,
    /// The queued sync operations. Absent in a store written before the queue was kept, which opens with none.
    #[serde(default)]
    pub queue: Vec<PendingOpWire>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingOpWire {
    pub op_id: String,
    pub revision_id: String,
    pub attempts: u32,
    pub created_at: u64,
}

/// What a write changed, to be applied in one storage transaction. `meta` is never present: a write changes no header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeltaWire {
    pub put_collections: Vec<CollectionWire>,
    pub put_revisions: Vec<RevisionWire>,
    pub delete_revision_ids: Vec<String>,
    pub enqueue: Vec<PendingOpWire>,
    /// Operation ids that left the queue (acknowledged). Only `acknowledge` sets it.
    pub dequeue: Vec<String>,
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

// ---- the vault's own file shape, only as far as the header and the collections go ---------------------------------

/// The vault file's Argon2id cost (snake_case, as the vault writes it).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FileKdf {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEpochKey {
    pub epoch: u64,
    pub key: EnvelopeWire,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileCollection {
    pub id: String,
    pub epoch: u64,
    pub key: EnvelopeWire,
    pub name: EnvelopeWire,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old_keys: Vec<FileEpochKey>,
}

/// A vault file with no items: header and collections. `open` builds one from the browser's records, then replays the
/// stored revisions through the vault's verified import. `items` is only ever empty here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSkeleton {
    pub format: String,
    pub account: String,
    pub kdf: FileKdf,
    pub salt: String,
    pub root_key: EnvelopeWire,
    pub collections: Vec<FileCollection>,
    pub items: Vec<serde_json::Value>,
}

/// The collections of a vault file and the ids of its items.
#[derive(Deserialize)]
pub struct FileFront {
    pub collections: Vec<FileCollection>,
    pub items: Vec<FileItemId>,
}

#[derive(Deserialize)]
pub struct FileItemId {
    pub id: String,
}

/// Just the KDF cost of a vault file, to check it fits before any work is done.
#[derive(Deserialize)]
pub struct FileKdfProbe {
    pub kdf: FileKdf,
}

/// The header of a vault file: the cost, the salt and the wrapped Account Root Key.
#[derive(Deserialize)]
pub struct FileHeaderProbe {
    pub kdf: FileKdf,
    pub salt: String,
    pub root_key: EnvelopeWire,
}

/// Just the time of a revision envelope (`RevisionEnvelope` has no accessor for it).
#[derive(Deserialize)]
pub struct EnvelopeTime {
    pub updated_at: u64,
}
