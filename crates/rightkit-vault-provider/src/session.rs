//! An unlocked view of one vault file, and the three things an AutoFill-style copy may ask of it.
//!
//! * [`Session::open`]: the read-write session. It holds this process's claim on the vault files for its whole life, so the
//!   calls of one process never read-modify-write the file at once. A claim from another thread waits for the release. A
//!   claim from the thread that holds one answers `locked` at once, because it could only wait for itself. Another process
//!   writing the same file is excluded only by the write lock the operations in `ops` and `phone` take (`filelock`).
//! * [`Session::open_read_only`] and [`Session::open_from_bytes`]: a read-only copy. It takes no claim and has no method
//!   that writes, so the vault file is never written through it.
//!
//! The root key is the 32-byte Account Root Key the host released after the person was verified. A key of the wrong
//! length is refused before the file is read. A key that is not this vault's root, and a file that was altered, answer
//! the same code (`unlock_failed`) and nothing is kept.
//!
//! The reserved agent collection is never listed or filled. A passkey is the one `store` layout, and the web
//! caller is `https://<rp_id>`: the platform has already matched the calling site to the relying party.

use std::path::Path;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::Duration;

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys as pk;
use rightkit_password_vault::{
    fills_on, template, totp, Error as VaultError, ItemKind, ItemSummary, Origin, RootKey,
    SecretString, Vault, VaultItemReader, AGENT_COLLECTION,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::caller;
use crate::error::Failure;
use crate::layout::Layout;
use crate::reply::secret_json;
use crate::store::{self, Stored};

/// The Account Root Key is 32 bytes.
const ROOT_KEY_LEN: usize = 32;
/// Longest relying-party ID: a DNS name.
const MAX_RP_ID: usize = 253;
/// Most identities one listing returns of each kind.
const MAX_IDENTITIES: usize = 20_000;

/// An unlocked view of one vault file.
pub struct Session {
    pub(crate) vault: Vault,
    pub(crate) layout: Layout,
    _claim: Option<ProcessClaim>,
}

/// This process's claim on the vault files. It records the holder's thread so that a claim from that same thread is refused
/// at once: waiting there would wait for itself. A claim is a flag, not a guard, so it may be released on any thread (a C
/// host can open a handle on one thread and close it on another).
struct ClaimState {
    held: bool,
    holder: Option<ThreadId>,
}

static VAULT_CLAIM: Mutex<ClaimState> = Mutex::new(ClaimState {
    held: false,
    holder: None,
});

/// Woken when a claim is released, so a waiting claim from another thread can take it.
static VAULT_RELEASED: Condvar = Condvar::new();

/// A claim held for the life of one session or one call. Dropping it releases the claim.
#[derive(Debug)]
pub(crate) struct ProcessClaim {
    _private: (),
}

/// The claim's lock. The state is two plain fields with no invariant a panic could break, so a poisoned lock is read through.
fn claim_state() -> MutexGuard<'static, ClaimState> {
    VAULT_CLAIM
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How long a claim waits for another thread's. A handle nobody closed must not hang every later call. Tests share one
/// claim, so theirs may queue for longer.
pub(crate) const CLAIM_WAIT: Duration = Duration::from_secs(if cfg!(test) { 120 } else { 10 });

/// Claims the vault files for this process. A claim from another thread waits up to `wait` for that thread to release its
/// claim, then answers `locked`. A claim from the thread that already holds one answers `locked` at once.
pub(crate) fn claim_process(wait: Duration) -> Result<ProcessClaim, Failure> {
    let me = std::thread::current().id();
    let mut state = claim_state();
    if state.held && state.holder == Some(me) {
        return Err(Failure::new(
            "locked",
            "the vault is already open on this thread",
        ));
    }
    (state, _) = VAULT_RELEASED
        .wait_timeout_while(state, wait, |state| state.held)
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.held {
        return Err(Failure::new(
            "locked",
            "the vault is still open on another thread",
        ));
    }
    state.held = true;
    state.holder = Some(me);
    Ok(ProcessClaim { _private: () })
}

impl Drop for ProcessClaim {
    fn drop(&mut self) {
        let mut state = claim_state();
        state.held = false;
        state.holder = None;
        VAULT_RELEASED.notify_all();
    }
}

#[derive(Serialize)]
struct PasswordIdentity {
    record_id: String,
    title: String,
    user: String,
    origins: Vec<String>,
}

#[derive(Serialize)]
struct PasskeyIdentity {
    record_id: String,
    rp_id: String,
    user_name: String,
    user_display_name: String,
    credential_id: String,
    user_handle: String,
    /// False for a device-bound credential: this copy cannot sign it, so AutoFill must not offer it.
    fillable: bool,
}

#[derive(Serialize)]
struct Identities {
    version: u32,
    passwords: Vec<PasswordIdentity>,
    passkeys: Vec<PasskeyIdentity>,
    /// Logins that hold a one-time code seed and name a site: never the seed or a code.
    one_time_codes: Vec<PasswordIdentity>,
}

/// One login the person can pick a value from.
#[derive(Serialize)]
struct LoginEntry {
    record_id: String,
    title: String,
    user: String,
    /// The saved origin a fill would be for: the first that the system asked about, else the first saved.
    origin: String,
    has_password: bool,
    has_one_time_code: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntriesRequest {
    /// The services the system asked about. Empty means every login.
    #[serde(default)]
    services: Vec<String>,
    #[serde(default)]
    codes_only: bool,
}

#[derive(Serialize)]
struct OneTimeCodeReply<'a> {
    code: &'a str,
    valid_for_seconds: u64,
}

#[derive(Serialize)]
struct PasswordFill<'a> {
    user: &'a str,
    password: &'a str,
}

/// One card's fill values. Borrowed from the zeroing strings the caller holds, so no copy of the number is made here.
#[derive(Serialize)]
struct CardFillReply<'a> {
    cardholder: &'a str,
    number: &'a str,
    expiry: &'a str,
    cvc: Option<&'a str>,
}

#[derive(Serialize)]
struct Assertion {
    credential_id: String,
    authenticator_data: String,
    signature: String,
    user_handle: String,
}

/// The root key as 32 bytes. A wrong length is `unlock_failed` (the code a host branches on) with the status
/// `InvalidArgument` (the number an ABI reports).
pub(crate) fn root_key_from(bytes: &[u8]) -> Result<RootKey, Failure> {
    let array = Zeroizing::new(<[u8; ROOT_KEY_LEN]>::try_from(bytes).map_err(|_| {
        Failure::with_status(
            "unlock_failed",
            "the root key is not 32 bytes",
            crate::status::Status::InvalidArgument,
        )
    })?);
    Ok(RootKey::from_bytes(&array))
}

/// The relying-party ID as plain ASCII host characters: an RP ID with a path or user-info in it must never change which
/// host is judged.
fn plain_rp_id(rp_id: &str) -> Result<&str, Failure> {
    let plain = !rp_id.is_empty()
        && rp_id.len() <= MAX_RP_ID
        && rp_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if plain {
        Ok(rp_id)
    } else {
        Err(Failure::malformed("relying party id"))
    }
}

/// Open only the selected credential. The provider's policy runs against the same
/// authenticated snapshot before its password is read. No writable session or root
/// key escapes. Preserve the per-process claim used by the native caller paths.
pub(crate) fn read_selected_password(
    path: &Path,
    layout: &Layout,
    root_key: &[u8],
    id: &str,
    authorize: impl FnOnce(&ItemSummary) -> Result<(), Failure>,
) -> Result<(ItemSummary, SecretString), Failure> {
    layout.validate()?;
    let key = root_key_from(root_key)?;
    let _claim = claim_process(CLAIM_WAIT)?;
    let missing = || Failure::new("not_found", "no such login");
    let classify = |error| match error {
        VaultError::Unknown(_) => missing(),
        other => Failure::from(other),
    };
    let mut selected = VaultItemReader::open(path, id).map_err(classify)?;
    selected.unlock_with_root_key(key)?;
    if selected.selected_collection_name()? == AGENT_COLLECTION {
        return Err(missing());
    }
    let item = selected.summary().map_err(classify)?;
    authorize(&item)?;
    let password = selected
        .login_password(&layout.login_password_field)
        .map_err(classify)?;
    Ok((item, password))
}

fn has_code_seed(item: &ItemSummary) -> bool {
    item.secret_fields
        .iter()
        .any(|f| f == totp::SEED_FIELD || f == totp::FALLBACK_SEED_FIELD)
}

fn password_origin(service_url: &str) -> Result<Origin, Failure> {
    Origin::parse(service_url)
        .map_err(|_| Failure::new("origin_mismatch", "the service is not an https origin"))
}

fn authorize_password_fill(
    item: &ItemSummary,
    page: &Origin,
    expected_user: Option<&str>,
) -> Result<(), Failure> {
    if item.kind != ItemKind::Login {
        return Err(Failure::new("not_found", "no such login"));
    }
    let saved: Vec<Origin> = item
        .origins
        .iter()
        .filter_map(|o| Origin::parse(o).ok())
        .collect();
    if !fills_on(&saved, page) {
        return Err(Failure::new(
            "origin_mismatch",
            "the saved origins do not include this service",
        ));
    }
    let user = item.username.as_deref().unwrap_or_default();
    if expected_user.is_some_and(|expected| expected != user) {
        return Err(Failure::new(
            "user_mismatch",
            "the login's user name is not the one asked for",
        ));
    }
    Ok(())
}

/// One verified, already-selected Apple password fill over a read-only provider
/// projection. The caller is responsible for OS user verification before releasing
/// the root key, and must zero the returned buffer or let it drop.
pub fn password_fill_at(
    path: &Path,
    layout: &Layout,
    root_key: &[u8],
    record_id: &str,
    service_url: &str,
    expected_user: Option<&str>,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let page = password_origin(service_url)?;
    let (item, password) = read_selected_password(path, layout, root_key, record_id, |item| {
        authorize_password_fill(item, &page, expected_user)
    })?;
    secret_json(&PasswordFill {
        user: item.username.as_deref().unwrap_or_default(),
        password: password.expose(),
    })
}

/// A native, already OS-verified password chooser for one exact service URL.
/// The host must provide paired, owner-published record/index files and two
/// independently provisioned keys released only for the same verification session.
/// This response uses the existing Apple identity shape, but contains only this
/// origin and never password values. It cannot fall back to a full vault scan.
#[cfg(feature = "record-store")]
pub fn password_candidates_at(
    vault_path: &Path,
    index_path: &Path,
    independent_index_key: &Zeroizing<[u8; 32]>,
    layout: &Layout,
    root_key: &[u8],
    service_url: &str,
) -> Result<Vec<u8>, Failure> {
    layout.validate()?;
    let page = password_origin(service_url)?;
    let root = root_key_from(root_key)?;
    let passwords = rightkit_password_vault::read_indexed_web_login_candidates(
        vault_path,
        index_path,
        independent_index_key,
        &page,
        root,
    )?
    .into_iter()
    .filter_map(|item| {
        if authorize_password_fill(&item, &page, None).is_err()
            || !item.secret_fields.contains(&layout.login_password_field)
        {
            return None;
        }
        let user = item.username.unwrap_or_default();
        if user.is_empty() {
            return None;
        }
        Some(PasswordIdentity {
            record_id: item.id,
            title: item.title,
            user,
            origins: vec![page.to_string()],
        })
    })
    .collect();
    serde_json::to_vec(&Identities {
        version: 1,
        passwords,
        passkeys: Vec::new(),
        one_time_codes: Vec::new(),
    })
    .map_err(|_| Failure::internal("identity json"))
}

impl Session {
    /// Opens the vault file at `path` and unlocks it with `root_key`, holding this process's claim for the life of the
    /// session. Waits while another thread holds the claim; answers `locked` when this thread already holds it. Nothing is
    /// kept if the key does not open it.
    pub fn open(path: &Path, layout: &Layout, root_key: &[u8]) -> Result<Session, Failure> {
        layout.validate()?;
        let key = root_key_from(root_key)?;
        let claim = claim_process(CLAIM_WAIT)?;
        let mut vault = Vault::open(path)?;
        vault.unlock_with_root_key(key)?;
        Ok(Session {
            vault,
            layout: layout.clone(),
            _claim: Some(claim),
        })
    }

    /// [`Session::open`] without a claim, for a read-only copy. It has no method that writes.
    pub fn open_read_only(
        path: &Path,
        layout: &Layout,
        root_key: &[u8],
    ) -> Result<Session, Failure> {
        layout.validate()?;
        let key = root_key_from(root_key)?;
        let mut vault = Vault::open(path)?;
        vault.unlock_with_root_key(key)?;
        Ok(Session {
            vault,
            layout: layout.clone(),
            _claim: None,
        })
    }

    /// [`Session::open_read_only`] over the bytes of a vault file already read.
    pub fn open_from_bytes(
        bytes: &[u8],
        layout: &Layout,
        root_key: &[u8],
    ) -> Result<Session, Failure> {
        layout.validate()?;
        let key = root_key_from(root_key)?;
        let mut vault = Vault::open_from_bytes(bytes)?;
        vault.unlock_with_root_key(key)?;
        Ok(Session {
            vault,
            layout: layout.clone(),
            _claim: None,
        })
    }

    /// A read-only copy takes no claim, and nothing may write through it.
    pub(crate) fn holds_claim(&self) -> bool {
        self._claim.is_some()
    }

    /// The readable passkeys of this session, outside the reserved agent collection.
    fn passkeys(&self) -> Result<Vec<Stored>, Failure> {
        store::load_passkeys(&self.vault, &self.layout)
    }

    /// The AutoFill identities as JSON: `{version, passwords: [{record_id, title, user, origins}], passkeys:
    /// [{record_id, rp_id, user_name, user_display_name, credential_id, user_handle, fillable}]}`. Binary values are
    /// base64url without padding. A login is listed only when it has a user name, a password and at least one valid
    /// https origin.
    pub fn identities_json(&self) -> Result<Vec<u8>, Failure> {
        let mut passwords = Vec::new();
        let mut one_time_codes = Vec::new();
        for item in store::visible_items(&self.vault)? {
            if item.kind != ItemKind::Login || passwords.len() >= MAX_IDENTITIES {
                continue;
            }
            let user = item.username.clone().unwrap_or_default();
            let origins: Vec<String> = item
                .origins
                .iter()
                .filter_map(|o| Origin::parse(o).ok())
                .map(|o| o.to_string())
                .collect();
            let has_password = item
                .secret_fields
                .contains(&self.layout.login_password_field);
            if has_code_seed(&item) && !origins.is_empty() && one_time_codes.len() < MAX_IDENTITIES
            {
                one_time_codes.push(PasswordIdentity {
                    record_id: item.id.clone(),
                    title: item.title.clone(),
                    user: user.clone(),
                    origins: origins.clone(),
                });
            }
            if user.is_empty() || origins.is_empty() || !has_password {
                continue;
            }
            passwords.push(PasswordIdentity {
                record_id: item.id,
                title: item.title,
                user,
                origins,
            });
        }
        let passkeys = self
            .passkeys()?
            .into_iter()
            .take(MAX_IDENTITIES)
            .map(|stored| PasskeyIdentity {
                record_id: stored.item.id,
                rp_id: stored.credential.rp_id().to_string(),
                user_name: stored.credential.user_name().to_string(),
                user_display_name: stored.credential.user_display_name().to_string(),
                credential_id: Base64UrlUnpadded::encode_string(stored.credential.credential_id()),
                user_handle: Base64UrlUnpadded::encode_string(stored.credential.user_handle()),
                fillable: stored.credential.counter_policy() == pk::CounterPolicy::Zero,
            })
            .collect();
        serde_json::to_vec(&Identities {
            version: 1,
            passwords,
            passkeys,
            one_time_codes,
        })
        .map_err(|_| Failure::internal("identity json"))
    }

    /// The logins a person may pick a value from, as JSON `{entries: [...]}`, names only. `request_json` is
    /// `{services?: [url], codes_only?: bool}`: with services, only logins saved for exactly one of them; with
    /// `codes_only`, only those holding a one-time code seed.
    pub fn login_entries_json(&self, request_json: &str) -> Result<Vec<u8>, Failure> {
        let request: EntriesRequest = serde_json::from_str(request_json)
            .map_err(|_| Failure::malformed("entries request"))?;
        let asked: Vec<Origin> = request
            .services
            .iter()
            .filter_map(|s| Origin::parse(s).ok())
            .collect();
        let mut entries = Vec::new();
        for item in store::visible_items(&self.vault)? {
            if item.kind != ItemKind::Login || entries.len() >= MAX_IDENTITIES {
                continue;
            }
            let saved: Vec<Origin> = item
                .origins
                .iter()
                .filter_map(|o| Origin::parse(o).ok())
                .collect();
            let chosen = if request.services.is_empty() {
                saved.first()
            } else {
                asked.iter().find_map(|page| {
                    saved
                        .iter()
                        .find(|own| fills_on(std::slice::from_ref(*own), page))
                })
            };
            let user = item.username.clone().unwrap_or_default();
            let has_password = !user.is_empty()
                && item
                    .secret_fields
                    .contains(&self.layout.login_password_field);
            let has_one_time_code = has_code_seed(&item);
            let wanted = has_one_time_code || (has_password && !request.codes_only);
            let Some(origin) = chosen.filter(|_| wanted) else {
                continue;
            };
            entries.push(LoginEntry {
                record_id: item.id,
                title: item.title,
                user,
                origin: origin.to_string(),
                has_password,
                has_one_time_code,
            });
        }
        serde_json::to_vec(&json!({ "entries": entries }))
            .map_err(|_| Failure::internal("entries json"))
    }

    /// The current one-time code of login `record_id` as JSON `{code, valid_for_seconds}`, only when the login is saved
    /// for `service_url` exactly. `now` is Unix seconds. The output holds the code: the caller zeroes it.
    pub fn one_time_code_json(
        &self,
        record_id: &str,
        service_url: &str,
        now: u64,
    ) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let page = password_origin(service_url)?;
        let item = store::visible_item(&self.vault, record_id, "no such login")?;
        authorize_password_fill(&item, &page, None)?;
        if !has_code_seed(&item) {
            return Err(Failure::new("not_found", "no one-time code in this login"));
        }
        let code = self.vault.totp(&item.id, now)?;
        secret_json(&OneTimeCodeReply {
            code: &code.code,
            valid_for_seconds: code.valid_for_seconds,
        })
    }

    /// One password as JSON `{user, password}`, released only when item `record_id` is a login whose saved origins
    /// include `service_url` exactly (https only; no registrable-domain, suffix or subdomain match) and, when
    /// `expected_user` is given, whose user name equals it. The output holds the password: the caller zeroes it.
    pub fn password_fill_json(
        &self,
        record_id: &str,
        service_url: &str,
        expected_user: Option<&str>,
    ) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let page = password_origin(service_url)?;
        let item = store::visible_item(&self.vault, record_id, "no such login")?;
        authorize_password_fill(&item, &page, expected_user)?;
        let user = item.username.as_deref().unwrap_or_default();
        let password = self
            .vault
            .reveal(&item.id, &self.layout.login_password_field)
            .map_err(|_| Failure::new("not_found", "no password in this login"))?;
        secret_json(&PasswordFill {
            user,
            password: password.expose(),
        })
    }

    /// One passkey assertion as JSON `{credential_id, authenticator_data, signature, user_handle}` (base64url, no
    /// padding; the signature is ASN.1 DER ECDSA). `user_verified` must be true: it is the caller's word that the person
    /// was verified for this very request, and without it nothing is signed.
    pub fn passkey_assert_json(
        &self,
        rp_id: &str,
        client_data_hash: &[u8],
        credential_id: &[u8],
        user_verified: bool,
    ) -> Result<Vec<u8>, Failure> {
        if !user_verified {
            return Err(Failure::new(
                "verification_required",
                "a passkey operation needs user verification",
            ));
        }
        let rp = plain_rp_id(rp_id)?;
        let hash = <[u8; 32]>::try_from(client_data_hash)
            .map_err(|_| Failure::malformed("client data hash length"))?;
        let mut stored = self
            .passkeys()?
            .into_iter()
            .find(|s| s.credential.credential_id() == credential_id)
            .ok_or(Failure::new("no_credential", "no_credential"))?;
        // The signature counter of a device-bound credential moves on every assertion and the new value must be stored
        // before the signature is released. This copy is read-only, so such a credential is refused up front.
        if stored.credential.counter_policy() != pk::CounterPolicy::Zero {
            return Err(Failure::new(
                "counter_not_persistable",
                "a device-bound passkey cannot be signed from a read-only copy",
            ));
        }
        let user_handle = stored.credential.user_handle().to_vec();
        let options = pk::RequestOptions {
            rp_id: Some(rp.to_string()),
            // The credential is chosen by id above; the core still compares its relying party with the validated one.
            allow_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            extensions: pk::RequestExtensions::default(),
        };
        let context =
            caller::web_context(format!("https://{rp}"), hash, pk::UserProof::Verification);
        let assertion = pk::get(&options, &context, &mut stored.credential)?;
        // The core signed with the credential asked for and a counter that did not move, or nothing is released.
        if assertion.credential_id.as_slice() != credential_id || assertion.sign_count != 0 {
            return Err(Failure::internal(
                "the assertion does not match the credential",
            ));
        }
        serde_json::to_vec(&Assertion {
            credential_id: Base64UrlUnpadded::encode_string(&assertion.credential_id),
            authenticator_data: Base64UrlUnpadded::encode_string(&assertion.authenticator_data),
            signature: Base64UrlUnpadded::encode_string(&assertion.signature),
            user_handle: Base64UrlUnpadded::encode_string(
                assertion
                    .user_handle
                    .as_deref()
                    .unwrap_or(user_handle.as_slice()),
            ),
        })
        .map_err(|_| Failure::internal("assertion json"))
    }

    /// The visible item with this id, or `not_found`. Items of the reserved agent collection are never found.
    fn visible_item(&self, record_id: &str) -> Result<ItemSummary, Failure> {
        store::visible_item(&self.vault, record_id, "no such record")
    }

    /// The cards and addresses a chooser may offer: `{cards: [{record_id, title, cardholder, last_four}],
    /// addresses: [{record_id, title, address_id, lines}]}`. A card's number and security code are never listed.
    pub fn fill_items(&self) -> Result<Value, Failure> {
        let mut cards = Vec::new();
        let mut addresses = Vec::new();
        for item in store::visible_items(&self.vault)? {
            if item.kind == ItemKind::Card {
                cards.push(json!({
                    "record_id": item.id,
                    "title": item.title,
                    "cardholder": item.fields.get("cardholder").cloned().unwrap_or_default(),
                    "last_four": item.fields.get("last_four").cloned().unwrap_or_default(),
                }));
            }
            for address in template::addresses(&item.fields) {
                addresses.push(json!({
                    "record_id": item.id,
                    "title": item.title,
                    "address_id": address.id,
                    "lines": template::address_lines(&address),
                }));
            }
        }
        Ok(json!({ "cards": cards, "addresses": addresses }))
    }

    /// One card's fill values as JSON `{cardholder, number, expiry, cvc}`, `cvc` null when the card has none. Only a card
    /// item answers; its number is read here and nowhere else. The number and the security code are held in strings that
    /// zero themselves, and the reply is a buffer that zeroes itself. The caller must have verified the person.
    pub fn card_fill(&self, record_id: &str) -> Result<Zeroizing<Vec<u8>>, Failure> {
        let item = self.visible_item(record_id)?;
        if item.kind != ItemKind::Card {
            return Err(Failure::new("not_found", "no such card"));
        }
        let number = Zeroizing::new(
            self.vault
                .reveal(&item.id, "number")
                .map_err(|_| Failure::new("not_found", "no card number in this card"))?
                .expose()
                .to_string(),
        );
        let cvc = if item.secret_fields.iter().any(|f| f == "cvc") {
            Some(Zeroizing::new(
                self.vault
                    .reveal(&item.id, "cvc")
                    .map_err(|_| Failure::new("not_found", "no security code in this card"))?
                    .expose()
                    .to_string(),
            ))
        } else {
            None
        };
        let cardholder = item.fields.get("cardholder").map_or("", String::as_str);
        let expiry = item.fields.get("expiry").map_or("", String::as_str);
        secret_json(&CardFillReply {
            cardholder,
            number: number.as_str(),
            expiry,
            cvc: cvc.as_ref().map(|code| code.as_str()),
        })
    }

    /// One address of an item: `{lines, line1, line2, city, region, postal_code, country}`. No secret.
    pub fn address_fill(&self, record_id: &str, address_id: &str) -> Result<Value, Failure> {
        let item = self.visible_item(record_id)?;
        let address = template::addresses(&item.fields)
            .into_iter()
            .find(|a| a.id == address_id)
            .ok_or(Failure::new("not_found", "no such address"))?;
        Ok(json!({
            "lines": template::address_lines(&address),
            "line1": address.line1,
            "line2": address.line2,
            "city": address.city,
            "region": address.region,
            "postal_code": address.postal_code,
            "country": address.country,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rightkit_password_vault::{ItemDraft, KdfParams, SecretString};
    use serde_json::Value;

    use super::*;
    use crate::status::Status;
    use crate::test_support::synthetic;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const NOW: u64 = 1_700_000_000;
    /// A synthetic password made at run time, so no secret literal sits in the source.
    fn password() -> String {
        ["synthetic", "pass", "1"].join("-")
    }

    struct Fixture {
        bytes: Vec<u8>,
        root: [u8; 32],
        login_id: String,
        synced_credential: Vec<u8>,
        bound_credential: Vec<u8>,
    }

    fn passkey_context<'a>(rp: &str) -> pk::ClientContext<'a> {
        pk::ClientContext {
            caller: pk::Caller::Web {
                origin: format!("https://{rp}"),
            },
            psl: &caller::SUFFIXES,
            policy: pk::MatchPolicy::default(),
            client_data: pk::ClientData::Hash([7u8; 32]),
            user: pk::UserProof::Verification,
            now_unix: NOW,
        }
    }

    fn passkey_credential(
        rp: &str,
        backup: pk::Backup,
    ) -> Result<pk::PasskeyCredential, Box<dyn std::error::Error>> {
        let options = pk::CreationOptions {
            rp_id: Some(rp.to_string()),
            user_handle: vec![9u8; 16],
            user_name: "alice@example.com".to_string(),
            user_display_name: "Alice".to_string(),
            algorithms: vec![pk::ALG_ES256],
            exclude_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            backup,
            extensions: pk::CreationExtensions::default(),
        };
        Ok(pk::create(&options, &passkey_context(rp), &[])?.credential)
    }

    fn draft(collection: &str, kind: ItemKind, user: &str, origins: &[&str]) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind,
            title: "Example".to_string(),
            username: Some(user.to_string()),
            origins: origins.iter().map(|o| (*o).to_string()).collect(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::new(),
            meta: None,
            keep_history: true,
        }
    }

    fn fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
        let layout = synthetic();
        let mut vault = Vault::create_in_memory(&password(), "Personal", KdfParams::minimum())?;
        let collection = vault
            .collections()?
            .first()
            .map(|c| c.id.clone())
            .ok_or("no collection")?;
        let mut login = draft(
            &collection,
            ItemKind::Login,
            "alice@example.com",
            &["https://example.com"],
        );
        login.secrets.insert(
            layout.login_password_field.clone(),
            SecretString::new(password()),
        );
        let login_id = vault.save(login, NOW)?.id;
        let mut ids = Vec::new();
        for (rp, backup) in [
            ("example.com", pk::Backup::Synced { backed_up: false }),
            ("bound.example.org", pk::Backup::DeviceBound),
        ] {
            let credential = passkey_credential(rp, backup)?;
            let mut item = draft(&collection, ItemKind::Passkey, "alice@example.com", &[]);
            let record = credential.to_json_bytes()?;
            item.secrets.insert(
                layout.passkey_record_field.clone(),
                SecretString::new(String::from_utf8(record.to_vec())?),
            );
            vault.save(item, NOW)?;
            ids.push(credential.credential_id().to_vec());
        }
        let root = *vault.export_root_key()?.expose();
        let mut ids = ids.into_iter();
        Ok(Fixture {
            bytes: vault.to_bytes()?,
            root,
            login_id,
            synced_credential: ids.next().ok_or("no credential")?,
            bound_credential: ids.next().ok_or("no credential")?,
        })
    }

    fn open(f: &Fixture) -> Result<Session, Failure> {
        Session::open_from_bytes(&f.bytes, &synthetic(), &f.root)
    }

    /// A JSON value at a pointer path, or null: no indexing that could panic.
    fn at<'a>(value: &'a Value, path: &str) -> &'a Value {
        value.pointer(path).unwrap_or(&Value::Null)
    }

    #[test]
    fn a_key_of_the_wrong_length_or_value_opens_nothing() -> TestResult {
        let f = fixture()?;
        let layout = synthetic();
        assert_eq!(
            Session::open_from_bytes(&f.bytes, &layout, f.root.get(..31).unwrap_or(&[]))
                .err()
                .map(|e| e.status),
            Some(Status::InvalidArgument)
        );
        assert_eq!(
            Session::open_from_bytes(&f.bytes, &layout, &[1u8; 32])
                .err()
                .map(|e| e.status),
            Some(Status::UnlockFailed)
        );
        assert_eq!(
            Session::open_from_bytes(b"not a vault", &layout, &f.root)
                .err()
                .map(|e| e.status),
            Some(Status::VaultFormat)
        );
        Ok(())
    }

    #[test]
    fn a_missing_vault_is_named() {
        let failure = Session::open(
            Path::new("/nonexistent-rightkit-test/vault.rkpv"),
            &synthetic(),
            &[0u8; 32],
        )
        .err();
        assert_eq!(failure.map(|f| f.code), Some("no_vault"));
    }

    #[test]
    fn identities_name_logins_and_passkeys_and_hold_no_secret() -> TestResult {
        let f = fixture()?;
        let json = open(&f)?.identities_json()?;
        let text = String::from_utf8(json.clone())?;
        assert!(!text.contains(password().as_str()));
        let value: Value = serde_json::from_slice(&json)?;
        assert_eq!(at(&value, "/passwords").as_array().map(Vec::len), Some(1));
        assert_eq!(*at(&value, "/passwords/0/origins/0"), "https://example.com");
        assert_eq!(at(&value, "/passkeys").as_array().map(Vec::len), Some(2));
        let fillable: Vec<bool> = at(&value, "/passkeys")
            .as_array()
            .map(|list| list.iter().map(|p| *at(p, "/fillable") == true).collect())
            .unwrap_or_default();
        assert_eq!(fillable.iter().filter(|b| **b).count(), 1);
        Ok(())
    }

    #[test]
    fn a_password_is_released_only_to_the_exact_origin_and_user() -> TestResult {
        let f = fixture()?;
        let session = open(&f)?;
        let filled = session.password_fill_json(
            &f.login_id,
            "https://example.com/login",
            Some("alice@example.com"),
        )?;
        let value: Value = serde_json::from_slice(&filled)?;
        assert_eq!(*at(&value, "/password"), password());
        for url in [
            "https://evil.example.com",
            "https://example.com.evil.net",
            "https://example.com:8443",
            "http://example.com",
            "example.com",
            "https://user@example.com",
        ] {
            assert_eq!(
                session
                    .password_fill_json(&f.login_id, url, None)
                    .err()
                    .map(|e| e.status),
                Some(Status::OriginMismatch),
                "{url}"
            );
        }
        assert_eq!(
            session
                .password_fill_json(
                    &f.login_id,
                    "https://example.com",
                    Some("mallory@example.com")
                )
                .err()
                .map(|e| e.status),
            Some(Status::UserMismatch)
        );
        assert_eq!(
            session
                .password_fill_json("item_missing", "https://example.com", None)
                .err()
                .map(|e| e.status),
            Some(Status::NoRecord)
        );
        Ok(())
    }

    #[test]
    fn a_passkey_item_is_not_a_password_record() -> TestResult {
        let f = fixture()?;
        let session = open(&f)?;
        let listing: Value = serde_json::from_slice(&session.identities_json()?)?;
        let passkey_record = at(&listing, "/passkeys/0/record_id")
            .as_str()
            .ok_or("no id")?
            .to_string();
        assert_eq!(
            session
                .password_fill_json(&passkey_record, "https://example.com", None)
                .err()
                .map(|e| e.status),
            Some(Status::NoRecord)
        );
        Ok(())
    }

    #[test]
    fn a_synced_passkey_signs_with_user_verification_and_a_zero_counter() -> TestResult {
        let f = fixture()?;
        let json =
            open(&f)?.passkey_assert_json("example.com", &[7u8; 32], &f.synced_credential, true)?;
        let value: Value = serde_json::from_slice(&json)?;
        let data = Base64UrlUnpadded::decode_vec(
            at(&value, "/authenticator_data")
                .as_str()
                .ok_or("no data")?,
        )?;
        // UP | UV | BE, no BS, no AT; the counter bytes are zero.
        assert_eq!(data.get(32), Some(&0x0D));
        assert_eq!(data.get(33..37), Some(&[0u8; 4][..]));
        let signature = Base64UrlUnpadded::decode_vec(
            at(&value, "/signature").as_str().ok_or("no signature")?,
        )?;
        assert_eq!(signature.first(), Some(&0x30));
        assert_eq!(
            Base64UrlUnpadded::decode_vec(at(&value, "/user_handle").as_str().ok_or("no handle")?)?,
            vec![9u8; 16]
        );
        Ok(())
    }

    #[test]
    fn nothing_is_signed_without_verification_or_for_the_wrong_relying_party() -> TestResult {
        let f = fixture()?;
        let session = open(&f)?;
        assert_eq!(
            session
                .passkey_assert_json("example.com", &[7u8; 32], &f.synced_credential, false)
                .err()
                .map(|e| e.status),
            Some(Status::NotVerified)
        );
        // The credential belongs to example.com; another relying party is refused by the core.
        assert_eq!(
            session
                .passkey_assert_json("other.example.net", &[7u8; 32], &f.synced_credential, true)
                .err()
                .map(|e| e.status),
            Some(Status::NoCredential)
        );
        for bad in [
            "example.com/@evil.com",
            "",
            "user@example.com",
            "example.com:443",
            "com",
        ] {
            assert!(
                session
                    .passkey_assert_json(bad, &[7u8; 32], &f.synced_credential, true)
                    .is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            session
                .passkey_assert_json("example.com", &[7u8; 31], &f.synced_credential, true)
                .err()
                .map(|e| e.status),
            Some(Status::InvalidArgument)
        );
        assert_eq!(
            session
                .passkey_assert_json("example.com", &[7u8; 32], &[1u8; 32], true)
                .err()
                .map(|e| e.status),
            Some(Status::NoCredential)
        );
        Ok(())
    }

    #[test]
    fn a_device_bound_passkey_is_refused_because_its_counter_cannot_be_stored() -> TestResult {
        let f = fixture()?;
        assert_eq!(
            open(&f)?
                .passkey_assert_json("bound.example.org", &[7u8; 32], &f.bound_credential, true)
                .err()
                .map(|e| e.status),
            Some(Status::CounterNotPersistable)
        );
        Ok(())
    }

    /// The fixture's vault file written under a fresh folder of the OS temp directory, for the claim tests. Synthetic.
    fn written_vault(
        f: &Fixture,
        name: &str,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "rightkit-vault-session-{}-{nanos}-{name}",
            std::process::id()
        ));
        let path = synthetic().vault_path(&dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &f.bytes)?;
        Ok(path)
    }

    #[test]
    fn a_second_open_on_the_same_thread_is_locked_and_another_thread_waits_for_the_release(
    ) -> TestResult {
        let f = fixture()?;
        let path = written_vault(&f, "claim")?;
        let layout = synthetic();
        let first = Session::open(&path, &layout, &f.root)?;
        // This thread already holds the claim: waiting would wait for itself, so the answer is at once.
        assert_eq!(
            Session::open(&path, &layout, &f.root).err().map(|e| e.code),
            Some("locked")
        );
        // Another thread gives up when the claim is not released in time.
        let refused = std::thread::spawn(|| {
            claim_process(Duration::from_millis(20))
                .err()
                .map(|e| e.code)
        });
        assert_eq!(refused.join().ok().flatten(), Some("locked"));
        // Another thread waits for the release and then opens; it is not refused.
        let waiting = {
            let path = path.clone();
            let root = f.root.to_vec();
            std::thread::spawn(move || Session::open(&path, &synthetic(), &root).is_ok())
        };
        drop(first);
        assert!(waiting.join().unwrap_or(false));
        Ok(())
    }
}
