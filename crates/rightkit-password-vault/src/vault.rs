//! The vault: one encrypted file, locked until the master password opens it.
//!
//! On disk everything about an item is sealed: its kind, title, user name, origins and secrets. The file
//! shows only ids, revision graph (revision ids, parents, key epochs, counters), timestamps and which collection an
//! item is in. Nothing decrypted is written anywhere; `lock` drops every key.
//!
//! # Revisions, heads, tombstones (file format `rightkit-password-vault/3`)
//!
//! An item is a graph of revisions. Each revision has a random 128-bit id (`rev_` and 32 hex digits), the ids of its
//! parents, the collection key epoch it is sealed under, and its own item key. Its envelopes are bound by
//! `keys::RevAad`: vault, collection, item, revision id, epoch, parents, updated time, tombstone flag and purge time.
//! A **head** is a revision no other revision names as a parent; it is derived, never stored, so it cannot disagree
//! with the graph. One head is the normal case. More than one is a conflict (an edit made on two devices, or an edit
//! against a delete): the item stays readable through its newest live head, both heads are kept,
//! [`Vault::conflicts`] lists them and only [`Vault::resolve`] merges them.
//!
//! Only heads keep sealed content. When a revision gains a child its key and body are dropped, leaving a stub (id,
//! parents, epoch, counter, time). A bounded number of earlier versions is kept inside the head's own sealed body
//! instead (`history.rs`), until [`Vault::clear_history`]. A host that syncs must therefore export a revision right
//! after writing it ([`Vault::export_revision`]).
//!
//! `delete` writes a tombstone revision (no content, a sealed mark) that carries when it may be purged. A tombstoned
//! item reads as absent (`Error::Unknown("item")`), is not listed or counted, and cannot be saved over.
//! [`Vault::purge_tombstones`] drops items whose every head is a tombstone past its retention time.
//!
//! # Integrity
//!
//! A manifest of every item's record and the header is sealed under the root key (`integrity.rs`) and checked on
//! every unlock path. Files of earlier formats are refused.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::keys::{
    keys_equal, new_salt, open, seal, unwrap_key, wrap_key, Aad, Envelope, KdfParams, MasterKeys,
    RevAad, RootAad, FORMAT, SUITE_V1,
};
use crate::origin::{fills_on, Origin};
use crate::secret::{random_id, Key, SecretString};

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "record-store",
    feature = "root-key"
))]
mod chooser_index;
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "record-store",
    feature = "root-key"
))]
pub use chooser_index::{
    publish_web_chooser_index, read_indexed_web_login_candidates, stage_web_chooser_index,
    update_web_chooser_index_for_item, CHOOSER_INDEX_FORMAT_VERSION,
};
mod adopt;
mod history;
mod integrity;
mod meta;
#[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
mod record_store;
mod recovery;
mod rotation;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "selected-read")))]
mod selected_read;
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "record-store",
    feature = "root-key"
))]
pub use selected_read::read_login_candidates;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "selected-read")))]
pub use selected_read::VaultItemReader;

use history::{encode_body, remember, renew_marks_of_changed_secrets, PastVersion};
pub use history::{ItemPatch, TrashedItem, VersionInfo, MAX_VERSIONS, TRASH_RETENTION_SECS};
pub use meta::{CustomField, FieldKind, ItemMeta, Section};
pub use recovery::{RecoveryMethod, RecoveryWrap};
pub use rotation::{RootRotation, MAX_LOCAL_RECORD_BYTES};

/// The format string of an exported revision envelope.
const ENVELOPE_FORMAT: &str = "rightkit-password-vault/revision/2";
/// How long a tombstone is kept before `purge_tombstones` may drop it: 30 days.
pub const TOMBSTONE_RETENTION_SECS: u64 = 30 * 24 * 60 * 60;
/// Most parents one revision may name (the sync crate's limit).
const MAX_PARENTS: usize = 16;
/// Largest serialized revision envelope `RevisionEnvelope::from_bytes` reads.
const MAX_ENVELOPE_BYTES: usize = 1024 * 1024;
/// Largest item body before encryption. Its sealed form is hex, twice the size, so the envelope stays under
/// `MAX_ENVELOPE_BYTES`. Only the agent collection, which never syncs, may use all of it.
const MAX_BODY_BYTES: usize = 500 * 1024;
/// Largest body of an item that syncs: its envelope stays under the 512 KiB one synced revision may carry.
const MAX_SYNCED_BODY_BYTES: usize = 250 * 1024;
/// The reserved collection that holds the agent module's sealed state items. It never leaves this device.
pub const AGENT_COLLECTION: &str = "RightPass Agent Access (managed)";
/// Largest vault file `open` reads and `persist` writes.
pub const MAX_VAULT_BYTES: usize = 256 * 1024 * 1024;
/// Stub revisions are compacted when an item holds more than this many revisions.
const MAX_REVISIONS_PER_ITEM: usize = 256;

/// What kind of credential an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Login,
    Passkey,
    ApiCredential,
    SshKey,
    Card,
    Note,
    Identity,
    /// A password with no site or account.
    Password,
    /// A record described by its template (`ItemMeta::template`): a bank account, a passport, a server and so on.
    Record,
}

/// The sealed body of an item. `extra` keeps fields a newer version wrote, so an older one does not drop them.
#[derive(Serialize, Deserialize)]
struct Body {
    kind: ItemKind,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    origins: Vec<String>,
    /// Non-secret labelled fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, String>,
    /// Secret fields by name: `password`, `totp_seed`, `token`, `private_key`, `number`, `note` and so on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "is_plain")]
    meta: ItemMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trashed_at: Option<u64>,
    /// Newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    history: Vec<PastVersion>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

fn is_plain(meta: &ItemMeta) -> bool {
    *meta == ItemMeta::default()
}

impl Drop for Body {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for value in self.secrets.values_mut() {
            value.zeroize();
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredEpochKey {
    epoch: u64,
    key: Envelope,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredCollection {
    id: String,
    /// The current (newest) key epoch. `key` is that epoch's key.
    epoch: u64,
    key: Envelope,
    /// Sealed by the current epoch's key, bound to the current epoch; re-sealed whenever the current epoch moves.
    name: Envelope,
    /// Every earlier epoch's key, wrapped like `key`, so old revisions stay readable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    old_keys: Vec<StoredEpochKey>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One revision of an item. A revision that is not a head has no `key` and `body` (a stub); a tombstone never has.
#[derive(Clone, Serialize, Deserialize)]
struct StoredRevision {
    /// `rev_` and 32 hex digits (random), or the derived id of a migrated format 1 record.
    id: String,
    /// The collection this revision was sealed for (part of its binding).
    collection: String,
    /// Sorted, unique.
    parents: Vec<String>,
    epoch: u64,
    /// Depth counter for display (`ItemSummary::revision`). Bound by the AAD only for `legacy` revisions.
    n: u64,
    /// When its author wrote it. Sealed.
    updated_at: u64,
    /// The earlier time this device orders it by, when the author's clock was ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen_at: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    tombstone: bool,
    /// For a tombstone: the Unix time after which `purge_tombstones` may drop it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purge_after: Option<u64>,
    /// For an imported tombstone: keep it here at least until this time, however old it arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keep_until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Envelope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<Envelope>,
    /// For a tombstone: an empty value sealed under the epoch key with the revision's binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<Envelope>,
}

impl StoredRevision {
    /// The time this device orders and shows the revision by.
    fn time(&self) -> u64 {
        self.seen_at.unwrap_or(self.updated_at)
    }

    /// A revision with no sealed content yet.
    fn unsealed(
        id: String,
        collection: &str,
        parents: Vec<String>,
        epoch: u64,
        n: u64,
        updated_at: u64,
        purge_after: Option<u64>,
    ) -> StoredRevision {
        StoredRevision {
            id,
            collection: collection.to_string(),
            parents,
            epoch,
            n,
            updated_at,
            seen_at: None,
            tombstone: purge_after.is_some(),
            purge_after,
            keep_until: None,
            key: None,
            body: None,
            mark: None,
        }
    }

    fn aad<'a>(&'a self, vault: &'a str, item: &'a str, purpose: &'a str) -> RevAad<'a> {
        RevAad {
            vault,
            purpose,
            collection: &self.collection,
            item,
            revision: &self.id,
            epoch: self.epoch,
            parents: &self.parents,
            updated_at: self.updated_at,
            tombstone: self.tombstone,
            purge_after: self.purge_after,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredItem {
    id: String,
    collection: String,
    revisions: Vec<StoredRevision>,
}

#[derive(Clone, Serialize, Deserialize)]
struct VaultFile {
    format: String,
    #[serde(default)]
    suite: u16,
    account: String,
    kdf: KdfParams,
    salt: String,
    root_key: Envelope,
    collections: Vec<StoredCollection>,
    items: Vec<StoredItem>,
    /// Every item's record digest (`integrity.rs`).
    #[serde(default)]
    manifest: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integrity: Option<Envelope>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

/// The file as read, before [`check_file`].
type RawVaultFile = VaultFile;

/// A new master password that is derived and wrapped but not yet written, so a host can register its Worker proof key
/// before the vault depends on it. [`Vault::commit_password`] writes it.
pub struct PendingPassword {
    previous: Option<MasterKeys>,
    next: MasterKeys,
    salt: String,
    kdf: KdfParams,
    root_key: Envelope,
    replaces: Envelope,
}

impl PendingPassword {
    /// The keys of the password being replaced. `None` for a reset after recovery.
    pub fn previous(&self) -> Option<&MasterKeys> {
        self.previous.as_ref()
    }

    /// The new Worker proof public key.
    pub fn public_key(&self) -> [u8; 32] {
        self.next.proof_public_key()
    }

    /// The new salt (hex) and cost.
    pub fn kdf(&self) -> (KdfParams, &str) {
        (self.kdf, &self.salt)
    }
}

/// Where an unconfirmed password change is kept in the file. It is outside the sealed local records so a locked vault
/// can open with the new password; the integrity value covers it, and it holds a wrap of the root key only.
const PENDING_PASSWORD: &str = "pending-password";
/// How long a Worker challenge, and so a rotate request signed over it, stays usable.
const WORKER_CHALLENGE_SECONDS: u64 = 60;
/// Local record: the keys of the password in the unconfirmed change.
const PENDING_KEYS: &str = "pending-password-keys";
/// Local record: the keys of a changed password until the server has its header, then the salts it replaced, each after
/// a space. A header another device wrote on one of those is put under the new password.
const PASSWORD_KEYS: &str = "password-keys";
const KEYS_LEN: usize = 64;

/// A password change the Worker was told about and has not been seen to take: everything needed to finish it.
#[derive(Serialize, Deserialize)]
struct UnconfirmedPassword {
    salt: String,
    kdf: KdfParams,
    root_key: Envelope,
    replaces: Envelope,
    /// When the signed rotate can no longer be accepted, by this device's clock.
    expires_at: u64,
}

/// The two sets of password keys around a change, for re-registering the Worker proof key.
pub struct PasswordChange {
    /// The keys of the old password. The new ones are [`Vault::master_keys`].
    pub previous: MasterKeys,
}

/// A group of items with its own key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub items: usize,
}

/// The non-secret view of an item. Secret values are never in it, only their field names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSummary {
    pub id: String,
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secret_fields: Vec<String>,
    pub meta: ItemMeta,
    pub revision: u64,
    pub updated_at: u64,
}

/// A new item, or new content for an existing one (`id` set). Saving always makes a new revision
/// under a fresh item key. A secret field left out of an update is removed; [`Vault::edit`] changes an item without
/// needing its secrets.
pub struct ItemDraft {
    pub id: Option<String>,
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretString>,
    /// `None` keeps what the item has.
    pub meta: Option<ItemMeta>,
    /// Keep what this save replaces as an earlier version. `false` for state a program rewrites (a counter, a module's
    /// own record): it also drops the versions the item has.
    pub keep_history: bool,
}

/// One head revision of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadInfo {
    /// The revision id.
    pub revision: String,
    pub parents: Vec<String>,
    pub epoch: u64,
    pub updated_at: u64,
    pub tombstone: bool,
    /// The non-secret view of this head. `None` for a tombstone.
    pub summary: Option<ItemSummary>,
}

/// An item with more than one head that is still readable (at least one live head).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub item: String,
    pub collection: String,
    /// Oldest first (by time, then id).
    pub heads: Vec<HeadInfo>,
}

/// What `import_revision` did with a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportOutcome {
    /// Stored. Its parents are all known (or it starts a new item), so it extends the item's history.
    Attached,
    /// Stored as a head that does not connect to what this vault holds (a parent is unknown, or it is a second root).
    /// It shows as a conflict if the item already has another head.
    Detached,
    /// This revision was already held, unchanged. Nothing was written.
    AlreadyKnown,
}

/// The result of `import_revision`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub item: String,
    pub revision: String,
    pub outcome: ImportOutcome,
    /// How many heads the item has now.
    pub heads: usize,
}

/// A collection key handed out for key distribution. Zeroed on drop; not `Clone`, `Display` or `Serialize`.
pub struct CollectionKeyExport {
    collection: String,
    epoch: u64,
    key: Zeroizing<[u8; 32]>,
}

impl CollectionKeyExport {
    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The raw key. Hand it only to the key distribution that wraps it to a device.
    pub fn expose(&self) -> &[u8; 32] {
        &self.key
    }
}

impl core::fmt::Debug for CollectionKeyExport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "CollectionKeyExport({}, epoch {}, 32 bytes)",
            self.collection, self.epoch
        )
    }
}

/// One item revision as ciphertext, for another device. It holds the revision id, the parents, the epoch and the two
/// sealed values; no plaintext. Serialize it with [`RevisionEnvelope::to_bytes`] and carry it as the sync
/// operation's ciphertext. A tombstone envelope has no sealed values, so the vault cannot authenticate it by itself:
/// the transport's signature must (the sync crate verifies it before the host imports).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionEnvelope {
    format: String,
    suite: u16,
    vault: String,
    collection: String,
    item: String,
    revision: String,
    parents: Vec<String>,
    epoch: u64,
    tombstone: bool,
    updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purge_after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Envelope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<Envelope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<Envelope>,
}

impl RevisionEnvelope {
    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn item(&self) -> &str {
        &self.item
    }

    /// The vault's revision id (not the sync operation's revision id).
    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    /// The collection key epoch the content is sealed under. The sync operation's `key_epoch` must equal it.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn is_tombstone(&self) -> bool {
        self.tombstone
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(|_| Error::Format("revision envelope"))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<RevisionEnvelope> {
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(Error::Format("revision envelope too large"));
        }
        let envelope: RevisionEnvelope =
            serde_json::from_slice(bytes).map_err(|_| Error::Format("revision envelope"))?;
        envelope.check_shape()?;
        Ok(envelope)
    }

    /// Everything that can be checked without a key.
    fn check_shape(&self) -> Result<()> {
        let bad = |reason: &'static str| Error::Invalid {
            what: "revision envelope",
            reason,
        };
        if self.format != ENVELOPE_FORMAT {
            return Err(bad("unknown envelope version"));
        }
        if self.suite != SUITE_V1 {
            return Err(bad("unknown suite"));
        }
        if !valid_id(&self.vault)
            || !valid_id(&self.collection)
            || !valid_id(&self.item)
            || !valid_id(&self.revision)
        {
            return Err(bad("an id is not well formed"));
        }
        if self.epoch == 0 {
            return Err(bad("key epoch starts at 1"));
        }
        if self.parents.len() > MAX_PARENTS {
            return Err(bad("too many parents"));
        }
        let mut previous: Option<&String> = None;
        for parent in &self.parents {
            if !valid_id(parent) || previous.is_some_and(|p| p >= parent) {
                return Err(bad("parents must be valid, sorted and unique"));
            }
            if *parent == self.revision {
                return Err(bad("a revision cannot be its own parent"));
            }
            previous = Some(parent);
        }
        if self.tombstone {
            if self.key.is_some() || self.body.is_some() {
                return Err(bad("a tombstone carries no content"));
            }
            if self.mark.is_none() || self.purge_after.is_none() {
                return Err(bad("a tombstone carries its sealed mark"));
            }
            if self.parents.is_empty() {
                return Err(bad("a tombstone needs a parent"));
            }
        } else if self.key.is_none() || self.body.is_none() {
            return Err(bad("a live revision carries its sealed content"));
        } else if self.mark.is_some() || self.purge_after.is_some() {
            return Err(bad("a live revision carries no tombstone mark"));
        }
        Ok(())
    }
}

struct CollectionKeys {
    current: u64,
    keys: BTreeMap<u64, Key>,
}

impl CollectionKeys {
    fn key(&self, epoch: u64) -> Result<&Key> {
        self.keys.get(&epoch).ok_or(Error::Authentication)
    }
}

struct Unlocked {
    root: Key,
    collections: BTreeMap<String, CollectionKeys>,
    /// Held after a password unlock, not after a device or root key unlock.
    master: Option<MasterKeys>,
}

impl Unlocked {
    fn copy(&self) -> Unlocked {
        let collections = self.collections.iter().map(|(id, held)| {
            let keys = held.keys.iter().map(|(epoch, key)| (*epoch, key.copy()));
            let held = CollectionKeys {
                current: held.current,
                keys: keys.collect(),
            };
            (id.clone(), held)
        });
        Unlocked {
            root: self.root.copy(),
            collections: collections.collect(),
            master: self.master.as_ref().map(MasterKeys::copy),
        }
    }
}

/// Holds back the file write while it lives, also when the work inside panics.
struct HeldWrite<'a>(&'a mut Vault);

impl Drop for HeldWrite<'_> {
    fn drop(&mut self) {
        self.0.write_held = false;
    }
}

pub struct Vault {
    /// `None` for a vault that lives in memory only (`create_in_memory`, `open_from_bytes`): `persist` writes nothing.
    path: Option<PathBuf>,
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    record_stamp: Option<record_store::Stamp>,
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    chooser_index: Option<chooser_index::AttachedChooserIndex>,
    file: VaultFile,
    unlocked: Option<Unlocked>,
    /// Holds only the items a selected read asked for. Such a vault is read only.
    partial: bool,
    /// Set inside `in_one_write`: `persist` waits for its end.
    write_held: bool,
}

fn collection_key_aad<'a>(account: &'a str, collection: &'a str, epoch: u64) -> Aad<'a> {
    Aad {
        account,
        purpose: "collection-key",
        collection,
        item: "",
        revision: epoch,
    }
}

fn collection_name_aad<'a>(account: &'a str, collection: &'a str, epoch: u64) -> Aad<'a> {
    Aad {
        account,
        purpose: "collection-name",
        collection,
        item: "",
        revision: epoch,
    }
}

/// Every key of a stored collection. All of them must open under `root`.
fn open_collection(root: &Key, account: &str, c: &StoredCollection) -> Result<CollectionKeys> {
    let open_key = |epoch: u64, sealed: &Envelope| {
        unwrap_key(root, &collection_key_aad(account, &c.id, epoch), sealed)
            .map_err(|_| Error::UnlockFailed)
    };
    let mut keys = BTreeMap::from([(c.epoch, open_key(c.epoch, &c.key)?)]);
    for old in &c.old_keys {
        keys.insert(old.epoch, open_key(old.epoch, &old.key)?);
    }
    Ok(CollectionKeys {
        current: c.epoch,
        keys,
    })
}

/// Ids are bound into associated data and written to the file and the wire: keep them short and plain.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn check_account_id(account: &str) -> Result<()> {
    if valid_id(account) {
        Ok(())
    } else {
        Err(Error::Invalid {
            what: "account id",
            reason: "is not well formed",
        })
    }
}

fn conflict_error() -> Error {
    Error::Invalid {
        what: "item",
        reason: "has conflicting revisions; resolve them first",
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn system_now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| Error::Invalid {
            what: "clock",
            reason: "the system clock is before 1970",
        })
}

/// The heads of an item: revisions no revision names as a parent. Oldest first, by time then id.
fn heads_of(item: &StoredItem) -> Vec<&StoredRevision> {
    let named: BTreeSet<&str> = item
        .revisions
        .iter()
        .flat_map(|r| r.parents.iter().map(String::as_str))
        .collect();
    let mut heads: Vec<&StoredRevision> = item
        .revisions
        .iter()
        .filter(|r| !named.contains(r.id.as_str()))
        .collect();
    heads.sort_by_key(|r| (r.time(), r.id.as_str()));
    heads
}

/// The head the item reads as: the newest live one. `None` when every head is a tombstone.
fn primary_live(item: &StoredItem) -> Option<&StoredRevision> {
    heads_of(item).into_iter().rev().find(|r| !r.tombstone)
}

/// A stub made for a revision this vault never received. No author writes at time zero.
fn is_missing_stub(revision: &StoredRevision) -> bool {
    revision.updated_at == 0 && !revision.tombstone && revision.key.is_none()
}

/// The stubs that link `envelope` to the `ancestors` the item holds: one for each parent it does not hold. A stub
/// takes at most `MAX_PARENTS` of them; any left over stay heads, which shows as a conflict rather than hiding one.
fn missing_stubs(
    item: &StoredItem,
    envelope: &RevisionEnvelope,
    ancestors: &[String],
) -> Vec<StoredRevision> {
    let find = |id: &String| item.revisions.iter().find(|r| &r.id == id);
    let link: BTreeSet<&String> = ancestors
        .iter()
        .filter(|a| find(a).is_some() && !envelope.parents.contains(a))
        .collect();
    let link: Vec<&String> = link.into_iter().collect();
    let Some(depth) = link.iter().filter_map(|a| find(a)).map(|r| r.n).max() else {
        return Vec::new();
    };
    let mut over = link.chunks(MAX_PARENTS);
    envelope
        .parents
        .iter()
        .filter(|p| find(p).is_none() && **p != envelope.revision)
        .map(|missing| {
            let parents = over.next().unwrap_or_default();
            StoredRevision::unsealed(
                missing.clone(),
                &envelope.collection,
                parents.iter().map(|p| (*p).clone()).collect(),
                envelope.epoch,
                depth.saturating_add(1),
                0,
                None,
            )
        })
        .collect()
}

/// Drop the sealed content of every revision that is not a head, and compact old stubs.
fn prune(item: &mut StoredItem) {
    let head_ids: BTreeSet<String> = heads_of(item).iter().map(|r| r.id.clone()).collect();
    for revision in item.revisions.iter_mut() {
        if !head_ids.contains(&revision.id) {
            revision.key = None;
            revision.body = None;
            revision.mark = None;
        }
    }
    if item.revisions.len() <= MAX_REVISIONS_PER_ITEM {
        return;
    }
    // Keep the heads and the parents of heads (they anchor what a conflict diverged from); drop the oldest of the rest.
    let anchored: BTreeSet<String> = item
        .revisions
        .iter()
        .filter(|r| head_ids.contains(&r.id))
        .flat_map(|r| r.parents.iter().cloned())
        .chain(head_ids.iter().cloned())
        .collect();
    let mut removable: Vec<(u64, u64, String)> = item
        .revisions
        .iter()
        .filter(|r| !anchored.contains(&r.id))
        .map(|r| (r.n, r.time(), r.id.clone()))
        .collect();
    removable.sort();
    let excess = item.revisions.len() - MAX_REVISIONS_PER_ITEM;
    let drop_ids: BTreeSet<String> = removable
        .into_iter()
        .take(excess)
        .map(|(_, _, id)| id)
        .collect();
    item.revisions.retain(|r| !drop_ids.contains(&r.id));
}

/// Would adding revision `new_id` with these parents close a loop in the graph the item already holds?
fn would_cycle(item: &StoredItem, new_id: &str, parents: &[String]) -> bool {
    let by_id: BTreeMap<&str, &StoredRevision> =
        item.revisions.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = parents.iter().map(String::as_str).collect();
    while let Some(id) = stack.pop() {
        if id == new_id {
            return true;
        }
        if !seen.insert(id) {
            continue;
        }
        if let Some(revision) = by_id.get(id) {
            stack.extend(revision.parents.iter().map(String::as_str));
        }
    }
    false
}

/// The manifest digest and integrity value of a one-item vault file, for the published vectors.
#[cfg(test)]
pub(crate) fn kat_integrity(bytes: &[u8], root: &Key) -> Result<(String, String, String)> {
    let mut file: VaultFile =
        serde_json::from_slice(bytes).map_err(|_| Error::Format("malformed"))?;
    integrity::reseal(&mut file, root, None)?;
    let digest = file.manifest.values().next().cloned().unwrap_or_default();
    let sealed = file.integrity.ok_or(Error::Format("malformed"))?;
    Ok((digest, sealed.n, sealed.c))
}

/// Refuse a file of another format or suite, and one whose structure could not be trusted.
fn check_file(file: VaultFile) -> Result<VaultFile> {
    if file.format != FORMAT {
        return Err(Error::Format("unknown format version"));
    }
    if file.suite != SUITE_V1 {
        return Err(Error::Format("unknown suite"));
    }
    validate(&file)?;
    Ok(file)
}

/// Structure a hostile or damaged file must not be able to break: unique ids, sane epochs, an item that always has a
/// head (a loop in the parent links would hide the item).
fn validate(file: &VaultFile) -> Result<()> {
    let bad = Error::Format("malformed");
    let mut collection_ids = BTreeSet::new();
    for c in &file.collections {
        if !collection_ids.insert(c.id.as_str()) || c.epoch == 0 {
            return Err(bad);
        }
        let mut epochs = BTreeSet::new();
        for old in &c.old_keys {
            if old.epoch == 0 || old.epoch >= c.epoch || !epochs.insert(old.epoch) {
                return Err(bad);
            }
        }
    }
    let mut item_ids = BTreeSet::new();
    for item in &file.items {
        if !item_ids.insert(item.id.as_str()) {
            return Err(bad);
        }
        validate_item(item)?;
    }
    Ok(())
}

fn validate_item(item: &StoredItem) -> Result<()> {
    let bad = Error::Format("malformed");
    if item.revisions.is_empty() || item.revisions.len() > 4 * MAX_REVISIONS_PER_ITEM {
        return Err(bad);
    }
    let mut revision_ids = BTreeSet::new();
    for r in &item.revisions {
        let content = (r.key.is_some(), r.body.is_some());
        let sound = content.0 == content.1
            && !(r.tombstone && content.0)
            && r.parents.len() <= MAX_PARENTS
            && r.epoch != 0
            && revision_ids.insert(r.id.as_str());
        if !sound {
            return Err(bad);
        }
    }
    if heads_of(item).is_empty() {
        return Err(bad);
    }
    Ok(())
}

/// Where a new revision goes: over the stored one at `existing`, or as a new item.
struct NextRevision<'a> {
    existing: Option<usize>,
    item_id: &'a str,
    collection: &'a str,
    parents: Vec<String>,
    n: u64,
    now: u64,
}

impl Vault {
    /// Create a vault file with one collection and return it unlocked. Refuses to overwrite an existing file and a
    /// master password below the strength floor.
    /// Makes its own account id, so it is for tests only (feature `test-vaults`): a product creates under the
    /// level-1 account id.
    #[cfg(any(test, feature = "test-vaults"))]
    pub fn create(
        path: &Path,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        crate::strength::check_master_password(password)?;
        if path.exists() {
            return Err(Error::AlreadyExists);
        }
        Self::create_at(
            Some(path.to_path_buf()),
            random_id("acct_")?,
            password,
            first_collection,
            kdf,
        )
    }

    /// `create` under the level-1 account id, which contract C1 makes the vault's id: what a product creates.
    pub fn create_for_account(
        path: &Path,
        account: &str,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        check_account_id(account)?;
        if path.exists() {
            return Err(Error::AlreadyExists);
        }
        Self::create_at(
            Some(path.to_path_buf()),
            account.to_string(),
            password,
            first_collection,
            kdf,
        )
    }

    /// A vault that lives in memory only: `create` without a path, a file or the exists check. Nothing is ever
    /// written; [`Vault::to_bytes`] gives the sealed file for the caller to store.
    /// Makes its own account id, so it is for tests only (feature `test-vaults`): a product creates under the
    /// level-1 account id.
    #[cfg(any(test, feature = "test-vaults"))]
    pub fn create_in_memory(
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        Self::create_at(None, random_id("acct_")?, password, first_collection, kdf)
    }

    /// `create_in_memory` under an account id the host already has. The id is part of the key derivation, so a
    /// device that signs in from nothing must be able to learn it before it derives.
    pub fn create_in_memory_for_account(
        account: &str,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        check_account_id(account)?;
        Self::create_at(None, account.to_string(), password, first_collection, kdf)
    }

    fn create_at(
        path: Option<PathBuf>,
        account: String,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        crate::strength::check_master_password(password)?;
        kdf.validate()?;
        let salt = new_salt()?;
        let master = MasterKeys::derive_hex(password, &salt, kdf, &account)?;
        let root = Key::random()?;
        let aad = RootAad {
            account: &account,
            kdf,
            salt: &salt,
        };
        let file = VaultFile {
            format: FORMAT.to_string(),
            suite: SUITE_V1,
            root_key: wrap_key(master.opening(), &aad, &root)?,
            account: account.clone(),
            kdf,
            salt,
            collections: Vec::new(),
            items: Vec::new(),
            manifest: BTreeMap::new(),
            integrity: None,
            extra: BTreeMap::new(),
        };
        let mut vault = Vault {
            path,
            #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
            record_stamp: None,
            #[cfg(all(
                not(target_arch = "wasm32"),
                feature = "record-store",
                feature = "root-key"
            ))]
            chooser_index: None,
            file,
            unlocked: Some(Unlocked {
                root,
                collections: BTreeMap::new(),
                master: Some(master),
            }),
            partial: false,
            write_held: false,
        };
        vault.add_collection(first_collection)?;
        Ok(vault)
    }

    /// Create a native record-store vault with one collection. The completed database is published
    /// exclusively, and there is no legacy file or sidecar. Portable seals stay readable by the old format.
    /// Makes its own account id, so it is for tests only (feature `test-vaults`): a product creates under the
    /// level-1 account id.
    #[cfg(any(test, feature = "test-vaults"))]
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    pub fn create_record_store(
        path: &Path,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        let mut vault = Self::create_in_memory(password, first_collection, kdf)?;
        let stamp = record_store::initialize(path, &vault.file)?;
        vault.path = Some(path.to_path_buf());
        vault.record_stamp = Some(stamp);
        Ok(vault)
    }

    /// `create_record_store` under the level-1 account id (contract C1).
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    pub fn create_record_store_for_account(
        path: &Path,
        account: &str,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<Vault> {
        let mut vault =
            Self::create_in_memory_for_account(account, password, first_collection, kdf)?;
        let stamp = record_store::initialize(path, &vault.file)?;
        vault.path = Some(path.to_path_buf());
        vault.record_stamp = Some(stamp);
        Ok(vault)
    }

    /// Stage a separate record database from this snapshot. The original is never modified and
    /// the candidate never replaces an existing path. This does not activate the candidate.
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    pub fn stage_record_store(&self, candidate: &Path) -> Result<()> {
        self.ensure_record_current()?;
        record_store::initialize(candidate, &self.file).map(|_| ())
    }

    /// Open the portable snapshot or, when enabled, the native record database. The vault is locked until `unlock`.
    /// Opening writes nothing.
    pub fn open(path: &Path) -> Result<Vault> {
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if record_store::is_record_store(path)? {
            let (file, stamp) = record_store::read(path, None)?;
            return Ok(Self::record_snapshot(path, file, stamp));
        }
        Self::open_portable(path)
    }

    /// The trusted owner engine may perform SQLite crash recovery on its existing store.
    /// This path does not create a database or provide write authority to a provider.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_owner(path: &Path) -> Result<Vault> {
        #[cfg(feature = "record-store")]
        if record_store::is_record_store(path)? {
            let (file, stamp) = record_store::read_owner(path)?;
            return Ok(Self::record_snapshot(path, file, stamp));
        }
        Self::open_portable(path)
    }

    /// Attach a local encrypted chooser index file so targeted single-item writes update it
    /// incrementally without rebuilding from the whole vault. The key must be independent of
    /// the vault root key and never synced.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    pub fn attach_web_chooser_index(
        &mut self,
        index_path: PathBuf,
        independent_key: Zeroizing<[u8; 32]>,
    ) {
        self.chooser_index = Some(chooser_index::AttachedChooserIndex {
            path: index_path,
            key: independent_key,
        });
    }

    /// Detach any previously attached local chooser index.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    pub fn detach_web_chooser_index(&mut self) {
        self.chooser_index = None;
    }

    /// Rebuild and atomically publish the attached encrypted chooser index for the vault's
    /// current committed record-store generation.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    pub fn rebuild_web_chooser_index(&self) -> Result<()> {
        let attached = self
            .chooser_index
            .as_ref()
            .ok_or(Error::Format("chooser index not attached"))?;
        chooser_index::publish_web_chooser_index(self, &attached.path, &attached.key)
    }

    /// The current `(store_id, generation)` of a record-store vault.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    pub fn record_store_identity(&self) -> Result<(&str, i64)> {
        record_store::identity(
            self.record_stamp
                .as_ref()
                .ok_or(Error::Format("record store required"))?,
        )
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    fn record_snapshot(path: &Path, file: VaultFile, stamp: record_store::Stamp) -> Vault {
        Vault {
            path: Some(path.to_path_buf()),
            record_stamp: Some(stamp),
            #[cfg(feature = "root-key")]
            chooser_index: None,
            file,
            unlocked: None,
            partial: false,
            write_held: false,
        }
    }

    fn open_portable(path: &Path) -> Result<Vault> {
        let bytes = match read_bounded(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NotFound),
            Err(e) => return Err(Error::Io(e.kind().to_string())),
        };
        let mut vault = Self::open_from_bytes(&bytes)?;
        vault.path = Some(path.to_path_buf());
        Ok(vault)
    }

    /// `open` over the bytes of a vault file: parse, check the format and suite, validate the cost. Locked, and in
    /// memory only: `persist` writes nothing.
    pub fn open_from_bytes(bytes: &[u8]) -> Result<Vault> {
        if bytes.len() > MAX_VAULT_BYTES {
            return Err(Error::Format("too large"));
        }
        let raw: RawVaultFile =
            serde_json::from_slice(bytes).map_err(|_| Error::Format("malformed"))?;
        let file = check_file(raw)?;
        file.kdf.validate()?;
        Ok(Vault {
            path: None,
            #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
            record_stamp: None,
            #[cfg(all(
                not(target_arch = "wasm32"),
                feature = "record-store",
                feature = "root-key"
            ))]
            chooser_index: None,
            file,
            unlocked: None,
            partial: false,
            write_held: false,
        })
    }

    /// Portable sealed JSON, independent of the local storage backend. Works locked.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.ensure_record_current()?;
        let bytes =
            |file: &VaultFile| serde_json::to_vec(file).map_err(|_| Error::Format("vault file"));
        // Inside `in_one_write` the integrity value is from before the changes: seal the copy that leaves.
        match (&self.unlocked, self.write_held) {
            (Some(unlocked), true) => {
                let mut file = self.file.clone();
                integrity::reseal(&mut file, &unlocked.root, None)?;
                bytes(&file)
            }
            _ => bytes(&self.file),
        }
    }

    /// The vault's header with no collections and no items, sealed as a whole file of its own: what a device that
    /// joins gets before sync brings the content. Needs the vault unlocked.
    pub fn skeleton_bytes(&self) -> Result<Vec<u8>> {
        let mut file = self.file.clone();
        file.collections.clear();
        file.items.clear();
        file.extra.clear();
        integrity::reseal(&mut file, &self.keys()?.root, None)?;
        serde_json::to_vec(&file).map_err(|_| Error::Format("vault file"))
    }

    /// The key derivation settings and salt (hex) of this vault. Works locked; neither is secret.
    pub fn kdf(&self) -> (KdfParams, &str) {
        (self.file.kdf, &self.file.salt)
    }

    /// Ids of every head revision of an item, tombstone heads included. Decrypts nothing. `Unknown("item")` if absent.
    pub fn head_ids(&self, id: &str) -> Result<Vec<String>> {
        Ok(heads_of(self.stored(id)?)
            .into_iter()
            .map(|r| r.id.clone())
            .collect())
    }

    /// The id of the head the item reads through. `Unknown("item")` if the item is deleted or absent.
    pub fn primary_revision(&self, id: &str) -> Result<String> {
        Ok(self.visible(id)?.1.id.clone())
    }

    pub fn account(&self) -> &str {
        &self.file.account
    }

    pub fn is_unlocked(&self) -> bool {
        self.ensure_record_current().is_ok() && self.unlocked.is_some()
    }

    #[cfg(feature = "engine")]
    pub(crate) fn is_invalidated(&self) -> bool {
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if let Some(stamp) = &self.record_stamp {
            return stamp.is_invalidated();
        }
        false
    }

    fn ensure_record_current(&self) -> Result<()> {
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if let Some(stamp) = &self.record_stamp {
            stamp.ensure_current()?;
        }
        Ok(())
    }

    /// Open the key hierarchy with the master password. A wrong password and an altered file both answer
    /// `UnlockFailed`.
    pub fn unlock(&mut self, password: &str) -> Result<()> {
        self.ensure_record_current()?;
        let master =
            MasterKeys::derive_hex(password, &self.file.salt, self.file.kdf, &self.file.account)?;
        match self.unlock_with_master_keys(master) {
            Err(Error::UnlockFailed) => self.unlock_with_pending_password(password),
            other => other,
        }
    }

    /// The new password of an unconfirmed change opens the vault through its pending wrap. Nothing is committed, and
    /// its keys are not kept: [`Vault::settle_password_change`] decides which password this vault has.
    fn unlock_with_pending_password(&mut self, password: &str) -> Result<()> {
        let pending = self.unconfirmed_password().ok_or(Error::UnlockFailed)?;
        pending.kdf.validate()?;
        let account = &self.file.account;
        let next = MasterKeys::derive_hex(password, &pending.salt, pending.kdf, account)?;
        let aad = RootAad {
            account,
            kdf: pending.kdf,
            salt: &pending.salt,
        };
        let root =
            unwrap_key(next.opening(), &aad, &pending.root_key).map_err(|_| Error::UnlockFailed)?;
        self.unlock_with_root(root)
    }

    /// The unconfirmed change, unless the header it was made from has since been replaced.
    fn unconfirmed_password(&self) -> Option<UnconfirmedPassword> {
        let value = self.file.extra.get(PENDING_PASSWORD)?;
        let pending: UnconfirmedPassword = serde_json::from_value(value.clone()).ok()?;
        (pending.replaces == self.file.root_key).then_some(pending)
    }

    /// `unlock` for a host that already derived the keys, to answer a Worker challenge before it had the vault.
    pub fn unlock_with_master_keys(&mut self, master: MasterKeys) -> Result<()> {
        self.ensure_record_current()?;
        let root = self.root_under(&master)?;
        self.unlock_with_root(root)?;
        if let Some(unlocked) = &mut self.unlocked {
            unlocked.master = Some(master);
        }
        Ok(())
    }

    fn root_under(&self, master: &MasterKeys) -> Result<Key> {
        let aad = RootAad {
            account: &self.file.account,
            kdf: self.file.kdf,
            salt: &self.file.salt,
        };
        unwrap_key(master.opening(), &aad, &self.file.root_key).map_err(|_| Error::UnlockFailed)
    }

    /// Open the key hierarchy from an Account Root Key that something other than the password released (a device
    /// record, `device.rs`; a recovery passkey or code). The integrity value must open under it and match the file,
    /// and every collection key at every epoch must open, so a stale or foreign root and an altered file both answer
    /// `UnlockFailed` and leave the vault locked.
    pub(crate) fn unlock_with_root(&mut self, root: Key) -> Result<()> {
        self.ensure_record_current()?;
        integrity::verify(&self.file, &root, !self.partial).map_err(|_| Error::UnlockFailed)?;
        let account = self.file.account.clone();
        let mut collections = BTreeMap::new();
        for c in &self.file.collections {
            collections.insert(c.id.clone(), open_collection(&root, &account, c)?);
        }
        self.unlocked = Some(Unlocked {
            root,
            collections,
            master: None,
        });
        Ok(())
    }

    /// A copy of the Account Root Key, for a host that seals it under a key of its own (feature `root-key`).
    #[cfg(feature = "root-key")]
    pub fn export_root_key(&self) -> Result<crate::secret::RootKey> {
        Ok(crate::secret::RootKey(Key::from_slice(
            self.keys()?.root.expose(),
        )?))
    }

    /// Unlock from an Account Root Key the host unsealed (feature `root-key`). It must pass the integrity check; a key
    /// that is not this vault's root answers `UnlockFailed` and the vault stays locked.
    #[cfg(feature = "root-key")]
    pub fn unlock_with_root_key(&mut self, root: crate::secret::RootKey) -> Result<()> {
        let crate::secret::RootKey(key) = root;
        self.unlock_with_root(key)
    }

    /// A copy of the Account Root Key, for a device record to wrap. The copy is zeroed on drop like the original.
    #[cfg(feature = "protected-unlock")]
    pub(crate) fn export_root(&self) -> Result<Key> {
        Key::from_slice(self.keys()?.root.expose())
    }

    /// Drop every key. Reading or changing items needs `unlock` again.
    pub fn lock(&mut self) {
        self.unlocked = None;
    }

    /// The password's keys, for registering and using the Worker proof key. `None` when the vault was opened another
    /// way; [`Vault::confirm_password`] brings them back. Also `None` while a password change is unconfirmed, so
    /// nothing is registered or wrapped under a password that may already be replaced.
    pub fn master_keys(&self) -> Option<&MasterKeys> {
        if self.password_change_pending() {
            return None;
        }
        self.unlocked.as_ref().and_then(|u| u.master.as_ref())
    }

    /// Check the current master password on an unlocked vault, and keep its keys. `UnlockFailed` when it is wrong.
    pub fn confirm_password(&mut self, password: &str) -> Result<()> {
        self.keys()?;
        let master =
            MasterKeys::derive_hex(password, &self.file.salt, self.file.kdf, &self.file.account)?;
        if !keys_equal(&self.root_under(&master)?, &self.keys()?.root) {
            return Err(Error::UnlockFailed);
        }
        self.keys_mut()?.master = Some(master);
        Ok(())
    }

    /// Re-wrap the root key under a new password. It takes the current password even though the vault is unlocked, so
    /// an unattended unlocked device cannot be taken over. The collections and items are unchanged. The result holds
    /// the old keys: the host replaces the Worker proof key with them.
    pub fn change_password(
        &mut self,
        current_password: &str,
        new_password: &str,
    ) -> Result<PasswordChange> {
        let pending = self.prepare_password_change(current_password, new_password)?;
        let previous = pending
            .previous
            .as_ref()
            .map(MasterKeys::copy)
            .ok_or(Error::Locked)?;
        self.commit_password(pending)?;
        Ok(PasswordChange { previous })
    }

    /// The first half of [`Vault::change_password`]: check the current password and derive the new one. Nothing is
    /// written.
    pub fn prepare_password_change(
        &mut self,
        current_password: &str,
        new_password: &str,
    ) -> Result<PendingPassword> {
        crate::strength::check_master_password(new_password)?;
        if self.password_change_pending() {
            return Err(Error::Conflict);
        }
        self.confirm_password(current_password)?;
        let previous = self.master_keys().map(MasterKeys::copy);
        self.pending(previous, new_password)
    }

    /// A new master password without the old one: the forgotten password recovery (R9), after the vault was opened by
    /// a device unlock, a recovery passkey or the recovery code. A host must not offer it otherwise. Nothing is
    /// written until [`Vault::commit_password`].
    pub fn prepare_password_reset(&self, new_password: &str) -> Result<PendingPassword> {
        crate::strength::check_master_password(new_password)?;
        self.pending(None, new_password)
    }

    /// `prepare_password_reset` and `commit_password` in one, for a host with no Worker to tell.
    pub fn reset_password_after_recovery(&mut self, new_password: &str) -> Result<()> {
        let pending = self.prepare_password_reset(new_password)?;
        self.commit_password(pending)
    }

    fn pending(&self, previous: Option<MasterKeys>, new_password: &str) -> Result<PendingPassword> {
        let account = &self.file.account;
        let kdf = self.file.kdf;
        let salt = new_salt()?;
        let next = MasterKeys::derive_hex(new_password, &salt, kdf, account)?;
        let aad = RootAad {
            account,
            kdf,
            salt: &salt,
        };
        let root_key = wrap_key(next.opening(), &aad, &self.keys()?.root)?;
        Ok(PendingPassword {
            previous,
            next,
            salt,
            kdf,
            root_key,
            replaces: self.file.root_key.clone(),
        })
    }

    /// Write `pending` into the vault before the Worker is told, so that no lost answer, crash or failed write can
    /// leave the Worker with a key this vault cannot reproduce. Both passwords open the vault until it is settled.
    /// `now` is this device's clock in seconds.
    pub fn record_password_change(&mut self, pending: &PendingPassword, now: u64) -> Result<()> {
        self.keys()?;
        if pending.replaces != self.file.root_key {
            return Err(Error::Conflict);
        }
        let record = serde_json::to_value(UnconfirmedPassword {
            salt: pending.salt.clone(),
            kdf: pending.kdf,
            root_key: pending.root_key.clone(),
            replaces: pending.replaces.clone(),
            expires_at: now.saturating_add(WORKER_CHALLENGE_SECONDS),
        })
        .map_err(|_| Error::Format("vault file"))?;
        let previous = self.file.clone();
        self.file.extra.insert(PENDING_PASSWORD.to_string(), record);
        let written = self
            .set_local_record_in_memory(PENDING_KEYS, Some(&pending.next.to_bytes()))
            .and_then(|()| self.persist());
        if written.is_err() {
            self.file = previous;
        }
        written
    }

    /// Whether a password change is waiting for the Worker to say which password it holds.
    pub fn password_change_pending(&self) -> bool {
        self.unconfirmed_password().is_some()
    }

    /// Give up the unconfirmed change: the Worker does not hold it.
    pub fn drop_password_change(&mut self) -> Result<()> {
        self.keys()?;
        let previous = self.file.clone();
        if self.file.extra.remove(PENDING_PASSWORD).is_none() {
            return Ok(());
        }
        let written = self
            .set_local_record_in_memory(PENDING_KEYS, None)
            .and_then(|()| self.persist());
        if written.is_err() {
            self.file = previous;
        }
        written
    }

    /// Settle an unconfirmed change against the salt the Worker holds now. `Some(true)`: it has the new password, which
    /// is now this vault's. `Some(false)`: it does not and will not, and the change is gone. `None`: nothing to settle,
    /// or the request can still arrive, so the change is kept. `now` is this device's clock in seconds; `u64::MAX` when
    /// the request was answered and so cannot arrive later.
    pub fn settle_password_change(&mut self, worker_salt: &str, now: u64) -> Result<Option<bool>> {
        let Some(pending) = self.unconfirmed_password() else {
            return Ok(None);
        };
        if worker_salt.eq_ignore_ascii_case(&pending.salt) {
            self.finish_password_change(pending)?;
            return Ok(Some(true));
        }
        // Bounded on both sides, so a clock set back cannot keep it pending.
        let in_flight = pending
            .expires_at
            .checked_sub(now)
            .is_some_and(|left| left <= WORKER_CHALLENGE_SECONDS);
        if in_flight && worker_salt.eq_ignore_ascii_case(&self.file.salt) {
            return Ok(None);
        }
        self.drop_password_change()?;
        Ok(Some(false))
    }

    /// With no Worker to ask: the password the person types as the current one is the one kept.
    pub fn resolve_password_change(&mut self, password: &str) -> Result<()> {
        let Some(pending) = self.unconfirmed_password() else {
            return Ok(());
        };
        if self.confirm_password(password).is_ok() {
            return self.drop_password_change();
        }
        let account = &self.file.account;
        let next = MasterKeys::derive_hex(password, &pending.salt, pending.kdf, account)?;
        let (held, _) = self.kept_keys(PENDING_KEYS)?.ok_or(Error::UnlockFailed)?;
        if held.proof_public_key() != next.proof_public_key() {
            return Err(Error::UnlockFailed);
        }
        self.finish_password_change(pending)
    }

    fn finish_password_change(&mut self, pending: UnconfirmedPassword) -> Result<()> {
        let lost = Error::Format("pending password");
        let (keys, _) = self.kept_keys(PENDING_KEYS)?.ok_or(lost)?;
        self.write_password(pending.root_key, pending.salt, pending.kdf, keys)
    }

    /// The keys a local record holds, and what follows them.
    fn kept_keys(&self, name: &str) -> Result<Option<(MasterKeys, Zeroizing<Vec<u8>>)>> {
        let Some(record) = self.local_record(name)? else {
            return Ok(None);
        };
        let bad = Error::Format("password keys");
        let (keys, rest) = record.split_at_checked(KEYS_LEN).ok_or(bad)?;
        let rest = Zeroizing::new(rest.to_vec());
        Ok(Some((MasterKeys::from_bytes_pair(keys)?, rest)))
    }

    /// `header` was written on a password this vault has since replaced, and the server may not have the new one yet:
    /// put the new password over `root` in it. The keys returned are the new password's.
    fn rewrap_replaced_password(
        &self,
        root: &Key,
        header: &mut VaultFile,
    ) -> Result<Option<MasterKeys>> {
        let Some((keys, replaced)) = self.kept_keys(PASSWORD_KEYS)? else {
            return Ok(None);
        };
        let mut replaced = replaced.split(|b| *b == b' ');
        if !replaced.any(|salt| salt == header.salt.as_bytes()) {
            return Ok(None);
        }
        // Kept from an older change than the password this vault has now: they must not go under its salt.
        let current = RootAad {
            account: &self.file.account,
            kdf: self.file.kdf,
            salt: &self.file.salt,
        };
        if unwrap_key(keys.opening(), &current, &self.file.root_key).is_err() {
            return Ok(None);
        }
        header.salt = self.file.salt.clone();
        header.kdf = self.file.kdf;
        let aad = RootAad {
            account: &self.file.account,
            kdf: header.kdf,
            salt: &header.salt,
        };
        header.root_key = wrap_key(keys.opening(), &aad, root)?;
        Ok(Some(keys))
    }

    /// The server has this vault's header: the keys kept for a password change are no longer needed.
    pub fn forget_password_keys(&mut self) -> Result<()> {
        if self.local_record(PASSWORD_KEYS)?.is_some() {
            self.set_local_record(PASSWORD_KEYS, None)?;
        }
        Ok(())
    }

    /// Write a prepared password. `Conflict` if the root key was rotated or the password changed since it was
    /// prepared. A change that was already settled answers `Ok`.
    pub fn commit_password(&mut self, pending: PendingPassword) -> Result<()> {
        self.keys()?;
        if pending.root_key == self.file.root_key {
            return Ok(());
        }
        if pending.replaces != self.file.root_key {
            return Err(Error::Conflict);
        }
        self.write_password(pending.root_key, pending.salt, pending.kdf, pending.next)
    }

    /// Replace the password wrap, record the header it replaces and clear any unconfirmed change, in one write.
    fn write_password(
        &mut self,
        root_key: Envelope,
        salt: String,
        kdf: KdfParams,
        keys: MasterKeys,
    ) -> Result<()> {
        let replaced = self.replaced_headers_with_current()?;
        let mut kept = keys.to_bytes();
        if let Some((_, salts)) = self.kept_keys(PASSWORD_KEYS)? {
            kept.extend_from_slice(&salts);
        }
        kept.push(b' ');
        kept.extend_from_slice(self.file.salt.as_bytes());
        let previous = self.file.clone();
        self.file.root_key = root_key;
        self.file.salt = salt;
        self.file.kdf = kdf;
        self.file.extra.remove(PENDING_PASSWORD);
        let write_result = self
            .set_local_record_in_memory(rotation::REPLACED_HEADERS, Some(&replaced))
            .and_then(|()| self.set_local_record_in_memory(PASSWORD_KEYS, Some(&kept)))
            .and_then(|()| self.set_local_record_in_memory(PENDING_KEYS, None))
            .and_then(|()| self.persist());
        if let Err(e) = write_result {
            self.file = previous;
            return Err(e);
        }
        self.keys_mut()?.master = Some(keys);
        Ok(())
    }

    /// Adds a collection. A name another collection already has (compared trimmed, without case) answers
    /// `AlreadyExists`. `adopt_collection` does not refuse one: two devices may name theirs alike, and the ids differ.
    pub fn add_collection(&mut self, name: &str) -> Result<Collection> {
        let name = name.trim();
        if name.is_empty() || name.len() > 120 {
            return Err(Error::Invalid {
                what: "collection name",
                reason: "must be 1 to 120 characters",
            });
        }
        if self
            .collection_names()?
            .iter()
            .any(|(_, held)| held.to_lowercase() == name.to_lowercase())
        {
            return Err(Error::AlreadyExists);
        }
        let id = random_id("col_")?;
        let key = Key::random()?;
        self.insert_collection(id, name, 1, key)
    }

    /// Add a collection that exists on another device, under its id, name and key epoch. The key is the one the
    /// other device holds at `epoch` (from key distribution). Earlier epochs, if any, come with
    /// `import_collection_key`. An id that is already here answers `AlreadyExists`.
    pub fn adopt_collection(
        &mut self,
        id: &str,
        name: &str,
        epoch: u64,
        key: &[u8; 32],
    ) -> Result<Collection> {
        let name = name.trim();
        if name.is_empty() || name.len() > 120 {
            return Err(Error::Invalid {
                what: "collection name",
                reason: "must be 1 to 120 characters",
            });
        }
        if !valid_id(id) {
            return Err(Error::Invalid {
                what: "collection id",
                reason: "is not well formed",
            });
        }
        if epoch == 0 {
            return Err(Error::Invalid {
                what: "key epoch",
                reason: "starts at 1",
            });
        }
        self.keys()?;
        if self.file.collections.iter().any(|c| c.id == id) {
            return Err(Error::AlreadyExists);
        }
        self.insert_collection(id.to_string(), name, epoch, Key::from_slice(key)?)
    }

    fn insert_collection(
        &mut self,
        id: String,
        name: &str,
        epoch: u64,
        key: Key,
    ) -> Result<Collection> {
        let account = self.file.account.clone();
        let stored = StoredCollection {
            id: id.clone(),
            epoch,
            key: wrap_key(
                &self.keys()?.root,
                &collection_key_aad(&account, &id, epoch),
                &key,
            )?,
            name: seal(
                &key,
                &collection_name_aad(&account, &id, epoch),
                name.as_bytes(),
            )?,
            old_keys: Vec::new(),
        };
        self.file.collections.push(stored);
        let mut keys = BTreeMap::new();
        keys.insert(epoch, key);
        self.keys_mut()?.collections.insert(
            id.clone(),
            CollectionKeys {
                current: epoch,
                keys,
            },
        );
        self.persist()?;
        Ok(Collection {
            id,
            name: name.to_string(),
            items: 0,
        })
    }

    /// Every collection's id and name, in file order. Opens no item.
    pub fn collection_names(&self) -> Result<Vec<(String, String)>> {
        let keys = self.keys()?;
        self.file
            .collections
            .iter()
            .map(|c| {
                let key = keys
                    .collections
                    .get(&c.id)
                    .ok_or(Error::Authentication)?
                    .key(c.epoch)?;
                let aad = collection_name_aad(&self.file.account, &c.id, c.epoch);
                let name = String::from_utf8(open(key, &aad, &c.name)?.to_vec())
                    .map_err(|_| Error::Authentication)?;
                Ok((c.id.clone(), name))
            })
            .collect()
    }

    /// Every collection with its item count. Items in the trash are not counted.
    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in self.list()? {
            *counts.entry(item.collection).or_default() += 1;
        }
        Ok(self
            .collection_names()?
            .into_iter()
            .map(|(id, name)| Collection {
                items: counts.get(&id).copied().unwrap_or(0),
                id,
                name,
            })
            .collect())
    }

    // ---- collection key epochs ----------------------------------------------------------------------------

    /// The epoch new revisions of this collection are sealed under.
    pub fn collection_epoch(&self, collection: &str) -> Result<u64> {
        Ok(self
            .keys()?
            .collections
            .get(collection)
            .ok_or(Error::Unknown("collection"))?
            .current)
    }

    /// Every epoch whose key this vault holds for the collection, oldest first.
    pub fn collection_epochs(&self, collection: &str) -> Result<Vec<u64>> {
        Ok(self
            .keys()?
            .collections
            .get(collection)
            .ok_or(Error::Unknown("collection"))?
            .keys
            .keys()
            .copied()
            .collect())
    }

    /// Start the collection's next key epoch with a new random key and return the epoch. Nothing is re-encrypted:
    /// existing revisions stay under their epoch (the old key is kept, wrapped under the root key) and the next
    /// revision written to the collection uses the new one. The collection name is re-sealed under the new key. If the
    /// file cannot be written nothing changes.
    pub fn rotate_collection(&mut self, collection: &str) -> Result<u64> {
        let next = self
            .collection_epoch(collection)?
            .checked_add(1)
            .ok_or(Error::Invalid {
                what: "key epoch",
                reason: "cannot grow further",
            })?;
        self.install_epoch(collection, next, Key::random()?)?;
        Ok(next)
    }

    /// The key of one epoch, for key distribution (the sync crate wraps it to each device's key). The only way a
    /// collection key leaves the vault. A removed or never-held epoch answers `Unknown`.
    pub fn export_collection_key(
        &self,
        collection: &str,
        epoch: u64,
    ) -> Result<CollectionKeyExport> {
        let held = self
            .keys()?
            .collections
            .get(collection)
            .ok_or(Error::Unknown("collection"))?;
        let key = held
            .keys
            .get(&epoch)
            .ok_or(Error::Unknown("collection key epoch"))?;
        Ok(CollectionKeyExport {
            collection: collection.to_string(),
            epoch,
            key: Zeroizing::new(*key.expose()),
        })
    }

    /// Keep a collection key received from another device. A newer epoch than the current one becomes current (the
    /// name is re-sealed under it); an older one is kept so old revisions open. An epoch already held must carry the
    /// same key: a different key at a held epoch is refused, whoever sent it. Returns whether the key was new.
    pub fn import_collection_key(
        &mut self,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
    ) -> Result<bool> {
        if epoch == 0 {
            return Err(Error::Invalid {
                what: "key epoch",
                reason: "starts at 1",
            });
        }
        let incoming = Key::from_slice(key)?;
        if let Some(held) = self
            .keys()?
            .collections
            .get(collection)
            .ok_or(Error::Unknown("collection"))?
            .keys
            .get(&epoch)
        {
            return if keys_equal(held, &incoming) {
                Ok(false)
            } else {
                Err(Error::Invalid {
                    what: "collection key",
                    reason: "a different key already holds this epoch",
                })
            };
        }
        self.install_epoch(collection, epoch, incoming)?;
        Ok(true)
    }

    /// Add `key` as the key of `epoch` (not yet held). If `epoch` is above the current one it becomes current.
    /// The file is written before the in-memory keys change, and restored if the write fails.
    fn install_epoch(&mut self, collection: &str, epoch: u64, key: Key) -> Result<()> {
        let at = self
            .file
            .collections
            .iter()
            .position(|c| c.id == collection)
            .ok_or(Error::Unknown("collection"))?;
        let account = self.file.account.clone();
        let replacement = {
            let unlocked = self.keys()?;
            let held = unlocked
                .collections
                .get(collection)
                .ok_or(Error::Unknown("collection"))?;
            let stored = self
                .file
                .collections
                .get(at)
                .ok_or(Error::Unknown("collection"))?;
            let wrapped = wrap_key(
                &unlocked.root,
                &collection_key_aad(&account, collection, epoch),
                &key,
            )?;
            let mut old_keys = stored.old_keys.clone();
            if epoch > stored.epoch {
                // The new key becomes current: the name moves with it, the previous current key becomes an old one.
                let name = open(
                    held.key(stored.epoch)?,
                    &collection_name_aad(&account, collection, stored.epoch),
                    &stored.name,
                )?;
                old_keys.push(StoredEpochKey {
                    epoch: stored.epoch,
                    key: stored.key.clone(),
                });
                old_keys.sort_by_key(|k| k.epoch);
                StoredCollection {
                    id: stored.id.clone(),
                    epoch,
                    key: wrapped,
                    name: seal(
                        &key,
                        &collection_name_aad(&account, collection, epoch),
                        &name,
                    )?,
                    old_keys,
                }
            } else {
                old_keys.push(StoredEpochKey {
                    epoch,
                    key: wrapped,
                });
                old_keys.sort_by_key(|k| k.epoch);
                StoredCollection {
                    id: stored.id.clone(),
                    epoch: stored.epoch,
                    key: stored.key.clone(),
                    name: stored.name.clone(),
                    old_keys,
                }
            }
        };
        let slot = self
            .file
            .collections
            .get_mut(at)
            .ok_or(Error::Unknown("collection"))?;
        let previous = std::mem::replace(slot, replacement);
        if let Err(e) = self.persist() {
            if let Some(slot) = self.file.collections.get_mut(at) {
                *slot = previous;
            }
            return Err(e);
        }
        let held = self
            .keys_mut()?
            .collections
            .get_mut(collection)
            .ok_or(Error::Unknown("collection"))?;
        held.keys.insert(epoch, key);
        if epoch > held.current {
            held.current = epoch;
        }
        Ok(())
    }

    // ---- reading ------------------------------------------------------------------------------------------

    /// Every readable item's non-secret view, in file order. A deleted or trashed item is not listed.
    pub fn list(&self) -> Result<Vec<ItemSummary>> {
        self.ensure_record_current()?;
        let mut out = Vec::with_capacity(self.file.items.len());
        for item in &self.file.items {
            if let Some(revision) = primary_live(item) {
                let body = self.body(item, revision)?;
                if body.trashed_at.is_none() {
                    out.push(summary_from(item, revision, &body));
                }
            }
        }
        Ok(out)
    }

    pub fn get(&self, id: &str) -> Result<ItemSummary> {
        let (item, revision) = self.readable(id)?;
        self.summary_of(item, revision)
    }

    /// The collection an item belongs to, tombstoned or not.
    pub fn collection_of(&self, id: &str) -> Result<String> {
        Ok(self.stored(id)?.collection.clone())
    }

    /// One secret field of one item. This is the only way a secret leaves the vault.
    pub fn reveal(&self, id: &str, field: &str) -> Result<SecretString> {
        let (item, revision) = self.readable(id)?;
        let mut body = self.body(item, revision)?;
        body.secrets
            .remove(field)
            .map(SecretString::new)
            .ok_or(Error::Unknown("secret field"))
    }

    /// Generate the current RFC 6238 TOTP code from the item's `totp_seed` (or fallback `totp`) secret.
    /// The seed is decrypted inside the vault and zeroed on drop; only the timed code leaves.
    pub fn totp(&self, id: &str, now_seconds: u64) -> Result<crate::totp::TotpCode> {
        let seed = match self.reveal(id, crate::totp::SEED_FIELD) {
            Ok(secret) => secret,
            Err(Error::Unknown(_)) => self.reveal(id, crate::totp::FALLBACK_SEED_FIELD)?,
            Err(err) => return Err(err),
        };
        let params = crate::totp::parse(seed.expose())?;
        drop(seed);
        crate::totp::code(&params, now_seconds)
    }

    /// Items saved for exactly this page origin.
    pub fn matches_for(&self, page_url: &str) -> Result<Vec<ItemSummary>> {
        let page = Origin::parse(page_url)?;
        Ok(self
            .list()?
            .into_iter()
            .filter(|item| {
                let saved: Vec<Origin> = item
                    .origins
                    .iter()
                    .filter_map(|o| Origin::parse(o).ok())
                    .collect();
                fills_on(&saved, &page)
            })
            .collect())
    }

    /// Every head of an item, oldest first, with a tombstone head included. An item whose every head is a tombstone
    /// reads as absent, like `get`.
    pub fn heads(&self, id: &str) -> Result<Vec<HeadInfo>> {
        let item = self.stored(id)?;
        if primary_live(item).is_none() {
            return Err(Error::Unknown("item"));
        }
        self.head_infos(item)
    }

    /// Does the file hold anything of item `id`, its deletion included?
    pub fn has_record(&self, id: &str) -> bool {
        self.file.items.iter().any(|item| item.id == id)
    }

    /// Items with more than one head that still have a live head, in file order. Resolve each with `resolve`.
    pub fn conflicts(&self) -> Result<Vec<Conflict>> {
        let mut out = Vec::new();
        for item in &self.file.items {
            if primary_live(item).is_none() || heads_of(item).len() < 2 {
                continue;
            }
            out.push(Conflict {
                item: item.id.clone(),
                collection: item.collection.clone(),
                heads: self.head_infos(item)?,
            });
        }
        Ok(out)
    }

    fn head_infos(&self, item: &StoredItem) -> Result<Vec<HeadInfo>> {
        heads_of(item)
            .into_iter()
            .map(|head| {
                Ok(HeadInfo {
                    revision: head.id.clone(),
                    parents: head.parents.clone(),
                    epoch: head.epoch,
                    updated_at: head.time(),
                    tombstone: head.tombstone,
                    summary: if head.tombstone {
                        None
                    } else {
                        Some(self.summary_of(item, head)?)
                    },
                })
            })
            .collect()
    }

    // ---- writing ------------------------------------------------------------------------------------------

    /// Runs `work`, then writes the file once, however many changes `work` made. Every other write replaces the whole
    /// file, so a long list of changes costs a full write each without this. If `work` or the write fails, the items,
    /// the collections and the keys are as they were before and the file is untouched. A call inside `work` joins the
    /// outer one.
    pub fn in_one_write<T, E: From<Error>>(
        &mut self,
        work: impl FnOnce(&mut Vault) -> core::result::Result<T, E>,
    ) -> core::result::Result<T, E> {
        if self.write_held {
            return work(self);
        }
        let file = self.file.clone();
        let unlocked = self.unlocked.as_ref().map(Unlocked::copy);
        self.write_held = true;
        let held = HeldWrite(self);
        let worked = work(&mut *held.0);
        drop(held);
        let done = worked.and_then(|value| {
            self.persist()?;
            Ok(value)
        });
        if done.is_err() {
            self.file = file;
            self.unlocked = unlocked;
        }
        done
    }

    /// Create an item, or write a new revision of one. `now` is the caller's clock in Unix seconds. The new
    /// revision is sealed under the collection's current epoch and names the item's single head as its parent. An
    /// item with conflicting heads refuses (`Invalid`): resolve first. A deleted item answers `Unknown`.
    pub fn save(&mut self, draft: ItemDraft, now: u64) -> Result<ItemSummary> {
        let title = draft.title.trim().to_string();
        if title.is_empty() || title.len() > 300 {
            return Err(Error::Invalid {
                what: "title",
                reason: "must be 1 to 300 characters",
            });
        }
        let mut origins = Vec::with_capacity(draft.origins.len());
        for origin in &draft.origins {
            origins.push(Origin::parse(origin)?.to_string());
        }
        let (item_id, parents, n, old, existing) = match &draft.id {
            Some(id) => {
                let at = self.item_at(id)?;
                let (item, head) = self.readable(id)?;
                if heads_of(item).len() > 1 {
                    return Err(conflict_error());
                }
                (
                    id.clone(),
                    vec![head.id.clone()],
                    head.n.saturating_add(1),
                    Some((head.id.clone(), self.body(item, head)?)),
                    Some(at),
                )
            }
            None => (random_id("item_")?, Vec::new(), 1, None, None),
        };
        let meta = match draft.meta {
            Some(meta) => meta.normalized()?,
            None => old
                .as_ref()
                .map(|(_, b)| b.meta.clone())
                .unwrap_or_default(),
        };
        meta.check_placement(&draft.fields)?;
        let mut body = Body {
            kind: draft.kind,
            title,
            username: draft
                .username
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty()),
            origins,
            fields: draft.fields,
            secrets: draft
                .secrets
                .iter()
                .map(|(name, value)| (name.clone(), value.expose().to_string()))
                .collect(),
            meta,
            trashed_at: None,
            history: Vec::new(),
            // Fields a newer version wrote survive an edit made by this one.
            extra: old
                .as_ref()
                .map(|(_, b)| b.extra.clone())
                .unwrap_or_default(),
        };
        crate::template::derive(body.kind, &mut body.fields, &body.secrets);
        if let Some((_, old)) = &old {
            renew_marks_of_changed_secrets(&mut body, old);
        }
        if let (Some((revision, old)), true) = (&old, draft.keep_history) {
            remember(&mut body, old, revision, now);
        }
        self.push_revision(
            NextRevision {
                existing,
                item_id: &item_id,
                collection: &draft.collection,
                parents,
                n,
                now,
            },
            &mut body,
        )?;
        self.get(&item_id)
    }

    /// Seals `body` as a new revision under the collection's current key and writes the file. If the write fails the
    /// vault is as it was.
    fn push_revision(&mut self, next: NextRevision<'_>, body: &mut Body) -> Result<()> {
        let NextRevision {
            existing,
            item_id,
            collection,
            parents,
            n,
            now,
        } = next;
        let epoch = self.collection_epoch(collection)?;
        let id = random_id("rev_")?;
        let plaintext = encode_body(body)?;
        if plaintext.len() > MAX_SYNCED_BODY_BYTES
            && !self
                .collection_names()?
                .iter()
                .any(|(id, name)| id == collection && name == AGENT_COLLECTION)
        {
            return Err(history::too_large());
        }
        let mut revision = StoredRevision::unsealed(id, collection, parents, epoch, n, now, None);
        self.seal_revision(item_id, &mut revision, Some(&plaintext))?;
        let previous = match existing {
            Some(at) => {
                let item = self.file.items.get_mut(at).ok_or(Error::Unknown("item"))?;
                let previous = item.clone();
                item.collection = collection.to_string();
                item.revisions.push(revision);
                prune(item);
                Some((at, previous))
            }
            None => {
                self.file.items.push(StoredItem {
                    id: item_id.to_string(),
                    collection: collection.to_string(),
                    revisions: vec![revision],
                });
                None
            }
        };
        if let Err(e) = self.persist_pushed_revision(existing) {
            match previous {
                Some((at, item)) => {
                    if let Some(slot) = self.file.items.get_mut(at) {
                        *slot = item;
                    }
                }
                None => {
                    self.file.items.pop();
                }
            }
            return Err(e);
        }
        Ok(())
    }

    /// Delete an item: write a tombstone revision over its head, using the system clock for the retention time.
    /// Not on wasm32, which has no system clock: use `delete_at`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn delete(&mut self, id: &str) -> Result<()> {
        self.delete_at(id, system_now()?).map(|_| ())
    }

    /// `delete` with the caller's clock. The tombstone may be purged `TOMBSTONE_RETENTION_SECS` after `now`. The
    /// content of the deleted revision is dropped at once. An item with conflicting heads refuses (`Invalid`).
    /// Returns the tombstone's revision id, which the sync layer binds and signs.
    pub fn delete_at(&mut self, id: &str, now: u64) -> Result<String> {
        let at = self.item_at(id)?;
        self.keys()?;
        let (parent, n, collection, epoch) = {
            let item = self.file.items.get(at).ok_or(Error::Unknown("item"))?;
            if primary_live(item).is_none() {
                return Err(Error::Unknown("item"));
            }
            let heads = heads_of(item);
            if heads.len() > 1 {
                return Err(conflict_error());
            }
            let head = *heads.first().ok_or(Error::Unknown("item"))?;
            let epoch = self
                .keys()?
                .collections
                .get(&item.collection)
                .map_or(head.epoch, |c| c.current);
            (
                head.id.clone(),
                head.n.saturating_add(1),
                item.collection.clone(),
                epoch,
            )
        };
        let mut tombstone = StoredRevision::unsealed(
            random_id("rev_")?,
            &collection,
            vec![parent],
            epoch,
            n,
            now,
            Some(now.saturating_add(TOMBSTONE_RETENTION_SECS)),
        );
        self.seal_revision(id, &mut tombstone, None)?;
        let item = self.file.items.get_mut(at).ok_or(Error::Unknown("item"))?;
        let previous = item.clone();
        let tombstone_id = tombstone.id.clone();
        item.revisions.push(tombstone);
        prune(item);
        if let Err(e) = self.persist_pushed_revision(Some(at)) {
            if let Some(slot) = self.file.items.get_mut(at) {
                *slot = previous;
            }
            return Err(e);
        }
        Ok(tombstone_id)
    }

    /// Drop every item whose heads are all tombstones past their retention time. Returns how many items went. The
    /// vault enforces only the time window: a host that syncs calls this only after every active device has
    /// acknowledged the tombstones. Needs the vault unlocked.
    pub fn purge_tombstones(&mut self, now: u64) -> Result<usize> {
        self.keys()?;
        let before = self.file.items.len();
        self.file.items.retain(|item| {
            let heads = heads_of(item);
            let expired = !heads.is_empty()
                && heads.iter().all(|h| {
                    h.tombstone
                        && h.purge_after.is_some_and(|t| t <= now)
                        && h.keep_until.is_none_or(|t| t <= now)
                });
            !expired
        });
        let purged = before - self.file.items.len();
        if purged > 0 {
            self.persist()?;
        }
        Ok(purged)
    }

    /// Merge the heads of a conflicted item. `chosen` is the head whose content wins (a live head's content is
    /// re-sealed under the current epoch; a tombstone head makes the merge a tombstone). The merge revision names
    /// every head as a parent, so the item has one head again. Returns the item, or `None` when the merge is a
    /// delete. `Invalid` if the item has no conflict, `Unknown("revision")` if `chosen` is not a current head.
    pub fn resolve(&mut self, id: &str, chosen: &str, now: u64) -> Result<Option<ItemSummary>> {
        let at = self.item_at(id)?;
        self.keys()?;
        let (parents, n, collection, tombstone, plaintext, epoch) = {
            let item = self.file.items.get(at).ok_or(Error::Unknown("item"))?;
            let heads = heads_of(item);
            if heads.len() < 2 {
                return Err(Error::Invalid {
                    what: "item",
                    reason: "has no conflict to resolve",
                });
            }
            let pick = heads
                .iter()
                .copied()
                .find(|h| h.id == chosen)
                .ok_or(Error::Unknown("revision"))?;
            if pick.collection != item.collection {
                return Err(Error::Format("revision collection"));
            }
            let mut parents: Vec<String> = heads.iter().map(|h| h.id.clone()).collect();
            parents.sort();
            parents.dedup();
            let n = heads
                .iter()
                .map(|h| h.n)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let epoch = self
                .keys()?
                .collections
                .get(&item.collection)
                .ok_or(Error::Unknown("collection"))?
                .current;
            let plaintext = if pick.tombstone {
                None
            } else {
                Some(self.plain(&item.id, pick)?)
            };
            (
                parents,
                n,
                item.collection.clone(),
                pick.tombstone,
                plaintext,
                epoch,
            )
        };
        let mut merge = StoredRevision::unsealed(
            random_id("rev_")?,
            &collection,
            parents,
            epoch,
            n,
            now,
            tombstone.then(|| now.saturating_add(TOMBSTONE_RETENTION_SECS)),
        );
        self.seal_revision(id, &mut merge, plaintext.as_ref().map(|p| p.as_slice()))?;
        let item = self.file.items.get_mut(at).ok_or(Error::Unknown("item"))?;
        let previous = item.clone();
        item.revisions.push(merge);
        prune(item);
        if let Err(e) = self.persist_pushed_revision(Some(at)) {
            if let Some(slot) = self.file.items.get_mut(at) {
                *slot = previous;
            }
            return Err(e);
        }
        if tombstone {
            Ok(None)
        } else {
            Ok(Some(self.get(id)?))
        }
    }

    // ---- revision export and import ----------------------------------------------------------------------

    /// One head revision as a ciphertext envelope for another device. No plaintext and no key is in it. Only a head
    /// has content to export; any other revision answers `Unknown("revision content")`.
    pub fn export_revision(&self, item: &str, revision: &str) -> Result<RevisionEnvelope> {
        self.keys()?;
        let stored = self.stored(item)?;
        let rev = stored
            .revisions
            .iter()
            .find(|r| r.id == revision)
            .ok_or(Error::Unknown("revision"))?;
        if !rev.tombstone && (rev.key.is_none() || rev.body.is_none()) {
            return Err(Error::Unknown("revision content"));
        }
        Ok(self.envelope_of(&stored.id, rev))
    }

    fn envelope_of(&self, item: &str, rev: &StoredRevision) -> RevisionEnvelope {
        RevisionEnvelope {
            format: ENVELOPE_FORMAT.to_string(),
            suite: SUITE_V1,
            vault: self.file.account.clone(),
            collection: rev.collection.clone(),
            item: item.to_string(),
            revision: rev.id.clone(),
            parents: rev.parents.clone(),
            epoch: rev.epoch,
            tombstone: rev.tombstone,
            updated_at: rev.updated_at,
            purge_after: rev.purge_after,
            key: rev.key.clone(),
            body: rev.body.clone(),
            mark: rev.mark.clone(),
        }
    }

    /// The item's one head as an envelope whose parents are `replaced`: the revisions the other devices hold, which
    /// this vault has replaced since, maybe more than once. With the head's own parents they would see a link to a
    /// revision they never got, and a conflict. `Unknown("single head")` while the item has more than one head.
    pub fn export_superseding(
        &mut self,
        item: &str,
        replaced: &[String],
    ) -> Result<RevisionEnvelope> {
        let heads = self.head_ids(item)?;
        let [head] = heads.as_slice() else {
            return Err(Error::Unknown("single head"));
        };
        if replaced.contains(head) {
            return Err(Error::Invalid {
                what: "revision",
                reason: "is still the head",
            });
        }
        // The parents are sealed, so the envelope is sealed anew with the replaced ones. The stored head is unchanged.
        let mut revision = self
            .stored(item)?
            .revisions
            .iter()
            .find(|r| &r.id == head)
            .ok_or(Error::Unknown("revision"))?
            .clone();
        let plaintext = if revision.tombstone {
            None
        } else {
            Some(self.plain(item, &revision)?)
        };
        revision.parents = replaced.to_vec();
        revision.parents.sort();
        revision.parents.dedup();
        self.seal_revision(
            item,
            &mut revision,
            plaintext.as_ref().map(|p| p.as_slice()),
        )?;
        let envelope = self.envelope_of(item, &revision);
        envelope.check_shape()?;
        Ok(envelope)
    }

    /// Store a revision another device made. A live revision is verified first: its two envelopes must open under
    /// the collection key of its epoch with the binding (vault, collection, item, revision id, epoch) built from the
    /// envelope's own fields, and the body must be a well-formed item. A key this vault does not hold for the epoch
    /// answers `Unknown("collection key epoch")` and stores nothing, so import the key first.
    ///
    /// It is stored as a head if its parents are known (or it starts a new item), otherwise as a detached head: a
    /// second head if the item already has one, which then shows in `conflicts`. Refused: another vault's revision,
    /// an unknown collection, an item that lives in another collection (unless the revision is live and follows the
    /// item's one head: a move made on another device, which the item then follows), a revision id already held with
    /// different content, a loop in the parent links, and a live revision whose parents are all tombstones (no
    /// resurrection). A parent that was already replaced loses its sealed content; a re-import of a known revision is a no-op.
    pub fn import_revision(
        &mut self,
        envelope: &RevisionEnvelope,
        now: u64,
    ) -> Result<ImportReport> {
        self.import_revision_after(envelope, now, &[])
    }

    /// [`Vault::import_revision`] for a revision with replaced revisions between it and this vault whose content no
    /// longer exists (the server's log compaction emptied them). `ancestors` are revisions the caller has
    /// authenticated as coming before it, across any number of the missing ones. Each parent this vault does not hold
    /// becomes a stub over the ancestors it does hold, so those stop being heads. A stub is never a head, holds no
    /// content, and stays as it is if its revision arrives later. Any other head stays a conflict.
    pub fn import_revision_after(
        &mut self,
        envelope: &RevisionEnvelope,
        now: u64,
        ancestors: &[String],
    ) -> Result<ImportReport> {
        self.keys()?;
        envelope.check_shape()?;
        if envelope.vault != self.file.account {
            return Err(Error::Invalid {
                what: "revision",
                reason: "belongs to another vault",
            });
        }
        if !self.keys()?.collections.contains_key(&envelope.collection) {
            return Err(Error::Unknown("collection"));
        }
        let existing = self.file.items.iter().position(|i| i.id == envelope.item);
        if let Some(at) = existing {
            let item = self.file.items.get(at).ok_or(Error::Unknown("item"))?;
            if let Some(known) = item.revisions.iter().find(|r| r.id == envelope.revision) {
                // A stub for a revision never received has nothing to compare with.
                let stub = is_missing_stub(known);
                let same = stub
                    || known.parents == envelope.parents
                        && known.epoch == envelope.epoch
                        && known.tombstone == envelope.tombstone
                        && known.collection == envelope.collection
                        && known.updated_at == envelope.updated_at
                        && known.purge_after == envelope.purge_after
                        && (known.key.is_none()
                            || known.body.is_none()
                            || (known.key == envelope.key && known.body == envelope.body));
                return if same {
                    Ok(ImportReport {
                        item: envelope.item.clone(),
                        revision: envelope.revision.clone(),
                        outcome: ImportOutcome::AlreadyKnown,
                        heads: heads_of(item).len(),
                    })
                } else {
                    Err(Error::Invalid {
                        what: "revision",
                        reason: "that revision id already holds different content",
                    })
                };
            }
            // A move: a live revision of another collection that follows the item's one head.
            let moves = !envelope.tombstone
                && matches!(
                    heads_of(item).as_slice(),
                    [head] if envelope.parents.contains(&head.id)
                );
            if item.collection != envelope.collection && !moves {
                return Err(Error::Invalid {
                    what: "revision",
                    reason: "its item is in another collection",
                });
            }
        }
        self.verify_envelope(envelope)?;
        let mut stubs = Vec::new();
        let (n, attached) = match existing {
            Some(at) => {
                let held = self.file.items.get(at).ok_or(Error::Unknown("item"))?;
                stubs = missing_stubs(held, envelope, ancestors);
                let mut linked = held.clone();
                linked.revisions.extend(stubs.iter().cloned());
                let item = &linked;
                if would_cycle(item, &envelope.revision, &envelope.parents) {
                    return Err(Error::Invalid {
                        what: "revision",
                        reason: "its parents form a loop",
                    });
                }
                let known: Vec<&StoredRevision> = envelope
                    .parents
                    .iter()
                    .filter_map(|p| item.revisions.iter().find(|r| &r.id == p))
                    .collect();
                if !envelope.tombstone
                    && !envelope.parents.is_empty()
                    && known.len() == envelope.parents.len()
                    && known.iter().all(|r| r.tombstone)
                {
                    return Err(Error::Invalid {
                        what: "revision",
                        reason: "would bring a deleted item back",
                    });
                }
                let depth = known.iter().map(|r| r.n).max().unwrap_or(0);
                (
                    depth.saturating_add(1),
                    !envelope.parents.is_empty() && known.len() == envelope.parents.len(),
                )
            }
            None => (1, envelope.parents.is_empty()),
        };
        let revision = StoredRevision {
            id: envelope.revision.clone(),
            collection: envelope.collection.clone(),
            parents: envelope.parents.clone(),
            epoch: envelope.epoch,
            n,
            updated_at: envelope.updated_at,
            seen_at: (envelope.updated_at > now).then_some(now),
            tombstone: envelope.tombstone,
            purge_after: envelope.purge_after,
            keep_until: envelope
                .tombstone
                .then(|| now.saturating_add(TOMBSTONE_RETENTION_SECS)),
            key: envelope.key.clone(),
            body: envelope.body.clone(),
            mark: envelope.mark.clone(),
        };
        let (previous, heads) = match existing {
            Some(at) => {
                let item = self.file.items.get_mut(at).ok_or(Error::Unknown("item"))?;
                let previous = item.clone();
                item.collection = envelope.collection.clone();
                item.revisions.append(&mut stubs);
                item.revisions.push(revision);
                prune(item);
                (Some((at, previous)), heads_of(item).len())
            }
            None => {
                let mut item = StoredItem {
                    id: envelope.item.clone(),
                    collection: envelope.collection.clone(),
                    revisions: vec![revision],
                };
                prune(&mut item);
                let heads = heads_of(&item).len();
                self.file.items.push(item);
                (None, heads)
            }
        };
        if let Err(e) = self.persist_pushed_revision(existing) {
            match previous {
                Some((at, item)) => {
                    if let Some(slot) = self.file.items.get_mut(at) {
                        *slot = item;
                    }
                }
                None => {
                    self.file.items.pop();
                }
            }
            return Err(e);
        }
        Ok(ImportReport {
            item: envelope.item.clone(),
            revision: envelope.revision.clone(),
            outcome: if attached {
                ImportOutcome::Attached
            } else {
                ImportOutcome::Detached
            },
            heads,
        })
    }

    /// Open an envelope's sealed values under the binding its own fields claim. Nothing is kept.
    fn verify_envelope(&self, envelope: &RevisionEnvelope) -> Result<()> {
        let epoch_key = self
            .keys()?
            .collections
            .get(&envelope.collection)
            .ok_or(Error::Unknown("collection"))?
            .keys
            .get(&envelope.epoch)
            .ok_or(Error::Unknown("collection key epoch"))?;
        let aad = |purpose| RevAad {
            vault: &envelope.vault,
            purpose,
            collection: &envelope.collection,
            item: &envelope.item,
            revision: &envelope.revision,
            epoch: envelope.epoch,
            parents: &envelope.parents,
            updated_at: envelope.updated_at,
            tombstone: envelope.tombstone,
            purge_after: envelope.purge_after,
        };
        if envelope.tombstone {
            let mark = envelope.mark.as_ref().ok_or(Error::Authentication)?;
            open(epoch_key, &aad("tombstone"), mark)?;
            return Ok(());
        }
        let (Some(key_env), Some(body_env)) = (&envelope.key, &envelope.body) else {
            return Err(Error::Authentication);
        };
        let item_key = unwrap_key(epoch_key, &aad("item-key"), key_env)?;
        let plaintext = open(&item_key, &aad("item-body"), body_env)?;
        // A body that opens but is not an item would break every listing: refuse it here.
        serde_json::from_slice::<Body>(&unpad(&plaintext)?).map_err(|_| Error::Authentication)?;
        Ok(())
    }

    // ---- internals ----------------------------------------------------------------------------------------

    fn keys(&self) -> Result<&Unlocked> {
        self.ensure_record_current()?;
        self.unlocked.as_ref().ok_or(Error::Locked)
    }

    fn keys_mut(&mut self) -> Result<&mut Unlocked> {
        self.ensure_record_current()?;
        self.unlocked.as_mut().ok_or(Error::Locked)
    }

    fn item_at(&self, id: &str) -> Result<usize> {
        self.file
            .items
            .iter()
            .position(|i| i.id == id)
            .ok_or(Error::Unknown("item"))
    }

    fn stored(&self, id: &str) -> Result<&StoredItem> {
        self.file
            .items
            .iter()
            .find(|i| i.id == id)
            .ok_or(Error::Unknown("item"))
    }

    /// The item and the head it reads as. A tombstoned item is `Unknown("item")`.
    fn visible(&self, id: &str) -> Result<(&StoredItem, &StoredRevision)> {
        let item = self.stored(id)?;
        let revision = primary_live(item).ok_or(Error::Unknown("item"))?;
        Ok((item, revision))
    }

    /// Seal a revision's content under its epoch key, bound to everything the revision says about itself: a new item
    /// key and padded body, or for a tombstone (`None`) the empty mark.
    fn seal_revision(
        &self,
        item: &str,
        revision: &mut StoredRevision,
        plaintext: Option<&[u8]>,
    ) -> Result<()> {
        let account = &self.file.account;
        let epoch_key = self
            .keys()?
            .collections
            .get(&revision.collection)
            .ok_or(Error::Unknown("collection"))?
            .key(revision.epoch)?;
        let (key, body, mark) = match plaintext {
            Some(plaintext) => {
                let item_key = Key::random()?;
                let key = wrap_key(
                    epoch_key,
                    &revision.aad(account, item, "item-key"),
                    &item_key,
                )?;
                let body = seal(
                    &item_key,
                    &revision.aad(account, item, "item-body"),
                    &pad(plaintext),
                )?;
                (Some(key), Some(body), None)
            }
            None => {
                let mark = seal(epoch_key, &revision.aad(account, item, "tombstone"), b"")?;
                (None, None, Some(mark))
            }
        };
        revision.key = key;
        revision.body = body;
        revision.mark = mark;
        Ok(())
    }

    /// The decrypted body bytes of a revision that holds content, without the padding.
    fn plain(&self, item_id: &str, rev: &StoredRevision) -> Result<Zeroizing<Vec<u8>>> {
        let account = &self.file.account;
        let (Some(key_env), Some(body_env)) = (&rev.key, &rev.body) else {
            return Err(Error::Unknown("item"));
        };
        let epoch_key = self
            .keys()?
            .collections
            .get(&rev.collection)
            .ok_or(Error::Authentication)?
            .key(rev.epoch)?;
        let item_key = unwrap_key(epoch_key, &rev.aad(account, item_id, "item-key"), key_env)?;
        unpad(&open(
            &item_key,
            &rev.aad(account, item_id, "item-body"),
            body_env,
        )?)
    }

    fn body(&self, item: &StoredItem, rev: &StoredRevision) -> Result<Body> {
        // Only the revision's own collection is bound by its seal. The item's label must agree with it, or an altered file
        // could show the item in another collection.
        if item.collection != rev.collection {
            return Err(Error::Authentication);
        }
        let plaintext = self.plain(&item.id, rev)?;
        serde_json::from_slice(&plaintext).map_err(|_| Error::Authentication)
    }

    fn summary_of(&self, item: &StoredItem, rev: &StoredRevision) -> Result<ItemSummary> {
        Ok(summary_from(item, rev, &self.body(item, rev)?))
    }

    /// The key epoch the item's readable revision is sealed under.
    pub fn primary_live_epoch(&self, id: &str) -> Result<u64> {
        Ok(self.visible(id)?.1.epoch)
    }

    /// Write after one item changed or was appended (`existing` is `None`).
    fn persist_pushed_revision(&mut self, existing: Option<usize>) -> Result<()> {
        if self.write_held {
            return Ok(());
        }
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if self.path.is_some() && self.record_stamp.is_some() {
            let position = existing.unwrap_or_else(|| self.file.items.len().saturating_sub(1));
            return self.persist_one_record(position);
        }
        let position = existing.unwrap_or_else(|| self.file.items.len().saturating_sub(1));
        self.persist_covering(Some(position))
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    fn persist_one_record(&mut self, position: usize) -> Result<()> {
        let manifest = self.file.manifest.clone();
        let sealed = self.file.integrity.clone();
        let root = self.keys()?.root.copy();
        integrity::reseal(&mut self.file, &root, Some(position))?;
        let written = match (
            &self.path,
            &self.record_stamp,
            self.file.items.get(position),
        ) {
            (Some(path), Some(stamp), Some(item)) => {
                record_store::persist_item(path, &self.file, position, item, stamp)
            }
            _ => Err(Error::Unknown("item")),
        };
        let previous_generation = match written {
            Ok((previous, _)) => previous,
            Err(e) => {
                self.file.manifest = manifest;
                self.file.integrity = sealed;
                return Err(e);
            }
        };
        #[cfg(feature = "root-key")]
        if let (Some(attached), Some(item)) = (&self.chooser_index, self.file.items.get(position)) {
            if chooser_index::update_web_chooser_index_for_item(
                self,
                &attached.path,
                &attached.key,
                &item.id,
                previous_generation,
            )
            .is_err()
            {
                let _rebuilt =
                    chooser_index::publish_web_chooser_index(self, &attached.path, &attached.key);
            }
        }
        #[cfg(not(feature = "root-key"))]
        let _ = previous_generation;
        Ok(())
    }

    /// Reseal the integrity value and write the file atomically with owner-only permissions. Only sealed data is
    /// written. An in-memory vault writes nothing. When the write fails the integrity value is as it was, so a caller
    /// that restores its own change leaves the vault consistent.
    fn persist(&mut self) -> Result<()> {
        self.persist_covering(None)
    }

    /// `persist` when only the item at `changed` differs, so the others are not hashed again.
    fn persist_covering(&mut self, changed: Option<usize>) -> Result<()> {
        if self.write_held {
            return Ok(());
        }
        let manifest = self.file.manifest.clone();
        let sealed = self.file.integrity.clone();
        let root = self.keys()?.root.copy();
        integrity::reseal(&mut self.file, &root, changed)?;
        let written = self.write_out();
        if written.is_err() {
            self.file.manifest = manifest;
            self.file.integrity = sealed;
        }
        written
    }

    fn write_out(&self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if let Some(stamp) = &self.record_stamp {
            record_store::persist(path, &self.file, stamp)?;
            #[cfg(feature = "root-key")]
            if let Some(attached) = &self.chooser_index {
                if self.unlocked.is_some() {
                    let _rebuilt = chooser_index::publish_web_chooser_index(
                        self,
                        &attached.path,
                        &attached.key,
                    );
                }
            }
            return Ok(());
        }
        let bytes =
            serde_json::to_vec_pretty(&self.file).map_err(|_| Error::Format("vault file"))?;
        if bytes.len() > MAX_VAULT_BYTES {
            // `open` would refuse it: keep the file that opens.
            return Err(Error::Invalid {
                what: "vault",
                reason: "is too large to store",
            });
        }
        write_file(path, &bytes)
    }
}

fn summary_from(item: &StoredItem, rev: &StoredRevision, body: &Body) -> ItemSummary {
    ItemSummary {
        id: item.id.clone(),
        collection: item.collection.clone(),
        kind: body.kind,
        title: body.title.clone(),
        username: body.username.clone(),
        origins: body.origins.clone(),
        fields: body.fields.clone(),
        secret_fields: body.secrets.keys().cloned().collect(),
        meta: body.meta.clone(),
        revision: rev.n,
        updated_at: rev.time(),
    }
}

/// Reads at most one byte more than `MAX_VAULT_BYTES`, which `open_from_bytes` then refuses.
fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_VAULT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Item bodies are padded before sealing so their length says little about them: a `0x80` byte, then zeros to the
/// next multiple of 256 up to 8 KiB, and of 4 KiB above that.
pub(crate) fn pad(plaintext: &[u8]) -> Zeroizing<Vec<u8>> {
    let needed = plaintext.len() + 1;
    let block = if needed <= 8 * 1024 { 256 } else { 4 * 1024 };
    let mut out = Zeroizing::new(Vec::with_capacity(needed.next_multiple_of(block)));
    out.extend_from_slice(plaintext);
    out.push(0x80);
    out.resize(needed.next_multiple_of(block), 0);
    out
}

fn unpad(padded: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let end = padded
        .iter()
        .rposition(|b| *b != 0)
        .filter(|at| padded.get(*at) == Some(&0x80))
        .ok_or(Error::Authentication)?;
    Ok(Zeroizing::new(
        padded.get(..end).ok_or(Error::Authentication)?.to_vec(),
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        rightkit_fs::ensure_private_dir(parent).map_err(|e| Error::Io(e.to_string()))?;
    }
    rightkit_fs::atomic_write_private(path, bytes).map_err(|e| Error::Io(e.to_string()))
}

/// A path-backed vault cannot exist on wasm32 (`open` and `create` fail there first); this keeps `persist` total.
#[cfg(target_arch = "wasm32")]
fn write_file(_path: &Path, _bytes: &[u8]) -> Result<()> {
    Err(Error::Io("no filesystem".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(collection: &str, id: Option<String>) -> ItemDraft {
        ItemDraft {
            id,
            collection: collection.to_string(),
            kind: ItemKind::Password,
            title: "Synthetic login".into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([(
                "password".to_string(),
                SecretString::new("synthetic-password-1".into()),
            )]),
            meta: None,
            keep_history: true,
        }
    }

    /// The envelope as the JSON object a transport carries, so a test can add or remove one part.
    fn as_map(envelope: &RevisionEnvelope) -> Result<serde_json::Map<String, serde_json::Value>> {
        match serde_json::from_slice(&envelope.to_bytes()?) {
            Ok(serde_json::Value::Object(map)) => Ok(map),
            _ => Err(Error::Format("test envelope")),
        }
    }

    fn as_bytes(map: serde_json::Map<String, serde_json::Value>) -> Result<Vec<u8>> {
        serde_json::to_vec(&map).map_err(|_| Error::Format("test envelope"))
    }

    #[test]
    fn an_item_moved_on_another_device_moves_here_and_takes_later_changes() -> Result<()> {
        let mut here = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let personal = here.collections()?.remove(0).id;
        let work = here.add_collection("Work")?.id;
        let mut there = Vault::open_from_bytes(&here.to_bytes()?)?;
        there.unlock("correct horse")?;
        let item = here.save(draft(&personal, None), 1)?.id;
        let mut sent = Vec::new();
        for (at, collection, password) in [
            (2, &personal, "synthetic-password-1"),
            (3, &work, "synthetic-password-1"),
            (4, &work, "synthetic-password-2"),
        ] {
            let mut next = draft(collection, Some(item.clone()));
            next.secrets.insert(
                "password".to_string(),
                SecretString::new(password.to_string()),
            );
            here.save(next, at)?;
            let head = here.primary_revision(&item)?;
            sent.push(here.export_revision(&item, &head)?);
        }
        let [before, moved, after] = sent.as_slice() else {
            return Err(Error::Format("test envelopes"));
        };
        there.import_revision(before, 5)?;
        // Not following the head held there, so not a move it can place.
        assert!(there.import_revision(after, 5).is_err());
        there.import_revision(moved, 5)?;
        there.import_revision(after, 5)?;
        assert_eq!(there.collection_of(&item)?, work);
        assert!(there.conflicts()?.is_empty());
        assert!(there.reveal(&item, "password")?.expose() == "synthetic-password-2");
        // A revision from before the move changes nothing when it comes again.
        there.import_revision(before, 6)?;
        assert_eq!(there.collection_of(&item)?, work);
        Ok(())
    }

    #[test]
    fn a_tombstone_carries_no_key_and_no_payload() -> Result<()> {
        let mut vault = Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        let first = vault.save(draft(&collection, None), 1_000)?;
        let second = vault.save(draft(&collection, Some(first.id.clone())), 2_000)?;
        let live_revision = vault.heads(&second.id)?.remove(0).revision;
        let live = as_map(&vault.export_revision(&second.id, &live_revision)?)?;
        let tombstone_revision = vault.delete_at(&second.id, 3_000)?;
        let tombstone = as_map(&vault.export_revision(&second.id, &tombstone_revision)?)?;

        assert!(RevisionEnvelope::from_bytes(&as_bytes(live.clone())?).is_ok());
        assert!(RevisionEnvelope::from_bytes(&as_bytes(tombstone.clone())?)?.is_tombstone());

        // A tombstone that still carries the live revision's key or body is refused.
        for part in ["key", "body"] {
            let mut map = tombstone.clone();
            map.insert(part.to_string(), live[part].clone());
            assert!(
                RevisionEnvelope::from_bytes(&as_bytes(map)?).is_err(),
                "a tombstone with its {part}"
            );
        }
        // A tombstone needs a parent.
        let mut no_parent = tombstone.clone();
        no_parent.insert("parents".to_string(), serde_json::json!([]));
        assert!(RevisionEnvelope::from_bytes(&as_bytes(no_parent)?).is_err());
        // A live revision without its sealed key is refused, and the tombstone flag cannot be set on it.
        let mut no_key = live.clone();
        no_key.remove("key");
        assert!(RevisionEnvelope::from_bytes(&as_bytes(no_key)?).is_err());
        let mut flagged = live.clone();
        flagged.insert("tombstone".to_string(), serde_json::json!(true));
        assert!(RevisionEnvelope::from_bytes(&as_bytes(flagged)?).is_err());
        Ok(())
    }
}
