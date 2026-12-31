//! How a phone gets into an account (R1, R2, R9). Level 1 is the Ward account: it answers who the account is, where
//! its Worker lives and a short-lived access ticket (contract C4). Level 2 is the master password: it proves itself to
//! the Worker (C2), opens the header the Worker serves and enrols this phone through the account's sign-in device
//! (`rightkit_vault_sync::account_device`). A forgotten password needs, besides the level-1 sign-in, the Cloudflare
//! proof's recovery ticket and the recovery code.
//!
//! Every derivation, unwrap and signature is the format's and the sync crate's own. This module is the order of the
//! calls.

use std::path::Path;

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_account_client::{self as client, AppSignIn, ClientError, Request, Transport, WARD};

use rightkit_password_vault::{RecoveryMethod, RecoveryWrap, Vault, AGENT_COLLECTION};
use rightkit_vault_sync::header::Header;
use rightkit_vault_sync::header_sync::{published, SignedHeader};
use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::session::sign_in as device_sign_in;
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, RecoveryChallenge, WorkerTarget};
use rightkit_vault_sync::{
    enroll_body, generate_recovery_code, header_body, recovery, recovery_wraps, sign_in_browser,
    sign_in_device_keys, Config, DeviceKeys, SignInState, SyncClient,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::error::Failure;
use crate::net::{host_of, Http};
use crate::phone;

/// What level 1 answers.
pub struct Account {
    pub account_id: String,
    /// The user's Worker. `None` until a vault has been set up.
    pub worker_origin: Option<String>,
    pub ticket: Zeroizing<String>,
}

/// An email account's sign-in.
pub struct Login<'a> {
    pub email: &'a str,
    pub account_password: &'a str,
    pub totp: Option<&'a str>,
}

/// What [`call`] says of a 401.
const REFUSED: &str = "the server refused";

fn call(
    http: &dyn Http,
    method: &str,
    url: &str,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> Result<Value, Failure> {
    let authorization = bearer.map(|token| Zeroizing::new(format!("Bearer {token}")));
    let (status, value) = http.send(
        method,
        url,
        authorization.as_ref().map(|a| a.as_str()),
        body,
    )?;
    match status {
        200..=299 => Ok(value),
        401 if value.get("error").and_then(Value::as_str) == Some("totp_required") => Err(
            Failure::new("totp_required", "enter the authenticator code"),
        ),
        401 => Err(Failure::new("caller_refused", REFUSED)),
        403 => Err(Failure::new(
            "caller_refused",
            "the server does not allow this",
        )),
        429 => Err(Failure::new("caller_refused", "too many tries; wait")),
        _ => Err(Failure::new(
            "unreachable",
            "the server could not be reached",
        )),
    }
}

fn answered() -> Failure {
    Failure::new("vault_format", "the server's answer is not understood")
}

/// The account service client's transport over this crate's HTTPS seam.
struct Post<'a>(&'a dyn Http);

impl Transport for Post<'_> {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        let body: Value = serde_json::from_str(&request.body).map_err(|_| "request".to_string())?;
        let (status, value) = self
            .0
            .send("POST", &request.url, None, Some(&body))
            .map_err(|failure| failure.code.to_string())?;
        Ok((status, value.to_string().into_bytes()))
    }
}

fn account_refused(error: ClientError) -> Failure {
    match error {
        ClientError::InvalidInput => Failure::malformed("the address or password cannot be used"),
        ClientError::AccountExists => {
            Failure::new("account_exists", "that address already has an account")
        }
        ClientError::Refused => Failure::new("caller_refused", "sign-in failed"),
        ClientError::TotpRequired => Failure::new("totp_required", "enter the authenticator code"),
        ClientError::RateLimited => Failure::new("caller_refused", "too many tries; wait"),
        ClientError::Offline(_) => Failure::new("unreachable", "the server could not be reached"),
        ClientError::Service => answered(),
    }
}

/// Creates an email account and answers its `account_id`.
pub fn sign_up(http: &dyn Http, email: &str, account_password: &str) -> Result<String, Failure> {
    client::sign_up(&Post(http), email, account_password).map_err(account_refused)
}

/// Level 1. `master_password`, when given, must differ from the account password.
pub fn log_in(
    http: &dyn Http,
    login: &Login<'_>,
    master_password: Option<&str>,
) -> Result<Account, Failure> {
    if master_password == Some(login.account_password) {
        return Err(Failure::malformed(
            "the account password must differ from the master password",
        ));
    }
    let signed = client::sign_in(&Post(http), login.email, login.account_password, login.totp)
        .map_err(account_refused)?;
    Ok(Account {
        account_id: signed.account_id,
        worker_origin: signed.sync_worker_url,
        ticket: Zeroizing::new(signed.access_ticket),
    })
}

/// A sign-in under way in the person's own browser: open `page`, and keep `pending` until the browser comes back.
/// `pending` is what only this sign-in knows; a host never shows or logs it.
pub struct SiteSignIn {
    pub page: String,
    pub pending: Zeroizing<String>,
}

/// Starts a level-1 sign-in at the site. The page comes back to the address only the phone's app can claim.
pub fn site_begin() -> Result<SiteSignIn, Failure> {
    let mut random = Zeroizing::new([0u8; 64]);
    getrandom::fill(random.as_mut_slice()).map_err(|_| Failure::internal("random source"))?;
    Ok(SiteSignIn {
        page: AppSignIn::on_a_phone(&WARD, &random).page(),
        pending: Zeroizing::new(Base64UrlUnpadded::encode_string(random.as_slice())),
    })
}

/// Ends the sign-in [`site_begin`] started: `returned` is the address the browser came back to. Answers the session
/// [`current`] takes, which lasts minutes. An account without a vault is refused here, before anybody types a master
/// password.
pub fn site_finish(
    http: &dyn Http,
    returned: &str,
    pending: &str,
) -> Result<Zeroizing<String>, Failure> {
    let not_ours = || Failure::caller_refused("that is not the sign-in this app started");
    let mut random = Zeroizing::new([0u8; 64]);
    let read = Base64UrlUnpadded::decode(pending, random.as_mut_slice()).map(<[u8]>::len);
    if read != Ok(64) {
        return Err(not_ours());
    }
    let request = AppSignIn::on_a_phone(&WARD, &random)
        .finish(returned)
        .map_err(|_| not_ours())?;
    let (status, body) = Post(http)
        .post(&request)
        .map_err(|_| Failure::new("unreachable", "the server could not be reached"))?;
    let signed = client::read_sign_in(status, &body).map_err(account_refused)?;
    let session = Zeroizing::new(signed.level1_session);
    worker(&Account {
        account_id: signed.account_id,
        worker_origin: signed.sync_worker_url,
        ticket: Zeroizing::new(signed.access_ticket),
    })?;
    if session.is_empty() {
        return Err(answered());
    }
    Ok(session)
}

/// The account of a website sign-in that is still current, with a ticket of its own: the Worker takes each one once.
pub fn current(http: &dyn Http, session: &str) -> Result<Account, Failure> {
    let (status, body) = Post(http)
        .post(&WARD.sign_in_again_request(session))
        .map_err(|_| Failure::new("unreachable", "the server could not be reached"))?;
    let signed = client::read_sign_in(status, &body).map_err(|error| match error {
        ClientError::Refused => Failure::new("signed_out", "sign in on the website again"),
        other => account_refused(other),
    })?;
    Ok(Account {
        account_id: signed.account_id,
        worker_origin: signed.sync_worker_url,
        ticket: Zeroizing::new(signed.access_ticket),
    })
}

/// What a Cloudflare recovery proof (`/recover/cf-prove`, Contracts v1.4) returns.
pub struct CloudflareProof {
    pub account_id: String,
    /// Account-service-only recovery session for `/login/bind`, never sent to a sync Worker.
    pub recovery_session: Zeroizing<String>,
    /// Sync Worker origin, when one is provisioned.
    pub worker_origin: Option<String>,
    /// Worker-scoped recovery ticket for `/v2/auth/{header,recover,rotate}`, never sent to `/login/bind`.
    pub recovery_ticket: Option<Zeroizing<String>>,
    /// Worker-scoped access ticket for post-rotation `/v2/auth/challenge`.
    pub access_ticket: Option<Zeroizing<String>>,
}

/// Prove Cloudflare ownership (`/recover/cf-prove`, Contracts v1.4).
pub fn cloudflare_proof(
    http: &dyn Http,
    oauth_code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<CloudflareProof, Failure> {
    let req = client::cf_prove_request(oauth_code, code_verifier, redirect_uri)
        .map_err(account_refused)?;
    let (status, body) = Post(http)
        .post(&req)
        .map_err(|_| Failure::new("unreachable", "the server could not be reached"))?;
    let proved = client::read_cf_prove(status, &body).map_err(account_refused)?;
    Ok(CloudflareProof {
        account_id: proved.account_id,
        recovery_session: Zeroizing::new(proved.recovery_session),
        worker_origin: proved.sync_worker_url,
        recovery_ticket: proved.recovery_ticket.map(Zeroizing::new),
        access_ticket: proved.access_ticket.map(Zeroizing::new),
    })
}

/// Replace an account's email login or authenticator using `recovery_session` (Contracts v1.4).
pub fn bind_email_with_recovery(
    http: &dyn Http,
    recovery_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<Account, Failure> {
    let req = client::bind_email_with_recovery_request(
        recovery_session,
        email,
        account_password,
        totp_seed,
    )
    .map_err(account_refused)?;
    let (status, body) = Post(http)
        .post(&req)
        .map_err(|_| Failure::new("unreachable", "the server could not be reached"))?;
    let signed = client::read_sign_in(status, &body).map_err(account_refused)?;
    Ok(Account {
        account_id: signed.account_id,
        worker_origin: signed.sync_worker_url,
        ticket: Zeroizing::new(signed.access_ticket),
    })
}

/// Where this phone's files go.
pub struct Files<'a> {
    pub vault: &'a Path,
    pub state: &'a Path,
}

/// What the host keeps in its key store after this phone got in. The files are already written.
pub struct Enrolled {
    pub account_id: String,
    pub worker_origin: String,
    pub root_key: Zeroizing<Vec<u8>>,
    pub device_seeds: Zeroizing<[u8; 64]>,
    /// Present after recovery (R9): the freshly rotated `RPR1-` recovery code to show once.
    pub new_recovery_code: Option<Zeroizing<String>>,
}

pub(crate) fn worker(account: &Account) -> Result<&str, Failure> {
    let origin = account
        .worker_origin
        .as_deref()
        .ok_or(Failure::new("not_found", "this account has no vault yet"))?;
    let origin = origin.trim_end_matches('/');
    host_of(origin)?;
    Ok(origin)
}

/// The header the Worker serves, as a locked vault of this account.
fn served_vault(state: &SignInState, account_id: &str) -> Result<(Header, Vault), Failure> {
    let header = Header::from_value(&state.header).ok_or_else(answered)?;
    if !header.check(account_id) {
        return Err(Failure::new(
            "vault_format",
            "the header belongs to another account",
        ));
    }
    let vault = Vault::open_from_bytes(&header.to_file())?;
    Ok((header, vault))
}

fn served_state(http: &dyn Http, origin: &str, bearer: &str) -> Result<SignInState, Failure> {
    let value = call(
        http,
        "GET",
        &format!("{origin}/v2/auth/header"),
        Some(bearer),
        None,
    )?;
    serde_json::from_value(value).map_err(|_| answered())
}

/// Proves the password to the Worker and answers the short session it gives.
fn prove(
    http: &dyn Http,
    origin: &str,
    account: &Account,
    password: &str,
) -> Result<Zeroizing<String>, Failure> {
    let asked = call(
        http,
        "POST",
        &format!("{origin}/v2/auth/challenge"),
        Some(&account.ticket),
        Some(&json!({})),
    )?;
    let challenge = Challenge::parse(asked.to_string().as_bytes()).map_err(|_| answered())?;
    let keys = challenge
        .derive_keys(password, &account.account_id)
        .map_err(|_| Failure::internal("key derivation"))?;
    let target = WorkerTarget {
        account_id: &account.account_id,
        origin,
    };
    let reply = call(
        http,
        "POST",
        &format!("{origin}/v2/auth/prove"),
        None,
        Some(&challenge.prove_body(&keys, target)),
    )
    .map_err(|failure| match failure.detail {
        REFUSED => Failure::new("wrong_password", "that is not your master password"),
        _ => failure,
    })?;
    let session = parse_session(reply.to_string().as_bytes()).map_err(|_| answered())?;
    Ok(Zeroizing::new(session.session))
}

/// Enrols this phone with the unlocked `vault` and writes its two files.
/// When `updated_recovery_wraps` is provided (recovery), publishes the new signed header and rotated recovery wraps
/// immediately using this newly enrolled device's session so the old recovery code stops working on the Worker at once.
fn enrol(
    http: &dyn Http,
    origin: &str,
    bearer: &str,
    state: &SignInState,
    vault: &mut Vault,
    files: &Files<'_>,
    updated_recovery_wraps: Option<(Value, Vec<Value>, Zeroizing<String>)>,
) -> Result<(Enrolled, DeviceKeys), Failure> {
    let mut seeds = Zeroizing::new([0u8; 64]);
    getrandom::fill(&mut seeds[..]).map_err(|_| Failure::internal("random source"))?;
    let keys = phone::device_keys(&seeds)?;
    let entry = sign_in_browser(state, vault, &keys).map_err(|_| {
        Failure::new(
            "caller_refused",
            "the account's device list does not allow this password to enrol",
        )
    })?;
    let account_id = vault.account().to_string();
    let root = state.roster.first().ok_or_else(answered)?.device.clone();
    let internal = |_| Failure::internal("sync client");
    let joined = SyncClient::join(
        &account_id,
        phone::device_keys(&seeds)?,
        root,
        Config::default(),
    )
    .map_err(internal)?;
    let mut snapshot = joined.snapshot();
    snapshot.roster = state.roster.clone();
    snapshot.roster.push(entry.clone());
    let mut client = SyncClient::restore(
        &account_id,
        phone::device_keys(&seeds)?,
        Config::default(),
        &snapshot,
    )
    .map_err(internal)?;
    // Records which version of the header this device holds, so a later one is taken and an older one is not.
    let record = serde_json::from_value::<SignedHeader>(state.record.clone()).ok();
    let header_action = client
        .sync_header(vault, record.as_ref())
        .map_err(|_| Failure::new("caller_refused", "the vault header was not accepted"))?;
    phone::refuse_existing(files.vault)?;
    call(
        http,
        "POST",
        &format!("{origin}/v2/auth/enroll"),
        Some(bearer),
        Some(&enroll_body(&entry)),
    )?;
    let mut new_recovery_code = None;
    if let Some((code_wrap_val, wraps, fresh_code)) = updated_recovery_wraps {
        let post = |path: &str, body: Vec<u8>| -> Option<Vec<u8>> {
            let value: Value = serde_json::from_slice(&body).ok()?;
            let (status, answer) = http
                .send("POST", &format!("{origin}{path}"), None, Some(&value))
                .ok()?;
            (200..=299)
                .contains(&status)
                .then(|| answer.to_string().into_bytes())
        };
        let (device_token, _) =
            device_sign_in(&post, origin, &account_id, &keys).ok_or_else(|| {
                Failure::new("caller_refused", "the new device could not open a session")
            })?;
        let publish = header_action
            .publish
            .ok_or_else(|| Failure::internal("no updated header to publish"))?;
        let mut header = Header::from_value(&publish.header)
            .ok_or_else(|| Failure::internal("the vault header could not be made"))?;
        header.recovery_wrap = Some(code_wrap_val);
        let signed = serde_json::to_value(&publish)
            .map_err(|_| Failure::internal("the signed header could not be encoded"))?;
        call(
            http,
            "POST",
            &format!("{origin}/v2/auth/header"),
            Some(&device_token),
            Some(&header_body(&header.to_value(), &wraps, &signed)),
        )?;
        published(vault, &publish)
            .map_err(|_| Failure::internal("the published header could not be marked"))?;
        new_recovery_code = Some(fresh_code);
    }
    let sync_state = Mirror::new(client, Some(AGENT_COLLECTION))
        .save(phone::STATE_FORMAT)
        .map_err(|_| Failure::internal("sync state"))?;
    let bytes = vault.to_bytes()?;
    let root_key = Zeroizing::new(vault.export_root_key()?.expose().to_vec());
    phone::write_new(files.vault, files.state, &bytes, &sync_state)?;
    Ok((
        Enrolled {
            account_id,
            worker_origin: origin.to_string(),
            root_key,
            device_seeds: seeds,
            new_recovery_code,
        },
        keys,
    ))
}

/// Level 2: the master password gets this phone in.
pub fn sign_in(
    http: &dyn Http,
    account: &Account,
    master_password: &str,
    files: &Files<'_>,
) -> Result<Enrolled, Failure> {
    phone::refuse_existing(files.vault)?;
    let origin = worker(account)?;
    let proved = prove(http, origin, account, master_password)?;
    let state = served_state(http, origin, &proved)?;
    let (_, mut vault) = served_vault(&state, &account.account_id)?;
    vault.unlock(master_password)?;
    Ok(enrol(http, origin, &proved, &state, &mut vault, files, None)?.0)
}

/// Whether [`recover`] reads `code` as a recovery code, by the same parser. The format has no checksum, so this cannot
/// tell a mistyped code of the right form from the right one.
pub fn is_recovery_code(code: &str) -> bool {
    recovery::canonicalize(code).is_ok()
}

/// A forgotten master password (Contracts 1.2 + R9):
/// 1. `GET /v2/auth/header` behind `recovery_ticket` fetches `{recovery_wraps, nonce, expires_at}`.
/// 2. The recovery code opens the matching `Code` wrap to recover the root key and derive `sign_in_device_keys`.
/// 3. `POST /v2/auth/recover` proves possession of that key and returns the full `SignInState` plus a second nonce.
/// 4. `POST /v2/auth/rotate` replaces the proof key with a signature by that same key over the rotate transcript.
/// 5. A fresh `RPR1-` recovery code is generated and wrapped, this phone is enrolled, and the new header + rotated
///    recovery wraps are published immediately so the used code stops working at once.
pub fn recover(
    http: &dyn Http,
    account: &Account,
    recovery_ticket: &str,
    recovery_code: &str,
    new_password: &str,
    files: &Files<'_>,
) -> Result<Enrolled, Failure> {
    phone::refuse_existing(files.vault)?;
    let origin = worker(account)?;
    let target = WorkerTarget {
        account_id: &account.account_id,
        origin,
    };

    // 1. Recovery ticket alone returns only `{recovery_wraps, nonce, expires_at}`.
    let challenge_val = call(
        http,
        "GET",
        &format!("{origin}/v2/auth/header"),
        Some(recovery_ticket),
        None,
    )?;
    let challenge =
        RecoveryChallenge::parse(challenge_val.to_string().as_bytes()).map_err(|_| answered())?;
    let code = recovery::canonicalize(recovery_code)
        .map_err(|_| Failure::malformed("that is not a recovery code"))?;

    // 2. Unwrap the root key from the `Code` recovery wrap before the vault header is fetched.
    let mut found_code_wrap = false;
    let mut opened_root = None;
    for raw in &challenge.recovery_wraps {
        let Ok(wrap) = serde_json::from_value::<RecoveryWrap>(raw.clone()) else {
            continue;
        };
        if wrap.method() != RecoveryMethod::Code {
            continue;
        }
        found_code_wrap = true;
        if let Ok(root) = wrap.open(&account.account_id, code.as_bytes()) {
            opened_root = Some(root);
            break;
        }
    }
    let root_key = match opened_root {
        Some(root) => root,
        None if found_code_wrap => {
            return Err(Failure::new(
                "unlock_failed",
                "that recovery code did not open the vault",
            ))
        }
        None => return Err(Failure::new("not_found", "no recovery code was set up")),
    };
    let signer = sign_in_device_keys(root_key.expose(), &account.account_id)
        .map_err(|_| Failure::internal("sign-in key"))?;

    // 3. Prove possession of the held key to obtain the full header, roster, wraps, and rotate nonce.
    let recovered_val = call(
        http,
        "POST",
        &format!("{origin}/v2/auth/recover"),
        Some(recovery_ticket),
        Some(&challenge.recover_body(&signer, target)),
    )?;
    let rotate_challenge =
        RecoveryChallenge::parse(recovered_val.to_string().as_bytes()).map_err(|_| answered())?;
    let state: SignInState = serde_json::from_value(recovered_val).map_err(|_| answered())?;
    let (_, mut vault) = served_vault(&state, &account.account_id)?;
    vault.unlock_with_root_key(root_key)?;

    // Mark the vault with the served header's version before the password changes, so the updated header
    // has a higher version and publishes cleanly.
    if let Ok(record) = serde_json::from_value::<SignedHeader>(state.record.clone()) {
        let mut reader = SyncClient::join(
            &account.account_id,
            DeviceKeys::generate().map_err(|_| Failure::internal("device keys"))?,
            state.roster.first().ok_or_else(answered)?.device.clone(),
            Config::default(),
        )
        .map_err(|_| Failure::internal("sync client"))?;
        let mut snapshot = reader.snapshot();
        snapshot.roster = state.roster.clone();
        reader = SyncClient::restore(
            &account.account_id,
            DeviceKeys::generate().map_err(|_| Failure::internal("device keys"))?,
            Config::default(),
            &snapshot,
        )
        .map_err(|_| answered())?;
        reader
            .sync_header(&mut vault, Some(&record))
            .map_err(|_| Failure::new("caller_refused", "the vault header was not accepted"))?;
    }

    // 4. Signed rotate over the 1.1 transcript with the second fresh nonce.
    let pending = vault.prepare_password_reset(new_password)?;
    let rotate_body = rotate_challenge
        .rotate_body(recovery_ticket, &signer, &pending, target)
        .map_err(|_| Failure::internal("rotate request"))?;
    call(
        http,
        "POST",
        &format!("{origin}/v2/auth/rotate"),
        None,
        Some(&rotate_body),
    )?;
    vault.commit_password(pending)?;

    // 5. Rotate the used recovery code (R9), preserving any non-Code wraps (such as a recovery passkey).
    let fresh_code =
        generate_recovery_code().map_err(|_| Failure::internal("recovery code generation"))?;
    let fresh_canonical = recovery::canonicalize(&fresh_code)
        .map_err(|_| Failure::internal("recovery code format"))?;
    let fresh_wrap = vault.recovery_wrap(RecoveryMethod::Code, fresh_canonical.as_bytes())?;
    // Sealed as the newest one: another device joins what the server holds with its own and keeps the newest.
    let root = vault.export_root_key()?;
    let next = state
        .recovery_wraps
        .iter()
        .filter_map(|served| recovery_wraps::verified(root.expose(), &account.account_id, served))
        .max();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let next = recovery_wraps::next_number(next, now);
    let fresh_wrap_val = serde_json::to_value(&fresh_wrap)
        .ok()
        .and_then(|wrap| recovery_wraps::stamp(root.expose(), &account.account_id, &wrap, next))
        .ok_or(Failure::internal("recovery wrap encoding"))?;
    let mut updated_wraps: Vec<Value> = state
        .recovery_wraps
        .iter()
        .filter(|raw| {
            serde_json::from_value::<RecoveryWrap>((*raw).clone())
                .map(|w| w.method() != RecoveryMethod::Code)
                .unwrap_or(true)
        })
        .cloned()
        .collect();
    updated_wraps.push(fresh_wrap_val.clone());

    let proved = prove(http, origin, account, new_password)?;
    let (enrolled, _) = enrol(
        http,
        origin,
        &proved,
        &state,
        &mut vault,
        files,
        Some((fresh_wrap_val, updated_wraps, fresh_code)),
    )?;
    Ok(enrolled)
}
