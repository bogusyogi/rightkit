//! Recovery lifecycle and backup in the engine: the access recovery code, the Emergency Kit view, the
//! stale-state check and the encrypted backup. Window-only methods, registered with the `vault.sync.*` ones.
//!
//! ```text
//! vault.recovery.kit                               -> {account, generation, root_device}
//! vault.recovery.status                            -> {account, state, code, offer, reasons, generation, ...}
//! vault.recovery.setup                             -> {code, generation, account, state_saved, show_once}
//! vault.recovery.rotate                            -> the same, a new code and a higher generation
//! vault.backup.export    {path, overwrite?}        -> {path, bytes, account, created_at, attachments_left_out}
//! vault.backup.restore   {path, password} -> {restored, account, generation, unlocked: false}
//! ```
//!
//! The access recovery code and its keys are [`crate::recovery`]. `<app>` below is `DriverConfig::format_prefix`.
//!
//! Registration (`POST /v2/recovery/register`, Bearer sync token) sends `{verifier, meta, generation}`. `meta` is the
//! vault's public header exactly as an enrollment bundle carries it (`Header::to_value`). The worker keeps the
//! verifier, never the code. Nothing in this module keeps the code: it is returned once and dropped.
//!
//! Local state, `<vault file>.recovery`, owner-only, written whole with an atomic replace:
//!
//! ```text
//! {"format": "<app>-recovery-state/1", "account", "generation", "registered": null | {"generation", "header", "at"},
//!  "pending": null | n}
//! ```
//!
//! * `generation`: the highest generation this device has issued or seen. It only goes up. A damaged file is refused,
//!   never reset, because a reset would let an older generation through.
//! * `registered`: what the worker last acknowledged, and the SHA-256 (hex) of the header it was sent with.
//! * `pending`: a registration was sent and its answer was not seen. Whether the worker changed is unknown, so the
//!   number is never reused and status says `recovery_stale` until a rotate settles it.
//!
//! The worker has no route a signed-in device can read the generation back from, so "the worker's generation" is the
//! one it last acknowledged. Stale means: this device's generation is above it, the header changed since it was sent
//! (a password change), or a registration is unconfirmed.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::http::{base64_decode, base64_encode};
use crate::recovery as shared_recovery;
use crate::recovery_wraps;
use rightkit_http::Request;
use rightkit_password_vault::attachment::FIELD_PREFIX;
use rightkit_password_vault::engine::{attachment_dir, VaultHandle};
use rightkit_password_vault::{Error as VaultError, RecoveryMethod, RecoveryWrap, Vault};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::header::{hex_encode, sha256, Header};
use super::relay::worker_code;
use super::{
    device_session, now_secs, refuse, text, with_vault, Fail, JobError, JobResult, SyncHost,
};

// ---- constants --------------------------------------------------------------------------------------------------

const REGISTER_PATH: &str = "/v2/recovery/register";
/// The longest answer read from the worker: `{"generation": n}`.
const MAX_REPLY_BYTES: usize = 64 * 1024;
/// A generation travels as a JSON number the worker checks with `Number.isSafeInteger`.
const MAX_GENERATION: u64 = (1 << 53) - 1;
/// How many times a registration the worker refused as `generation_regressed` is offered one generation higher.
const REGRESSION_RETRIES: u32 = 8;
/// The worker's `ACCOUNT` pattern allows 128 characters.
const MAX_ACCOUNT_BYTES: usize = 128;
const MAX_PATH_BYTES: usize = 4096;
const MAX_PASSWORD_BYTES: usize = 1024;
/// The largest backup file read back.
const MAX_BACKUP_BYTES: u64 = 256 * 1024 * 1024;

/// One slow operation at a time (register, export, restore): two of them would interleave their state writes.
static TURN: Mutex<()> = Mutex::new(());
/// The read-modify-write of the state file, held for that only.
static STATE: Mutex<()> = Mutex::new(());

// ---- the code (shared in crate::recovery, RP-C07) -------------------------------------------------

/// A fresh printed recovery code (`RPR1-XXXX-...`, 160 bits) from the shared recovery module.
fn new_code() -> Result<Zeroizing<String>, &'static str> {
    shared_recovery::generate_code().map_err(|_| "the recovery code could not be generated")
}

/// The verifier the worker keeps: the Ed25519 public key derived by `crate::recovery::RecoveryKeys`.
fn verifier_of(code: &str, account: &str) -> Result<String, &'static str> {
    let keys = shared_recovery::RecoveryKeys::derive(code, account)
        .map_err(|_| "the recovery key could not be derived")?;
    Ok(keys.verifier_hex())
}

/// An account id the recovery derivation and the worker both accept (`valid_id` in the web core, the worker's `ACCOUNT`).
fn check_account(account: &str) -> JobResult<()> {
    let ok = !account.is_empty()
        && account.len() <= MAX_ACCOUNT_BYTES
        && account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'));
    if ok {
        Ok(())
    } else {
        Err(refuse(
            "invalid",
            "this account id cannot be used for recovery",
        ))
    }
}

// ---- local state ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Registered {
    generation: u64,
    /// SHA-256 (hex) of the header the worker was sent.
    header: String,
    at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    account: String,
    generation: u64,
    registered: Option<Registered>,
    pending: Option<u64>,
    /// The root key sealed for the current recovery code, and for a recovery passkey. Sealed data.
    code_wrap: Option<Value>,
    passkey_wrap: Option<Value>,
}

impl State {
    fn fresh(account: &str) -> State {
        State {
            account: account.to_string(),
            generation: 0,
            registered: None,
            pending: None,
            code_wrap: None,
            passkey_wrap: None,
        }
    }

    /// The highest number any registration used or may have used.
    fn highest(&self) -> u64 {
        let registered = self.registered.as_ref().map_or(0, |r| r.generation);
        self.generation
            .max(registered)
            .max(self.pending.unwrap_or(0))
    }

    fn to_bytes(&self, format: &str) -> JobResult<Vec<u8>> {
        let registered = self
            .registered
            .as_ref()
            .map(|r| json!({ "generation": r.generation, "header": r.header, "at": r.at }));
        serde_json::to_vec(&json!({
            "format": format,
            "account": self.account,
            "generation": self.generation,
            "registered": registered,
            "pending": self.pending,
            "code_wrap": self.code_wrap,
            "passkey_wrap": self.passkey_wrap,
        }))
        .map_err(|_| refuse("state", "the recovery state could not be encoded"))
    }

    /// `None` when the file is damaged. A file for another account is no state for this one: a fresh start.
    fn parse(bytes: &[u8], format: &str, account: &str) -> Option<State> {
        let doc: Value = serde_json::from_slice(bytes).ok()?;
        (doc.get("format")?.as_str()? == format).then_some(())?;
        if doc.get("account")?.as_str()? != account {
            return Some(State::fresh(account));
        }
        let registered = match doc.get("registered") {
            None | Some(Value::Null) => None,
            Some(item) => Some(Registered {
                generation: item.get("generation")?.as_u64()?,
                header: item.get("header")?.as_str()?.to_string(),
                at: item.get("at")?.as_u64()?,
            }),
        };
        let pending = match doc.get("pending") {
            None | Some(Value::Null) => None,
            Some(n) => Some(n.as_u64()?),
        };
        let wrap = |name: &str| doc.get(name).filter(|v| !v.is_null()).cloned();
        Some(State {
            account: account.to_string(),
            generation: doc.get("generation")?.as_u64()?,
            registered,
            pending,
            code_wrap: wrap("code_wrap"),
            passkey_wrap: wrap("passkey_wrap"),
        })
    }
}

fn state_format(host: &SyncHost) -> String {
    format!("{}-recovery-state/1", host.format_prefix)
}

pub(super) fn backup_format(host: &SyncHost) -> String {
    format!("{}-backup/1", host.format_prefix)
}

fn state_path(host: &SyncHost) -> PathBuf {
    host.vault_path.with_extension("rkpv.recovery")
}

fn load_state(host: &SyncHost, account: &str) -> JobResult<State> {
    match std::fs::read(state_path(host)) {
        Ok(bytes) => State::parse(&bytes, &state_format(host), account).ok_or_else(|| {
            refuse(
                "state",
                "the recovery state file is damaged. It is kept as it is so no older generation is accepted; remove it only after checking the recovery code again",
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::fresh(account)),
        Err(e) => Err(refuse(
            "state",
            format!("the recovery state could not be read: {e}"),
        )),
    }
}

/// Reads the state, applies `change` and writes it back, under the state lock for that only.
fn update(host: &SyncHost, account: &str, change: impl FnOnce(&mut State)) -> JobResult<()> {
    let _guard = STATE
        .lock()
        .map_err(|_| refuse("state", "the recovery state is unavailable"))?;
    let mut state = load_state(host, account)?;
    change(&mut state);
    let bytes = state.to_bytes(&state_format(host))?;
    rightkit_fs::atomic::atomic_write_private(&state_path(host), &bytes).map_err(|e| {
        refuse(
            "state",
            format!("the recovery state could not be written: {e}"),
        )
    })
}

/// The reasons the worker's recovery state is behind this device. Empty when there is nothing to settle.
fn stale_reasons(state: &State, header_hash: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if let Some(registered) = &state.registered {
        if state.generation > registered.generation {
            reasons.push("generation");
        }
        if registered.header != header_hash {
            reasons.push("header");
        }
    }
    if state.pending.is_some() {
        reasons.push("unconfirmed");
    }
    reasons
}

// ---- the vault --------------------------------------------------------------------------------------------------

pub(super) struct Facts {
    pub(super) account: String,
    header: Header,
    /// `Vault::to_bytes`: sealed data only.
    file: Vec<u8>,
    unlocked: bool,
}

/// The vault's account, public header and file bytes, read under the vault lock for this call only.
pub(super) fn read_vault(host: &SyncHost) -> JobResult<Facts> {
    if !host.vault_path.exists() {
        return Err(refuse("no_vault", "there is no vault on this device"));
    }
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let (account, file, sealed, unlocked) = with_vault(&handle, |v| {
        let file = v.to_bytes()?;
        // Unlocked, the header carries the value a new device checks it with.
        let sealed = if v.is_unlocked() {
            v.skeleton_bytes()?
        } else {
            file.clone()
        };
        Ok((v.account().to_string(), file, sealed, v.is_unlocked()))
    })
    .map_err(Fail::into_job)?;
    let header = Header::from_file(&sealed)
        .filter(|h| h.vault_id == account)
        .ok_or_else(|| {
            refuse(
                "error",
                "this vault's file is not in a format recovery can use",
            )
        })?;
    Ok(Facts {
        account,
        header,
        file,
        unlocked,
    })
}

pub(super) fn require_unlocked(facts: &Facts) -> JobResult<()> {
    if facts.unlocked {
        Ok(())
    } else {
        Err(refuse("locked", "the vault is locked"))
    }
}

fn header_hash(header: &Header) -> String {
    hex_encode(&sha256(header.stable_value().to_string().as_bytes()))
}

fn flag(params: &Value, name: &str) -> JobResult<bool> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(refuse("invalid", format!("`{name}` must be true or false"))),
    }
}

// ---- the window methods -----------------------------------------------------------------------------------------

/// One of the recovery and backup methods. Run with no sync actor: they read the vault through its handle.
pub fn call(host: &Arc<SyncHost>, method: &str, params: &Value) -> JobResult<Value> {
    let slow = matches!(
        method,
        "vault.recovery.setup"
            | "vault.recovery.rotate"
            | "vault.recovery.reset"
            | "vault.backup.export"
            | "vault.backup.run"
            | "vault.backup.drill"
            | "vault.backup.restore"
    );
    let _turn = if slow {
        Some(
            TURN.lock()
                .map_err(|_| refuse("error", "recovery is unavailable"))?,
        )
    } else {
        None
    };
    match method {
        "vault.recovery.kit" => kit(host),
        "vault.recovery.status" => status(host),
        "vault.recovery.setup" => issue(host, Issue::Setup),
        "vault.recovery.rotate" => issue(host, Issue::Rotate),
        "vault.recovery.reset" => reset(host, params),
        "vault.recovery.passkey" => passkey(host, params),
        "vault.backup.export" => export(host, params),
        "vault.backup.restore" => restore(host, params),
        "vault.backup.drill" => drill(host, params),
        "vault.backup.configure" => super::backup::configure(host, params),
        "vault.backup.status" => Ok(super::backup::status(host)),
        "vault.backup.run" => super::backup::run(host),
        other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
    }
}

/// After `vault.change_password` succeeded: the password change is a generation step (D.9), and the header the worker
/// holds is now the old one. Best effort, because the call it follows has already happened; if the write fails the
/// header hash still marks the worker's state stale.
pub fn password_changed(host: &SyncHost) {
    let Some(handle) = host.vault_handle() else {
        return;
    };
    let Ok(account) = with_vault(&handle, |v| Ok(v.account().to_string())) else {
        return;
    };
    // Best effort: a state file that cannot be written leaves the generation as it was.
    let bumped = update(host, &account, |s| {
        s.generation = s.highest().saturating_add(1);
    });
    if bumped.is_err() {
        (host.notice)("the recovery state could not record the new generation");
    }
}

/// `vault.recovery.kit`: what a printed recovery sheet names beside the code.
fn kit(host: &Arc<SyncHost>) -> JobResult<Value> {
    let facts = read_vault(host)?;
    require_unlocked(&facts)?;
    let generation = load_state(host, &facts.account).map_or(0, |s| s.generation);
    Ok(json!({
        "account": facts.account,
        "generation": generation,
        // What a recovering browser pins, so the server cannot give it another account's device list. Null while sync is
        // off: print the sheet again once it is on.
        "root_device": host.status_value().get("root_device"),
    }))
}

/// `vault.recovery.status`: what this device knows about the recovery code. It asks the worker nothing.
fn status(host: &Arc<SyncHost>) -> JobResult<Value> {
    let facts = read_vault(host)?;
    let state = load_state(host, &facts.account)?;
    let reasons = stale_reasons(&state, &header_hash(&facts.header));
    let (kind, code, offer) = if state.registered.is_none() && state.pending.is_none() {
        ("not_set", "recovery_not_set", Some("setup"))
    } else if reasons.is_empty() {
        ("active", "ok", None)
    } else {
        ("stale", "recovery_stale", Some("rotate"))
    };
    Ok(json!({
        "account": facts.account,
        "state": kind,
        "code": code,
        "offer": offer,
        "reasons": reasons,
        "generation": state.generation,
        "registered_generation": state.registered.as_ref().map(|r| r.generation),
        "registered_at": state.registered.as_ref().map(|r| r.at),
        "configured": host.server_host().is_some(),
        "token_present": host.token_present(),
    }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Issue {
    Setup,
    Rotate,
}

/// `vault.recovery.setup` and `vault.recovery.rotate`: a new code, its verifier registered with the worker, the code
/// returned once. Nothing is returned that the worker did not acknowledge, and a registration whose answer was lost is
/// marked, never forgotten.
fn issue(host: &Arc<SyncHost>, kind: Issue) -> JobResult<Value> {
    let server = host.server_host().ok_or_else(|| {
        refuse(
            "not_configured",
            "set the sync server and token first: the worker keeps the verifier",
        )
    })?;
    let facts = read_vault(host)?;
    require_unlocked(&facts)?;
    check_account(&facts.account)?;
    let state = load_state(host, &facts.account)?;
    match kind {
        Issue::Setup if state.registered.is_some() => {
            return Err(refuse(
                "recovery_exists",
                "a recovery code is already set; rotate it to replace it",
            ))
        }
        Issue::Rotate if state.registered.is_none() && state.pending.is_none() => {
            return Err(refuse(
                "recovery_not_set",
                "no recovery code is set yet; set one up first",
            ))
        }
        _ => {}
    }
    if state.highest() >= MAX_GENERATION {
        return Err(refuse("state", "the recovery generation cannot go higher"));
    }
    let code = new_code().map_err(|m| refuse("error", m))?;
    let verifier = verifier_of(&code, &facts.account).map_err(|m| refuse("error", m))?;
    let hash = header_hash(&facts.header);

    // Marked before anything is sent: an answer that never arrives must not leave a number that could be used again.
    let mut chosen = 0u64;
    let mut before = None;
    update(host, &facts.account, |s| {
        before = s.pending;
        chosen = s.highest().saturating_add(1);
        s.pending = Some(chosen);
    })?;
    // The code's device first: a code the server accepts but no device list knows would recover nothing.
    match SyncHost::enroll_code(host, &code) {
        Some(Ok(())) => {}
        // It may have got as far as ending the old code's device: the mark stays, and status says to rotate.
        Some(Err((error, older))) => {
            let older = older || state.registered.is_some();
            return Err(old_code_note(error, older, "may have stopped working"));
        }
        None => {
            update(host, &facts.account, |s| {
                if s.pending == Some(chosen) {
                    s.pending = before;
                }
            })?;
            return Err(host.not_running());
        }
    }
    let (handle, canonical) = (
        host.vault_handle()
            .ok_or_else(|| refuse("locked", "the vault is locked"))?,
        shared_recovery::canonicalize(&code).map_err(super::sync_refusal)?,
    );
    let wrap = with_vault(&handle, |v| {
        Ok(v.recovery_wrap(RecoveryMethod::Code, canonical.as_bytes())?)
    })
    .map_err(Fail::into_job)?;
    let wrap = stamped_wrap(host, &handle, &facts.account, &wrap, 1)?;
    let mut registration = facts.header.clone();
    registration.recovery_wrap = Some(wrap.clone());
    let meta = registration.to_value();
    let direct = super::connect_server(host, &facts.account)?.map_or(Ok(None), |(_, direct)| {
        direct
            .recovery_register(&json!({ "verifier": verifier, "meta": meta, "generation": chosen }))
    });
    let registered = match direct {
        Ok(Some(accepted)) => Ok(accepted),
        Ok(None) => {
            let session = device_session(&host.store, &server, &facts.account).map_err(|m| {
                old_code_note(refuse("key_store", m), true, "has already stopped working")
            })?;
            register(&session, &verifier, &meta, chosen)
        }
        Err(_) => Err(refuse(
            UNSURE,
            "the sync server could not be reached; the recovery code may not have been set",
        )),
    };
    match registered {
        Ok(accepted) => {
            let saved = update(host, &facts.account, |s| {
                s.generation = s.generation.max(accepted);
                s.registered = Some(Registered {
                    generation: accepted,
                    header: hash,
                    at: now_secs(),
                });
                s.pending = None;
                s.code_wrap = Some(wrap.clone());
            })
            .is_ok();
            host.changed();
            Ok(json!({
                "code": code.as_str(),
                "generation": accepted,
                "account": facts.account,
                "state_saved": saved,
                "show_once": true,
            }))
        }
        Err(error) => {
            let error = old_code_note(error, true, "has already stopped working");
            // Only an answer that never came leaves the worker's state unknown; a refusal changed nothing.
            if error.code != UNSURE {
                // Best effort: if the state file cannot be written the pending marker stays and is retried.
                let cleared = update(host, &facts.account, |s| {
                    if s.pending == Some(chosen) {
                        s.pending = None;
                    }
                    // The old code's device is gone from the device list, so the old code no longer recovers.
                    s.registered = None;
                });
                if cleared.is_err() {
                    (host.notice)("the recovery state kept a pending registration marker");
                }
            }
            Err(error)
        }
    }
}

/// A replacement that failed after the device list was touched says what became of an older code, wherever it was made.
fn old_code_note(mut error: JobError, older: bool, became: &str) -> JobError {
    if older {
        error.message = format!(
            "{}. Any older recovery code {became}: make a new one",
            error.message
        );
    }
    error
}

// ---- forgotten password (R9) ------------------------------------------------------------------------------------

/// The wraps the server keeps for a browser that recovers: this device's joined with the newer ones `served`, which
/// it then holds too (`recovery_wraps`).
pub(super) fn published_wraps(
    host: &SyncHost,
    account: &str,
    root: &[u8; 32],
    served: &[Value],
) -> Vec<Value> {
    let Ok(state) = load_state(host, account) else {
        return Vec::new();
    };
    let join = |held: &Option<Value>, method| {
        recovery_wraps::merge(root, account, held.as_ref(), method, served)
    };
    let code = join(&state.code_wrap, RecoveryMethod::Code);
    let passkey = join(&state.passkey_wrap, RecoveryMethod::PasskeyPrf);
    let news = |new: &Option<Value>, old: &Option<Value>| new.is_some() && new != old;
    if news(&code, &state.code_wrap) || news(&passkey, &state.passkey_wrap) {
        // A state file that cannot be written leaves the join for the next pass.
        let _saved = update(host, account, |s| {
            s.code_wrap = code.clone().or_else(|| s.code_wrap.take());
            s.passkey_wrap = passkey.clone().or_else(|| s.passkey_wrap.take());
        });
    }
    code.into_iter().chain(passkey).collect()
}

/// `wrap` as this device holds and publishes it: stamped with the vault's root key, numbered at least `at_least` and
/// above the one of its method held here.
fn stamped_wrap(
    host: &SyncHost,
    handle: &VaultHandle,
    account: &str,
    wrap: &RecoveryWrap,
    at_least: u64,
) -> JobResult<Value> {
    let failed = || refuse("error", "the recovery wrap could not be encoded");
    let root =
        with_vault(handle, |v| Ok(v.export_root_key()?)).map_err(Fail::into_job)?;
    let held = load_state(host, account).ok().and_then(|s| match wrap.method() {
        RecoveryMethod::Code => s.code_wrap,
        RecoveryMethod::PasskeyPrf => s.passkey_wrap,
    });
    let next = held
        .and_then(|w| recovery_wraps::verified(root.expose(), account, &w))
        .map_or(1, |n| n.saturating_add(1));
    let value = serde_json::to_value(wrap).map_err(|_| failed())?;
    recovery_wraps::stamp(root.expose(), account, &value, next.max(at_least)).ok_or_else(failed)
}

fn hex_secret(text: &str) -> JobResult<Zeroizing<Vec<u8>>> {
    super::header::hex_decode(text)
        .map(Zeroizing::new)
        .ok_or_else(|| refuse("invalid", "the passkey output is not hex"))
}

/// `vault.recovery.passkey {prf}`: seal the root key for a recovery passkey's PRF output (hex). Needs the vault
/// unlocked; the wrap goes to the server with the header.
fn passkey(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let prf = hex_secret(text(params, "prf")?)?;
    let facts = read_vault(host)?;
    require_unlocked(&facts)?;
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let wrap = with_vault(&handle, |v| {
        Ok(v.recovery_wrap(RecoveryMethod::PasskeyPrf, &prf)?)
    })
    .map_err(Fail::into_job)?;
    let wrap = stamped_wrap(host, &handle, &facts.account, &wrap, now_secs())?;
    update(host, &facts.account, |s| s.passkey_wrap = Some(wrap))?;
    host.changed();
    Ok(json!({ "passkey_set": true }))
}

/// `vault.recovery.reset {new_password, recovery_ticket, code?, prf?}`: the forgotten password. The ticket is the
/// Cloudflare account proof (C4), checked by the server when it takes the new proof key; the vault is written only after
/// that. The unwrap is `code`, `prf`, or a vault opened by a device unlock and not by the password. A used recovery code is replaced
/// and the new one is returned once.
fn reset(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let new_password = Zeroizing::new(text(params, "new_password")?.to_string());
    let ticket = text(params, "recovery_ticket")?.to_string();
    if host.server_host().is_none() {
        return Err(refuse(
            "not_configured",
            "set the sync server first: it checks the account proof",
        ));
    }
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let facts = read_vault(host)?;
    let state = load_state(host, &facts.account)?;
    let given = |name: &str| params.get(name).and_then(Value::as_str);
    let unwrap = match (given("code"), given("prf")) {
        (Some(code), _) => {
            let canonical = shared_recovery::canonicalize(code).map_err(super::sync_refusal)?;
            Some((
                Zeroizing::new(canonical.as_bytes().to_vec()),
                state.code_wrap.clone(),
            ))
        }
        (None, Some(prf)) => Some((hex_secret(prf)?, state.passkey_wrap.clone())),
        (None, None) => None,
    };
    // With neither, the unwrap must have been a device unlock. A vault opened with the password changes its password
    // the ordinary way, which asks for the current one.
    if unwrap.is_none()
        && with_vault(&handle, |v| {
            Ok(v.master_keys().is_some() || v.password_change_pending())
        })
        .map_err(Fail::into_job)?
    {
        return Err(refuse(
            "unwrap_needed",
            "unlock with this device's biometrics, or give the recovery code or passkey",
        ));
    }
    if let Some((secret, wrap)) = unwrap {
        let wrap: RecoveryWrap = wrap
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or_else(|| {
                refuse(
                    "recovery_not_set",
                    "this device has no recovery wrap of that kind",
                )
            })?;
        with_vault(&handle, |v| Ok(v.unlock_with_recovery(&secret, &wrap)))
            .map_err(Fail::into_job)?
            .map_err(|e| match e {
                VaultError::UnlockFailed => refuse(
                    "unlock_failed",
                    "that recovery code or passkey does not open this vault",
                ),
                other => refuse("invalid", other.to_string()),
            })?;
    }
    // An earlier unconfirmed change is settled first, so this one does not overwrite the only record of it.
    with_vault(&handle, |v| Ok(super::settle_before_change(host, v))).map_err(Fail::into_job)??;
    let pending = with_vault(&handle, |v| Ok(v.prepare_password_reset(&new_password)?))
        .map_err(Fail::into_job)?;
    let (_, server) = super::connect_server(host, &facts.account)?
        .ok_or_else(|| refuse("not_configured", "set the sync server first"))?;
    // Contracts 1.2: the ticket alone rotates nothing. This enrolled device signs with its own key.
    let refused = || {
        refuse(
            "server_refused",
            "the sync server did not accept the account proof; the password was not changed",
        )
    };
    let name = host.server_host().ok_or_else(refused)?;
    let origin = format!("https://{name}");
    let challenge = server
        .auth_recovery_challenge(&ticket)
        .map_err(|_| refused())?
        .ok_or_else(refused)?;
    let keys = super::device_keys(&host.store).map_err(|m| refuse("key_store", m))?;
    let challenge =
        crate::worker_auth::RecoveryChallenge::parse(&challenge).map_err(super::sync_refusal)?;
    let body = challenge
        .rotate_body(
            &ticket,
            &keys,
            &pending,
            crate::worker_auth::WorkerTarget {
                account_id: &facts.account,
                origin: &origin,
            },
        )
        .map_err(super::sync_refusal)?;
    // Recorded before the Worker is told: an answer that does not arrive leaves the new password able to open it.
    with_vault(&handle, |v| {
        Ok(v.record_password_change(&pending, super::now_secs())?)
    })
    .map_err(Fail::into_job)?;
    let answer = server.auth_rotate(&body);
    if !matches!(answer, Ok(true)) {
        let turned_down = matches!(
            answer,
            Ok(false) | Err(crate::transport::TransportError::Refused { .. })
        );
        let after = server.auth_challenge().ok().flatten();
        let settled = with_vault(&handle, |v| {
            let now = super::now_secs();
            Ok(super::settle_rotate(v, after.as_deref(), turned_down, now))
        })
        .map_err(Fail::into_job)?
        .map_err(super::sync_refusal)?;
        match settled {
            Some(true) => {}
            Some(false) => return Err(refused()),
            None => {
                return Err(refuse(
                    "offline",
                    "the password change is not confirmed: the sync server did not answer. Sync finishes it when it can be reached",
                ));
            }
        }
    }
    let mut pending = Some(pending);
    with_vault(&handle, |v| {
        if let Some(pending) = pending.take() {
            v.commit_password(pending)?;
        }
        Ok(())
    })
    .map_err(Fail::into_job)?;
    password_changed(host);
    SyncHost::ensure_started(host);
    let mut answer = json!({ "reset": true });
    if state.registered.is_some() {
        let replaced = issue(host, Issue::Rotate);
        if let Some(map) = answer.as_object_mut() {
            match replaced {
                Ok(code) => map.insert("recovery".into(), code),
                Err(error) => map.insert("recovery_error".into(), json!(error.message)),
            };
        }
    }
    Ok(answer)
}

// ---- the worker -------------------------------------------------------------------------------------------------

/// The error code of a request whose outcome the worker alone knows.
const UNSURE: &str = "offline";

enum Posted {
    Accepted(u64),
    /// `409 generation_regressed`: the worker holds a higher generation than the one offered.
    Regressed,
}

fn post_register(session: &crate::http::DeviceSession, body: &Value) -> JobResult<Posted> {
    let payload = serde_json::to_vec(body)
        .map_err(|_| refuse("error", "the registration could not be encoded"))?;
    let url = format!("{}{REGISTER_PATH}", session.base());
    let response = session
        .send(
            || {
                Request::post(&url)
                    .header("content-type", "application/json")
                    .body(payload.clone())
            },
            MAX_REPLY_BYTES,
        )
        .ok_or_else(|| {
            refuse(
                "auth",
                "this device has no sync token; store one in the sync settings",
            )
        })?
        .map_err(|_| {
            refuse(
                UNSURE,
                "the sync server could not be reached; the recovery code may not have been set",
            )
        })?;
    match response.status {
        200..=299 => {
            let accepted = serde_json::from_slice::<Value>(&response.body)
                .ok()
                .and_then(|doc| doc.get("generation").and_then(Value::as_u64));
            accepted.map(Posted::Accepted).ok_or_else(|| {
                refuse(
                    UNSURE,
                    "the sync server's answer was not understood; check the recovery status and rotate again",
                )
            })
        }
        409 if worker_code(&response.body) == "generation_regressed" => Ok(Posted::Regressed),
        401 | 403 => Err(refuse(
            "auth",
            "the sync server did not accept this device's sync token",
        )),
        429 | 500..=599 => Err(refuse(
            UNSURE,
            "the sync server is busy or down; try again in a moment",
        )),
        _ => Err(refuse(
            "server_refused",
            format!(
                "the sync server refused it: {}",
                worker_code(&response.body)
            ),
        )),
    }
}

/// Registers `verifier` and `header` at `start`, or at the next generations up when the worker answers
/// `generation_regressed` (a recovery elsewhere moved it past this device; an attempt it refuses changes nothing).
/// Answers the generation the worker acknowledged, never one below the one offered.
fn register(
    session: &crate::http::DeviceSession,
    verifier: &str,
    header: &Value,
    start: u64,
) -> JobResult<u64> {
    let mut generation = start;
    for _ in 0..=REGRESSION_RETRIES {
        let body = json!({ "verifier": verifier, "meta": header, "generation": generation });
        match post_register(session, &body)? {
            Posted::Accepted(acknowledged) if acknowledged >= generation => {
                return Ok(acknowledged)
            }
            Posted::Accepted(_) => return Err(refuse(
                UNSURE,
                "the sync server acknowledged an older generation than it was sent; rotate again",
            )),
            Posted::Regressed => {
                generation = generation
                    .checked_add(1)
                    .filter(|next| *next <= MAX_GENERATION)
                    .ok_or_else(|| refuse("state", "the recovery generation cannot go higher"))?;
            }
        }
    }
    Err(refuse(
        "recovery_server_newer",
        "the sync server holds a much newer recovery state than this device. Sync this device, then rotate again",
    ))
}

// ---- backup -----------------------------------------------------------------------------------------------------

/// The real path of an existing folder that is not the vault's own.
pub(super) fn outside_vault_folder(host: &SyncHost, folder: &Path) -> JobResult<PathBuf> {
    let folder = std::fs::canonicalize(folder)
        .ok()
        .filter(|f| f.is_dir())
        .ok_or_else(|| refuse("invalid", "the folder for the backup does not exist"))?;
    if let Some(vault_dir) = host
        .vault_path
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
    {
        if folder.starts_with(&vault_dir) {
            return Err(refuse(
                "invalid",
                "choose a folder outside this app's own data",
            ));
        }
    }
    Ok(folder)
}

/// A path the person chose, made safe to write: absolute, in an existing folder, not inside the folder that holds the
/// vault and its state files, and not an existing file unless `overwrite`.
fn backup_target(host: &SyncHost, given: &str, overwrite: bool) -> JobResult<PathBuf> {
    let path = PathBuf::from(given.trim());
    if given.len() > MAX_PATH_BYTES || !path.is_absolute() {
        return Err(refuse("invalid", "the backup path must be a full path"));
    }
    let name = path
        .file_name()
        .ok_or_else(|| refuse("invalid", "the backup path names no file"))?;
    let folder = path
        .parent()
        .ok_or_else(|| refuse("invalid", "the backup path names no folder"))?;
    let folder = outside_vault_folder(host, folder)?;
    let target = folder.join(name);
    match std::fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() => Err(refuse("invalid", "that path is a folder")),
        Ok(_) if !overwrite => Err(refuse(
            "exists",
            "a file is already there; choose another name",
        )),
        Ok(_) => Ok(target),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(e) => Err(refuse(
            "invalid",
            format!("the backup path could not be checked: {e}"),
        )),
    }
}

/// `vault.backup.export {path, overwrite?}`: the vault file's sealed bytes and its public header in one owner-only file.
/// It opens only with the password and the Secret Key; neither is in it. Attached files are not in it either:
/// `attachments_left_out` counts them, and `vault.backup.run` is the backup that copies them.
///
/// ```text
/// {"format": "<app>-backup/1", "account", "created_at", "generation",
///  "header": {HeaderWire}, "vault": base64(Vault::to_bytes)}
/// ```
fn export(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let facts = read_vault(host)?;
    require_unlocked(&facts)?;
    let given = text(params, "path")?.trim();
    let target = backup_target(host, given, flag(params, "overwrite")?)?;
    let created_at = now_secs();
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("locked", "the vault is locked"))?;
    let left_out = with_vault(&handle, |v| {
        let trashed = v.trashed()?;
        Ok(v.list()?
            .iter()
            .chain(trashed.iter().map(|item| &item.summary))
            .flat_map(|item| &item.secret_fields)
            .filter(|field| field.starts_with(FIELD_PREFIX))
            .count())
    })
    .map_err(Fail::into_job)?;
    let bytes = backup_document(host, &facts, created_at)?;
    rightkit_fs::atomic::atomic_write_private(&target, &bytes)
        .map_err(|e| refuse("backup", format!("the backup could not be written: {e}")))?;
    Ok(json!({
        "path": given,
        "bytes": bytes.len(),
        "account": facts.account,
        "created_at": created_at,
        "attachments_left_out": left_out,
    }))
}

pub(super) fn backup_document(
    host: &SyncHost,
    facts: &Facts,
    created_at: u64,
) -> JobResult<Vec<u8>> {
    let generation = load_state(host, &facts.account).map_or(0, |s| s.generation);
    serde_json::to_vec(&json!({
        "format": backup_format(host),
        "account": facts.account,
        "created_at": created_at,
        "generation": generation,
        "header": facts.header.to_value(),
        "vault": base64_encode(&facts.file),
    }))
    .map_err(|_| refuse("error", "the backup could not be encoded"))
}

pub(super) struct Backup {
    account: String,
    generation: u64,
    header: Value,
    pub(super) file: Vec<u8>,
}

pub(super) fn parse_backup(bytes: &[u8], format: &str) -> Option<Backup> {
    let doc: Value = serde_json::from_slice(bytes).ok()?;
    let map = doc.as_object()?;
    (map.get("format")?.as_str()? == format).then_some(())?;
    Some(Backup {
        account: map.get("account")?.as_str()?.to_string(),
        generation: map.get("generation")?.as_u64()?,
        header: map.get("header")?.clone(),
        file: base64_decode(map.get("vault")?.as_str()?)?,
    })
}

fn restore_refusal(error: VaultError) -> JobError {
    match error {
        VaultError::UnlockFailed => refuse("unlock_failed", "the password is not right"),
        other => refuse("invalid", other.to_string()),
    }
}

/// A backup opened in memory with the owner's password.
struct OpenedBackup {
    backup: Backup,
    /// Unlocked.
    vault: Vault,
    file: Vec<u8>,
    source: PathBuf,
}

/// A wrong password, or a file that was altered, is refused here, before anything is written.
fn open_backup(host: &SyncHost, params: &Value) -> JobResult<OpenedBackup> {
    let password = Zeroizing::new(text(params, "password")?.to_string());
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return Err(refuse("invalid", "the password is empty or too long"));
    }
    let source = PathBuf::from(text(params, "path")?.trim());
    if !source.is_absolute() {
        return Err(refuse("invalid", "the backup path must be a full path"));
    }
    let size = std::fs::metadata(&source)
        .map_err(|e| refuse("invalid", format!("the backup could not be read: {e}")))?
        .len();
    if size > MAX_BACKUP_BYTES {
        return Err(refuse("invalid", "that file is too large to be a backup"));
    }
    let bytes = std::fs::read(&source)
        .map_err(|e| refuse("invalid", format!("the backup could not be read: {e}")))?;
    let backup = parse_backup(&bytes, &backup_format(host))
        .ok_or_else(|| refuse("invalid", "that file is not a backup of this app"))?;
    check_account(&backup.account)?;

    let mut vault = Vault::open_from_bytes(&backup.file).map_err(restore_refusal)?;
    if vault.account() != backup.account {
        return Err(refuse(
            "invalid",
            "the backup's account does not match its vault",
        ));
    }
    vault.unlock(&password).map_err(restore_refusal)?;
    let file = vault.to_bytes().map_err(restore_refusal)?;
    let sound = Header::from_file(&file).is_some_and(|h| {
        h.vault_id == backup.account
            && Header::from_value(&backup.header)
                .is_some_and(|b| b.stable_value() == h.stable_value())
    });
    if !sound {
        return Err(refuse(
            "invalid",
            "the backup's header does not match its vault",
        ));
    }
    Ok(OpenedBackup {
        backup,
        vault,
        file,
        source,
    })
}

/// `vault.backup.drill {path, password}`: everything a restore does except writing.
fn drill(host: &SyncHost, params: &Value) -> JobResult<Value> {
    let opened = open_backup(host, params)?;
    let files = attached_files(&opened);
    let contents = super::backup::inspect(&opened.vault, &files)?;
    super::backup::drilled(host, &contents)
}

fn attached_files(opened: &OpenedBackup) -> PathBuf {
    let folder = opened.source.parent().unwrap_or(Path::new(""));
    super::backup::files_folder(folder, &opened.backup.account)
}

/// `vault.backup.restore {path, password}`: into an empty vault slot only. The backup is opened in
/// memory first, so a wrong password, or a file that was altered, writes nothing. The vault file goes last, which is what makes the vault exist. The vault stays locked: the
/// person unlocks it with the password.
///
/// Sync is off afterwards. Sync state left from the vault that was here before describes newer items than the backup
/// has, and would report each of them to the other devices as deleted. It is renamed, not read; the device key it
/// belonged to and the server's address are forgotten, so this device can only come back to the account as a new one.
fn restore(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let vault_exists = || {
        refuse(
            "vault_exists",
            "this device already has a vault; a backup is restored only into an empty one",
        )
    };
    if host.vault_path.exists() {
        return Err(vault_exists());
    }
    let opened = open_backup(host, params)?;
    let files = attached_files(&opened);
    let OpenedBackup {
        backup,
        mut vault,
        file,
        ..
    } = opened;
    vault.lock();

    if host.vault_path.exists() {
        return Err(vault_exists());
    }
    host.reconcile_interrupted_install()?;
    // Stage the native vault and copy immutable content-addressed attachments before mutating
    // sync state, recovery state, or the OS credential store.
    if let Some(dir) = host.vault_path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|e| refuse("state", e.to_string()))?;
    }
    let prepared = host.prepare_native_restore(&file)?;
    super::backup::copy_files(&files, &attachment_dir(&host.vault_path)).map_err(|e| {
        refuse(
            "state",
            format!("the attached files were not restored: {e}"),
        )
    })?;
    host.stop_and_wait()?;
    // Set aside any pre-existing sync state before writing the restore install intent marker
    // so an interruption cannot cause prior sync state to be deleted.
    let set_aside = leave_sync(host)?;
    let rollback = |aside: &Option<PathBuf>| {
        if let Some(old_sync) = aside {
            if !host.snapshot_path.exists() {
                let _ = std::fs::rename(old_sync, &host.snapshot_path);
            }
        }
        host.clear_install_intent();
    };
    if let Err(err) = host.begin_install_intent("restore", &backup.account) {
        rollback(&set_aside);
        return Err(err);
    }
    if let Err(err) = update(host, &backup.account, |s| {
        s.generation = s.generation.max(backup.generation);
    }) {
        rollback(&set_aside);
        return Err(err);
    }
    if let Err(failure) = host.install_portable_vault(&file, prepared) {
        if !failure.uncertain_publish {
            rollback(&set_aside);
        }
        return Err(failure.error);
    }
    host.clear_install_intent();
    Ok(json!({
        "restored": true,
        "account": backup.account,
        "generation": backup.generation,
        "unlocked": false,
        "old_sync_state": set_aside,
    }))
}

/// Puts this device's sync state aside and forgets its identity. Returns where the state went, if there was one.
fn leave_sync(host: &SyncHost) -> JobResult<Option<PathBuf>> {
    let failed = |e: std::io::Error| {
        refuse(
            "state",
            format!("the old sync state could not be put aside: {e}"),
        )
    };
    let kept = if host.snapshot_path.exists() {
        let aside = host
            .vault_path
            .with_extension(format!("rkpv.sync-before-{}", now_secs()));
        if aside.exists() {
            return Err(refuse("state", "try again in a moment"));
        }
        std::fs::rename(&host.snapshot_path, &aside).map_err(failed)?;
        Some(aside)
    } else {
        None
    };
    super::travel::remove(&host.vault_path.with_extension("rkpv.files")).map_err(failed)?;
    super::travel::clear_marker(host)?;
    host.store
        .delete(super::DEVICE_KEY_ACCOUNT)
        .map_err(|e| refuse("key_store", e.to_string()))?;
    host.apply_host(None)?;
    host.publish(super::off_status(
        false,
        "not_configured",
        "sync is off since the backup was restored",
    ));
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: &str = "app-recovery-state/1";

    fn state(generation: u64, registered: Option<(u64, &str)>, pending: Option<u64>) -> State {
        State {
            account: "acct_test".to_string(),
            generation,
            registered: registered.map(|(g, h)| Registered {
                generation: g,
                header: h.to_string(),
                at: 7,
            }),
            pending,
            code_wrap: None,
            passkey_wrap: None,
        }
    }

    #[test]
    fn a_new_code_is_canonical_and_prints_in_groups() {
        let shown = new_code().unwrap();
        assert!(shown.starts_with(shared_recovery::CODE_PREFIX));
        assert_eq!(shown.split('-').count(), 9);
        assert!(shown.split('-').skip(1).all(|g| g.len() == 4));
        let canonical = shared_recovery::canonicalize(&shown).unwrap();
        assert_eq!(shown.replace('-', ""), canonical.as_str());
    }

    #[test]
    fn two_codes_differ() {
        assert_ne!(*new_code().unwrap(), *new_code().unwrap());
    }

    #[test]
    fn the_verifier_follows_the_code_and_the_account() {
        let code = "RPR10123456789ABCDEFGHJKMNPQRSTV";
        let one = verifier_of(code, "acct_one").unwrap();
        assert_eq!(one.len(), 64);
        assert_eq!(one, verifier_of(code, "acct_one").unwrap());
        assert_ne!(one, verifier_of(code, "acct_two").unwrap());
        assert_ne!(
            one,
            verifier_of("RPR10123456789ABCDEFGHJKMNPQRSTW", "acct_one").unwrap()
        );
    }

    #[test]
    fn accounts_the_worker_would_refuse_are_refused_here() {
        assert!(check_account("acct_abc-1.2:3").is_ok());
        assert!(check_account("").is_err());
        assert!(check_account("acct with space").is_err());
        assert!(check_account(&"a".repeat(MAX_ACCOUNT_BYTES + 1)).is_err());
    }

    #[test]
    fn state_round_trips() {
        let kept = state(5, Some((4, "abcd")), Some(6));
        let bytes = kept.to_bytes(FORMAT).unwrap();
        assert_eq!(State::parse(&bytes, FORMAT, "acct_test"), Some(kept));
        let bare = state(0, None, None);
        assert_eq!(
            State::parse(&bare.to_bytes(FORMAT).unwrap(), FORMAT, "acct_test"),
            Some(bare)
        );
    }

    #[test]
    fn a_damaged_state_is_refused_and_another_accounts_is_not_ours() {
        assert_eq!(State::parse(b"{", FORMAT, "acct_test"), None);
        assert_eq!(
            State::parse(br#"{"format":"x"}"#, FORMAT, "acct_test"),
            None
        );
        let torn = br#"{"format":"app-recovery-state/1","account":"acct_test"}"#;
        assert_eq!(State::parse(torn, FORMAT, "acct_test"), None);
        let other = state(9, Some((9, "h")), None).to_bytes(FORMAT).unwrap();
        assert_eq!(
            State::parse(&other, FORMAT, "acct_else"),
            Some(State::fresh("acct_else"))
        );
    }

    #[test]
    fn highest_counts_every_number_that_may_have_been_used() {
        assert_eq!(state(3, Some((2, "h")), Some(8)).highest(), 8);
        assert_eq!(state(3, Some((5, "h")), None).highest(), 5);
        assert_eq!(state(0, None, None).highest(), 0);
    }

    #[test]
    fn staleness_has_a_reason_for_each_transition() {
        assert!(stale_reasons(&state(1, Some((1, "h")), None), "h").is_empty());
        assert_eq!(
            stale_reasons(&state(2, Some((1, "h")), None), "h"),
            vec!["generation"]
        );
        assert_eq!(
            stale_reasons(&state(1, Some((1, "old")), None), "new"),
            vec!["header"]
        );
        assert_eq!(
            stale_reasons(&state(1, Some((1, "h")), Some(2)), "h"),
            vec!["unconfirmed"]
        );
        assert_eq!(
            stale_reasons(&state(0, None, Some(1)), "h"),
            vec!["unconfirmed"]
        );
        assert!(stale_reasons(&state(0, None, None), "h").is_empty());
    }

    #[test]
    fn a_backup_reads_back_and_refuses_other_files() {
        let envelope = json!({
            "format": "app-backup/1", "account": "acct_test", "created_at": 1, "generation": 4,
            "header": {"format": "x"}, "vault": base64_encode(b"sealed"),
        });
        let backup = parse_backup(envelope.to_string().as_bytes(), "app-backup/1").unwrap();
        assert_eq!(backup.account, "acct_test");
        assert_eq!(backup.generation, 4);
        assert_eq!(backup.file, b"sealed");
        assert!(parse_backup(br#"{"format":"other"}"#, "app-backup/1").is_none());
        assert!(parse_backup(b"not json", "app-backup/1").is_none());
    }
}
