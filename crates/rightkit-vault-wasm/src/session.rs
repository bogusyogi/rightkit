//! `Core`: one unlocked vault, as plain Rust. The wasm-bindgen layer (`wasm.rs`) is a thin shell over exactly these
//! functions, and the native consumer calls them directly, so what runs in a browser is what is tested natively.
//!
//! Boundary rules kept here:
//! * Inputs that carry a secret (password, Secret Key kit, item draft) are taken as `Zeroizing<String>` and dropped, so
//!   zeroed, as soon as they are used. The Secret Key leaves only in the one-time `create` result.
//! * A secret leaves only as the return value of `reveal`, `totp`, `generate_password` or `create`, as `Zeroizing`.
//!   Lists, items and deltas hold names and ciphertext, never secret values.
//! * Everything stored by the browser is ciphertext: the header, the collection wraps, one revision envelope per head and
//!   per queued revision (a queued revision keeps its row until `acknowledge`).
//! * Every input is bounded before it is parsed.
//! * A write that fails after the vault changed in memory poisons the `Core`: its keys are dropped and every later
//!   call answers `locked`, so memory and storage can never disagree. The worker reopens from storage.
#![deny(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use data_encoding::HEXLOWER;
use rightkit_password_vault::revealable::{has_totp_seed, is_revealable};
use rightkit_password_vault::{
    generate_password as vault_generate_password, Error as VaultError, ImportOutcome, ItemDraft,
    ItemKind, ItemSummary, KdfParams, PasswordOptions, RevisionEnvelope, RootKey, SecretKey, Vault,
};
use rightkit_vault_sync::{DeviceKeys, RosterEntry};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::crypt::{hex_encode, open_device_keys, seal_device_keys};
use crate::error::{from_vault, Code, CoreError, Result};
use crate::pairing::{seal_bundle, seeds_of, BundleSeal};
use crate::prf::{self, Bound, PrfInput, VaultSeal};
use crate::roster::PinWire;
use crate::totp;
use crate::wire::{
    Bytes, CollectionInfoWire, CollectionWire, DeltaWire, DraftWire, EnvelopeTime, EnvelopeWire,
    EpochKeyWire, FileCollection, FileEpochKey, FileFront, FileHeaderProbe, FileKdf, FileKdfProbe,
    FileSkeleton, HeaderWire, ImportResultWire, KdfWire, MetaWire, OptionsWire, PendingOpWire,
    PersistedWire, RemoveResultWire, RevisionWire, SaveResultWire, SummaryWire, TotpWire,
};
use crate::{
    kdf_capacity_kib, FIRST_COLLECTION, HEAP_CEILING_BYTES, MAX_COLLECTIONS, MAX_DRAFT_BYTES,
    MAX_ENVELOPE_BYTES, MAX_FIELD_BYTES, MAX_ID_BYTES, MAX_KIT_BYTES, MAX_OPTIONS_BYTES,
    MAX_PASSWORD_BYTES, MAX_PERSISTED_BYTES, MAX_QUERY_CHARS, MAX_REVISIONS, MAX_SAFE_SECONDS,
    MAX_SEARCH_HITS, MAX_SECRETS, MAX_SECRET_CHARS, MAX_TITLE_CHARS, VAULT_FORMAT,
};

/// Working memory beyond the key derivation while a vault is opened: copies of the input, the parsed records and the
/// vault's own state. The input counts three times.
const OPEN_OVERHEAD_BYTES: u64 = 16 * 1024 * 1024;

/// The whole wasm linear memory, in bytes: what the browser has given the module, which is what the ceiling limits.
#[cfg(target_arch = "wasm32")]
fn memory_bytes(_opened: u64) -> usize {
    ::core::arch::wasm32::memory_size::<0>().saturating_mul(65536)
}

/// Natively there is no linear memory: the size of what was opened stands in for it.
#[cfg(not(target_arch = "wasm32"))]
fn memory_bytes(opened: u64) -> usize {
    usize::try_from(opened).unwrap_or(usize::MAX)
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| CoreError::internal())
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn check_id(id: &str) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(CoreError::invalid("An id is not well formed."))
    }
}

fn check_field(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_FIELD_BYTES || name.chars().any(char::is_control) {
        Err(CoreError::invalid("A field name is not valid."))
    } else {
        Ok(())
    }
}

/// A time from the caller, in whole seconds. Refuses a negative, non-finite or unsafe-integer value.
pub fn seconds(value: f64) -> Result<u64> {
    if value.is_finite() && (0.0..=MAX_SAFE_SECONDS).contains(&value) {
        Ok(value.floor() as u64)
    } else {
        Err(CoreError::invalid("The time is not valid."))
    }
}

pub(crate) fn to_params(wire: KdfWire) -> Result<KdfParams> {
    let params = KdfParams {
        memory_kib: wire.memory_kib,
        iterations: wire.iterations,
        lanes: wire.lanes,
    };
    params.validate().map_err(from_vault)?;
    Ok(params)
}

/// Refuse a cost this build cannot allocate. The cost is never lowered to fit.
pub(crate) fn check_capacity(kdf: &KdfParams, input_bytes: usize) -> Result<()> {
    if kdf.memory_kib > kdf_capacity_kib() {
        return Err(CoreError::new(
            Code::KdfUnsupported,
            // No "memory" in this text: `coded()` in wasm.ts tests the whole message for it before it reads the code.
            "This build cannot run the key derivation cost this vault asks for.",
        ));
    }
    let needed = u64::from(kdf.memory_kib)
        .saturating_mul(1024)
        .saturating_add((input_bytes as u64).saturating_mul(3))
        .saturating_add(OPEN_OVERHEAD_BYTES);
    if needed > HEAP_CEILING_BYTES {
        return Err(CoreError::new(
            Code::Memory,
            "This vault is too large to open with its key derivation cost in this build.",
        ));
    }
    Ok(())
}

pub(crate) fn check_password(password: &str) -> Result<()> {
    if password.len() > MAX_PASSWORD_BYTES {
        Err(CoreError::invalid("The password is too long."))
    } else {
        Ok(())
    }
}

/// The kit text, or `secret_key_needed` when there is none (an empty or blank kit is none).
pub(crate) fn take_kit(kit: Option<Zeroizing<String>>) -> Result<Zeroizing<String>> {
    match kit {
        Some(text) if !text.trim().is_empty() => {
            if text.len() > MAX_KIT_BYTES {
                Err(CoreError::invalid("The Secret Key is not well formed."))
            } else {
                Ok(text)
            }
        }
        _ => Err(CoreError::new(
            Code::SecretKeyNeeded,
            "This browser needs the Secret Key to open the vault.",
        )),
    }
}

/// The persisted size bound, shared by every way in.
fn check_size(bytes: usize) -> Result<()> {
    if bytes > MAX_PERSISTED_BYTES {
        Err(CoreError::new(
            Code::Memory,
            "This vault has more stored data than this build will open.",
        ))
    } else {
        Ok(())
    }
}

/// Parse the browser's records and check what can be checked without a key.
fn read_persisted(persisted_json: &str) -> Result<PersistedWire> {
    let persisted: PersistedWire = serde_json::from_str(persisted_json)
        .map_err(|_| CoreError::format("The stored vault is not readable."))?;
    if persisted.meta.format != VAULT_FORMAT {
        return Err(CoreError::format("The stored vault has an unknown format."));
    }
    if persisted.revisions.len() > MAX_REVISIONS || persisted.collections.len() > MAX_COLLECTIONS {
        return Err(CoreError::new(
            Code::Memory,
            "This vault has more records than this build will open.",
        ));
    }
    check_id(&persisted.meta.vault_id)?;
    to_params(persisted.meta.kdf)?;
    Ok(persisted)
}

/// The skeleton file a stored header and its collections make: the vault opens it, and every stored revision is then
/// replayed through the verified import.
fn skeleton_bytes(meta: &MetaWire, collections: &[CollectionWire]) -> Result<Vec<u8>> {
    let skeleton = FileSkeleton {
        format: meta.format.clone(),
        account: meta.vault_id.clone(),
        kdf: FileKdf {
            memory_kib: meta.kdf.memory_kib,
            iterations: meta.kdf.iterations,
            lanes: meta.kdf.lanes,
        },
        salt: meta.salt_hex.clone(),
        root_key: meta.root_key.clone(),
        collections: collections.iter().map(file_collection).collect(),
        items: Vec::new(),
    };
    serde_json::to_vec(&skeleton).map_err(|_| CoreError::internal())
}

/// Unlock a vault with the password and the Secret Key kit; both are consumed.
fn unlock_with(
    vault: &mut Vault,
    password: Zeroizing<String>,
    kit: Zeroizing<String>,
) -> Result<()> {
    let secret = SecretKey::parse(&kit).map_err(from_vault)?;
    drop(kit);
    let outcome = vault.unlock(&password, &secret).map_err(from_vault);
    drop(secret);
    drop(password);
    outcome
}

/// The Account Root Key a password and Secret Key open from a header alone (no collections, no items): the vault's own
/// unlock, then its own export. `unlock_failed` for a wrong password or Secret Key.
pub(crate) fn root_from_header(
    password: Zeroizing<String>,
    kit: Zeroizing<String>,
    header: &HeaderWire,
) -> Result<RootKey> {
    let skeleton = FileSkeleton {
        format: header.format.clone(),
        account: header.vault_id.clone(),
        kdf: FileKdf {
            memory_kib: header.kdf.memory_kib,
            iterations: header.kdf.iterations,
            lanes: header.kdf.lanes,
        },
        salt: header.salt_hex.clone(),
        root_key: header.root_key.clone(),
        collections: Vec::new(),
        items: Vec::new(),
    };
    let bytes = serde_json::to_vec(&skeleton).map_err(|_| CoreError::internal())?;
    let mut vault = Vault::open_from_bytes(&bytes).map_err(from_vault)?;
    unlock_with(&mut vault, password, kit)?;
    vault.export_root_key().map_err(from_vault)
}

fn random_op_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| CoreError::internal())?;
    Ok(format!("op_{}", HEXLOWER.encode(&bytes)))
}

fn collection_wire(c: FileCollection) -> CollectionWire {
    CollectionWire {
        id: c.id,
        epoch: c.epoch,
        key: c.key,
        old_keys: c
            .old_keys
            .into_iter()
            .map(|k| EpochKeyWire {
                epoch: k.epoch,
                key: k.key,
            })
            .collect(),
        name: c.name,
    }
}

fn file_collection(c: &CollectionWire) -> FileCollection {
    FileCollection {
        id: c.id.clone(),
        epoch: c.epoch,
        key: c.key.clone(),
        name: c.name.clone(),
        old_keys: c
            .old_keys
            .iter()
            .map(|k| FileEpochKey {
                epoch: k.epoch,
                key: k.key.clone(),
            })
            .collect(),
    }
}

fn summary_wire(item: ItemSummary, revision: String) -> SummaryWire {
    SummaryWire {
        id: item.id,
        collection: item.collection,
        kind: item.kind,
        title: item.title,
        username: item.username,
        origins: item.origins,
        fields: item.fields,
        has_code: has_totp_seed(&item.secret_fields),
        secret_fields: item.secret_fields,
        revision,
        updated_at: item.updated_at,
    }
}

/// Counts bytes written, keeps none.
struct Counter(usize);

impl Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The sealed body's shape, borrowed, to measure it without copying a secret.
#[derive(Serialize)]
struct BodyProbe<'a> {
    kind: ItemKind,
    title: &'a str,
    username: Option<&'a str>,
    origins: &'a [String],
    fields: &'a std::collections::BTreeMap<String, String>,
    secrets: &'a std::collections::BTreeMap<String, String>,
}

/// Bounds on a draft, and a check that its sealed envelope will fit what storage and sync accept.
fn check_draft(draft: &DraftWire) -> Result<()> {
    if let Some(id) = &draft.id {
        check_id(id)?;
    }
    check_id(&draft.collection)?;
    if draft.title.chars().count() > MAX_TITLE_CHARS {
        return Err(CoreError::invalid("The title is too long."));
    }
    if draft.origins.len() > 32 || draft.origins.iter().any(|o| o.len() > 2048) {
        return Err(CoreError::invalid("Too many or too long origins."));
    }
    if draft.fields.len() > 64 {
        return Err(CoreError::invalid("Too many fields."));
    }
    for (name, value) in &draft.fields {
        check_field(name)?;
        if value.len() > 8192 {
            return Err(CoreError::invalid("A field is too long."));
        }
    }
    if draft.secrets.len() > MAX_SECRETS {
        return Err(CoreError::invalid("Too many secret fields."));
    }
    for (name, value) in draft.secrets.map() {
        check_field(name)?;
        if value.len() > MAX_SECRET_CHARS * 4 || value.chars().count() > MAX_SECRET_CHARS {
            return Err(CoreError::invalid("A secret is too long."));
        }
    }
    let probe = BodyProbe {
        kind: draft.kind,
        title: &draft.title,
        username: draft.username.as_deref(),
        origins: &draft.origins,
        fields: &draft.fields,
        secrets: draft.secrets.map(),
    };
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, &probe).map_err(|_| CoreError::internal())?;
    // The sealed body is hex of body plus tag, doubled; the rest of the envelope is a few KiB at most.
    if counter.0.saturating_mul(2).saturating_add(8192) > MAX_ENVELOPE_BYTES {
        return Err(CoreError::invalid("The item is too large to store."));
    }
    Ok(())
}

/// The password generator. Needs no vault.
pub fn generate_password(options_json: &str) -> Result<Zeroizing<String>> {
    if options_json.len() > MAX_OPTIONS_BYTES {
        return Err(CoreError::invalid("The options are too long."));
    }
    let text = if options_json.trim().is_empty() {
        "{}"
    } else {
        options_json
    };
    let wire: OptionsWire = serde_json::from_str(text)
        .map_err(|_| CoreError::invalid("The password options are not readable."))?;
    let default = PasswordOptions::default();
    let options = PasswordOptions {
        length: wire
            .length
            .map_or(default.length, |l| usize::try_from(l).unwrap_or(usize::MAX)),
        lower: wire.lower.unwrap_or(default.lower),
        upper: wire.upper.unwrap_or(default.upper),
        digits: wire.digits.unwrap_or(default.digits),
        symbols: wire.symbols.unwrap_or(default.symbols),
        ..default
    };
    let secret = vault_generate_password(options).map_err(from_vault)?;
    Ok(Zeroizing::new(secret.expose().to_string()))
}

/// One unlocked vault held in memory. Dropping it, or `lock`, drops every key (the vault's keys are zeroed on drop).
pub struct Core {
    vault: Vault,
    poisoned: bool,
    input_bytes: u64,
    /// The Account Root Key, kept only by a core opened with the password and the Secret Key.
    root: Option<RootKey>,
    /// The device the stored header names, when the core was opened from the browser's records.
    device_id: Option<String>,
    /// Every revision a queued sync operation still names, with the operation id and the item the revision belongs
    /// to. Kept by the core, not the caller, so a head replaced while it is queued is never in a delete list. Built
    /// by `build_delta` (enqueue), removed by `acknowledge`, rebuilt by `open` from the stored queue.
    pending: BTreeMap<String, Queued>,
}

/// A queued revision: the id of its sync operation and the item it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Queued {
    op_id: String,
    item: String,
}

/// The queue a stored vault opens with. Each queued operation must name a stored revision: its row holds the bytes the
/// operation sends, so a queued operation whose row is missing refuses the open rather than sending nothing. The
/// item of each revision comes from its row. A revision queued twice refuses the open.
fn rebuild_queue(
    queue: &[PendingOpWire],
    revisions: &[RevisionWire],
) -> Result<BTreeMap<String, Queued>> {
    if queue.len() > MAX_REVISIONS {
        return Err(CoreError::new(
            Code::Memory,
            "This vault has more queued changes than this build will open.",
        ));
    }
    let items: BTreeMap<&str, &str> = revisions
        .iter()
        .map(|r| (r.revision_id.as_str(), r.item_id.as_str()))
        .collect();
    let mut pending = BTreeMap::new();
    for op in queue {
        check_id(&op.op_id)?;
        check_id(&op.revision_id)?;
        let item = items.get(op.revision_id.as_str()).ok_or_else(|| {
            CoreError::format("A queued revision is missing from the stored vault.")
        })?;
        let queued = Queued {
            op_id: op.op_id.clone(),
            item: (*item).to_string(),
        };
        if pending.insert(op.revision_id.clone(), queued).is_some() {
            return Err(CoreError::format("A revision is queued twice."));
        }
    }
    Ok(pending)
}

impl Core {
    /// A new vault. Returns the core and the result JSON `{"kit": ..., "persisted": ...}`: the Secret Key kit string
    /// (the only time it leaves) and the ciphertext the browser stores. The result text is zeroed when dropped.
    pub fn create(
        password: Zeroizing<String>,
        kdf_json: &str,
        device_id: &str,
        now_seconds: f64,
    ) -> Result<(Core, Zeroizing<String>)> {
        seconds(now_seconds)?;
        check_password(&password)?;
        check_id(device_id)?;
        if kdf_json.len() > MAX_OPTIONS_BYTES {
            return Err(CoreError::invalid(
                "The key derivation settings are too long.",
            ));
        }
        let wire: KdfWire = serde_json::from_str(kdf_json)
            .map_err(|_| CoreError::invalid("The key derivation settings are not readable."))?;
        let kdf = to_params(wire)?;
        check_capacity(&kdf, 0)?;

        let (vault, kit) =
            Vault::create_in_memory(&password, FIRST_COLLECTION, kdf).map_err(from_vault)?;
        drop(password);
        let bytes = vault.to_bytes().map_err(from_vault)?;
        let file: FileSkeleton =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::internal())?;
        if !file.items.is_empty() {
            return Err(CoreError::internal());
        }
        let persisted = PersistedWire {
            meta: MetaWire {
                format: file.format,
                vault_id: file.account,
                kdf: KdfWire {
                    memory_kib: file.kdf.memory_kib,
                    iterations: file.kdf.iterations,
                    lanes: file.kdf.lanes,
                },
                salt_hex: file.salt,
                root_key: file.root_key,
                device_id: device_id.to_string(),
            },
            collections: file.collections.into_iter().map(collection_wire).collect(),
            revisions: Vec::new(),
            queue: Vec::new(),
        };
        let persisted_json = to_json(&persisted)?;

        let kit_text = kit.secret_key.to_kit_string();
        if !kit_text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(CoreError::internal());
        }
        // Built once at its final size, so the kit is never copied into a buffer that is then outgrown and freed unzeroed.
        let mut result = Zeroizing::new(String::with_capacity(
            persisted_json.len() + kit_text.len() + 48,
        ));
        result.push_str("{\"kit\":\"");
        result.push_str(&kit_text);
        result.push_str("\",\"persisted\":");
        result.push_str(&persisted_json);
        result.push('}');
        drop(kit_text);
        drop(kit);
        Ok((
            Core {
                vault,
                poisoned: false,
                input_bytes: 0,
                root: None,
                device_id: None,
                pending: BTreeMap::new(),
            },
            result,
        ))
    }

    /// Open a vault from the browser's ciphertext records. `secret_key_kit` of `None` answers `secret_key_needed`
    /// before any work. Every stored revision is verified under the vault's keys; one that fails refuses the open.
    /// The Account Root Key is exported from the unlocked vault and kept, so this core may seal a passkey record or an
    /// enrollment bundle.
    pub fn open(
        persisted_json: &str,
        password: Zeroizing<String>,
        secret_key_kit: Option<Zeroizing<String>>,
    ) -> Result<Core> {
        check_size(persisted_json.len())?;
        check_password(&password)?;
        let kit = take_kit(secret_key_kit)?;
        let persisted = read_persisted(persisted_json)?;
        let kdf = to_params(persisted.meta.kdf)?;
        check_capacity(&kdf, persisted_json.len())?;
        let bytes = skeleton_bytes(&persisted.meta, &persisted.collections)?;
        let mut vault = Vault::open_from_bytes(&bytes).map_err(from_vault)?;
        drop(bytes);
        unlock_with(&mut vault, password, kit)?;
        let root = vault.export_root_key().map_err(from_vault)?;
        for stored in &persisted.revisions {
            replay(&mut vault, stored)?;
        }
        let pending = rebuild_queue(&persisted.queue, &persisted.revisions)?;
        Ok(Core {
            vault,
            poisoned: false,
            input_bytes: persisted_json.len() as u64,
            root: Some(root),
            device_id: Some(persisted.meta.device_id),
            pending,
        })
    }

    /// Open a vault from the browser's ciphertext records and a passkey record: the Account Root Key the authenticator's
    /// PRF output unwraps (`prf.rs`). `unlock_failed` when the record does not open; `stale_prf` when it opens to a root
    /// key that does not open the stored collections (the account's root key was replaced since). The core keeps no root
    /// key, so it cannot seal another record.
    pub fn open_with_prf(
        persisted_json: &str,
        input: &PrfInput<'_>,
        envelope_json: &str,
    ) -> Result<Core> {
        check_size(persisted_json.len())?;
        let persisted = read_persisted(persisted_json)?;
        let bound = Bound {
            account: persisted.meta.vault_id.clone(),
            device_id: persisted.meta.device_id.clone(),
        };
        let root = prf::open_vault(input, envelope_json, &bound)?;
        let bytes = skeleton_bytes(&persisted.meta, &persisted.collections)?;
        let mut vault = Vault::open_from_bytes(&bytes).map_err(from_vault)?;
        drop(bytes);
        vault
            .unlock_with_root_key(RootKey::from_bytes(&root))
            .map_err(|error| {
                let error = from_vault(error);
                if error.code() == Code::UnlockFailed {
                    CoreError::new(
                        Code::StalePrf,
                        "The passkey record is out of date for this vault.",
                    )
                } else {
                    error
                }
            })?;
        drop(root);
        for stored in &persisted.revisions {
            replay(&mut vault, stored)?;
        }
        let pending = rebuild_queue(&persisted.queue, &persisted.revisions)?;
        Ok(Core {
            vault,
            poisoned: false,
            input_bytes: persisted_json.len() as u64,
            root: None,
            device_id: Some(persisted.meta.device_id),
            pending,
        })
    }

    /// The vault's own file form: ciphertext only, the same bytes `rightkit-password-vault` writes to disk. It holds
    /// no revision rows and no sync queue, so it is not the browser's store: a browser keeps the `PersistedWire` JSON
    /// that `create` returns and reopens it with `open`. `from_bytes` opens this file form only.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.ready()?;
        self.vault.to_bytes().map_err(from_vault)
    }

    /// Open a vault from `to_bytes` output (or a vault file). Same checks and errors as `open`. The core starts with
    /// an empty queue because the file form stores none: `pending` protects only queued revisions that `open` rebuilt
    /// from the stored queue, so this core must not be used as the browser's store.
    pub fn from_bytes(
        bytes: &[u8],
        password: Zeroizing<String>,
        secret_key_kit: Option<Zeroizing<String>>,
    ) -> Result<Core> {
        check_size(bytes.len())?;
        check_password(&password)?;
        let kit = take_kit(secret_key_kit)?;
        let probe: FileKdfProbe = serde_json::from_slice(bytes)
            .map_err(|_| CoreError::format("The vault is not readable."))?;
        let kdf = to_params(KdfWire {
            memory_kib: probe.kdf.memory_kib,
            iterations: probe.kdf.iterations,
            lanes: probe.kdf.lanes,
        })?;
        check_capacity(&kdf, bytes.len())?;
        let mut vault = Vault::open_from_bytes(bytes).map_err(from_vault)?;
        unlock_with(&mut vault, password, kit)?;
        let root = vault.export_root_key().map_err(from_vault)?;
        Ok(Core {
            vault,
            poisoned: false,
            input_bytes: bytes.len() as u64,
            root: Some(root),
            device_id: None,
            pending: BTreeMap::new(),
        })
    }

    /// Drop every key now. Later calls answer `locked`.
    pub fn lock(&mut self) {
        self.vault.lock();
        self.root = None;
    }

    pub fn is_unlocked(&self) -> bool {
        !self.poisoned && self.vault.is_unlocked()
    }

    /// The account id (the vault id in the header).
    pub fn account(&self) -> &str {
        self.vault.account()
    }

    /// The Account Root Key of a core opened with the password and the Secret Key. A core that is locked answers `locked`;
    /// one opened any other way (created here, or from a passkey record) answers `pair_order`.
    fn unlocked_root(&self) -> Result<&RootKey> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        self.root.as_ref().ok_or_else(|| {
            CoreError::pair_order("This vault was not opened with the password and Secret Key.")
        })
    }

    /// Seal `{ root key, device key set }` under the key the passkey's PRF output derives (purpose `vault`, `prf.rs`) and
    /// return the `{ n, c }` envelope as JSON. Only a core opened with the password and the Secret Key may call this: a
    /// passkey record can only be made from a validated unlock. `device_keys_json` is the envelope the device record
    /// stores; it is opened with the root key held here. The context must name this vault and the device it was opened
    /// for. The PRF output is consumed.
    pub fn seal_for_prf(
        &self,
        output: Zeroizing<Vec<u8>>,
        context_json: &str,
        kdf_salt_hex: &str,
        device_keys_json: Option<&str>,
    ) -> Result<String> {
        let root = self.unlocked_root()?;
        prf::seal_vault(
            &PrfInput {
                output: &output,
                context_json,
                kdf_salt_hex,
            },
            &VaultSeal {
                root: root.expose(),
                device_keys_json,
                account: self.account(),
                device_id: self.device_id.as_deref(),
            },
        )
    }

    /// The approver's side of pairing, as plain Rust for a native approver and for the registry consumer (it is not a
    /// wasm export): seal this vault's Account Root Key, its public header and the recovery generation to the new
    /// device named in `params`. The core must have been opened with the password and the Secret Key.
    pub fn enrollment_bundle(&self, params: &BundleSeal<'_>) -> Result<Vec<u8>> {
        let root = self.unlocked_root()?;
        let bytes = self.vault.to_bytes().map_err(from_vault)?;
        let header: FileHeaderProbe =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::internal())?;
        if params.transcript.account != self.account() {
            return Err(CoreError::invalid(
                "The bundle names another account than this vault.",
            ));
        }
        let wire = HeaderWire {
            format: VAULT_FORMAT.to_string(),
            vault_id: self.account().to_string(),
            kdf: KdfWire {
                memory_kib: header.kdf.memory_kib,
                iterations: header.kdf.iterations,
                lanes: header.kdf.lanes,
            },
            salt_hex: header.salt,
            root_key: header.root_key,
        };
        seal_bundle(params, root.expose(), &wire)
    }

    /// Prepare the root device's public signing key, signed root `RosterEntry` (`seq = 1`),
    /// sealed device keys, and roster pin for single-owner sync deployment claim (`POST /v2/owner/claim`).
    ///
    /// When `existing_device_id` and `existing_device_keys_json` are supplied, opens the vault's
    /// existing sealed device keys so retries and reloads reuse the exact same root signing key.
    /// Otherwise generates fresh `DeviceKeys` inside Rust core (`rightkit-vault-sync`), seals them
    /// under the vault's Account Root Key, and returns only public claim data + ciphertext.
    pub fn prepare_owner_claim(
        &self,
        existing_device_id: Option<&str>,
        existing_device_keys_json: Option<&str>,
    ) -> Result<String> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        let account = self.account().to_string();
        let root = self.vault.export_root_key().map_err(from_vault)?;

        let (keys, sealed) = match (existing_device_id, existing_device_keys_json) {
            (None, None) => {
                let mut seeds = Zeroizing::new([0u8; 64]);
                getrandom::fill(seeds.as_mut_slice()).map_err(|_| CoreError::internal())?;
                let (sign_seed, enc_seed) = seeds_of(&seeds)?;
                let keys = DeviceKeys::from_seeds(sign_seed, enc_seed)
                    .map_err(|_| CoreError::internal())?;
                let dev_id = keys.id().as_str().to_string();
                let sealed = seal_device_keys(root.expose(), &account, &dev_id, &seeds)?;
                (keys, sealed)
            }
            (Some(dev_id), Some(keys_json)) if !dev_id.is_empty() && !keys_json.is_empty() => {
                let envelope: EnvelopeWire = serde_json::from_str(keys_json)
                    .map_err(|_| CoreError::format("The stored device keys are not readable."))?;
                let plain = open_device_keys(root.expose(), &account, dev_id, &envelope)
                    .ok_or_else(|| CoreError::format("The stored device keys do not open."))?;
                let seeds =
                    Zeroizing::new(<[u8; 64]>::try_from(plain.as_slice()).map_err(|_| {
                        CoreError::format("The stored device keys are not well formed.")
                    })?);
                let (sign_seed, enc_seed) = seeds_of(&seeds)?;
                let keys = DeviceKeys::from_seeds(sign_seed, enc_seed)
                    .map_err(|_| CoreError::internal())?;
                if keys.id().as_str() != dev_id {
                    return Err(CoreError::format("The stored device keys do not match."));
                }
                (keys, envelope)
            }
            _ => {
                return Err(CoreError::invalid(
                    "Both existing device id and sealed device keys must be provided together.",
                ));
            }
        };

        let device_id = keys.id().as_str().to_string();
        let owner_root_sign_key = hex_encode(&keys.sign_public());
        let entry = RosterEntry::bootstrap(&account, &keys);
        let entry_json = serde_json::to_string(&entry).map_err(|_| CoreError::internal())?;
        let pin = PinWire {
            root_device: device_id.clone(),
            roster_seq: 1,
            roster_hash: hex_encode(&entry.hash()),
            generation: 0,
        };

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct OwnerClaimWire<'a> {
            account: &'a str,
            device_id: &'a str,
            owner_root_sign_key: &'a str,
            entry_json: &'a str,
            device_keys: EnvelopeWire,
            pin: PinWire,
        }

        to_json(&OwnerClaimWire {
            account: &account,
            device_id: &device_id,
            owner_root_sign_key: &owner_root_sign_key,
            entry_json: &entry_json,
            device_keys: sealed,
            pin,
        })
    }

    /// The wasm linear memory in bytes (a browser build), or the size of what was opened (a native build).
    pub fn heap_bytes(&self) -> usize {
        memory_bytes(self.input_bytes)
    }

    fn ready(&self) -> Result<()> {
        if self.poisoned {
            Err(CoreError::locked())
        } else {
            Ok(())
        }
    }

    fn poison(&mut self) {
        self.vault.lock();
        self.root = None;
        self.poisoned = true;
    }

    /// A vault error from a write. One that can come after a change poisons the core.
    fn guard<T>(&mut self, result: core::result::Result<T, VaultError>) -> Result<T> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let error = from_vault(error);
                if error.may_leave_changes() {
                    self.poison();
                }
                Err(error)
            }
        }
    }

    /// Serialize a result of a write that already changed the vault; if that fails, memory is ahead of storage.
    fn seal<T: Serialize>(&mut self, value: &T) -> Result<String> {
        let text = to_json(value);
        if text.is_err() {
            self.poison();
        }
        text
    }

    /// The head revisions an item has now. An item the vault does not know has none.
    fn head_set(&self, item: &str) -> Result<BTreeSet<String>> {
        match self.vault.head_ids(item) {
            Ok(ids) => Ok(ids.into_iter().collect()),
            Err(VaultError::Unknown(_)) => Ok(BTreeSet::new()),
            Err(other) => Err(from_vault(other)),
        }
    }

    // ---- reading -----------------------------------------------------------------------------------------------

    /// Every item's non-secret view as JSON (`ItemSummary[]`).
    pub fn list(&self) -> Result<String> {
        self.ready()?;
        let items = self.vault.list().map_err(from_vault)?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let revision = self.vault.primary_revision(&item.id).map_err(from_vault)?;
            out.push(summary_wire(item, revision));
        }
        to_json(&out)
    }

    /// Ids and titles of the items whose title, user name or origin holds every word of `query`, by title. At most 200.
    /// Titles are not secret values in the vault's own model; nothing else leaves.
    pub fn search_titles(&self, query: &str) -> Result<String> {
        self.ready()?;
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(CoreError::invalid("The search is too long."));
        }
        let lowered = query.to_lowercase();
        let terms: Vec<&str> = lowered.split_whitespace().collect();
        let mut hits: Vec<(String, String)> = Vec::new();
        for item in self.vault.list().map_err(from_vault)? {
            let haystack = [
                item.title.as_str(),
                item.username.as_deref().unwrap_or(""),
                &item.origins.join("\n"),
            ]
            .join("\n")
            .to_lowercase();
            if terms.iter().all(|t| haystack.contains(t)) {
                hits.push((item.title, item.id));
            }
        }
        hits.sort();
        hits.truncate(MAX_SEARCH_HITS);
        #[derive(Serialize)]
        struct Hit {
            id: String,
            title: String,
        }
        let out: Vec<Hit> = hits
            .into_iter()
            .map(|(title, id)| Hit { id, title })
            .collect();
        to_json(&out)
    }

    pub fn get(&self, item_id: &str) -> Result<String> {
        self.ready()?;
        check_id(item_id)?;
        let item = self.vault.get(item_id).map_err(from_vault)?;
        let revision = self.vault.primary_revision(item_id).map_err(from_vault)?;
        to_json(&summary_wire(item, revision))
    }

    /// One secret field of one item. The only call that returns a secret value besides `generate_password`. The names
    /// the vault uses itself (`revealable::is_revealable`) are refused.
    pub fn reveal(&self, item_id: &str, field: &str) -> Result<Zeroizing<String>> {
        self.ready()?;
        check_id(item_id)?;
        check_field(field)?;
        if !is_revealable(field) {
            return Err(CoreError::invalid(
                "That secret is used by the vault and is never shown.",
            ));
        }
        let secret = self.vault.reveal(item_id, field).map_err(from_vault)?;
        Ok(Zeroizing::new(secret.expose().to_string()))
    }

    /// The item's current one-time code and the seconds it stays valid, as JSON.
    pub fn totp(&self, item_id: &str, now_seconds: f64) -> Result<String> {
        let now = seconds(now_seconds)?;
        self.ready()?;
        check_id(item_id)?;
        let (code, valid_for_seconds) = totp::current(&self.vault, item_id, now)?;
        to_json(&TotpWire {
            code,
            valid_for_seconds,
        })
    }

    pub fn collections(&self) -> Result<String> {
        self.ready()?;
        let out: Vec<CollectionInfoWire> = self
            .vault
            .collections()
            .map_err(from_vault)?
            .into_iter()
            .map(|c| CollectionInfoWire {
                id: c.id,
                name: c.name,
                items: c.items,
            })
            .collect();
        to_json(&out)
    }

    // ---- writing -----------------------------------------------------------------------------------------------

    pub(crate) fn check_open(&self) -> Result<()> {
        self.ready()
    }

    pub(crate) fn vault_mut(&mut self) -> &mut Vault {
        &mut self.vault
    }

    /// The Account Root Key of the open vault, for the device keys sealed under it.
    pub(crate) fn root_key(&self) -> Result<RootKey> {
        self.ready()?;
        self.vault.export_root_key().map_err(from_vault)
    }

    /// The sync state now holds every queued revision.
    pub(crate) fn clear_queue(&mut self) {
        self.pending.clear();
    }

    /// Everything the browser stores, written whole: a sync pass can change any item, a collection or its keys. One
    /// envelope per head, tombstones included, and no queue.
    pub(crate) fn persisted(&mut self, meta: &MetaWire) -> Result<PersistedWire> {
        self.ready()?;
        let bytes = self.vault.to_bytes().map_err(from_vault)?;
        let file: FileFront = serde_json::from_slice(&bytes).map_err(|_| CoreError::internal())?;
        let mut revisions = Vec::new();
        for item in &file.items {
            for id in self.head_set(&item.id)? {
                let envelope = self
                    .vault
                    .export_revision(&item.id, &id)
                    .map_err(from_vault)?;
                revisions.push(RevisionWire {
                    revision_id: id,
                    item_id: item.id.clone(),
                    collection_id: envelope.collection().to_string(),
                    epoch: envelope.epoch(),
                    tombstone: envelope.is_tombstone(),
                    parents: envelope.parents().to_vec(),
                    bytes: Bytes(envelope.to_bytes().map_err(from_vault)?),
                });
            }
        }
        Ok(PersistedWire {
            meta: meta.clone(),
            collections: file.collections.into_iter().map(collection_wire).collect(),
            revisions,
            queue: Vec::new(),
        })
    }

    /// Create an item or write a new revision. Returns `{item, delta}` as JSON: the item's non-secret view and what to
    /// store (the new head envelope, the head it replaced, one queued sync operation).
    pub fn save(&mut self, draft_json: Zeroizing<String>, now_seconds: f64) -> Result<String> {
        self.ready()?;
        let now = seconds(now_seconds)?;
        if draft_json.len() > MAX_DRAFT_BYTES {
            return Err(CoreError::invalid("The item is too large."));
        }
        let draft: DraftWire = serde_json::from_str(&draft_json)
            .map_err(|_| CoreError::invalid("The item could not be read."))?;
        drop(draft_json);
        let draft = self.carry_over(draft)?;
        check_draft(&draft)?;
        let DraftWire {
            id,
            collection,
            kind,
            title,
            username,
            origins,
            fields,
            secrets,
            keep_secrets: _,
        } = draft;
        let before = match &id {
            Some(existing) => self.head_set(existing)?,
            None => BTreeSet::new(),
        };
        let item_draft = ItemDraft {
            id,
            collection,
            kind,
            title,
            username,
            origins,
            fields,
            secrets: secrets.into_secret_strings(),
            meta: None,
            keep_history: true,
        };
        let saved = self.vault.save(item_draft, now);
        let item = self.guard(saved)?;
        let done = self.finish_save(item, &before, now);
        let result = match done {
            Ok(result) => result,
            Err(error) => {
                self.poison();
                return Err(error);
            }
        };
        self.seal(&result)
    }

    /// Put the stored secrets `keep_secrets` names into the draft of an existing item, read here so that none crosses
    /// the boundary. A secret the draft sets wins over the stored one; a new item has nothing to keep.
    fn carry_over(&self, mut draft: DraftWire) -> Result<DraftWire> {
        let Some(id) = draft.id.as_deref() else {
            return Ok(draft);
        };
        check_id(id)?;
        if draft.keep_secrets.len() > MAX_SECRETS {
            return Err(CoreError::invalid("Too many secret fields."));
        }
        for name in &draft.keep_secrets {
            check_field(name)?;
            if !draft.secrets.map().contains_key(name) {
                let stored = self.vault.reveal(id, name).map_err(from_vault)?;
                draft
                    .secrets
                    .insert(name.clone(), stored.expose().to_string());
            }
        }
        Ok(draft)
    }

    fn finish_save(
        &mut self,
        item: ItemSummary,
        before: &BTreeSet<String>,
        now: u64,
    ) -> Result<SaveResultWire> {
        let revision = self.vault.primary_revision(&item.id).map_err(from_vault)?;
        let delta = self.build_delta(&item.id, before, now, true)?;
        Ok(SaveResultWire {
            item: summary_wire(item, revision),
            delta,
        })
    }

    /// Delete an item: a tombstone revision. Returns `{delta}` as JSON.
    pub fn remove(&mut self, item_id: &str, now_seconds: f64) -> Result<String> {
        self.ready()?;
        check_id(item_id)?;
        let now = seconds(now_seconds)?;
        let before = self.head_set(item_id)?;
        let deleted = self.vault.delete_at(item_id, now);
        self.guard(deleted)?;
        let delta = match self.build_delta(item_id, &before, now, true) {
            Ok(delta) => delta,
            Err(error) => {
                self.poison();
                return Err(error);
            }
        };
        self.seal(&RemoveResultWire { delta })
    }

    /// Store a revision another device made (ciphertext envelope bytes, already verified by the sync layer for the
    /// transport). The vault opens it under the collection key of its epoch before keeping it. Returns
    /// `{outcome, delta}` as JSON.
    pub fn import_revision(&mut self, bytes: &[u8], now_seconds: f64) -> Result<String> {
        self.ready()?;
        let now = seconds(now_seconds)?;
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(CoreError::invalid("The revision is too large."));
        }
        let envelope = RevisionEnvelope::from_bytes(bytes).map_err(from_vault)?;
        let item = envelope.item().to_string();
        let before = self.head_set(&item)?;
        let report = self
            .vault
            .import_revision(&envelope, now)
            .map_err(|error| match error {
                VaultError::Authentication => {
                    CoreError::invalid("The revision could not be verified.")
                }
                other => from_vault(other),
            })?;
        let outcome = match report.outcome {
            ImportOutcome::Attached => "attached",
            ImportOutcome::Detached => "detached",
            ImportOutcome::AlreadyKnown => "already_known",
        };
        let delta = match self.build_delta(&item, &before, now, false) {
            Ok(delta) => delta,
            Err(error) => {
                self.poison();
                return Err(error);
            }
        };
        self.seal(&ImportResultWire { outcome, delta })
    }

    /// One head revision as ciphertext envelope bytes for another device.
    pub fn export_revision(&mut self, item_id: &str, revision_id: &str) -> Result<Vec<u8>> {
        self.ready()?;
        check_id(item_id)?;
        check_id(revision_id)?;
        let envelope = self
            .vault
            .export_revision(item_id, revision_id)
            .map_err(from_vault)?;
        let bytes = envelope.to_bytes().map_err(from_vault)?;
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(CoreError::format("The revision is too large to export."));
        }
        Ok(bytes)
    }

    /// What storage must change for an item whose head set went from `before` to what it is now: put the envelope of
    /// every new head, delete every head that was replaced. The browser keeps one envelope per head, because only a
    /// head holds sealed content.
    fn build_delta(
        &mut self,
        item: &str,
        before: &BTreeSet<String>,
        now: u64,
        enqueue: bool,
    ) -> Result<DeltaWire> {
        let after = self.head_set(item)?;
        let mut delta = DeltaWire::default();
        for id in after.difference(before) {
            let envelope = self.vault.export_revision(item, id).map_err(from_vault)?;
            let bytes = envelope.to_bytes().map_err(from_vault)?;
            if bytes.len() > MAX_ENVELOPE_BYTES {
                return Err(CoreError::format("The revision is too large to store."));
            }
            delta.put_revisions.push(RevisionWire {
                revision_id: id.clone(),
                item_id: item.to_string(),
                collection_id: envelope.collection().to_string(),
                epoch: envelope.epoch(),
                tombstone: envelope.is_tombstone(),
                parents: envelope.parents().to_vec(),
                bytes: Bytes(bytes),
            });
            if enqueue {
                let op_id = random_op_id()?;
                delta.enqueue.push(PendingOpWire {
                    op_id: op_id.clone(),
                    revision_id: id.clone(),
                    attempts: 0,
                    created_at: now,
                });
                self.pending.insert(
                    id.clone(),
                    Queued {
                        op_id,
                        item: item.to_string(),
                    },
                );
            }
        }
        // A replaced head that a queued operation still names stays in storage until that operation is acknowledged.
        for id in before.difference(&after) {
            if !self.pending.contains_key(id) {
                delta.delete_revision_ids.push(id.clone());
            }
        }
        Ok(delta)
    }

    /// Acknowledge a queued revision: the sync layer delivered it and the server took it. Returns `DeltaWire` JSON
    /// that dequeues its operation and, when the revision is no longer a head, deletes its row. Refuses a revision
    /// that is not queued, so a second acknowledgement or a made-up id changes nothing.
    ///
    /// Why this order cannot lose data: the queue entry leaves memory only after the head set has been read, and the
    /// caller writes the returned delta (queue row and row delete) in one storage transaction. Until that transaction
    /// commits, the queue row and the revision row both still exist, so a page that closes at any step leaves the
    /// revision in storage and still queued. Once it commits, nothing queued remains without its bytes, and the
    /// revision is gone only when no head needs it. A reopen rebuilds the same queue from the stored queue rows.
    pub fn acknowledge(&mut self, revision_id: &str) -> Result<String> {
        self.ready()?;
        check_id(revision_id)?;
        let queued = self
            .pending
            .get(revision_id)
            .cloned()
            .ok_or_else(|| CoreError::invalid("That revision is not queued."))?;
        let heads = self.head_set(&queued.item)?;
        self.pending.remove(revision_id);
        let mut delta = DeltaWire::default();
        delta.dequeue.push(queued.op_id);
        if !heads.contains(revision_id) {
            delta.delete_revision_ids.push(revision_id.to_string());
        }
        self.seal(&delta)
    }
}

/// Check one stored revision against its record, then hand it to the vault's verified import. The vault opens both
/// of its sealed values under the collection key of its epoch, so a record that was altered, moved to another item or
/// another vault, or sealed under a key this vault does not hold, refuses the open.
fn replay(vault: &mut Vault, stored: &RevisionWire) -> Result<()> {
    if stored.bytes.0.len() > MAX_ENVELOPE_BYTES {
        return Err(CoreError::format("A stored revision is too large."));
    }
    let envelope = RevisionEnvelope::from_bytes(&stored.bytes.0)
        .map_err(|_| CoreError::format("A stored revision is not readable."))?;
    if envelope.revision() != stored.revision_id
        || envelope.item() != stored.item_id
        || envelope.collection() != stored.collection_id
        || envelope.epoch() != stored.epoch
        || envelope.is_tombstone() != stored.tombstone
        || envelope.parents() != stored.parents.as_slice()
    {
        return Err(CoreError::format(
            "A stored revision does not match its record.",
        ));
    }
    // The envelope's own time keeps the original update time and tombstone retention.
    let time: EnvelopeTime = serde_json::from_slice(&stored.bytes.0)
        .map_err(|_| CoreError::format("A stored revision is not readable."))?;
    vault
        .import_revision(&envelope, time.updated_at)
        .map_err(|_| CoreError::format("A stored revision could not be verified."))?;
    Ok(())
}

impl Drop for Core {
    fn drop(&mut self) {
        // Drops every key (each is `Zeroizing`); explicit so the intent survives a change of the vault's internals.
        self.vault.lock();
        self.root = None;
    }
}

impl core::fmt::Debug for Core {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Core(..)")
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
