//! The operations a platform provider calls, as plain functions over plain arguments. Each takes the vault file's path (the
//! host builds it with [`Layout::vault_path`]) and returns a `serde_json::Value`, or JSON text through [`envelope`]. Nothing
//! here panics. Nothing carries a key or a request value in an error.
//!
//! Order of every passkey operation, and why:
//!
//! 1. Validate the layout, parse the request and the caller facts (bounded, strict).
//! 2. Establish the caller (`caller::establish`) and let the passkey core validate it (origin, relying party, public
//!    suffix, app binding) **before the vault file is opened**. A caller that fails never makes the file be read.
//! 3. For a creation or an assertion, require `user_verified`: the host passes it only after its own user verification
//!    succeeded, which is also what released the root key. Anything else is refused before the file is opened.
//! 4. Open the vault with the root key, do the work, store what changed **before** the response is returned (a relying
//!    party is never given a credential the vault does not hold, and a device-bound counter is saved before a signature is
//!    released). The open takes this process's claim on the vault. A claim held by another thread (an open handle of the AutoFill
//!    C ABI, a write in progress) is waited for; a claim held by this thread answers `locked`, because waiting would wait for
//!    itself.
//!
//! [`enrol`] returns bytes: the Account Root Key, once, in a buffer that zeroes itself. The host seals it under a platform
//! key and zeroes its own copy. Nothing is written by it. [`generate`], [`reveal_login`] and [`card_fill`] return a secret
//! as JSON bytes in a buffer that zeroes itself; [`envelope_secret`] wraps one for a host.

use std::path::Path;

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_passkeys as pk;
use rightkit_password_vault::{
    Error as VaultError, ItemPatch, PasswordOptions, SecretString, Vault,
};
use serde::Serialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::assetlinks;
use crate::caller::{self, CallerFacts, Stage};
use crate::error::Failure;
use crate::filelock;
use crate::layout::Layout;
use crate::logins::{self, Target};
use crate::reply::secret_json;
use crate::session::{read_selected_password, Session};
use crate::store;
use crate::webauthn::{self, Purpose};

/// A generated password's reply body: `{password}`.
#[derive(Serialize)]
struct GeneratedReply<'a> {
    password: &'a str,
}

/// A login's reply body: `{username, password}`.
#[derive(Serialize)]
struct LoginReply<'a> {
    username: &'a str,
    password: &'a str,
}

/// Longest password an enrolment accepts.
const MAX_PASSWORD: usize = 4096;
/// Longest generator options text.
const MAX_OPTIONS: usize = 4096;
/// Longest set of characters a generator option names.
const MAX_CHARACTERS: usize = 256;

/// Wraps a result as the JSON text a host reads: `{"ok":true, ...}` or `{"ok":false,"error":<code>,"detail":<fixed text>}`.
pub fn envelope(result: Result<Value, Failure>) -> String {
    let value = match result {
        Ok(Value::Object(mut map)) => {
            map.insert("ok".to_string(), Value::Bool(true));
            Value::Object(map)
        }
        Ok(other) => json!({ "ok": true, "value": other }),
        Err(failure) => failure_value(failure),
    };
    value.to_string()
}

pub fn failure_value(failure: Failure) -> Value {
    json!({ "ok": false, "error": failure.code, "detail": failure.detail })
}

/// The reply a host reads for an operation whose body holds a secret: the body with `"ok":true` first, or the refusal. The
/// body is an object this module wrote (it always has at least one member). The reply is written into a buffer of its exact
/// length that zeroes itself; the body zeroes itself when it is dropped.
pub fn envelope_secret(result: Result<Zeroizing<Vec<u8>>, Failure>) -> Zeroizing<Vec<u8>> {
    const OK_HEAD: &[u8] = b"{\"ok\":true,";
    let body = match result {
        Ok(body) => body,
        Err(failure) => return failure_text(failure),
    };
    let Some(rest) = body.as_slice().strip_prefix(b"{") else {
        return failure_text(Failure::internal("reply body"));
    };
    let mut out = Zeroizing::new(Vec::with_capacity(OK_HEAD.len() + rest.len()));
    out.extend_from_slice(OK_HEAD);
    out.extend_from_slice(rest);
    out
}

/// A refusal as the secret envelope's bytes. The fallback is a fixed text, so a failure to write the refusal still answers.
fn failure_text(failure: Failure) -> Zeroizing<Vec<u8>> {
    secret_json(&failure_value(failure))
        .unwrap_or_else(|_| Zeroizing::new(b"{\"ok\":false,\"error\":\"internal\"}".to_vec()))
}

fn require_verified(user_verified: bool) -> Result<(), Failure> {
    if user_verified {
        Ok(())
    } else {
        Err(Failure::new(
            "verification_required",
            "a passkey operation needs user verification",
        ))
    }
}

fn response_text(value: &Value) -> Result<Value, Failure> {
    let text = serde_json::to_string(value).map_err(|_| Failure::internal("response json"))?;
    Ok(json!({ "response_json": text }))
}

/// Enrols a device: opens the existing vault file at `vault_path`, unlocks it with the master password, and
/// returns the Account Root Key once, as 32 bytes in a buffer that zeroes itself when it is dropped.
///
/// The caller must seal these bytes under its own platform key and then zero its own copy (a Java `byte[]`, a Swift `Data`
/// or a C buffer): this crate keeps no copy. Nothing is written and no process lock is taken, because the file is not
/// changed. A wrong password and an altered file both answer `unlock_failed`.
pub fn enrol(vault_path: &Path, password: &str) -> Result<Zeroizing<Vec<u8>>, Failure> {
    if password.is_empty() || password.len() > MAX_PASSWORD {
        return Err(Failure::malformed("enrolment fields"));
    }
    let mut vault = Vault::open(vault_path)?;
    vault.unlock(password)?;
    let root = vault.export_root_key()?;
    Ok(Zeroizing::new(root.expose().to_vec()))
}

/// A generated password: `{password}`, as JSON bytes in a buffer that zeroes itself. The options are a JSON object whose
/// every member is optional: `length` (8 to 128, default 20), `lower`, `upper`, `digits`, `symbols`, `avoid_ambiguous`
/// (booleans), `exclude` and `allowed_symbols` (text, `allowed_symbols` may be `null`), and `min_lower`, `min_upper`,
/// `min_digits`, `min_symbols` (small counts). A member this version does not know is refused. The host must not log it.
pub fn generate(options_json: &str) -> Result<Zeroizing<Vec<u8>>, Failure> {
    if options_json.len() > MAX_OPTIONS {
        return Err(Failure::malformed("generator options"));
    }
    let value: Value =
        serde_json::from_str(options_json).map_err(|_| Failure::malformed("generator options"))?;
    let members = value
        .as_object()
        .ok_or(Failure::malformed("generator options"))?;
    let mut options = PasswordOptions::default();
    let mut rules: Option<String> = None;
    for (name, member) in members {
        match name.as_str() {
            "length" => options.length = option_count(member)?,
            "lower" => options.lower = option_flag(member)?,
            "upper" => options.upper = option_flag(member)?,
            "digits" => options.digits = option_flag(member)?,
            "symbols" => options.symbols = option_flag(member)?,
            "avoid_ambiguous" => options.avoid_ambiguous = option_flag(member)?,
            "exclude" => options.exclude = option_text(member, MAX_CHARACTERS)?,
            "allowed_symbols" => {
                options.allowed_symbols = match member {
                    Value::Null => None,
                    other => Some(option_text(other, MAX_CHARACTERS)?),
                }
            }
            "min_lower" => options.min_lower = option_small(member)?,
            "min_upper" => options.min_upper = option_small(member)?,
            "min_digits" => options.min_digits = option_small(member)?,
            "min_symbols" => options.min_symbols = option_small(member)?,
            "rules" => {
                rules = match member {
                    Value::Null => None,
                    other => Some(option_text(other, 1024)?),
                }
            }
            _ => return Err(Failure::malformed("generator option")),
        }
    }
    if let Some(rules) = rules {
        options = rightkit_password_vault::options_for_rules(&rules, options)?;
    }
    let password = rightkit_password_vault::generate_password(options)?;
    secret_json(&GeneratedReply {
        password: password.expose(),
    })
}

fn option_flag(value: &Value) -> Result<bool, Failure> {
    value
        .as_bool()
        .ok_or(Failure::malformed("generator option"))
}

fn option_count(value: &Value) -> Result<usize, Failure> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(Failure::malformed("generator option"))
}

fn option_small(value: &Value) -> Result<u8, Failure> {
    value
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .ok_or(Failure::malformed("generator option"))
}

fn option_text(value: &Value, max: usize) -> Result<String, Failure> {
    match value.as_str() {
        Some(text) if text.len() <= max => Ok(text.to_string()),
        _ => Err(Failure::malformed("generator option")),
    }
}

/// The relying party a request names, for the host to fetch its Digital Asset Links file from. Pure.
/// `{rp_id}`; `rp_id` is `null` when the request names none (a web caller's default, refused for an app later).
pub fn relying_party(purpose_code: i32, request_json: &str) -> Result<Value, Failure> {
    let purpose = Purpose::from_code(purpose_code).ok_or(Failure::malformed("purpose"))?;
    let rp_id = match purpose {
        Purpose::Get => webauthn::parse_get(request_json)?.rp_id,
        Purpose::Create => webauthn::parse_create(request_json)?.rp_id,
    };
    Ok(json!({ "rp_id": rp_id }))
}

/// Does the relying party's assetlinks text bind this package and certificate. Pure. `{bound, reason}`.
pub fn decide_app_binding(
    assetlinks_json: &str,
    package: &str,
    cert_sha256_hex: &str,
) -> Result<Value, Failure> {
    let listed = assetlinks::bound_apps(assetlinks_json)?;
    Ok(match assetlinks::observed_app(package, cert_sha256_hex) {
        Err(reason) => json!({ "bound": false, "reason": reason.as_str() }),
        Ok(app) if assetlinks::is_listed(&listed, &app) => {
            json!({ "bound": true, "reason": "match" })
        }
        Ok(_) => json!({ "bound": false, "reason": "no_match" }),
    })
}

/// The logins that may be offered to the target: `{logins: [{id, title, username}]}`. No secret.
pub fn list_logins(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let scope = logins::scope(&target)?;
    let session = Session::open(vault_path, layout, root_key)?;
    let found: Vec<Value> = store::visible_items(&session.vault)?
        .iter()
        .filter(|item| logins::item_matches(&scope, item, layout))
        .map(logins::identity)
        .collect();
    Ok(json!({ "logins": found }))
}

/// Verify hints from a native caller's identity inventory without scanning the vault.
/// No discovery, no secrets, no fallback to full scan. A later fill authorizes independently.
#[cfg(feature = "record-store")]
pub fn list_nominated_logins(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
    candidate_ids: &[&str],
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let scope = logins::scope(&target)?;
    let key = crate::session::root_key_from(root_key)?;
    let found: Vec<Value> =
        rightkit_password_vault::read_login_candidates(vault_path, candidate_ids, key)?
            .iter()
            .filter(|item| logins::item_matches(&scope, item, layout))
            .map(logins::identity)
            .collect();
    Ok(json!({ "logins": found }))
}

/// Cold exact-web-origin chooser, enabled only by a trusted native owner after
/// provisioning an independent local SQLCipher index key. Not a browser/JNI/FFI entrypoint.
#[cfg(feature = "record-store")]
pub fn list_indexed_web_logins(
    vault_path: &Path,
    index_path: &Path,
    independent_key: &Zeroizing<[u8; 32]>,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let scope = logins::scope(&target)?;
    let logins::Scope::Web { origin } = &scope else {
        return Err(Failure::unsupported("web chooser only"));
    };
    let origin = rightkit_password_vault::Origin::parse(origin)
        .map_err(|_| Failure::caller_refused("verified HTTPS origin required"))?;
    let key = crate::session::root_key_from(root_key)?;
    let found: Vec<Value> = rightkit_password_vault::read_indexed_web_login_candidates(
        vault_path,
        index_path,
        independent_key,
        &origin,
        key,
    )?
    .iter()
    .filter(|item| logins::item_matches(&scope, item, layout))
    .map(logins::identity)
    .collect();
    Ok(json!({ "logins": found }))
}

/// One login's username and password, after the target is decided again: `{username, password}`, as JSON bytes in a buffer
/// that zeroes itself. The caller must have verified the person for this fill before it released the root key.
pub fn reveal_login(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    item_id: &str,
    target_json: &str,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let scope = logins::scope(&target)?;
    let (item, password) = read_selected_password(vault_path, layout, root_key, item_id, |item| {
        if logins::item_matches(&scope, item, layout) {
            Ok(())
        } else {
            Err(Failure::caller_refused(
                "the login is not bound to this target",
            ))
        }
    })?;
    let username = item.username.as_deref().unwrap_or_default();
    secret_json(&LoginReply {
        username,
        password: password.expose(),
    })
}

/// Saves a new login for the target (never an overwrite): `{id}`. The caller must have shown the person what is saved
/// and verified them.
pub fn save_login(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
    title: &str,
    username: &str,
    password: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let _write = filelock::hold(vault_path)?;
    let mut session = Session::open(vault_path, layout, root_key)?;
    let draft =
        logins::new_login_draft(&session.vault, layout, &target, title, username, password)?;
    let saved = session.vault.save(draft, caller::now_unix())?;
    Ok(json!({ "id": saved.id }))
}

/// The login a save for `username` at the target may replace: `{"match": {id, title, revision}}`, or `{"match": null}`
/// when there is none or several ([`logins::update_candidate`]). No secret, and nothing is written.
pub fn login_update_candidate(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
    username: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    let _write = filelock::hold(vault_path)?;
    let session = Session::open(vault_path, layout, root_key)?;
    let found = logins::update_candidate(&session.vault, layout, &target, username)?;
    let found =
        found.map(|item| json!({ "id": item.id, "title": item.title, "revision": item.revision }));
    Ok(json!({ "match": found }))
}

/// Replaces the password of the login [`login_update_candidate`] named, after the person chose to: `{id}`. `chosen` is
/// that answer's id and revision. The old version stays in the item's history. Refused as `item_changed`, with nothing
/// written, unless that item is still the one login to replace and is still at that revision.
pub fn update_login(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    target_json: &str,
    chosen: (&str, u64),
    username: &str,
    password: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let target = Target::parse(target_json)?;
    if !logins::fits(username, password) {
        return Err(Failure::malformed("login fields"));
    }
    let (record_id, revision) = chosen;
    let _write = filelock::hold(vault_path)?;
    let mut session = Session::open(vault_path, layout, root_key)?;
    let changed = || Failure::new("item_changed", "the login changed since it was offered");
    let found = logins::update_candidate(&session.vault, layout, &target, username)?;
    if !found.is_some_and(|item| item.id == record_id) {
        return Err(changed());
    }
    let mut patch = ItemPatch::default();
    patch.set_secrets.insert(
        layout.login_password_field.clone(),
        SecretString::new(password.to_string()),
    );
    match session
        .vault
        .edit(record_id, revision, patch, caller::now_unix())
    {
        Ok(saved) => Ok(json!({ "id": saved.id })),
        Err(VaultError::Conflict) => Err(changed()),
        Err(other) => Err(other.into()),
    }
}

/// The cards and addresses a chooser may offer, `{cards: [{record_id, title, cardholder, last_four}],
/// addresses: [{record_id, title, address_id, lines}]}`. No secret: a card's number and security code are read only by
/// [`card_fill`].
pub fn fill_items(vault_path: &Path, layout: &Layout, root_key: &[u8]) -> Result<Value, Failure> {
    layout.validate()?;
    Session::open(vault_path, layout, root_key)?.fill_items()
}

/// One card's fill values, `{cardholder, number, expiry, cvc}` (`cvc` is `null` when the card has none), as JSON bytes in a
/// buffer that zeroes itself. The host must not log the number. The caller must have verified the person first.
pub fn card_fill(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    record_id: &str,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    layout.validate()?;
    Session::open(vault_path, layout, root_key)?.card_fill(record_id)
}

/// One address of an item, `{lines, line1, line2, city, region, postal_code, country}`, the lines in the order the
/// country writes them. No secret.
pub fn address_fill(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    record_id: &str,
    address_id: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    Session::open(vault_path, layout, root_key)?.address_fill(record_id, address_id)
}

/// The passkeys that may answer a get request: `{candidates: [{credential_id, user_name, user_display_name, rp_id}]}`.
/// No key and no user handle. Needs the vault open, so the person was verified to get here; it proves no user
/// verification for signing.
pub fn list_passkeys(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    caller_json: &str,
    request_json: &str,
) -> Result<Value, Failure> {
    layout.validate()?;
    let facts = CallerFacts::parse(caller_json)?;
    let request = webauthn::parse_get(request_json)?;
    let established = caller::establish(
        &facts,
        Purpose::Get,
        Stage::Listing,
        request.rp_id.as_deref(),
        &request.challenge,
    )?;
    let options = pk::RequestOptions {
        rp_id: request.rp_id.clone(),
        allow_credentials: request.allow.clone(),
        user_verification: pk::UserVerification::Required,
        extensions: request.extensions.clone(),
    };
    let context = caller::context(&established, pk::UserProof::None);
    // The core validates the caller against an empty store first: a bad caller never makes the file be read.
    pk::candidates(&options, &context, &[])?;
    if request.allow_requested && request.allow.is_empty() {
        return Ok(json!({ "candidates": [] }));
    }
    let session = Session::open(vault_path, layout, root_key)?;
    let credentials: Vec<pk::PasskeyCredential> = store::load_passkeys(&session.vault, layout)?
        .into_iter()
        .map(|stored| stored.credential)
        .collect();
    let found = pk::candidates(&options, &context, &credentials)?;
    let candidates: Vec<Value> = found
        .into_iter()
        .map(|c| {
            json!({
                "credential_id": Base64UrlUnpadded::encode_string(c.credential_id()),
                "user_name": c.user_name(),
                "user_display_name": c.user_display_name(),
                "rp_id": c.rp_id(),
            })
        })
        .collect();
    Ok(json!({ "candidates": candidates }))
}

/// True when a sync state file sits beside `vault_path`, meaning this device's vault is synced.
fn vault_is_synced(vault_path: &Path) -> bool {
    let mut state = vault_path.as_os_str().to_os_string();
    state.push(".sync");
    Path::new(&state).is_file()
}

/// Creates and stores a passkey: `{response_json}` is the `RegistrationResponseJSON` for the platform's create response.
pub fn create_passkey(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    caller_json: &str,
    request_json: &str,
    user_verified: bool,
) -> Result<Value, Failure> {
    layout.validate()?;
    let facts = CallerFacts::parse(caller_json)?;
    let request = webauthn::parse_create(request_json)?;
    let established = caller::establish(
        &facts,
        Purpose::Create,
        Stage::Signing,
        request.rp_id.as_deref(),
        &request.challenge,
    )?;
    require_verified(user_verified)?;
    let options = pk::CreationOptions {
        rp_id: request.rp_id.clone(),
        user_handle: request.user_handle.clone(),
        user_name: request.user_name.clone(),
        user_display_name: request.user_display_name.clone(),
        algorithms: request.algorithms.clone(),
        exclude_credentials: request.exclude.clone(),
        user_verification: pk::UserVerification::Required,
        backup: pk::Backup::Synced {
            backed_up: vault_is_synced(vault_path),
        },
        extensions: request.extensions.clone(),
    };
    let context = caller::context(&established, pk::UserProof::Verification);
    // Validate the caller before the file is read, with the same check as a listing; `create` does it again before it
    // draws a secret.
    let probe = pk::RequestOptions {
        rp_id: request.rp_id.clone(),
        allow_credentials: Vec::new(),
        user_verification: pk::UserVerification::Required,
        extensions: pk::RequestExtensions::default(),
    };
    pk::candidates(&probe, &context, &[])?;
    let _write = filelock::hold(vault_path)?;
    let mut session = Session::open(vault_path, layout, root_key)?;
    let existing: Vec<pk::PasskeyCredential> = store::load_passkeys(&session.vault, layout)?
        .into_iter()
        .map(|stored| stored.credential)
        .collect();
    let creation = pk::create(&options, &context, &existing)?;
    store::store_new(
        &mut session.vault,
        layout,
        &creation.credential,
        caller::now_unix(),
    )?;
    response_text(&webauthn::registration_json(
        &creation.attestation,
        established.client_data_json.as_deref(),
    ))
}

/// What the system asks when a site or app wants a new passkey.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    rp_id: String,
    /// base64url without padding, as are the handle and the excluded ids.
    client_data_hash: String,
    user_name: String,
    user_handle: String,
    #[serde(default)]
    algorithms: Vec<i64>,
    #[serde(default)]
    excluded: Vec<String>,
}

/// Creates a passkey for a request the platform itself made (an AutoFill registration), and answers
/// `{credential_id, attestation_object}`. The platform has matched the calling site or app to the relying party, so
/// the origin is `https://<rp_id>`. `user_verified` as in [`create_passkey`].
pub fn register_passkey(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    registration_json: &str,
    user_verified: bool,
) -> Result<Value, Failure> {
    let asked: Registration = serde_json::from_str(registration_json)
        .map_err(|_| Failure::malformed("registration request"))?;
    if !asked.algorithms.is_empty() && !asked.algorithms.contains(&-7) {
        return Err(Failure::new(
            "unsupported_algorithm",
            "the relying party does not accept ES256",
        ));
    }
    let caller = json!({
        "privileged_origin": format!("https://{}", asked.rp_id),
        "client_data_hash": asked.client_data_hash,
    });
    // The platform's client data hash is what is signed; the challenge is not, and is only there to be well formed.
    let request = json!({
        "challenge": asked.client_data_hash,
        "rp": {"id": asked.rp_id, "name": asked.rp_id},
        "user": {"id": asked.user_handle, "name": asked.user_name, "displayName": asked.user_name},
        "pubKeyCredParams": [{"type": "public-key", "alg": -7}],
        "excludeCredentials": asked
            .excluded
            .iter()
            .map(|id| json!({"type": "public-key", "id": id}))
            .collect::<Vec<_>>(),
    });
    let made = create_passkey(
        vault_path,
        layout,
        root_key,
        &caller.to_string(),
        &request.to_string(),
        user_verified,
    )?;
    let response: Value = made
        .get("response_json")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| Failure::internal("registration response"))?;
    Ok(json!({
        "credential_id": response.get("id"),
        "attestation_object": response.pointer("/response/attestationObject"),
    }))
}

/// Signs an assertion with the credential the person chose: `{response_json}` is the `AuthenticationResponseJSON`.
/// `credential_id_b64` is the chosen credential's id, base64url without padding. The core checks the caller, the relying
/// party against the credential's own and the allow list again, whatever the chooser did.
pub fn get_assertion(
    vault_path: &Path,
    layout: &Layout,
    root_key: &[u8],
    caller_json: &str,
    request_json: &str,
    credential_id_b64: &str,
    user_verified: bool,
) -> Result<Value, Failure> {
    layout.validate()?;
    let facts = CallerFacts::parse(caller_json)?;
    let request = webauthn::parse_get(request_json)?;
    let established = caller::establish(
        &facts,
        Purpose::Get,
        Stage::Signing,
        request.rp_id.as_deref(),
        &request.challenge,
    )?;
    require_verified(user_verified)?;
    if request.allow_requested && request.allow.is_empty() {
        return Err(Failure::new(
            "no_credential",
            "no usable allowed credential",
        ));
    }
    let chosen = Base64UrlUnpadded::decode_vec(credential_id_b64)
        .map_err(|_| Failure::malformed("credential id"))?;
    let options = pk::RequestOptions {
        rp_id: request.rp_id.clone(),
        allow_credentials: request.allow.clone(),
        user_verification: pk::UserVerification::Required,
        extensions: request.extensions.clone(),
    };
    let context = caller::context(&established, pk::UserProof::Verification);
    pk::candidates(&options, &context, &[])?;

    // A largeBlob write is known to write from the start. A counter that moves is known only once the record is read:
    // then the lock is taken and everything is read and signed again under it.
    let mut write = match request.extensions.large_blob {
        Some(pk::LargeBlobRequest::Write(_)) => Some(filelock::hold(vault_path)?),
        _ => None,
    };
    let assertion = loop {
        let mut session = Session::open(vault_path, layout, root_key)?;
        let mut stored = store::load_passkeys(&session.vault, layout)?;
        let entry = stored
            .iter_mut()
            .find(|s| s.credential.credential_id() == chosen.as_slice())
            .ok_or(Failure::new("no_credential", "no_credential"))?;
        let counter_before = entry.credential.sign_count();
        // Computed per assertion, so a read-only get takes no write lock; it is stored when the record is written anyway.
        entry
            .credential
            .refresh_backup_state(vault_is_synced(vault_path));
        let assertion = pk::get(&options, &context, &mut entry.credential)?;
        let large_blob_written = assertion
            .client_extension_results
            .large_blob
            .as_ref()
            .and_then(|b| b.written)
            == Some(true);
        // Persist when a device-bound credential's counter moved or largeBlob.write mutated the credential record.
        if entry.credential.sign_count() == counter_before && !large_blob_written {
            break assertion;
        }
        if write.is_none() {
            // Never wait for the lock with a session open: its holder may be waiting for the session.
            drop(session);
            write = Some(filelock::hold(vault_path)?);
            continue;
        }
        store::store_update(
            &mut session.vault,
            layout,
            &entry.item,
            &entry.credential,
            caller::now_unix(),
        )?;
        break assertion;
    };
    response_text(&webauthn::assertion_json(
        &assertion,
        established.client_data_json.as_deref(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use rightkit_password_vault::{template, ItemDraft, ItemKind, KdfParams, SecretString, Vault};

    use super::*;
    use crate::test_support::synthetic;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // Synthetic values only: repeated patterns, example.com, no real certificate or person.
    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CERT_OTHER: &str = "ff23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CHALLENGE: &str = "AAECAwQFBgcICQoLDA0ODw";
    /// Synthetic passwords made at run time, so no secret literal sits in the source.
    fn password() -> String {
        ["correct", "horse", "battery", "staple"].join(" ")
    }

    fn saved_password() -> String {
        ["synthetic", "pass", "3"].join("-")
    }
    /// Synthetic card values made at run time, so no card literal sits in the source.
    fn card_number() -> String {
        ["4111", "1111", "1111", "1111"].join(" ")
    }
    fn card_cvc() -> String {
        ["1", "2", "3"].concat()
    }
    const NOW: u64 = 1_700_000_000;

    fn temp_files_dir(name: &str) -> PathBuf {
        // Unique per process, per test and per run. Not removed afterwards: the files are synthetic and live under the
        // OS temp directory.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "rightkit-vault-provider-{}-{nanos}-{name}",
            std::process::id()
        ))
    }

    /// Creates the vault file under `dir` (and its folder) and returns its root key.
    fn make_vault(dir: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let path = synthetic().vault_path(dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let vault = Vault::create(&path, &password(), "Personal", KdfParams::minimum())?;
        let key = vault.export_root_key()?.expose().to_vec();
        Ok(key)
    }

    const WEB: &str = r#"{"web_origin":"https://example.com","origin_framework_verified":true}"#;

    fn text_of(value: &Value, name: &str) -> Result<String, Box<dyn std::error::Error>> {
        let text = value.get(name).and_then(Value::as_str);
        Ok(text.ok_or("a text member is missing")?.to_string())
    }

    fn secret_of(dir: &Path, key: &[u8], id: &str) -> Result<String, Box<dyn std::error::Error>> {
        let layout = synthetic();
        let session = Session::open(&layout.vault_path(dir), &layout, key)?;
        let secret = session.vault.reveal(id, &layout.login_password_field)?;
        Ok(secret.expose().to_string())
    }

    #[test]
    fn one_login_of_the_exact_site_and_user_name_can_be_updated_and_keeps_its_history() -> TestResult
    {
        let dir = temp_files_dir("update-login");
        let key = make_vault(&dir)?;
        let layout = synthetic();
        let path = layout.vault_path(&dir);
        let offered = |target: &str, user: &str| {
            login_update_candidate(&path, &layout, &key, target, user)
                .map(|v| v.get("match").cloned().unwrap_or_default())
        };
        let saved = save_login(
            &path,
            &layout,
            &key,
            WEB,
            "Site",
            "person",
            &saved_password(),
        )?;
        let id = text_of(&saved, "id")?;

        let found = offered(WEB, "person")?;
        assert_eq!(text_of(&found, "id")?, id);
        assert_eq!(text_of(&found, "title")?, "Site");
        let revision = found.get("revision").and_then(Value::as_u64);
        let revision = revision.ok_or("no revision")?;
        // Another user name, another origin and no user name at all offer nothing.
        assert!(offered(WEB, "Person")?.is_null());
        assert!(offered(WEB, "")?.is_null());
        let other = WEB.replace("example.com", "login.example.com");
        assert!(offered(&other, "person")?.is_null());

        // A revision that is not the offered one writes nothing.
        let chosen = (id.as_str(), revision + 1);
        let stale = update_login(&path, &layout, &key, WEB, chosen, "person", &password());
        assert_eq!(stale.err().map(|f| f.status.code()), Some(14));
        assert_eq!(secret_of(&dir, &key, &id)?, saved_password());

        let chosen = (id.as_str(), revision);
        update_login(&path, &layout, &key, WEB, chosen, "person", &password())?;
        assert_eq!(secret_of(&dir, &key, &id)?, password());
        {
            let session = Session::open(&path, &layout, &key)?;
            let versions = session.vault.versions(&id)?;
            let [old] = versions.as_slice() else {
                return Err("one earlier version".into());
            };
            let field = &layout.login_password_field;
            let kept = session.vault.reveal_version(&id, &old.revision, field)?;
            assert_eq!(kept.expose(), saved_password());
        }
        // The same offer does not serve twice.
        let again = update_login(
            &path,
            &layout,
            &key,
            WEB,
            chosen,
            "person",
            &saved_password(),
        );
        assert_eq!(again.err().map(|f| f.code), Some("item_changed"));

        // Two logins of the same user name: no offer, and no update of either.
        save_login(
            &path,
            &layout,
            &key,
            WEB,
            "Second",
            "person",
            &saved_password(),
        )?;
        assert!(offered(WEB, "person")?.is_null());
        let chosen = (id.as_str(), revision + 1);
        let ambiguous = update_login(
            &path,
            &layout,
            &key,
            WEB,
            chosen,
            "person",
            &saved_password(),
        );
        assert_eq!(ambiguous.err().map(|f| f.code), Some("item_changed"));
        assert_eq!(secret_of(&dir, &key, &id)?, password());
        Ok(())
    }

    /// Adds one card and one identity with a home address to the vault under `dir`, through the session the library
    /// opens. Returns the two record ids.
    fn add_fill_items(
        dir: &Path,
        key: &[u8],
    ) -> Result<(String, String), Box<dyn std::error::Error>> {
        let layout = synthetic();
        let mut session = Session::open(&layout.vault_path(dir), &layout, key)?;
        let collection = store::target_collection(&session.vault)?;
        let mut card_secrets = BTreeMap::new();
        card_secrets.insert("number".to_string(), SecretString::new(card_number()));
        card_secrets.insert("cvc".to_string(), SecretString::new(card_cvc()));
        let mut card_fields = BTreeMap::new();
        card_fields.insert("cardholder".to_string(), "Synthetic Holder".to_string());
        card_fields.insert("expiry".to_string(), "12/30".to_string());
        let card = session.vault.save(
            ItemDraft {
                id: None,
                collection: collection.clone(),
                kind: ItemKind::Card,
                title: "Synthetic card".to_string(),
                username: None,
                origins: Vec::new(),
                fields: card_fields,
                secrets: card_secrets,
                meta: None,
                keep_history: true,
            },
            NOW,
        )?;
        let mut address_fields = BTreeMap::new();
        template::set_address(
            &mut address_fields,
            &template::Address {
                id: "home".to_string(),
                line1: "1 Main St".to_string(),
                city: "Springfield".to_string(),
                region: "IL".to_string(),
                postal_code: "62704".to_string(),
                country: "US".to_string(),
                ..template::Address::default()
            },
        )?;
        let identity = session.vault.save(
            ItemDraft {
                id: None,
                collection,
                kind: ItemKind::Identity,
                title: "Synthetic identity".to_string(),
                username: None,
                origins: Vec::new(),
                fields: address_fields,
                secrets: BTreeMap::new(),
                meta: None,
                keep_history: true,
            },
            NOW,
        )?;
        Ok((card.id, identity.id))
    }

    fn browser_caller(origin: &str) -> String {
        json!({
            "package": "com.example.browser",
            "signer_cert_sha256": [CERT],
            "privileged_origin": origin,
            "client_data_hash": Base64UrlUnpadded::encode_string(&[9u8; 32]),
        })
        .to_string()
    }

    fn create_request(rp: &str) -> String {
        json!({
            "challenge": CHALLENGE,
            "rp": { "id": rp, "name": "Example" },
            "user": { "id": "AQID", "name": "person@example.com", "displayName": "Person" },
            "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }],
        })
        .to_string()
    }

    fn get_request(rp: &str, allow: &str) -> String {
        format!(r#"{{"challenge":"{CHALLENGE}","rpId":"{rp}"{allow}}}"#)
    }

    /// A JSON value at a pointer path, or null: no indexing that could panic.
    fn at<'a>(value: &'a Value, path: &str) -> &'a Value {
        value.pointer(path).unwrap_or(&Value::Null)
    }

    fn code_of<T>(result: Result<T, Failure>) -> Option<&'static str> {
        result.err().map(|f| f.code)
    }

    #[test]
    fn a_passkey_made_in_a_privileged_browser_lists_and_signs_in_the_same_browser_only(
    ) -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("roundtrip");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let caller = browser_caller("https://example.com");

        let created = create_passkey(
            &path,
            &layout,
            &key,
            &caller,
            &create_request("example.com"),
            true,
        )?;
        let registration: Value = serde_json::from_str(
            at(&created, "/response_json")
                .as_str()
                .ok_or("no response")?,
        )?;
        let id = at(&registration, "/id")
            .as_str()
            .ok_or("no id")?
            .to_string();
        // A privileged browser builds its own clientDataJSON: the provider leaves it out.
        assert!(at(&registration, "/response")
            .get("clientDataJSON")
            .is_none());
        // A4: unsynced vault (no <vault>.sync) sets BE=1 (0x08), BS=0 (0x10 == 0).
        let auth_data = Base64UrlUnpadded::decode_vec(
            at(&registration, "/response/authenticatorData")
                .as_str()
                .ok_or("no auth data")?,
        )?;
        assert_eq!(auth_data.get(32).copied().map(|f| f & 0x18), Some(0x08));

        // A4 + A8: synced vault sets BS=1 (0x18), and PRF/largeBlob extensions round-trip cleanly.
        let mut sync_file = path.as_os_str().to_os_string();
        sync_file.push(".sync");
        std::fs::write(&sync_file, b"synced")?;
        let ext_create = json!({
            "challenge": CHALLENGE,
            "rp": { "id": "synced.example", "name": "Synced" },
            "user": { "id": "BAUG", "name": "synced@example.com", "displayName": "Synced" },
            "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }],
            "extensions": { "credProps": true, "prf": {}, "largeBlob": { "support": "required" } },
        })
        .to_string();
        let synced_caller = browser_caller("https://synced.example");
        let ext_made = create_passkey(&path, &layout, &key, &synced_caller, &ext_create, true)?;
        let ext_reg: Value = serde_json::from_str(
            at(&ext_made, "/response_json")
                .as_str()
                .ok_or("no ext response")?,
        )?;
        let synced_auth = Base64UrlUnpadded::decode_vec(
            at(&ext_reg, "/response/authenticatorData")
                .as_str()
                .ok_or("no synced auth")?,
        )?;
        assert_eq!(synced_auth.get(32).copied().map(|f| f & 0x18), Some(0x18));
        assert_eq!(
            *at(&ext_reg, "/clientExtensionResults"),
            json!({ "credProps": { "rk": true }, "prf": { "enabled": true }, "largeBlob": { "supported": true } })
        );
        let ext_id = at(&ext_reg, "/id").as_str().ok_or("no ext id")?;
        let write_req = get_request(
            "synced.example",
            r#","extensions":{"largeBlob":{"write":"bWFkZS11cA"}}"#,
        );
        let write_out = get_assertion(
            &path,
            &layout,
            &key,
            &synced_caller,
            &write_req,
            ext_id,
            true,
        )?;
        let write_val: Value = serde_json::from_str(
            at(&write_out, "/response_json")
                .as_str()
                .ok_or("no write response")?,
        )?;
        assert_eq!(
            *at(&write_val, "/clientExtensionResults"),
            json!({ "largeBlob": { "written": true } })
        );
        let read_req = get_request(
            "synced.example",
            r#","extensions":{"prf":{"eval":{"first":"c2FsdA"}},"largeBlob":{"read":true}}"#,
        );
        let read_out = get_assertion(
            &path,
            &layout,
            &key,
            &synced_caller,
            &read_req,
            ext_id,
            true,
        )?;
        let read_val: Value = serde_json::from_str(
            at(&read_out, "/response_json")
                .as_str()
                .ok_or("no read response")?,
        )?;
        assert_eq!(
            at(&read_val, "/clientExtensionResults/largeBlob/blob"),
            &json!("bWFkZS11cA")
        );
        assert_eq!(
            at(&read_val, "/clientExtensionResults/prf/results/first")
                .as_str()
                .map(str::len),
            Some(43)
        );

        let listed = list_passkeys(
            &path,
            &layout,
            &key,
            &caller,
            &get_request("example.com", ""),
        )?;
        assert_eq!(at(&listed, "/candidates").as_array().map(Vec::len), Some(1));

        let signed = get_assertion(
            &path,
            &layout,
            &key,
            &caller,
            &get_request("example.com", ""),
            &id,
            true,
        )?;
        assert!(at(&signed, "/response_json").as_str().is_some());

        // The same passkey is not offered to a look-alike origin, and an assertion for it is refused.
        let phish = browser_caller("https://example.com.evil.test");
        assert_eq!(
            code_of(list_passkeys(
                &path,
                &layout,
                &key,
                &phish,
                &get_request("example.com", "")
            )),
            Some("origin_refused")
        );
        assert!(get_assertion(
            &path,
            &layout,
            &key,
            &phish,
            &get_request("example.com", ""),
            &id,
            true
        )
        .is_err());
        Ok(())
    }

    /// The BE (0x08) and BS (0x10) bits of a create or get reply.
    fn backup_bits(reply: &Value) -> Result<u8, Box<dyn std::error::Error>> {
        let response: Value =
            serde_json::from_str(at(reply, "/response_json").as_str().ok_or("no response")?)?;
        let data = Base64UrlUnpadded::decode_vec(
            at(&response, "/response/authenticatorData")
                .as_str()
                .ok_or("no auth data")?,
        )?;
        Ok(data.get(32).ok_or("short auth data")? & 0x18)
    }

    #[test]
    fn an_assertion_reports_the_current_backup_state_and_never_lowers_it() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("backup-state");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let caller = browser_caller("https://example.com");
        let mut state = path.as_os_str().to_os_string();
        state.push(".sync");
        let register = || {
            create_passkey(
                &path,
                &layout,
                &key,
                &caller,
                &create_request("example.com"),
                true,
            )
        };
        let ask = |id: &str| {
            get_assertion(
                &path,
                &layout,
                &key,
                &caller,
                &get_request("example.com", ""),
                id,
                true,
            )
        };
        let id_of = |reply: &Value| -> Result<String, Box<dyn std::error::Error>> {
            let response: Value =
                serde_json::from_str(at(reply, "/response_json").as_str().ok_or("no response")?)?;
            Ok(at(&response, "/id").as_str().ok_or("no id")?.to_string())
        };

        let early = register()?;
        assert_eq!(backup_bits(&early)?, 0x08);
        let early = id_of(&early)?;
        assert_eq!(backup_bits(&ask(&early)?)?, 0x08);

        std::fs::write(&state, b"synced")?;
        assert_eq!(backup_bits(&ask(&early)?)?, 0x18);
        let late = id_of(&register()?)?;

        // A copy of the vault with no sync state beside it keeps the stored BS=1.
        std::fs::remove_file(&state)?;
        assert_eq!(backup_bits(&ask(&late)?)?, 0x18);
        Ok(())
    }

    #[test]
    fn a_device_bound_passkey_is_never_reported_backed_up() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("device-bound");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let caller = browser_caller("https://example.com");
        let request = webauthn::parse_create(&create_request("example.com"))?;
        let established = caller::establish(
            &CallerFacts::parse(&caller)?,
            Purpose::Create,
            Stage::Signing,
            request.rp_id.as_deref(),
            &request.challenge,
        )?;
        let options = pk::CreationOptions {
            rp_id: request.rp_id.clone(),
            user_handle: request.user_handle.clone(),
            user_name: request.user_name.clone(),
            user_display_name: request.user_display_name.clone(),
            algorithms: request.algorithms.clone(),
            exclude_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            backup: pk::Backup::DeviceBound,
            extensions: request.extensions.clone(),
        };
        let context = caller::context(&established, pk::UserProof::Verification);
        let bound = pk::create(&options, &context, &[])?.credential;
        let mut session = Session::open(&path, &layout, &key)?;
        store::store_new(&mut session.vault, &layout, &bound, NOW)?;
        drop(session);

        let mut state = path.as_os_str().to_os_string();
        state.push(".sync");
        std::fs::write(&state, b"synced")?;
        let signed = get_assertion(
            &path,
            &layout,
            &key,
            &caller,
            &get_request("example.com", ""),
            &Base64UrlUnpadded::encode_string(bound.credential_id()),
            true,
        )?;
        assert_eq!(backup_bits(&signed)?, 0);

        // Its counter is a write: it waits for the lock, and after a sign-out it finds nothing and writes nothing.
        let lock = filelock::hold(&path)?;
        let (vault, id) = (path.clone(), bound.credential_id().to_vec());
        let (layout_copy, key_copy, caller_copy) = (layout.clone(), key.clone(), caller.clone());
        let waiting = std::thread::spawn(move || {
            get_assertion(
                &vault,
                &layout_copy,
                &key_copy,
                &caller_copy,
                &get_request("example.com", ""),
                &Base64UrlUnpadded::encode_string(&id),
                true,
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!waiting.is_finished(), "saved without the write lock");
        std::fs::remove_file(&path)?;
        drop(lock);
        let answered = waiting.join().map_err(|_| "the thread failed")?;
        assert_eq!(answered.err().map(|e| e.code), Some("no_vault"));
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn an_app_gets_a_passkey_only_when_the_relying_party_lists_it() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("app");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let links = |cert: &str| {
            format!(
                r#"[{{"relation":["delegate_permission/common.get_login_creds"],"target":{{"namespace":"android_app","package_name":"com.example.app","sha256_cert_fingerprints":["{cert}"]}}}}]"#
            )
        };
        let app = |cert: &str, listed: &str| {
            json!({
                "package": "com.example.app",
                "signer_cert_sha256": [cert],
                "asset_links": links(listed),
            })
            .to_string()
        };
        let good = app(CERT, CERT);
        let created = create_passkey(
            &path,
            &layout,
            &key,
            &good,
            &create_request("example.com"),
            true,
        )?;
        let registration: Value = serde_json::from_str(
            at(&created, "/response_json")
                .as_str()
                .ok_or("no response")?,
        )?;
        // An app caller gets a clientDataJSON built here, naming the apk key hash and the package.
        let client_data = at(&registration, "/response/clientDataJSON")
            .as_str()
            .ok_or("no client data")?;
        let client_data = String::from_utf8(Base64UrlUnpadded::decode_vec(client_data)?)?;
        assert!(client_data.contains(r#""type":"webauthn.create""#));
        assert!(client_data.contains(r#""androidPackageName":"com.example.app""#));
        assert!(client_data.contains("android:apk-key-hash:"));

        // A repackaged app (same package, other certificate) is refused for the listing and the signature alike.
        let repackaged = app(CERT_OTHER, CERT);
        assert_eq!(
            code_of(list_passkeys(
                &path,
                &layout,
                &key,
                &repackaged,
                &get_request("example.com", "")
            )),
            Some("app_not_bound")
        );
        let id = at(&registration, "/id").as_str().ok_or("no id")?;
        assert_eq!(
            code_of(get_assertion(
                &path,
                &layout,
                &key,
                &repackaged,
                &get_request("example.com", ""),
                id,
                true
            )),
            Some("app_not_bound")
        );
        Ok(())
    }

    #[test]
    fn nothing_is_signed_or_created_without_user_verification() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("proof");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let caller = browser_caller("https://example.com");
        assert_eq!(
            code_of(create_passkey(
                &path,
                &layout,
                &key,
                &caller,
                &create_request("example.com"),
                false
            )),
            Some("verification_required")
        );
        assert_eq!(
            code_of(get_assertion(
                &path,
                &layout,
                &key,
                &caller,
                &get_request("example.com", ""),
                "AQIDBAUGBwgJCgsMDQ4PEA",
                false,
            )),
            Some("verification_required")
        );
        Ok(())
    }

    #[test]
    fn a_refused_caller_never_makes_the_vault_be_read() {
        // No vault exists here: a read would answer `no_vault`. The caller is refused first.
        let layout = synthetic();
        let missing = Path::new("/nonexistent-rightkit-provider-dir/vault/vault.rkpv");
        let phish = browser_caller("https://evil.test");
        assert_eq!(
            code_of(list_passkeys(
                missing,
                &layout,
                &[0u8; 32],
                &phish,
                &get_request("example.com", "")
            )),
            Some("origin_refused")
        );
    }

    #[test]
    fn a_refused_caller_never_makes_the_vault_be_read_on_creation_either() {
        let layout = synthetic();
        let missing = Path::new("/nonexistent-rightkit-provider-dir/vault/vault.rkpv");
        let phish = browser_caller("https://example.com.evil.test");
        assert_eq!(
            code_of(create_passkey(
                missing,
                &layout,
                &[0u8; 32],
                &phish,
                &create_request("example.com"),
                true,
            )),
            Some("origin_refused")
        );
    }

    #[test]
    fn an_allow_list_of_unusable_entries_lists_nothing() -> TestResult {
        let layout = synthetic();
        let missing = Path::new("/nonexistent-rightkit-provider-dir/vault/vault.rkpv");
        let caller = browser_caller("https://example.com");
        let request = get_request(
            "example.com",
            r#","allowCredentials":[{"type":"other","id":"AQID"}]"#,
        );
        let listed = list_passkeys(missing, &layout, &[0u8; 32], &caller, &request)?;
        assert_eq!(at(&listed, "/candidates").as_array().map(Vec::len), Some(0));
        Ok(())
    }

    #[test]
    fn the_wrong_root_key_opens_nothing() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("wrongkey");
        make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let caller = browser_caller("https://example.com");
        assert_eq!(
            code_of(list_passkeys(
                &path,
                &layout,
                &[1u8; 32],
                &caller,
                &get_request("example.com", "")
            )),
            Some("unlock_failed")
        );
        Ok(())
    }

    #[test]
    fn a_login_is_saved_listed_and_revealed_only_for_its_own_target() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("login");
        let key = make_vault(&dir)?;
        let path = layout.vault_path(&dir);
        let page = json!({ "package": "com.example.browser", "signer_cert_sha256": [CERT], "web_origin": "https://example.com", "origin_framework_verified": true }).to_string();
        let saved = save_login(
            &path,
            &layout,
            &key,
            &page,
            "Example",
            "person",
            &saved_password(),
        )?;
        let id = at(&saved, "/id").as_str().ok_or("no id")?.to_string();

        let listed = list_logins(&path, &layout, &key, &page)?;
        assert_eq!(at(&listed, "/logins").as_array().map(Vec::len), Some(1));
        let revealed: Value =
            serde_json::from_slice(&reveal_login(&path, &layout, &key, &id, &page)?)?;
        assert_eq!(*at(&revealed, "/password"), saved_password());

        let other = json!({ "package": "com.example.browser", "signer_cert_sha256": [CERT], "web_origin": "https://example.org", "origin_framework_verified": true }).to_string();
        assert_eq!(
            code_of(reveal_login(&path, &layout, &key, &id, &other)),
            Some("caller_refused")
        );
        Ok(())
    }

    #[cfg(feature = "record-store")]
    #[test]
    fn nominated_chooser_is_bounded_exact_and_does_not_fall_back() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("candidate-record-store");
        let key = make_vault(&dir)?;
        let portable = layout.vault_path(&dir);
        let record_store = dir.join("candidate.sqlite");
        let target = |origin: &str| {
            json!({
                "package": "com.example.browser", "signer_cert_sha256": [CERT],
                "web_origin": origin, "origin_framework_verified": true
            })
            .to_string()
        };
        let page = target("https://example.com");
        let other = target("https://example.net");
        let mut session = Session::open(&portable, &layout, &key)?;
        let hidden = session
            .vault
            .add_collection(rightkit_password_vault::AGENT_COLLECTION)?
            .id;
        let mut save =
            |target: &str, name: &str, collection: Option<String>| -> Result<String, Failure> {
                let mut draft = logins::new_login_draft(
                    &session.vault,
                    &layout,
                    &Target::parse(target)?,
                    name,
                    name,
                    &saved_password(),
                )?;
                if let Some(collection) = collection {
                    draft.collection = collection;
                }
                Ok(session.vault.save(draft, NOW)?.id)
            };
        let chosen = save(&page, "chosen", None)?;
        let unseen = save(&page, "unseen", None)?;
        let unrelated = save(&other, "other origin", None)?;
        let trashed = save(&page, "trashed", None)?;
        let hidden = save(&page, "agent only", Some(hidden))?;
        session.vault.trash(&trashed, NOW)?;
        session.vault.stage_record_store(&record_store)?;
        drop(session);

        let listed = list_nominated_logins(
            &record_store,
            &layout,
            &key,
            &page,
            &[&unrelated, &chosen, "missing", &chosen, &trashed, &hidden],
        )?;
        assert_eq!(
            listed,
            json!({ "logins": [{ "id": chosen, "title": "chosen", "username": "chosen" }] })
        );
        assert!(!listed.to_string().contains(&unseen));
        assert_eq!(
            code_of(list_nominated_logins(
                &portable,
                &layout,
                &key,
                &page,
                &[&chosen],
            )),
            Some("vault_format")
        );
        assert_eq!(
            code_of(list_nominated_logins(
                &record_store,
                &layout,
                &key,
                &page,
                &["missing"; 33],
            )),
            Some("malformed")
        );
        assert_eq!(
            code_of(list_nominated_logins(
                &record_store,
                &layout,
                &[0u8; 32],
                &page,
                &[&chosen],
            )),
            Some("unlock_failed")
        );
        Ok(())
    }

    #[cfg(feature = "record-store")]
    #[test]
    fn encrypted_web_chooser_finds_candidates_and_refuses_a_stale_snapshot() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("encrypted-chooser");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("vault.sqlite");
        let index = dir.join("chooser.sqlite");
        let index_key = Zeroizing::new([17; 32]); // Synthetic only; real keys are generated and held by the owner.
        let mut vault =
            Vault::create_record_store(&path, &password(), "Personal", KdfParams::minimum())?;
        let root = vault.export_root_key()?;
        let page = json!({
            "package": "com.example.browser", "signer_cert_sha256": [CERT],
            "web_origin": "https://candidate.invalid", "origin_framework_verified": true
        })
        .to_string();
        let target = Target::parse(&page)?;
        let item = logins::new_login_draft(
            &vault,
            &layout,
            &target,
            "Synthetic chooser login",
            "person",
            &saved_password(),
        )?;
        let id = vault.save(item, NOW)?.id;
        rightkit_password_vault::stage_web_chooser_index(&vault, &index, &index_key)?;
        let bytes = std::fs::read(&index)?;
        assert!(!bytes.starts_with(b"SQLite format 3"));
        assert!(!bytes
            .windows("candidate.invalid".len())
            .any(|part| part == b"candidate.invalid"));
        let result =
            list_indexed_web_logins(&path, &index, &index_key, &layout, root.expose(), &page)?;
        assert_eq!(at(&result, "/logins/0/id"), &json!(id));
        assert!(!result.to_string().contains(&saved_password()));
        let native = |origin: &str| {
            crate::password_candidates_at(&path, &index, &index_key, &layout, root.expose(), origin)
        };
        let reply: Value = serde_json::from_slice(&native("https://candidate.invalid")?)?;
        assert_eq!(
            reply,
            json!({
                "version": 1, "one_time_codes": [], "passkeys": [], "passwords": [{
                    "record_id": id, "title": "Synthetic chooser login", "user": "person",
                    "origins": ["https://candidate.invalid"],
                }]
            })
        );
        let other: Value = serde_json::from_slice(&native("https://not.candidate.invalid")?)?;
        assert_eq!(
            other,
            json!({"version": 1, "one_time_codes": [], "passkeys": [], "passwords": []})
        );
        assert!(native("http://candidate.invalid").is_err());

        assert!(list_indexed_web_logins(
            &path,
            &index,
            &Zeroizing::new([18; 32]),
            &layout,
            root.expose(),
            &page
        )
        .is_err());
        vault.trash(&id, NOW + 1)?;
        assert_eq!(
            code_of(native("https://candidate.invalid")),
            Some("vault_format")
        );

        assert_eq!(
            code_of(list_indexed_web_logins(
                &path,
                &index,
                &index_key,
                &layout,
                root.expose(),
                &page
            )),
            Some("vault_format")
        );
        Ok(())
    }

    #[test]
    fn a_device_enrols_once_with_its_master_password() -> TestResult {
        let dir = temp_files_dir("enrol");
        let key = make_vault(&dir)?;
        let path = synthetic().vault_path(&dir);
        let root = enrol(&path, &password())?;
        assert_eq!(root.as_slice(), key.as_slice());
        assert_eq!(
            code_of(enrol(&path, "not the password")),
            Some("unlock_failed")
        );
        let absent = dir.join("absent").join("vault.rkpv");
        assert_eq!(code_of(enrol(&absent, &password())), Some("no_vault"));
        Ok(())
    }

    #[test]
    fn a_generated_password_follows_its_options_and_a_bad_option_is_refused() -> TestResult {
        let bytes = generate(r#"{"length":24,"symbols":false}"#)?;
        let value: Value = serde_json::from_slice(&bytes)?;
        let text = at(&value, "/password").as_str().ok_or("no password")?;
        assert_eq!(text.len(), 24);
        assert!(text.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(code_of(generate(r#"{"length":3}"#)), Some("malformed"));
        assert_eq!(code_of(generate(r#"{"unknown":1}"#)), Some("malformed"));
        assert_eq!(code_of(generate("[]")), Some("malformed"));
        Ok(())
    }

    #[test]
    fn cards_and_addresses_are_listed_and_filled_only_for_their_own_records() -> TestResult {
        let layout = synthetic();
        let dir = temp_files_dir("fill");
        let key = make_vault(&dir)?;
        let (card_id, identity_id) = add_fill_items(&dir, &key)?;
        let path = layout.vault_path(&dir);

        let listed = fill_items(&path, &layout, &key)?;
        assert_eq!(at(&listed, "/cards").as_array().map(Vec::len), Some(1));
        assert_eq!(*at(&listed, "/cards/0/last_four"), json!("1111"));
        assert_eq!(*at(&listed, "/addresses/0/address_id"), json!("home"));
        assert!(at(&listed, "/cards/0/number").is_null());

        let card: Value = serde_json::from_slice(&card_fill(&path, &layout, &key, &card_id)?)?;
        assert_eq!(*at(&card, "/number"), json!(card_number()));
        assert_eq!(*at(&card, "/cvc"), json!(card_cvc()));

        let address = address_fill(&path, &layout, &key, &identity_id, "home")?;
        assert_eq!(*at(&address, "/lines/0"), json!("1 Main St"));
        assert_eq!(
            code_of(address_fill(&path, &layout, &key, &identity_id, "work")),
            Some("not_found")
        );
        assert_eq!(
            code_of(card_fill(&path, &layout, &key, &identity_id)),
            Some("not_found")
        );
        Ok(())
    }

    #[test]
    fn the_envelope_names_ok_and_never_carries_a_value_in_an_error() -> TestResult {
        let ok: Value = serde_json::from_str(&envelope(Ok(json!({"a": 1}))))?;
        assert_eq!(*at(&ok, "/ok"), json!(true));
        let err: Value = serde_json::from_str(&envelope(Err(Failure::malformed("challenge"))))?;
        assert_eq!(*at(&err, "/ok"), json!(false));
        assert_eq!(*at(&err, "/error"), json!("malformed"));
        Ok(())
    }

    #[test]
    fn a_secret_envelope_puts_ok_first_and_a_refusal_carries_no_body() -> TestResult {
        let body = secret_json(&json!({ "password": saved_password() }))?;
        let ok: Value = serde_json::from_slice(&envelope_secret(Ok(body)))?;
        assert_eq!(*at(&ok, "/ok"), json!(true));
        assert_eq!(*at(&ok, "/password"), saved_password());
        let err: Value = serde_json::from_slice(&envelope_secret(Err(Failure::malformed(
            "generator options",
        ))))?;
        assert_eq!(*at(&err, "/ok"), json!(false));
        assert_eq!(*at(&err, "/error"), json!("malformed"));
        assert!(at(&err, "/password").is_null());
        Ok(())
    }

    #[test]
    fn the_binding_decision_reports_a_reason() -> TestResult {
        let links = format!(
            r#"[{{"relation":["delegate_permission/common.get_login_creds"],"target":{{"namespace":"android_app","package_name":"com.example.app","sha256_cert_fingerprints":["{CERT}"]}}}}]"#
        );
        let yes = decide_app_binding(&links, "com.example.app", CERT)?;
        assert_eq!(*at(&yes, "/bound"), json!(true));
        let no = decide_app_binding(&links, "com.example.app", CERT_OTHER)?;
        assert_eq!(*at(&no, "/reason"), json!("no_match"));
        let bad = decide_app_binding(&links, "example", CERT)?;
        assert_eq!(*at(&bad, "/reason"), json!("bad_app_id"));
        Ok(())
    }

    #[test]
    fn the_relying_party_is_read_from_either_request() -> TestResult {
        let get = relying_party(0, &get_request("example.com", ""))?;
        assert_eq!(*at(&get, "/rp_id"), json!("example.com"));
        let create = relying_party(1, &create_request("example.com"))?;
        assert_eq!(*at(&create, "/rp_id"), json!("example.com"));
        assert!(relying_party(7, "{}").is_err());
        Ok(())
    }
}
