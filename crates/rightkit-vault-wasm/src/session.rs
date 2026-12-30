//! `Core`: one unlocked vault, as plain Rust. The wasm-bindgen layer (`wasm.rs`) is a thin shell over exactly these
//! functions, and the native tests call them directly, so what runs in a browser is what is tested natively.
//!
//! The browser stores the whole sealed format 3 file (`MetaWire::file`). Every write hands back a new header record to
//! replace the stored one, so the vault's manifest and integrity value are always the ones that match its content, and
//! the store's one-writer check refuses a tab that missed another tab's write.
//!
//! Boundary rules kept here:
//! * Inputs that carry a secret (password, recovery code, item draft) are taken as `Zeroizing<String>` and dropped, so
//!   zeroed, as soon as they are used.
//! * A secret leaves only as the return value of `reveal`, `totp`, `generate_password` or `recover`, as `Zeroizing`.
//!   Lists, items and deltas hold names and ciphertext, never secret values.
//! * Every input is bounded before it is parsed.
//! * A write that fails after the vault changed in memory poisons the `Core`: its keys are dropped and every later
//!   call answers `locked`, so memory and storage can never disagree. The worker reopens from storage.
#![deny(unsafe_code)]

use std::io::Write;

use data_encoding::BASE64;
use rightkit_password_vault::form::{self, kept_out_of_form};
use rightkit_password_vault::revealable::{has_totp_seed, is_revealable};
use rightkit_password_vault::template::first_unfit;
use rightkit_password_vault::{
    generate_password as vault_generate_password, Error as VaultError, ImportOutcome, ItemDraft,
    ItemKind, ItemMeta, ItemSummary, KdfParams, PasswordOptions, RecoveryMethod, RecoveryWrap,
    RevisionEnvelope, RootKey, Vault,
};
use rightkit_vault_sync::recovery::{canonicalize, generate_code};
use rightkit_vault_sync::worker_auth::registration;
use rightkit_vault_sync::{DeviceKeys, RosterEntry};
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::app::app;
use crate::crypt::random_array;
use crate::crypt::{
    aead_open, aead_seal, hex_encode, hkdf32, open_device_keys, seal_device_keys, seeds_of,
    NONCE_LEN,
};
use crate::error::{from_vault, pasted_code, Code, CoreError, Result};
use crate::origin::PinnedOrigin;
use crate::prf::{self, Bound, PrfInput, VaultSeal};
use crate::roster::PinWire;
use crate::totp;
use crate::wire::{
    Bytes, CollectionInfoWire, DeltaWire, DraftWire, EnvelopeWire, FileProbe, ImportResultWire,
    KdfWire, MetaWire, OptionsWire, PersistedWire, RemoveResultWire, SaveResultWire, SummaryWire,
    TotpWire,
};
use crate::{
    kdf_capacity_kib, FIRST_COLLECTION, HEAP_CEILING_BYTES, MAX_DRAFT_BYTES, MAX_ENVELOPE_BYTES,
    MAX_FIELD_BYTES, MAX_ID_BYTES, MAX_OPTIONS_BYTES, MAX_PASSWORD_BYTES, MAX_PERSISTED_BYTES,
    MAX_QUERY_CHARS, MAX_SAFE_SECONDS, MAX_SEARCH_HITS, MAX_SECRETS, MAX_SECRET_CHARS,
    MAX_TITLE_CHARS, VAULT_FORMAT,
};

const NOTE_INFO: &[u8] = b"rightpass-web/note/1 key";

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

pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| CoreError::internal())
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

pub(crate) fn check_id(id: &str) -> Result<()> {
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

/// A time in seconds as milliseconds, rounded up, so that no earlier moment of the same second counts as after it.
fn milliseconds(seconds_given: f64) -> Result<u64> {
    seconds(seconds_given)?;
    Ok((seconds_given * 1000.0).ceil() as u64)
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

/// Parse the stored records, check what can be checked without a key, and open the sealed file, still locked.
fn read_persisted(persisted_json: &str) -> Result<(PersistedWire, Vault)> {
    check_size(persisted_json.len())?;
    let persisted: PersistedWire = serde_json::from_str(persisted_json)
        .map_err(|_| CoreError::format("The stored vault is not readable."))?;
    let meta = &persisted.meta;
    if meta.format != VAULT_FORMAT {
        return Err(CoreError::format("The stored vault has an unknown format."));
    }
    if !persisted.collections.is_empty()
        || !persisted.revisions.is_empty()
        || !persisted.queue.is_empty()
    {
        return Err(CoreError::format(
            "The stored vault has records this build does not write.",
        ));
    }
    check_id(&meta.vault_id)?;
    check_id(&meta.device_id)?;
    let unreadable = || CoreError::format("The stored vault is not readable.");
    let probe: FileProbe = serde_json::from_slice(&meta.file.0).map_err(|_| unreadable())?;
    let kdf = to_params(KdfWire {
        memory_kib: probe.kdf.memory_kib,
        iterations: probe.kdf.iterations,
        lanes: probe.kdf.lanes,
    })?;
    // The record must say what its file says: a changed copy of either is refused.
    if probe.format != meta.format
        || probe.suite != meta.suite
        || probe.account != meta.vault_id
        || probe.salt != meta.salt_hex
        || kdf != to_params(meta.kdf)?
    {
        return Err(CoreError::format(
            "The stored vault does not match its header.",
        ));
    }
    check_capacity(&kdf, meta.file.0.len())?;
    let vault = Vault::open_from_bytes(&meta.file.0).map_err(from_vault)?;
    Ok((persisted, vault))
}

fn parse_recovery_wrap(json: Option<&str>) -> Result<RecoveryWrap> {
    json.and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| CoreError::new(Code::RecoveryInvalid, "This vault has no recovery code."))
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
        template: item.meta.template,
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
    /// The device this browser is, as the header record names it.
    device_id: String,
    /// The stored recovery wrap, kept so a write does not lose it.
    recovery_wrap: Option<String>,
    /// The recovery passkey's wrap (`session_recovery.rs`).
    passkey_wrap: Option<String>,
    /// What the last sync here learned: the server and this vault hold the same.
    pub(crate) in_step: bool,
    /// What was due in the trash has been deleted since the vault was opened.
    pub(crate) purged: bool,
    /// When the master password opened this vault, in milliseconds, if the page said and no passkey start has used it.
    password_at: Option<u64>,
    /// The field the last `save` refused, if it refused one.
    refused: Option<String>,
}

/// How long after the master password a passkey unlock can be turned on without typing it again.
pub const PASSWORD_FRESH_MS: u64 = 60_000;

/// The vault record that says a whole first pull has finished here. It is this browser's alone: it never syncs.
pub(crate) const FIRST_DOWNLOAD: &str = "first-download";

impl Core {
    pub(crate) fn over(
        vault: Vault,
        device_id: String,
        recovery_wrap: Option<String>,
        input: u64,
    ) -> Core {
        let mut core = Core {
            vault,
            poisoned: false,
            input_bytes: input,
            device_id,
            recovery_wrap,
            passkey_wrap: None,
            in_step: false,
            purged: false,
            password_at: None,
            refused: None,
        };
        core.stamp_unstamped();
        core
    }

    /// The vault of `account`, keys derived from the master password (contract C1). The account id is the level-1
    /// `account_id`: a browser that signs in from nothing learns it from the account service before it derives. The
    /// strength floor is the vault's and is checked before any derivation.
    pub fn create_for_account(
        account: &str,
        password: &str,
        kdf: KdfParams,
        device_id: &str,
    ) -> Result<Core> {
        check_password(password)?;
        check_id(account)?;
        check_id(device_id)?;
        check_capacity(&kdf, 0)?;
        let vault = Vault::create_in_memory_for_account(account, password, FIRST_COLLECTION, kdf)
            .map_err(from_vault)?;
        Ok(Core::over(vault, device_id.to_string(), None, 0))
    }

    /// A vault of this browser alone, under a random account id. Returns the core and its `PersistedWire` JSON.
    pub fn create(
        password: Zeroizing<String>,
        kdf_json: &str,
        device_id: &str,
        now_seconds: f64,
    ) -> Result<(Core, String)> {
        let at = milliseconds(now_seconds)?;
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
        let account = hex_encode(&random_array::<16>()?);
        let vault = Vault::create_in_memory_for_account(&account, &password, FIRST_COLLECTION, kdf)
            .map_err(from_vault)?;
        drop(password);
        let mut core = Core::over(vault, device_id.to_string(), None, 0);
        core.password_at = Some(at);
        let persisted = core.persisted_json()?;
        Ok((core, persisted))
    }

    /// Open the stored vault with the master password. The manifest and integrity value are checked by the vault on
    /// this unlock as on every other.
    pub fn open(persisted_json: &str, password: Zeroizing<String>) -> Result<Core> {
        check_password(&password)?;
        let (persisted, mut vault) = read_persisted(persisted_json)?;
        vault.unlock(&password).map_err(from_vault)?;
        drop(password);
        let mut core = Core::over(
            vault,
            persisted.meta.device_id,
            persisted.meta.recovery_wrap,
            persisted_json.len() as u64,
        );
        core.passkey_wrap = persisted.meta.passkey_wrap;
        Ok(core)
    }

    /// [`Core::open`], keeping when the password was given: for [`PASSWORD_FRESH_MS`] after it, passkey unlock can
    /// be turned on without asking again.
    pub fn open_at(
        persisted_json: &str,
        password: Zeroizing<String>,
        now_seconds: f64,
    ) -> Result<Core> {
        let at = milliseconds(now_seconds)?;
        let mut core = Core::open(persisted_json, password)?;
        core.password_at = Some(at);
        Ok(core)
    }

    /// One password, one passkey start: called once a start has succeeded.
    pub(crate) fn use_up_password(&mut self) {
        self.password_at = None;
    }

    /// Refuses with `password_required` unless the master password opened this vault within [`PASSWORD_FRESH_MS`] and
    /// no start has used that unlock.
    pub(crate) fn require_fresh_password(&self, now_ms: u64) -> Result<()> {
        if !self.is_unlocked() {
            return Err(CoreError::locked());
        }
        // A time before the unlock is too late as well: the clock was set back.
        let fresh = self.password_at.is_some_and(|at| {
            now_ms
                .checked_sub(at)
                .is_some_and(|age| age <= PASSWORD_FRESH_MS)
        });
        if !fresh {
            return Err(CoreError::new(
                Code::PasswordRequired,
                "Enter the master password.",
            ));
        }
        Ok(())
    }

    /// Open the stored vault with a passkey record: the Account Root Key the authenticator's PRF output unwraps
    /// (`prf.rs`). `unlock_failed` when the record does not open; `stale_prf` when it opens to a root key that does not
    /// open this vault (the root key was replaced since). A core opened this way cannot seal another record.
    pub fn open_with_prf(
        persisted_json: &str,
        input: &PrfInput<'_>,
        envelope_json: &str,
    ) -> Result<Core> {
        let (persisted, mut vault) = read_persisted(persisted_json)?;
        let bound = Bound {
            account: persisted.meta.vault_id.clone(),
            device_id: persisted.meta.device_id.clone(),
        };
        let root = prf::open_vault(input, envelope_json, &bound)?;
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
        let mut core = Core::over(
            vault,
            persisted.meta.device_id,
            persisted.meta.recovery_wrap,
            persisted_json.len() as u64,
        );
        core.passkey_wrap = persisted.meta.passkey_wrap;
        Ok(core)
    }

    /// A forgotten master password (R9): open with the printed recovery code, set a new password and replace the code.
    /// Returns the core and the new code. The caller must have the person prove the Cloudflare account first and must
    /// then replace the Worker's proof key (contract C2 `rotate` with the recovery ticket).
    pub fn recover(
        persisted_json: &str,
        code: Zeroizing<String>,
        new_password: Zeroizing<String>,
    ) -> Result<(Core, Zeroizing<String>)> {
        check_password(&new_password)?;
        let (persisted, mut vault) = read_persisted(persisted_json)?;
        let wrap = parse_recovery_wrap(persisted.meta.recovery_wrap.as_deref())?;
        let refused = || {
            CoreError::new(
                Code::RecoveryInvalid,
                "That recovery code does not open this vault.",
            )
        };
        let secret = pasted_code(&code).map_err(|e| match e.code() {
            Code::RecoveryInvalid => refused(),
            _ => e,
        })?;
        drop(code);
        vault
            .unlock_with_recovery(secret.as_bytes(), &wrap)
            .map_err(|_| refused())?;
        vault
            .reset_password_after_recovery(&new_password)
            .map_err(from_vault)?;
        drop(new_password);
        let mut core = Core::over(
            vault,
            persisted.meta.device_id,
            None,
            persisted_json.len() as u64,
        );
        // The root key is unchanged, so a recovery passkey still opens this vault.
        core.passkey_wrap = persisted.meta.passkey_wrap;
        // Held only so that the new code's wrap counts as newer than it.
        core.recovery_wrap = persisted.meta.recovery_wrap;
        core.stamp_unstamped();
        let next = core.new_recovery_code()?;
        Ok((core, next))
    }

    /// Prepare a master-password change for C2 Worker proof rotation (`PendingPasswordRotate`).
    pub(crate) fn prepare_password_change_inner(
        &mut self,
        current: &str,
        next: &str,
    ) -> Result<rightkit_password_vault::PendingPassword> {
        self.ready()?;
        check_password(next)?;
        self.vault
            .prepare_password_change(current, next)
            .map_err(from_vault)
    }

    /// Commit a prepared master-password change after `POST /v2/auth/rotate` succeeded.
    pub(crate) fn commit_password_inner(
        &mut self,
        pending: rightkit_password_vault::PendingPassword,
    ) -> Result<()> {
        self.ready()?;
        self.vault.commit_password(pending).map_err(from_vault)
    }

    /// Change the master password of a local-only (unsynced) vault and return the `DeltaWire` to persist.
    pub fn change_password_local(
        &mut self,
        current: Zeroizing<String>,
        next: Zeroizing<String>,
    ) -> Result<String> {
        // A change left pending has no Worker to settle it here: the password typed as current decides.
        self.ready()?;
        self.vault
            .resolve_password_change(&current)
            .map_err(from_vault)?;
        let pending = self.prepare_password_change_inner(&current, &next)?;
        self.commit_password_inner(pending)?;
        to_json(&DeltaWire::replacing(self.meta()?))
    }

    /// A fresh recovery code and its wrap, which replaces any earlier one in the next write.
    pub fn new_recovery_code(&mut self) -> Result<Zeroizing<String>> {
        self.ready()?;
        let code = generate_code().map_err(|_| CoreError::internal())?;
        let secret = canonicalize(&code).map_err(|_| CoreError::internal())?;
        let wrap = self
            .vault
            .recovery_wrap(RecoveryMethod::Code, secret.as_bytes())
            .map_err(from_vault)?;
        self.recovery_wrap = Some(self.stamped(&wrap)?);
        // A newer code replaces one still waiting to be seen.
        self.vault
            .set_local_record("unshown-recovery-code", None)
            .map_err(from_vault)?;
        Ok(code)
    }

    /// The header record for storage: the whole sealed file.
    pub(crate) fn meta(&self) -> Result<MetaWire> {
        let bytes = self.vault.to_bytes().map_err(from_vault)?;
        check_size(BASE64.encode_len(bytes.len()))?;
        let probe: FileProbe = serde_json::from_slice(&bytes).map_err(|_| CoreError::internal())?;
        Ok(MetaWire {
            format: probe.format,
            suite: probe.suite,
            vault_id: probe.account,
            kdf: KdfWire {
                memory_kib: probe.kdf.memory_kib,
                iterations: probe.kdf.iterations,
                lanes: probe.kdf.lanes,
            },
            salt_hex: probe.salt,
            device_id: self.device_id.clone(),
            file: Bytes(bytes),
            recovery_wrap: self.recovery_wrap_value().map(|w| w.to_string()),
            passkey_wrap: self.passkey_wrap_value().map(|w| w.to_string()),
        })
    }

    pub(crate) fn persisted(&self) -> Result<PersistedWire> {
        self.ready()?;
        Ok(PersistedWire {
            meta: self.meta()?,
            collections: Vec::new(),
            revisions: Vec::new(),
            queue: Vec::new(),
        })
    }

    pub fn persisted_json(&self) -> Result<String> {
        to_json(&self.persisted()?)
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// The vault's own file form: ciphertext only.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.ready()?;
        self.vault.to_bytes().map_err(from_vault)
    }

    /// `{public_key, salt, kdf}` for the Worker (contract C2), only for a core opened with the master password.
    pub fn worker_registration(&self) -> Result<Value> {
        self.ready()?;
        registration(&self.vault)
            .map_err(|_| CoreError::pair_order("Open the vault with the master password first."))
    }

    /// Drop every key now. Later calls answer `locked`.
    pub fn lock(&mut self) {
        self.password_at = None;
        self.vault.lock();
    }

    pub fn is_unlocked(&self) -> bool {
        !self.poisoned && self.vault.is_unlocked()
    }

    /// The account id (the vault id in the header).
    pub fn account(&self) -> &str {
        self.vault.account()
    }

    /// The root key, only for a core opened with the master password: a passkey record is made from a validated unlock.
    pub(crate) fn password_root(&self) -> Result<RootKey> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        if self.vault.master_keys().is_none() {
            return Err(CoreError::pair_order(
                "This vault was not opened with the master password.",
            ));
        }
        self.vault.export_root_key().map_err(from_vault)
    }

    /// Seal `{ root key, device key set }` under the key the passkey's PRF output derives (purpose `vault`, `prf.rs`) and
    /// return the `{ n, c }` envelope as JSON. Only a core opened with the master password may call this. `device_keys_json` is the envelope the device record
    /// stores; it is opened with the root key held here. The context must name this vault and the device it was opened
    /// for. The PRF output is consumed.
    pub fn seal_for_prf(
        &self,
        output: Zeroizing<Vec<u8>>,
        context_json: &str,
        kdf_salt_hex: &str,
        device_keys_json: Option<&str>,
    ) -> Result<String> {
        let root = self.password_root()?;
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
                device_id: Some(&self.device_id),
            },
        )
    }

    pub fn prepare_owner_claim(
        &mut self,
        existing_device_id: Option<&str>,
        existing_device_keys_json: Option<&str>,
    ) -> Result<String> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        let account = self.account().to_string();
        let root = self.vault.export_root_key().map_err(from_vault)?;
        // `None` for a core not opened with the password: then nothing can be registered on the Worker.
        let proof = registration(&self.vault).ok();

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
        self.device_id.clone_from(&device_id);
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
            worker_auth: Option<Value>,
        }

        to_json(&OwnerClaimWire {
            account: &account,
            device_id: &device_id,
            owner_root_sign_key: &owner_root_sign_key,
            entry_json: &entry_json,
            device_keys: sealed,
            pin,
            worker_auth: proof,
        })
    }

    // ---- the list (`browse.rs`) ---------------------------------------------------------------------------------

    pub(crate) fn summaries(&self) -> Result<Vec<ItemSummary>> {
        self.ready()?;
        self.vault.list().map_err(from_vault)
    }

    pub(crate) fn folder_names(&self) -> Result<Vec<(String, String)>> {
        self.ready()?;
        self.vault.collection_names().map_err(from_vault)
    }

    pub(crate) fn json<T: Serialize>(&self, value: &T) -> Result<String> {
        to_json(value)
    }

    // ---- batches (`import.rs`) ----------------------------------------------------------------------------------

    pub(crate) fn unlocked_vault(&mut self) -> Result<&mut Vault> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        Ok(&mut self.vault)
    }

    /// The write of a batch: the whole vault. A failure leaves memory ahead of storage, so it poisons the core.
    pub(crate) fn replace_stored(&mut self) -> Result<DeltaWire> {
        match self.meta() {
            Ok(meta) => Ok(DeltaWire::replacing(meta)),
            Err(error) => {
                self.poison();
                Err(error)
            }
        }
    }

    /// Serialize the result of a batch write.
    pub(crate) fn finish<T: Serialize>(&mut self, value: &T) -> Result<String> {
        self.seal(value)
    }

    // ---- a note sealed under this vault --------------------------------------------------------------------------

    fn note_key(&self) -> Result<crate::crypt::Key32> {
        self.ready()?;
        if !self.vault.is_unlocked() {
            return Err(CoreError::locked());
        }
        let root = self.vault.export_root_key().map_err(from_vault)?;
        hkdf32(None, root.expose(), NOTE_INFO)
    }

    /// Seal bytes the browser must keep but only the open vault may read, such as an unsaved recovery sheet.
    /// `purpose` is bound in, so a note sealed for one use does not open for another.
    /// The sync address as storage keeps it (P0.4): sealed under this vault's key, so only the address this code was
    /// given by the account service opens again. A plain or foreign value written into storage is refused.
    pub fn seal_sync_address(&self, origin: &PinnedOrigin) -> Result<String> {
        let sealed = self.seal_note(app().sync_address_purpose, origin.as_str().as_bytes())?;
        Ok(data_encoding::BASE64URL_NOPAD.encode(&sealed))
    }

    pub fn open_sync_address(&self, stored: &str) -> Result<PinnedOrigin> {
        let refused = || CoreError::format("The stored sync address was not set by this vault.");
        let sealed = data_encoding::BASE64URL_NOPAD
            .decode(stored.as_bytes())
            .map_err(|_| refused())?;
        let plain = self
            .open_note(app().sync_address_purpose, &sealed)
            .map_err(|_| refused())?;
        PinnedOrigin::parse(core::str::from_utf8(&plain).map_err(|_| refused())?)
    }

    pub fn seal_note(&self, purpose: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let key = self.note_key()?;
        let (nonce, body) = aead_seal(&key, purpose.as_bytes(), plain)?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn open_note(&self, purpose: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let key = self.note_key()?;
        let refused = || CoreError::format("The stored note does not open.");
        if sealed.len() <= NONCE_LEN {
            return Err(refused());
        }
        let (nonce, body) = sealed.split_at(NONCE_LEN);
        let nonce: &[u8; NONCE_LEN] = nonce.try_into().map_err(|_| refused())?;
        aead_open(&key, purpose.as_bytes(), nonce, body).ok_or_else(refused)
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
        self.poisoned = true;
    }

    /// A vault error from a write. One that can come after a change poisons the core.
    pub(crate) fn guard<T>(&mut self, result: core::result::Result<T, VaultError>) -> Result<T> {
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
        let out = totp::current(&self.vault, item_id, now)?;
        to_json(&TotpWire {
            code: out.code,
            valid_for_seconds: out.valid_for_seconds,
            period: out.period,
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

    pub(crate) fn vault(&self) -> &Vault {
        &self.vault
    }

    pub(crate) fn vault_mut(&mut self) -> &mut Vault {
        &mut self.vault
    }

    /// The Account Root Key of the open vault, for the device keys sealed under it.
    pub(crate) fn root_key(&self) -> Result<RootKey> {
        self.ready()?;
        self.vault.export_root_key().map_err(from_vault)
    }

    /// Save an item. Returns `{item, delta}`; `delta` replaces the stored vault.
    pub fn save(&mut self, draft_json: Zeroizing<String>, now_seconds: f64) -> Result<String> {
        self.refused = None;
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
            template,
            title,
            username,
            origins,
            fields,
            secrets,
            keep_secrets: _,
        } = draft;
        let held = match &id {
            Some(id) => Some(self.vault.get(id).map_err(from_vault)?),
            None => None,
        };
        let meta = match template {
            Some(_) if held.is_some() => {
                return Err(CoreError::invalid("An item keeps its type."));
            }
            Some(template) => {
                if !form::forms()
                    .iter()
                    .any(|f| f.template == template.as_str() && f.kind == kind)
                {
                    return Err(CoreError::invalid("There is no such record type."));
                }
                Some(ItemMeta {
                    template: Some(template),
                    ..ItemMeta::default()
                })
            }
            None => None,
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
            meta,
            keep_history: true,
        };
        if let Some(field) = self.unfit(&item_draft, held.as_ref()) {
            self.refused = Some(field);
            return Err(CoreError::new(
                Code::FieldInvalid,
                "A value does not fit its field.",
            ));
        }
        let saved = self.vault.save(item_draft, now);
        let item = self.guard(saved)?;
        let done = self.finish_save(item);
        let result = match done {
            Ok(result) => result,
            Err(error) => {
                self.poison();
                return Err(error);
            }
        };
        self.seal(&result)
    }

    /// The name of the first value of `draft` that does not fit its field. Of a stored item only a value that
    /// changes is checked, so one that already breaks a rule does not stop another edit.
    fn unfit(&self, draft: &ItemDraft, held: Option<&ItemSummary>) -> Option<String> {
        let meta = match held {
            Some(item) => item.meta.clone(),
            None => draft.meta.clone().unwrap_or_default(),
        };
        first_unfit(
            draft.kind,
            &meta,
            &draft.fields,
            &draft.secrets,
            |name, secret| match held {
                None => true,
                Some(item) if secret => !self.vault.reveal(&item.id, name).is_ok_and(|old| {
                    draft
                        .secrets
                        .get(name)
                        .is_some_and(|new| new.expose() == old.expose())
                }),
                Some(item) => item.fields.get(name) != draft.fields.get(name),
            },
        )
    }

    /// The name of the field the last `save` refused with `field_invalid`. Never its value.
    pub fn refused_field(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// Whether a whole first pull has finished for this vault in this browser.
    pub fn first_download_done(&self) -> bool {
        !self.poisoned && matches!(self.vault.local_record(FIRST_DOWNLOAD), Ok(Some(_)))
    }

    /// Kept with the vault. If it cannot be written the next pass tries again.
    pub(crate) fn note_first_download(&mut self) {
        if !self.first_download_done() {
            let _kept = self.vault.set_local_record(FIRST_DOWNLOAD, Some(b"1"));
        }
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
        // What the form does not show keeps its value, whatever the draft says of it.
        let item = self.vault.get(id).map_err(from_vault)?;
        for (name, secret) in kept_out_of_form(&item) {
            if secret {
                let stored = self.vault.reveal(id, &name).map_err(from_vault)?;
                draft.secrets.insert(name, stored.expose().to_string());
            } else if let Some(value) = item.fields.get(&name) {
                draft.fields.insert(name, value.clone());
            }
        }
        Ok(draft)
    }

    fn finish_save(&mut self, item: ItemSummary) -> Result<SaveResultWire> {
        let revision = self.vault.primary_revision(&item.id).map_err(from_vault)?;
        Ok(SaveResultWire {
            item: summary_wire(item, revision),
            delta: self.replace_stored()?,
        })
    }

    /// Delete an item: a tombstone revision. Returns `{delta}` as JSON.
    pub fn remove(&mut self, item_id: &str, now_seconds: f64) -> Result<String> {
        self.ready()?;
        check_id(item_id)?;
        let now = seconds(now_seconds)?;
        let deleted = self.vault.delete_at(item_id, now);
        self.guard(deleted)?;
        let delta = self.replace_stored()?;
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
        let delta = self.replace_stored()?;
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
}

impl Drop for Core {
    fn drop(&mut self) {
        // Drops every key (each is `Zeroizing`); explicit so the intent survives a change of the vault's internals.
        self.vault.lock();
    }
}

impl core::fmt::Debug for Core {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Core(..)")
    }
}

#[path = "session_recovery.rs"]
mod session_recovery;

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
