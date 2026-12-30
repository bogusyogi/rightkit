//! Passkeys for the app's passkey provider (the program the OS calls), over `rightkit-passkeys`.
//!
//! The provider holds no key and no credential: it sends what the OS asked for and the proof it gathered, and gets
//! authenticator data and a signature. The methods are on a service of their own ([`SiblingService`]) and on no list of the
//! window, the command line or an agent.
//!
//! ```text
//! vault.passkey.status  {}                                      -> {unlocked}
//! vault.passkey.unlock  {}                                      -> {unlocked}   the OS verifies the person
//! vault.passkey.all     {limit?}                                -> {passkeys: [{rp_id, credential_id, user_handle, user_name, user_display_name}]}
//! vault.passkey.list    {rp_id, allow?, limit?}                 -> {candidates: [{credential_id, user_name, user_display_name}]}
//! vault.passkey.create  {rp_id, client_data_hash, user: {id, name?, display_name?}, algorithms, exclude?, user_proof}
//!                                                               -> {credential_id, authenticator_data}
//! vault.passkey.get     {rp_id, client_data_hash, credential_id, allow?, user_proof}
//!                                                               -> {credential_id, authenticator_data, signature, user_handle}
//! ```
//!
//! * Bytes are base64url without padding. `user_proof` must be `verification`: the provider says the OS verified the person
//!   for this operation, and the user flags are set from that alone.
//! * A creation is stored before its authenticator data is returned, so no site is given a credential the vault lacks.
//! * A passkey is an item of kind `passkey` outside the agent collection: `rp_id` and `credential_id` as fields, and the
//!   record of `rightkit_passkeys::PasskeyCredential` as the secret `passkey_record`. A record this version cannot read is
//!   skipped, not guessed at.
//! * The relying party is checked as a host name (no address, no single label, no public suffix). That the calling site or
//!   app may use it is the OS's check: the request carries no origin.
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_daemon::{Service, Suite};
use rightkit_passkeys as pk;
use rightkit_password_vault::engine::{
    CommandSet, JobError, JobResult, Sink, VaultAccess, VaultHandle, AGENT_COLLECTION,
};
use rightkit_password_vault::{ItemDraft, ItemKind, ItemSummary, SecretString, Vault};
use serde_json::{json, Value};

use crate::{
    invalid, locked, now_secs, refuse, text, vault_error, Changed, SiblingService, Slot,
    WindowModule,
};

pub const STATUS: &str = "vault.passkey.status";
pub const LIST: &str = "vault.passkey.list";
pub const CREATE: &str = "vault.passkey.create";
pub const GET: &str = "vault.passkey.get";
/// Unlocks with the device's own check, Windows Hello or Touch ID, asked by the engine.
pub const UNLOCK: &str = "vault.passkey.unlock";
/// Every passkey's names, for the OS's own list of what can sign in.
pub const ALL: &str = "vault.passkey.all";
pub const METHODS: &[&str] = &[STATUS, LIST, CREATE, GET, UNLOCK, ALL];
/// Most passkeys one `all` answers with.
const MAX_ALL: usize = 5000;

/// The secret field that holds the credential record.
const RECORD_FIELD: &str = rightkit_password_vault::engine::PASSKEY_RECORD_FIELD;
const FIELD_RP_ID: &str = rightkit_password_vault::names::PASSKEY_RP_ID_FIELD;
const FIELD_CREDENTIAL_ID: &str = rightkit_password_vault::names::PASSKEY_CREDENTIAL_ID_FIELD;
/// The proof the provider sends when Windows verified the person.
const PROOF_VERIFICATION: &str = "verification";
/// Most candidates one `list` answers with.
const MAX_LIST: usize = 256;
/// Longest relying-party ID: a DNS name.
const MAX_RP_ID: usize = 253;

/// The passkey service's state.
pub struct PasskeyHost {
    vault: Slot,
    changed: Changed,
    window: OnceLock<Arc<dyn CommandSet>>,
    backed_up: OnceLock<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl PasskeyHost {
    /// `changed` is called after a passkey was stored.
    pub fn new(changed: Changed) -> Arc<PasskeyHost> {
        Arc::new(PasskeyHost {
            vault: Slot::default(),
            changed,
            window: OnceLock::new(),
            backed_up: OnceLock::new(),
        })
    }

    /// Gives [`UNLOCK`] the window's commands, which hold the device unlock. Without them it is refused.
    pub fn serve_unlock(&self, window: Arc<dyn CommandSet>) {
        // Set once, when the engine is put together.
        self.window.get_or_init(|| window);
    }

    /// Reports whether the vault is currently synced/backed up, so new passkeys set the WebAuthn BS flag accurately.
    pub fn serve_backup_state(&self, is_backed_up: Arc<dyn Fn() -> bool + Send + Sync>) {
        self.backed_up.get_or_init(|| is_backed_up);
    }

    fn is_backed_up(&self) -> bool {
        self.backed_up.get().is_some_and(|check| check())
    }

    fn unlock(&self) -> JobResult<Value> {
        let window = self
            .window
            .get()
            .ok_or_else(|| refuse("unknown_method", "this app unlocks in its window only"))?;
        let sink: Sink = Arc::new(|_| {});
        // No lock is held here: the OS is asking the person.
        window.call("vault.unlock_device", &json!({}), false, &sink)?;
        Ok(json!({ "unlocked": true }))
    }

    /// Serves [`METHODS`] to the app's own passkey provider. Shut the service down when the engine ends.
    pub fn start(self: &Arc<Self>, suite: &Suite, who: &SiblingService) -> Result<Service, String> {
        let host = Arc::clone(self);
        let dispatch = Arc::new(move |method: &str, params: &Value| host.dispatch(method, params));
        who.start(suite, "passkey", METHODS, dispatch)
    }

    fn dispatch(&self, method: &str, params: &Value) -> JobResult<Value> {
        if method == UNLOCK {
            return self.unlock();
        }
        let handle = self.vault.get()?;
        let access: VaultAccess<'_> = handle.access();
        if method == STATUS {
            // A vault that does not exist yet, or cannot be opened, is a vault that is not unlocked.
            let unlocked = access
                .with(|vault| Ok(vault.is_unlocked()))
                .unwrap_or(false);
            return Ok(json!({ "unlocked": unlocked }));
        }
        let now = now_secs();
        let backed_up = self.is_backed_up();
        let answer = access.with(|vault| match method {
            LIST => list(vault, params),
            ALL => all(vault, params),
            CREATE => create(vault, params, now, backed_up),
            GET => get(vault, params, now, backed_up),
            _ => Err(refuse("unknown_method", "unknown method")),
        })?;
        if method == CREATE
            || (method == GET
                && answer
                    .pointer("/client_extension_results/largeBlob/written")
                    .and_then(Value::as_bool)
                    == Some(true))
        {
            (self.changed)();
        }
        Ok(answer)
    }
}

/// Only the vault is taken from the window's command set: the provider's methods are on a service of their own.
impl WindowModule for PasskeyHost {
    fn methods(&self) -> &'static [&'static str] {
        &[]
    }

    fn call(&self, _method: &str, _params: &Value) -> JobResult<Value> {
        Err(refuse("unknown_method", "unknown method"))
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }
}

/// A passkey core error as a job error: its stable name only, never a value.
fn passkey_error(e: pk::PasskeyError) -> JobError {
    let code = match e {
        pk::PasskeyError::CredentialExcluded => "credential_excluded",
        pk::PasskeyError::NoCredential => "no_credential",
        pk::PasskeyError::UnsupportedAlgorithm => "unsupported_algorithm",
        pk::PasskeyError::Origin(_)
        | pk::PasskeyError::AppNotBound
        | pk::PasskeyError::RpIdRequired
        | pk::PasskeyError::UserPresenceRequired
        | pk::PasskeyError::UserVerificationRequired => "denied",
        pk::PasskeyError::InvalidUserHandle
        | pk::PasskeyError::InvalidChallenge
        | pk::PasskeyError::ClientDataUnavailable
        | pk::PasskeyError::InvalidRecord(_)
        | pk::PasskeyError::UnsupportedVersion(_) => "invalid",
        _ => "internal",
    };
    refuse(code, e.as_str())
}

fn unb64(text: &str, name: &str) -> JobResult<Vec<u8>> {
    Base64UrlUnpadded::decode_vec(text)
        .map_err(|_| invalid(format!("`{name}` is not base64url without padding")))
}

fn bytes(params: &Value, name: &str) -> JobResult<Vec<u8>> {
    unb64(text(params, name)?, name)
}

fn hash32(params: &Value, name: &str) -> JobResult<[u8; 32]> {
    <[u8; 32]>::try_from(bytes(params, name)?.as_slice())
        .map_err(|_| invalid(format!("`{name}` must be 32 bytes")))
}

/// A list of base64url values. Absent or null is the empty list.
fn byte_list(params: &Value, name: &str) -> JobResult<Vec<Vec<u8>>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            if items.len() > MAX_LIST {
                return Err(invalid(format!("`{name}` is too long")));
            }
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .ok_or_else(|| invalid(format!("`{name}` must hold text")))
                        .and_then(|t| unb64(t, name))
                })
                .collect()
        }
        Some(_) => Err(invalid(format!("`{name}` must be a list"))),
    }
}

/// The relying-party ID as plain ASCII host characters. Anything else is refused here, before it can be put into the
/// origin the core validates (an RP ID with a path or user-info in it must never change which host is judged).
fn rp_id(params: &Value) -> JobResult<&str> {
    let rp = text(params, "rp_id")?;
    let plain = !rp.is_empty()
        && rp.len() <= MAX_RP_ID
        && rp
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if plain {
        Ok(rp)
    } else {
        Err(invalid("`rp_id` is not a plain ASCII host name"))
    }
}

/// A create or a get needs the provider's word that Windows verified the person. Nothing else is accepted.
fn require_verification(params: &Value) -> JobResult<()> {
    if text(params, "user_proof")? == PROOF_VERIFICATION {
        Ok(())
    } else {
        Err(refuse(
            "denied",
            "a passkey operation needs user verification",
        ))
    }
}

/// The public suffix list `rightkit-passkeys` asks its host for: the compiled-in list of the `psl` crate (ICANN and
/// private sections). The core's rule is "when unsure, say yes": a name the list cannot place, or that is itself the
/// suffix, is a public suffix, so the relying party is refused rather than trusted.
struct Suffixes;

impl pk::PublicSuffixList for Suffixes {
    fn is_public_suffix(&self, domain: &str) -> bool {
        psl::suffix_str(domain).is_none_or(|suffix| suffix == domain)
    }
}

/// The caller as the core sees it. The Windows request carries no origin: the OS has matched the calling site or app to
/// the RP ID. So the caller is a web caller at `https://<rp_id>`, which makes the core validate the RP ID as a host
/// (syntax, no IP address, no single label, no public suffix) and nothing more. The client data hash is the OS's.
fn context<'a>(
    rp_id: &str,
    client_data_hash: [u8; 32],
    proof: pk::UserProof,
) -> pk::ClientContext<'a> {
    pk::ClientContext {
        caller: pk::Caller::Web {
            origin: format!("https://{rp_id}"),
        },
        psl: &Suffixes,
        policy: pk::MatchPolicy::default(),
        client_data: pk::ClientData::Hash(client_data_hash),
        user: proof,
        now_unix: now_secs(),
    }
}

struct Stored {
    item: ItemSummary,
    credential: pk::PasskeyCredential,
}

fn agent_collection(vault: &Vault) -> JobResult<Option<String>> {
    Ok(vault
        .collections()
        .map_err(vault_error)?
        .into_iter()
        .find(|c| c.name == AGENT_COLLECTION)
        .map(|c| c.id))
}

/// Every readable passkey of an unlocked vault, outside the reserved agent collection.
fn load(vault: &Vault) -> JobResult<Vec<Stored>> {
    if !vault.is_unlocked() {
        return Err(locked());
    }
    let hidden = agent_collection(vault)?;
    let mut out = Vec::new();
    for item in vault.list().map_err(vault_error)? {
        if item.kind != ItemKind::Passkey || hidden.as_deref() == Some(item.collection.as_str()) {
            continue;
        }
        let Ok(record) = vault.reveal(&item.id, RECORD_FIELD) else {
            continue;
        };
        let Ok(credential) = pk::PasskeyCredential::from_json_bytes(record.expose().as_bytes())
        else {
            continue;
        };
        out.push(Stored { item, credential });
    }
    Ok(out)
}

/// The record of `credential` as the secret field value.
fn record_secret(credential: &pk::PasskeyCredential) -> JobResult<SecretString> {
    let json = credential.to_json_bytes().map_err(passkey_error)?;
    let text = String::from_utf8(json.to_vec())
        .map_err(|_| refuse("internal", "the passkey record is not text"))?;
    Ok(SecretString::new(text))
}

/// The collection a new passkey goes into: the first one that is not the reserved agent collection.
fn target_collection(vault: &Vault) -> JobResult<String> {
    vault
        .collections()
        .map_err(vault_error)?
        .into_iter()
        .find(|c| c.name != AGENT_COLLECTION)
        .map(|c| c.id)
        .ok_or_else(|| {
            refuse(
                "no_collection",
                "the vault has no collection to keep a passkey in",
            )
        })
}

/// Writes a new passkey item. The credential exists for the relying party only after this returns.
fn store_new(vault: &mut Vault, credential: &pk::PasskeyCredential, now: u64) -> JobResult<()> {
    let collection = target_collection(vault)?;
    let user = if credential.user_name().is_empty() {
        credential.user_display_name()
    } else {
        credential.user_name()
    };
    let mut fields = BTreeMap::new();
    fields.insert(FIELD_RP_ID.to_string(), credential.rp_id().to_string());
    fields.insert(
        FIELD_CREDENTIAL_ID.to_string(),
        Base64UrlUnpadded::encode_string(credential.credential_id()),
    );
    let mut secrets = BTreeMap::new();
    secrets.insert(RECORD_FIELD.to_string(), record_secret(credential)?);
    vault
        .save(
            ItemDraft {
                id: None,
                collection,
                kind: ItemKind::Passkey,
                title: credential.rp_id().to_string(),
                username: Some(user.to_string()),
                origins: Vec::new(),
                fields,
                secrets,
                meta: None,
                keep_history: false,
            },
            now,
        )
        .map(|_| ())
        .map_err(vault_error)
}

/// Writes a new revision of an existing passkey item with its record replaced (a device-bound credential's signature
/// counter moved). Every other secret field of the item is read and written back: a field left out of a save is removed.
fn store_update(
    vault: &mut Vault,
    item: &ItemSummary,
    credential: &pk::PasskeyCredential,
    now: u64,
) -> JobResult<()> {
    let mut secrets = BTreeMap::new();
    for name in &item.secret_fields {
        if name != RECORD_FIELD {
            secrets.insert(
                name.clone(),
                vault.reveal(&item.id, name).map_err(vault_error)?,
            );
        }
    }
    secrets.insert(RECORD_FIELD.to_string(), record_secret(credential)?);
    vault
        .save(
            ItemDraft {
                id: Some(item.id.clone()),
                collection: item.collection.clone(),
                kind: item.kind,
                title: item.title.clone(),
                username: item.username.clone(),
                origins: item.origins.clone(),
                fields: item.fields.clone(),
                secrets,
                meta: None,
                keep_history: false,
            },
            now,
        )
        .map(|_| ())
        .map_err(vault_error)
}

/// `vault.passkey.list`: `{candidates: [{credential_id, user_name, user_display_name}]}`.
fn list(vault: &Vault, params: &Value) -> JobResult<Value> {
    let rp = rp_id(params)?;
    let allow = byte_list(params, "allow")?;
    let limit = match params.get("limit").and_then(Value::as_u64) {
        Some(n) => usize::try_from(n).unwrap_or(MAX_LIST).min(MAX_LIST),
        None => MAX_LIST,
    };
    let credentials: Vec<pk::PasskeyCredential> =
        load(vault)?.into_iter().map(|s| s.credential).collect();
    let options = pk::RequestOptions {
        rp_id: Some(rp.to_string()),
        allow_credentials: allow,
        user_verification: pk::UserVerification::Required,
        ..pk::RequestOptions::default()
    };
    // No hash is signed here, so a zero hash stands in; the core validates the caller and the RP ID and filters.
    let ctx = context(rp, [0u8; 32], pk::UserProof::None);
    let found = pk::candidates(&options, &ctx, &credentials).map_err(passkey_error)?;
    let candidates: Vec<Value> = found
        .into_iter()
        .take(limit)
        .map(|c| {
            json!({
                "credential_id": Base64UrlUnpadded::encode_string(c.credential_id()),
                "user_name": c.user_name(),
                "user_display_name": c.user_display_name(),
            })
        })
        .collect();
    Ok(json!({ "candidates": candidates }))
}

/// `vault.passkey.all`: names and ids only, never a key.
pub(crate) fn all(vault: &Vault, params: &Value) -> JobResult<Value> {
    let limit = match params.get("limit").and_then(Value::as_u64) {
        Some(n) => usize::try_from(n).unwrap_or(MAX_ALL).min(MAX_ALL),
        None => MAX_ALL,
    };
    let passkeys: Vec<Value> = load(vault)?
        .into_iter()
        .take(limit)
        .map(|stored| {
            let c = stored.credential;
            json!({
                "rp_id": c.rp_id(),
                "credential_id": Base64UrlUnpadded::encode_string(c.credential_id()),
                "user_handle": Base64UrlUnpadded::encode_string(c.user_handle()),
                "user_name": c.user_name(),
                "user_display_name": c.user_display_name(),
            })
        })
        .collect();
    Ok(json!({ "passkeys": passkeys }))
}

/// `vault.passkey.create`: `{credential_id, authenticator_data, client_extension_results}`, after the credential is stored.
fn create(vault: &mut Vault, params: &Value, now: u64, backed_up: bool) -> JobResult<Value> {
    require_verification(params)?;
    let rp = rp_id(params)?;
    let hash = hash32(params, "client_data_hash")?;
    let user = params
        .get("user")
        .filter(|u| u.is_object())
        .ok_or_else(|| invalid("missing `user`"))?;
    let user_handle = bytes(user, "id")?;
    let optional_text = |name: &str| {
        user.get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    // The list must hold at least one algorithm: the core reads an empty list as "the WebAuthn default", which includes
    // ES256, and a relying party that offered nothing usable must not be answered as if it had offered ES256.
    let algorithms = params
        .get("algorithms")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.len() <= MAX_LIST)
        .and_then(|list| list.iter().map(Value::as_i64).collect::<Option<Vec<i64>>>())
        .ok_or_else(|| invalid("`algorithms` must be a non-empty list of integers"))?;
    let exclude = byte_list(params, "exclude")?;
    let extensions =
        pk::CreationExtensions::from_json(params.get("extensions")).map_err(passkey_error)?;

    let existing: Vec<pk::PasskeyCredential> =
        load(vault)?.into_iter().map(|s| s.credential).collect();
    let options = pk::CreationOptions {
        rp_id: Some(rp.to_string()),
        user_handle,
        user_name: optional_text("name"),
        user_display_name: optional_text("display_name"),
        algorithms,
        exclude_credentials: exclude,
        user_verification: pk::UserVerification::Required,
        backup: pk::Backup::Synced { backed_up },
        extensions,
    };
    let ctx = context(rp, hash, pk::UserProof::Verification);
    let creation = pk::create(&options, &ctx, &existing).map_err(passkey_error)?;
    store_new(vault, &creation.credential, now)?;
    Ok(json!({
        "credential_id": Base64UrlUnpadded::encode_string(&creation.attestation.credential_id),
        "authenticator_data": Base64UrlUnpadded::encode_string(&creation.attestation.authenticator_data),
        "client_extension_results": creation.attestation.client_extension_results.to_json(),
    }))
}

/// `vault.passkey.get`: `{credential_id, authenticator_data, signature, user_handle, client_extension_results}`.
/// The core checks the caller, the RP ID against the credential's own and the allow list again, whatever the provider's chooser did.
fn get(vault: &mut Vault, params: &Value, now: u64, backed_up: bool) -> JobResult<Value> {
    require_verification(params)?;
    let rp = rp_id(params)?;
    let hash = hash32(params, "client_data_hash")?;
    let allow = byte_list(params, "allow")?;
    let chosen = bytes(params, "credential_id")?;
    let extensions =
        pk::RequestExtensions::from_json(params.get("extensions")).map_err(passkey_error)?;

    let mut stored = load(vault)?;
    let entry = stored
        .iter_mut()
        .find(|s| s.credential.credential_id() == chosen.as_slice())
        .ok_or_else(|| refuse("no_credential", "no_credential"))?;
    let counter_before = entry.credential.sign_count();
    let options = pk::RequestOptions {
        rp_id: Some(rp.to_string()),
        allow_credentials: allow,
        user_verification: pk::UserVerification::Required,
        extensions,
    };
    let ctx = context(rp, hash, pk::UserProof::Verification);
    // Computed per assertion: a flag change alone is not written, but goes with any write made below.
    entry.credential.refresh_backup_state(backed_up);
    let assertion = pk::get(&options, &ctx, &mut entry.credential).map_err(passkey_error)?;
    let large_blob_written = assertion
        .client_extension_results
        .large_blob
        .as_ref()
        .and_then(|b| b.written)
        == Some(true);
    // Persist when a device-bound counter moved or a largeBlob write updated the credential record.
    if entry.credential.sign_count() != counter_before || large_blob_written {
        store_update(vault, &entry.item, &entry.credential, now)?;
    }
    Ok(json!({
        "credential_id": Base64UrlUnpadded::encode_string(&assertion.credential_id),
        "authenticator_data": Base64UrlUnpadded::encode_string(&assertion.authenticator_data),
        "signature": Base64UrlUnpadded::encode_string(&assertion.signature),
        "user_handle": assertion
            .user_handle
            .as_deref()
            .map(Base64UrlUnpadded::encode_string),
        "client_extension_results": assertion.client_extension_results.to_json(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk::PublicSuffixList;

    #[test]
    fn the_passkey_endpoint_serves_its_six_methods_only() {
        assert_eq!(METHODS.len(), 6);
        assert!(METHODS
            .iter()
            .all(|method| method.starts_with("vault.passkey.")));
        assert!(METHODS.contains(&STATUS));
    }

    #[test]
    fn a_relying_party_with_a_path_or_user_info_is_refused_before_the_core_sees_it() {
        for bad in [
            "example.com/@evil.com",
            "evil.com#.example.com",
            "user@example.com",
            "example.com:443",
            "",
            "exa mple.com",
        ] {
            assert!(rp_id(&json!({ "rp_id": bad })).is_err(), "{bad}");
        }
        assert_eq!(
            rp_id(&json!({ "rp_id": "login.example.com" })).ok(),
            Some("login.example.com")
        );
    }

    #[test]
    fn only_verification_is_proof_enough_to_create_or_sign() {
        assert!(require_verification(&json!({ "user_proof": "verification" })).is_ok());
        for other in ["presence", "none", "", "Verification"] {
            assert!(require_verification(&json!({ "user_proof": other })).is_err());
        }
        assert!(require_verification(&json!({})).is_err());
    }

    #[test]
    fn lists_are_strict_base64url() {
        assert_eq!(
            byte_list(&json!({ "allow": ["AQID"] }), "allow").ok(),
            Some(vec![vec![1, 2, 3]])
        );
        assert!(byte_list(&json!({ "allow": ["AQID="] }), "allow").is_err());
        assert!(byte_list(&json!({ "allow": [1] }), "allow").is_err());
        assert_eq!(byte_list(&json!({}), "allow").ok(), Some(Vec::new()));
    }

    #[test]
    fn core_errors_become_the_codes_the_provider_reads() {
        assert_eq!(
            passkey_error(pk::PasskeyError::CredentialExcluded).code,
            "credential_excluded"
        );
        assert_eq!(
            passkey_error(pk::PasskeyError::NoCredential).code,
            "no_credential"
        );
        assert_eq!(
            passkey_error(pk::PasskeyError::UserVerificationRequired).code,
            "denied"
        );
        assert_eq!(passkey_error(pk::PasskeyError::AppNotBound).code, "denied");
    }

    #[test]
    fn the_suffix_list_refuses_suffixes_and_admits_registrable_names() {
        assert!(Suffixes.is_public_suffix("com"));
        assert!(Suffixes.is_public_suffix("co.uk"));
        assert!(!Suffixes.is_public_suffix("example.com"));
        assert!(!Suffixes.is_public_suffix("example.co.uk"));
    }

    #[test]
    fn all_lists_every_passkey_without_its_key_and_unlock_needs_the_window() {
        use rightkit_password_vault::KdfParams;

        let dir = std::env::temp_dir().join(format!("rk-passkeys-all-{}", std::process::id()));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let Ok(mut vault) = Vault::create(
            &dir.join("vault"),
            "made-up test passphrase 41",
            "Personal",
            KdfParams::minimum(),
        ) else {
            unreachable!("a made-up vault is created")
        };
        let made = create(
            &mut vault,
            &json!({ "rp_id": "example.com", "user_proof": "verification",
                "client_data_hash": Base64UrlUnpadded::encode_string(&[7u8; 32]),
                "user": { "id": "AQID", "name": "u@example.com", "display_name": "U" },
                "algorithms": [-7],
                "extensions": { "credProps": true, "prf": {}, "largeBlob": { "support": "required" } } }),
            1,
            false,
        );
        assert!(made.is_ok(), "{:?}", made.err().map(|e| e.message));
        let made_val = made.unwrap_or_default();
        // A4: unsynced vault sets BE=1 (0x08) and BS=0 (0x10 == 0).
        let auth_data = made_val["authenticator_data"]
            .as_str()
            .and_then(|s| Base64UrlUnpadded::decode_vec(s).ok())
            .unwrap_or_default();
        assert_eq!(auth_data.get(32).copied().map(|f| f & 0x18), Some(0x08));
        // A8: creation extension results are forwarded.
        assert_eq!(
            made_val["client_extension_results"],
            json!({ "credProps": { "rk": true }, "prf": { "enabled": true }, "largeBlob": { "supported": true } })
        );
        let cred_id = made_val["credential_id"].as_str().unwrap_or_default();
        let written = get(
            &mut vault,
            &json!({
                "rp_id": "example.com",
                "user_proof": "verification",
                "client_data_hash": Base64UrlUnpadded::encode_string(&[8u8; 32]),
                "credential_id": cred_id,
                "extensions": { "largeBlob": { "write": "bWFkZS11cA" } },
            }),
            2,
            false,
        )
        .unwrap_or_default();
        assert_eq!(
            written["client_extension_results"],
            json!({ "largeBlob": { "written": true } })
        );
        let read_back = get(
            &mut vault,
            &json!({
                "rp_id": "example.com",
                "user_proof": "verification",
                "client_data_hash": Base64UrlUnpadded::encode_string(&[9u8; 32]),
                "credential_id": cred_id,
                "extensions": { "prf": { "eval": { "first": "c2FsdA" } }, "largeBlob": { "read": true } },
            }),
            3,
            false,
        )
        .unwrap_or_default();
        assert_eq!(
            read_back.pointer("/client_extension_results/largeBlob/blob"),
            Some(&json!("bWFkZS11cA"))
        );
        assert_eq!(
            read_back
                .pointer("/client_extension_results/prf/results/first")
                .and_then(Value::as_str)
                .map(str::len),
            Some(43)
        );
        // A4: synced vault sets BE=1 and BS=1 (0x18).
        let synced = create(
            &mut vault,
            &json!({ "rp_id": "synced.example", "user_proof": "verification",
                "client_data_hash": Base64UrlUnpadded::encode_string(&[6u8; 32]),
                "user": { "id": "BAUG", "name": "s@example.com", "display_name": "S" },
                "algorithms": [-7] }),
            4,
            true,
        )
        .unwrap_or_default();
        let synced_auth = synced["authenticator_data"]
            .as_str()
            .and_then(|s| Base64UrlUnpadded::decode_vec(s).ok())
            .unwrap_or_default();
        assert_eq!(synced_auth.get(32).copied().map(|f| f & 0x18), Some(0x18));
        let listed = all(&vault, &json!({})).unwrap_or_default();
        assert_eq!(listed["passkeys"][0]["rp_id"], "example.com");
        assert_eq!(listed["passkeys"][0]["user_name"], "u@example.com");
        assert_eq!(listed["passkeys"][0]["user_handle"], "AQID");
        assert_eq!(listed["passkeys"][0].as_object().map(|o| o.len()), Some(5));

        let host = PasskeyHost::new(Arc::new(|| {}));
        assert_eq!(
            host.dispatch(UNLOCK, &json!({}))
                .err()
                .map(|e| e.code.to_string()),
            Some("unknown_method".to_string())
        );
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
    }

    #[test]
    fn an_assertion_reports_the_current_backup_state_and_never_lowers_it() {
        use rightkit_password_vault::KdfParams;

        let dir = std::env::temp_dir().join(format!("rk-passkeys-bs-{}", std::process::id()));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let Ok(mut vault) = Vault::create(
            &dir.join("vault"),
            "made-up test passphrase 41",
            "Personal",
            KdfParams::minimum(),
        ) else {
            unreachable!("a made-up vault is created")
        };
        // The BE (0x08) and BS (0x10) bits of an answer.
        let backup_bits = |answer: &Value| {
            answer["authenticator_data"]
                .as_str()
                .and_then(|s| Base64UrlUnpadded::decode_vec(s).ok())
                .and_then(|data| data.get(32).map(|flags| flags & 0x18))
        };
        let hash = Base64UrlUnpadded::encode_string(&[5u8; 32]);
        let ask = |vault: &mut Vault, id: &str, backed_up: bool| {
            get(
                vault,
                &json!({ "rp_id": "example.com", "user_proof": "verification",
                    "client_data_hash": hash, "credential_id": id }),
                2,
                backed_up,
            )
            .unwrap_or_default()
        };
        let register = |vault: &mut Vault, user: &str, backed_up: bool| {
            create(
                vault,
                &json!({ "rp_id": "example.com", "user_proof": "verification",
                    "client_data_hash": hash, "user": { "id": user, "name": "u@example.com" }, "algorithms": [-7] }),
                1,
                backed_up,
            )
            .unwrap_or_default()
        };

        let made = register(&mut vault, "AQID", false);
        assert_eq!(backup_bits(&made), Some(0x08));
        let id = made["credential_id"].as_str().unwrap_or_default();
        assert_eq!(backup_bits(&ask(&mut vault, id, false)), Some(0x08));
        assert_eq!(backup_bits(&ask(&mut vault, id, true)), Some(0x18));

        let made = register(&mut vault, "BAUG", true);
        let id = made["credential_id"].as_str().unwrap_or_default();
        assert_eq!(backup_bits(&ask(&mut vault, id, false)), Some(0x18));

        let options = pk::CreationOptions {
            rp_id: Some("example.com".to_string()),
            user_handle: vec![7, 8, 9],
            user_name: "u@example.com".to_string(),
            user_display_name: String::new(),
            algorithms: Vec::new(),
            exclude_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            backup: pk::Backup::DeviceBound,
            extensions: pk::CreationExtensions::default(),
        };
        let ctx = context("example.com", [0u8; 32], pk::UserProof::Verification);
        let Ok(bound) = pk::create(&options, &ctx, &[]) else {
            unreachable!("a device-bound credential is created")
        };
        assert!(store_new(&mut vault, &bound.credential, 1).is_ok());
        let id = Base64UrlUnpadded::encode_string(bound.credential.credential_id());
        assert_eq!(backup_bits(&ask(&mut vault, &id, true)), Some(0));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
    }
}
