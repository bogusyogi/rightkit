//! Agent access, engine side (RightPass W4-04 / W4-05): use, never read.
//!
//! The engine process runs the connector `Gateway` itself. No method in this module returns a secret to
//! any client. An agent asks for a typed action (`vault.agent.call`); the engine authorizes it with
//! `policy::authorize` on its own clock and its own grants, reads the one credential field out of the
//! unlocked vault inside this process, sends the request, and answers with the allow-listed, redacted
//! result and a receipt id. The credential is a `SecretString` that lives for one call, is never put in
//! a `Value`, a log, a receipt or an error, and is searched for by value (raw and percent-encoded) in
//! everything that leaves the module.
//!
//! # Methods
//!
//! Agent endpoint (`Channel::Agent`; the connection must say `hello` first and stay bound):
//!
//! | Method | Params | Answer |
//! | --- | --- | --- |
//! | `vault.agent.hello` | `{principal_id \| public_key, principal_token?, harness?, client?}` | `{principal_id, display_name, status, challenge}`; principals paired with a `public_key` sign every later request with `auth` (`wire`); principals without a `public_key` authenticate with `principal_token` |
//! | `vault.agent.services` | `{filter?}` | `{services: [{alias, connector, actions[], expires_at?}]}` |
//! | `vault.agent.call` | `{service, action, args?, task_id, idempotency_key?}` | `{status, request_id?, result?: {value, truncated, http_status}, receipt_id?, error_code?, expires_at?}` |
//! | `vault.agent.request` | `{service, operation, target?, task_id, reason, duration_seconds?}` (an agent-sent `plan` is ignored) | `{status, request_id?, receipt_id?, error_code?, expires_at?}` |
//! | `vault.agent.request.status` | `{request_id}` | `{status, request_id, expires_at?}` |
//! | `vault.agent.request.cancel` | `{request_id}` | `{status, request_id}` |
//! | `vault.agent.receipt` | `{receipt_id}` | receipt view (this principal's only) |
//! | `vault.agent.browser_login` | `{service, session, task_id, reason}` | `{status: "unavailable"}` |
//! | `vault.agent.ssh_sign` | `{key, request_id, task_id}` | `{status: "unavailable"}` |
//!
//! Window endpoint (`Channel::Window`; a connection that ever said `hello` is refused here):
//!
//! | Method | Params | Answer |
//! | --- | --- | --- |
//! | `vault.agent.approvals` | | `{approvals: [{request_id, plan_hash, principal, service, connector, action, host, method, path, exact, once: {query, body, complete} or null, ...}]}`; an `ssh_sign` has `action` `login`, `signature` or `unknown_data` and `host` the verified host or the namespace |
//! | `vault.agent.decide` | `{request_id, decision: "approve"\|"deny", plan_hash (required to approve), duration_seconds?, uses?}` | `{request_id, status, expires_at?, uses?}` |
//! | `vault.agent.principals` | | `{principals: [...]}` |
//! | `vault.agent.pair` | `{display_name, harness, peer: {executable, user?}, aliases?: [{alias, connector, item_id, secret_field?}], ssh_keys?: [item_id], principal_id?, rotate_token?}` | `{principal_id, status, principal_token?}` |
//! | `vault.agent.revoke` | `{principal_id}` | `{principal_id, status, grants_removed}` |
//! | `vault.agent.receipts` | `{principal_id?, limit?}` | `{receipts: [...]}` |
//! | `vault.agent.grants` | | `{grants: [{principal_id, display_name, service, host, methods, paths, uses_left, expires_at, last_used_at, active}], halted}` (no grant ID, no secret) |
//! | `vault.agent.halt`, `vault.agent.resume` | | `{halted, stored}` (`stored: false`: a halt that a restart would lose, or a resume that did not happen) |
//!
//! `status` is one of `ok`, `approval_required`, `denied`, `unavailable`, `expired`, `invalid_request`,
//! `upstream_error`, `transport_failure`, `response_rejected`, `cancelled`, `unknown_outcome`. `error_code` is one of a
//! fixed set: `denied`, `rate_limited`, `too_many_pending`, `invalid`, `duplicate_key`, `key_reuse`, `expired`,
//! `secret_unavailable`, `upstream_error`, `transport`, `response_rejected`, `withheld`, `unavailable`,
//! `unknown_outcome`, `too_many_keys`, `repair_required`, `user_required`, `confirmed_per_call`. An unknown alias and an alias outside the
//! principal's pairing both answer `denied`.
//!
//! Refusals with a typed error (not an answer): `halted` (every agent method while the owner has halted access),
//! `collection_conflict` (a vault collection is named like the agent collection but not exactly), `user_required`
//! (a pairing without an OS user), `repair_required` (a stored pairing without an OS user; pair it again with one).
//!
//! # Owner halt
//!
//! [`AgentEngine::halt`] is the global kill switch. The host may call it, and the window reaches it with
//! `vault.agent.halt`, also while the vault is locked. A halt bumps the epoch (an in-flight call cannot read its
//! secret), clears live bindings, pending approvals and queued SSH waits, and refuses every agent method until
//! [`AgentEngine::resume`]. The flag is in memory at once and is written into the sealed state at the next write. A halt
//! while the vault is locked is also kept as the file `AgentConfig::halt_marker`, so a restart before the next unlock
//! stays halted. Without that file such a halt lasts only as long as the process, and `halt` answers `false`.
//!
//! # Confirmed on each use
//!
//! An action marked `owner_confirms_each_use` is never run by a grant. The call queues the exact request (URL and body
//! are shown to the owner); an approval lets that same request run once, within ten minutes. It is kept in memory only.
//!
//! # Idempotency keys
//!
//! A keyed call records `(principal, key)` as a hash (SHA-256 over the principal and the key, no parameters) with
//! its receipt, for 24 hours. When that record is pruned, by age or by the 400-record cap, 64 bits of its hash stay in
//! the sealed state for 30 days. A key is never run again in that time; use a new key for a new call.
//!
//! # Where state lives
//!
//! Persistent state is two sealed items of the vault itself, in one reserved collection
//! (`AGENT_COLLECTION`): a `Note` titled [`STATE_TITLE`] (principals, grants, idempotency keys) and a `Note`
//! titled [`RECEIPTS_TITLE`] (the receipts log, 1000 entries, 400 KiB or 90 days). The state also holds the owner's halt flag
//! and the pruned idempotency keys (format 2). Each holds its JSON in one
//! *secret* field named `state`, so `vault.list` and `vault.get` show only the field name, and every write
//! goes through `Vault::save`, so it is sealed under a fresh item key under the collection key under the
//! root key and written atomically with the rest of the vault file. Nothing is written while the vault is
//! locked, and the decrypted copy held here is dropped by [`AgentHook::on_lock`]. The pending-approval queue,
//! the connection bindings and the rate counters are memory only: a lock or a restart cancels queued
//! requests, as `04_Agent_Access.md` section 11 says.
//!
//! # Lock order
//!
//! Vault lock first, then this module's state lock, never the reverse. The network phase of a call holds
//! neither: the vault lock is taken for one `reveal` and released before a byte is sent.
//!
//! # SSH signing
//!
//! `vault.agent.ssh_sign` stays status-only (INTEGRATION-DECISIONS 4). Signing happens on the per-principal
//! SSH endpoints the host runs: [`AgentEngine::ssh_principals`] says which principals have one and
//! [`AgentEngine::ssh_signer`] is the `rightkit_vault_ssh::SshSigner` for one principal. A principal's keys are
//! the vault `SshKey` items the owner listed in `ssh_keys` when pairing; the signer lists and signs those and no
//! others. It reaches the vault through the [`VaultHandle`] the vault command set gave the hook
//! ([`AgentHook::attach_vault`]), never through a hook call's `VaultAccess`. A sign request is judged by the key's
//! own constraints; when the key says confirm, a pending entry (`ssh: true`, plan hash over principal, key, host
//! and the SHA-256 of the data, plus a fresh nonce) goes to the same queue the window decides on, and the signer
//! waits on a `Condvar` with no vault lock held. After the wait, the principal's pairing, the key, its policy and
//! the vault's lock state are checked again and the seed is read, used and zeroized in one critical section.
//! No signature leaves the engine without its receipt being written.
//!
//! # Identity
//!
//! A principal is paired by the owner's window with an OS peer expectation (an absolute executable path and
//! the user SID or uid it runs as; a pairing without a user is refused). `hello` binds the principal to the connection only if the host's
//! [`PeerCheck`](rightkit_password_vault::engine::PeerCheck) confirms the peer is that executable; the binding is
//! re-checked on every call, dropped
//! when the connection closes, when the vault locks and when the principal is revoked. No method takes a
//! principal: the principal is the connection's binding. The peer expectation names the program, not the
//! agent running it; see the open risks in INTEGRATION.md.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
mod grants;
mod system_ssh;

use grants::{
    destination_of, grant_from, matching_code, strike, Asked, GrantIssue, StoredApproval, Terms,
    UseKind, DEFAULT_GRANT_SECONDS, MAX_GRANT_SECONDS, SUSPEND_AFTER,
};
pub use grants::{FillRequest, FillSink};

use rightkit_vault_ssh::SystemAgent;
use std::ops::Deref;
use std::sync::Weak;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, JobError, JobResult, VaultAccess, VaultHandle, AGENT_COLLECTION,
    AGENT_METHODS, AGENT_WINDOW_METHODS,
};
use rightkit_password_vault::policy::{
    authorize, ApprovalMode, Decision, DenyReason, Grant, Operation, Principal, PrincipalStatus,
    PrincipalType,
};
use rightkit_password_vault::{Error as VaultError, ItemDraft, ItemKind, SecretString, Vault};
use rightkit_vault_connectors::{
    load_custom, CallRequest, ConnectorError, Gateway, Params, PolicyContext, ReceiptStatus,
    RequestPlan, SecretProvider, Transport,
};
use rightkit_vault_ssh::{
    decide as ssh_decide, fingerprint as ssh_fingerprint, public_blob_from_authorized_key,
    sha256 as ssh_sha256, sign_with, ApprovalOutcome, Decision as SshDecision, Identity,
    KeyConstraints, KeyEntry, Refusal, RequestKind, SignContext, Signature, SshSigner,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::owner_check::{Approval, OwnerCheck, OwnerRefusal, SystemOwnerCheck};
use crate::wire;
use rightkit_vault_connectors::proxy::Proxy;
use rightkit_vault_connectors::{HttpUpstream, Upstream};

/// Title of the sealed item that holds principals, grants and idempotency keys.
pub const STATE_TITLE: &str = "rightpass-agent-state";
/// Title of the sealed item that holds the receipts log.
pub const RECEIPTS_TITLE: &str = "rightpass-agent-receipts";

/// The sealed state format. 2 adds `halted`, `pruned_keys` and a grant's `last_used_at`; a version 1 state is
/// migrated in place by [`migrate`] and no grant record is dropped.
const FORMAT_VERSION: u32 = 2;
const POLICY_VERSION: u32 = 1;
/// The longest a minted token is left alive before it is revoked.
const TOKEN_LIFE_SECS: u64 = 15 * 60;

/// A pending request lives this long, in seconds.
const PENDING_TTL_SECS: u64 = 600;
/// A decided request stays readable to its agent this long.
const SETTLED_KEEP_SECS: u64 = 600;
const PENDING_PER_PRINCIPAL: usize = 8;
const PENDING_TOTAL: usize = 64;
/// `call` and `request` per principal per window.
const HEAVY_PER_WINDOW: usize = 30;
/// Every other agent method per principal per window.
const LIGHT_PER_WINDOW: usize = 240;
const RATE_WINDOW_SECS: u64 = 60;
const MAX_BINDINGS: usize = 64;
const MAX_PRINCIPALS: usize = 32;
const MAX_ALIASES: usize = 32;
const MAX_CUSTOM: usize = 64;
const MAX_ARGS: usize = 32;
const MAX_ARG_BYTES: usize = 32 * 1024;
const MAX_USES: u64 = 1000;
const GRANT_KEEP_SECS: u64 = 24 * 60 * 60;
const GRANT_MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const RECEIPT_CAP: usize = 1000;
/// Largest encoded receipts log. The oldest go first, so an agent that fills it cannot stop later writes.
const RECEIPT_LOG_BYTES: usize = 400 * 1024;
const RECEIPT_RETENTION_SECS: u64 = 90 * 24 * 60 * 60;
const IDEM_CAP: usize = 400;
const IDEM_RETENTION_SECS: u64 = 24 * 60 * 60;
/// Pruned keys kept over all principals, and by one of them, so one cannot use up the others' share. Full means a new
/// keyed call is refused (`too_many_keys`). At `TOMB_CHARS` each they leave room for the rest of the state item.
const TOMB_CAP: usize = 14_000;
const TOMB_PRINCIPAL_CAP: usize = 5_000;
/// A used key is refused for this many days. After that it is forgotten.
const TOMB_DAYS: u64 = 30;
/// One pruned key: 16 hex characters of its hash, then the day it was used as 4.
const TOMB_HASH_CHARS: usize = 16;
const TOMB_CHARS: usize = TOMB_HASH_CHARS + 4;
/// How long the policy treats a `call` as current, in seconds of the engine's clock.
const REQUEST_VALIDITY_SECS: u64 = 60;
/// An SSH sign approval waits this long for the owner, in seconds. Shorter than `PENDING_TTL_SECS`: a worker
/// of the host's endpoint is blocked meanwhile.
const SSH_APPROVAL_SECS: u64 = 120;
/// Most characters of a confirmed request's URL query or body that the owner is shown.
const SHOWN_CHARS: usize = 4_000;
/// The longest one `Condvar` wait: the owner's clock is re-read at least this often.
const SSH_WAIT_SLICE: Duration = Duration::from_millis(500);
/// SSH key items one principal may be paired to.
const MAX_SSH_KEYS: usize = 16;
/// The `SshKey` item fields the signer reads (`rightkit-vault-ssh/INTEGRATION.md` section 1).
const SSH_FIELD_PUBLIC: &str = "public_key";
const SSH_FIELD_COMMENT: &str = "comment";
const SSH_FIELD_EXPOSABLE: &str = "exposable";
const SSH_FIELD_CONSTRAINTS: &str = "constraints";
const SSH_SECRET_SEED: &str = "seed";

/// The engine's clock in Unix seconds. Injectable so a proof does not depend on the run time.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------------
// Small helpers. Every message is fixed text: nothing an agent sent, nothing a service answered and no
// secret is ever copied into an error.
// ---------------------------------------------------------------------------------------------------

fn refuse(code: &str, message: &str) -> JobError {
    JobError::new(code, message)
}

fn invalid() -> JobError {
    refuse("invalid", "a parameter is missing or not valid")
}

fn forbidden() -> JobError {
    refuse("forbidden", "this connection may not call that method")
}

fn denied() -> JobError {
    refuse("denied", "the request is denied")
}

fn ve(e: VaultError) -> JobError {
    match e {
        VaultError::Locked => refuse("locked", "the vault is locked"),
        VaultError::NotFound => refuse("no_vault", "there is no vault"),
        _ => refuse("vault_error", "the vault could not complete the request"),
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn random_hex(prefix: &str, bytes: usize) -> JobResult<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|_| refuse("random", "no randomness is available"))?;
    Ok(format!("{prefix}{}", hex(&buf)))
}

/// SHA-256 over length-prefixed parts, as lowercase hex.
fn sha_hex(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let bytes: &[u8] = digest.as_ref();
    hex(bytes)
}

fn token_digest(token: &str) -> String {
    sha_hex(&["rightpass-agent-token/1", token])
}

/// Whether `token` is the one `digest` was made from, in time that does not depend on where they differ.
fn token_matches(token: &str, digest: &str) -> bool {
    let found = token_digest(token);
    found.len() == digest.len()
        && found
            .bytes()
            .zip(digest.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// The token part of `hello`: the pairing's stored digest against what the caller sent.
fn check_token(digest: Option<&str>, token: Option<&str>) -> JobResult<()> {
    let Some(digest) = digest else {
        return Err(refuse(
            "re_pair_required",
            "this pairing has no capability token: pair it again",
        ));
    };
    let Some(token) = token else {
        return Err(refuse(
            "token_required",
            "hello needs the capability token the pairing issued",
        ));
    };
    if !token_matches(token, digest) {
        return Err(denied());
    }
    Ok(())
}

fn is_ident(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

fn is_target(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 512
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-' | '/' | '@'))
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Agent-supplied display text: no control, direction or invisible character, cut to `max` characters.
fn clean_text(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .take(max)
        .collect()
}

/// A name taken from agent input, made safe to store in a receipt (same rule as the gateway's).
fn sanitise(raw: &str) -> String {
    raw.chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '?'
            }
        })
        .collect()
}

fn valid_exe(exe: &str) -> bool {
    !exe.is_empty()
        && exe.len() <= 520
        && !exe.chars().any(char::is_control)
        && std::path::Path::new(exe).is_absolute()
}

fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 128
        && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

fn ident<'a>(params: &'a Value, key: &str, max: usize) -> JobResult<&'a str> {
    match text(params, key) {
        Some(value) if is_ident(value, max) => Ok(value),
        _ => Err(invalid()),
    }
}

fn opt_ident(params: &Value, key: &str, max: usize) -> JobResult<Option<String>> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) if is_ident(v, max) => Ok(Some(v.clone())),
        Some(_) => Err(invalid()),
    }
}

fn opt_u64(params: &Value, key: &str) -> JobResult<Option<u64>> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(invalid),
    }
}

/// `args` is flat: names `a-z 0-9 _`, values text, whole numbers or booleans. The connector's own
/// parameter kinds are the real check.
fn args_from(value: Option<&Value>) -> JobResult<Params> {
    let mut out = Params::new();
    let Some(value) = value else {
        return Ok(out);
    };
    if value.is_null() {
        return Ok(out);
    }
    let object = value.as_object().ok_or_else(invalid)?;
    if object.len() > MAX_ARGS {
        return Err(invalid());
    }
    for (name, value) in object {
        let rendered = match value {
            Value::String(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            _ => return Err(invalid()),
        };
        let name_ok = !name.is_empty()
            && name.len() <= 40
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !name_ok || rendered.len() > MAX_ARG_BYTES {
            return Err(invalid());
        }
        out.insert(name.clone(), rendered);
    }
    Ok(out)
}

fn percent_encode(secret: &str, upper: bool) -> String {
    let mut out = String::new();
    for b in secret.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if upper {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

/// The answer of `call`, `request` and the status methods. Absent fields are left out.
fn answer(
    status: &str,
    request_id: Option<&str>,
    receipt_id: Option<&str>,
    code: Option<&str>,
    expires_at: Option<u64>,
) -> Value {
    let mut out = Map::new();
    out.insert("status".into(), json!(status));
    if let Some(v) = request_id {
        out.insert("request_id".into(), json!(v));
    }
    if let Some(v) = receipt_id {
        out.insert("receipt_id".into(), json!(v));
    }
    if let Some(v) = code {
        out.insert("error_code".into(), json!(v));
    }
    if let Some(v) = expires_at {
        out.insert("expires_at".into(), json!(v));
    }
    Value::Object(out)
}

// ---------------------------------------------------------------------------------------------------
// Stored records. None of them holds a secret, a header, a body or a parameter value.
// ---------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RStatus {
    /// Recorded before the request is sent. Still open when the state is loaded only after a stop mid-call.
    Started,
    /// A `Started` receipt found open at a load: the call may or may not have reached the service. Never `Ok`.
    UnknownOutcome,
    Ok,
    ApprovalRequired,
    Denied,
    Expired,
    InvalidRequest,
    Unavailable,
    UpstreamError,
    TransportFailure,
    ResponseRejected,
}

impl RStatus {
    fn name(self) -> &'static str {
        match self {
            RStatus::Started => "started",
            RStatus::UnknownOutcome => "unknown_outcome",
            RStatus::Ok => "ok",
            RStatus::ApprovalRequired => "approval_required",
            RStatus::Denied => "denied",
            RStatus::Expired => "expired",
            RStatus::InvalidRequest => "invalid_request",
            RStatus::Unavailable => "unavailable",
            RStatus::UpstreamError => "upstream_error",
            RStatus::TransportFailure => "transport_failure",
            RStatus::ResponseRejected => "response_rejected",
        }
    }

    /// What an agent is told. A call that never reported back is an unknown outcome: never a failure, never a success.
    fn agent_name(self) -> &'static str {
        match self {
            RStatus::Started | RStatus::UnknownOutcome => "unknown_outcome",
            other => other.name(),
        }
    }

    fn from_receipt(status: ReceiptStatus) -> RStatus {
        match status {
            ReceiptStatus::Ok => RStatus::Ok,
            ReceiptStatus::ApprovalRequired => RStatus::ApprovalRequired,
            ReceiptStatus::Denied => RStatus::Denied,
            ReceiptStatus::Expired => RStatus::Expired,
            ReceiptStatus::InvalidRequest => RStatus::InvalidRequest,
            ReceiptStatus::Unavailable => RStatus::Unavailable,
            ReceiptStatus::UpstreamError => RStatus::UpstreamError,
            ReceiptStatus::TransportFailure => RStatus::TransportFailure,
            ReceiptStatus::ResponseRejected => RStatus::ResponseRejected,
        }
    }

    /// The fixed error code that goes with a non-ok status.
    fn code(self) -> Option<&'static str> {
        match self {
            RStatus::Ok | RStatus::ApprovalRequired => None,
            RStatus::Started | RStatus::UnknownOutcome => Some("unknown_outcome"),
            RStatus::TransportFailure => Some("transport"),
            RStatus::Denied => Some("denied"),
            RStatus::Expired => Some("expired"),
            RStatus::InvalidRequest => Some("invalid"),
            RStatus::Unavailable => Some("secret_unavailable"),
            RStatus::UpstreamError => Some("upstream_error"),
            RStatus::ResponseRejected => Some("response_rejected"),
        }
    }
}

/// What the owner paired the principal to: the program on the other end of the connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PeerExpectation {
    executable: String,
    #[serde(default)]
    user: Option<String>,
}

/// One alias the principal may name: the connector it reaches and the vault item that holds the credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AliasBinding {
    alias: String,
    connector: String,
    item_id: String,
    secret_field: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PrincipalRecord {
    id: String,
    display_name: String,
    harness: String,
    peer: PeerExpectation,
    status: PrincipalStatus,
    aliases: Vec<AliasBinding>,
    /// The agent's Ed25519 public key (`wire`). A principal without one is paired again before it uses a grant.
    #[serde(default)]
    public_key: Option<String>,
    /// Denials and unexpected destinations since it was paired. `SUSPEND_AFTER` of them suspend it.
    #[serde(default)]
    strikes: u32,
    /// Vault `SshKey` item ids this principal's SSH endpoint may list and sign with. An old record has none.
    #[serde(default)]
    ssh_keys: Vec<String>,
    paired_at: u64,
    #[serde(default)]
    revoked_at: Option<u64>,
    /// SHA-256 of the capability token `pair` issued; the token itself is never stored. A record written before
    /// tokens has none and cannot say hello until it is paired again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredGrant {
    grant: Grant,
    /// The alias the owner approved it for, for display.
    alias: String,
    plan_hash: String,
    created_at: u64,
    /// The last time a use of this grant reached the service (or failed after it was sent). Absent before format 2.
    #[serde(default)]
    last_used_at: Option<u64>,
    #[serde(default)]
    terms: Terms,
    /// What the agent said it was for.
    #[serde(default)]
    reason: String,
    #[serde(default)]
    approval: Option<StoredApproval>,
    /// The item's destination when the grant was made. A grant whose item points elsewhere now is void.
    #[serde(default)]
    destination: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IdemRecord {
    principal_id: String,
    /// SHA-256 of the principal and the key: the key itself is not stored.
    key_hash: String,
    plan_hash: String,
    receipt_id: String,
    at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Persisted {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    principals: Vec<PrincipalRecord>,
    #[serde(default)]
    grants: Vec<StoredGrant>,
    #[serde(default)]
    idempotency: Vec<IdemRecord>,
    /// The owner's global halt. Persisted so a restart stays halted.
    #[serde(default)]
    halted: bool,
    /// Keys used and pruned, by principal: `TOMB_CHARS` characters each, oldest first. A key here is never run again.
    #[serde(default)]
    pruned_keys: BTreeMap<String, String>,
    /// The owner switched the system SSH agent on. Sealed, so a marker file alone lists no key.
    #[serde(default)]
    system_ssh: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ReceiptLog {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    receipts: Vec<ReceiptRecord>,
}

/// One line of the audit trail. Identifiers, the exact target and an outcome category; never a grant
/// ID, a parameter value, a header, a body or a secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReceiptRecord {
    receipt_id: String,
    request_id: String,
    task_id: String,
    principal_id: String,
    service: String,
    connector: String,
    action: String,
    target: String,
    method: String,
    path: String,
    decision: Option<String>,
    status: RStatus,
    http_status: Option<u16>,
    at: u64,
    /// The chain value of the receipt before this one, and this one's: see `chain_of`.
    #[serde(default)]
    prev: String,
    #[serde(default)]
    chain: String,
}

// ---------------------------------------------------------------------------------------------------
// Memory-only state.
// ---------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReqState {
    Pending,
    Approved,
    Denied,
    Cancelled,
    Expired,
}

/// A request waiting for the owner. The plan is built by the engine from its own connector table, never
/// taken from the agent, and `plan_hash` binds the owner's approval to exactly that plan.
#[derive(Debug, Clone)]
struct Pending {
    request_id: String,
    principal_id: String,
    alias: String,
    resource_id: String,
    connector: String,
    action: String,
    host: String,
    method: String,
    path: String,
    /// True when `path` is the canonical path of one planned call; false when it is the action's template.
    exact: bool,
    claimed_target: Option<String>,
    reason: String,
    task_id: String,
    requested_seconds: Option<u64>,
    plan_hash: String,
    created_at: u64,
    expires_at: u64,
    state: ReqState,
    settled_at: u64,
    grant_expires_at: Option<u64>,
    /// The one request this approval releases, for an action confirmed on each use.
    once: Option<Box<Once>>,
    /// An SSH sign confirmation (`connector` "ssh", `resource_id` the key item): approving it makes no grant, it
    /// only releases the waiting signer.
    ssh: bool,
    /// A grant for `proxy`, `token`, `run` or `fill`. `None` for a connector call.
    asked: Option<Box<Asked>>,
    /// The grant the owner's approval made.
    grant_id: Option<String>,
    /// What an SSH prompt says, one checked or marked fact to a line, none cut.
    lines: Vec<String>,
    /// One write through a proxy, waiting for the owner.
    write: Option<Box<Write>>,
}

/// One connection that said hello: who it claims to be, what its requests are signed over and the last `seq`.
#[derive(Debug, Clone)]
struct Binding {
    principal: String,
    challenge: String,
    seq: u64,
}

/// A request that the owner confirms on its own. Approving it makes no grant.
#[derive(Debug, Clone)]
struct Write {
    query: String,
    body: String,
    content_type: String,
    /// Whether that is all of it, as the owner must see it to approve.
    complete: bool,
    spent: bool,
}

#[derive(Debug, Clone)]
struct Once {
    plan: RequestPlan,
    /// Set when the approved request was taken to be sent, so it runs once.
    spent: bool,
}

struct Deferred {
    receipt_id: String,
    status: RStatus,
    http_status: Option<u16>,
}

/// Who answers for the owner.
enum OwnerAnswer {
    Ask(Arc<dyn OwnerCheck>),
    Password(JobResult<bool>),
}

#[derive(Default)]
struct Hosts {
    owner: Option<Arc<dyn OwnerCheck>>,
    fill: Option<Arc<dyn FillSink>>,
    upstream: Option<Arc<dyn Upstream>>,
    trust_peer: bool,
    token_life: Option<Duration>,
}

#[derive(Default)]
struct Inner {
    loaded: bool,
    data: Persisted,
    receipts: Vec<ReceiptRecord>,
    collection: Option<String>,
    state_item: Option<String>,
    receipts_item: Option<String>,
    dirty_state: bool,
    dirty_receipts: bool,
    pending: Vec<Pending>,
    /// Connection id to the principal bound by `hello`.
    bindings: BTreeMap<u64, Binding>,
    rate: BTreeMap<String, VecDeque<u64>>,
    /// Receipt outcomes that could not be written (locked, disk): applied at the next write.
    deferred: Vec<Deferred>,
}

#[derive(Clone)]
struct PlanFacts {
    connector: String,
    action: String,
    host: String,
    method: String,
    path: String,
    exact: bool,
}

fn plan_hash(principal: &str, resource: &str, f: &PlanFacts) -> String {
    sha_hex(&[
        "rightpass-agent-plan/1",
        principal,
        resource,
        &f.connector,
        &f.action,
        &f.host,
        &f.method,
        &f.path,
        if f.exact { "exact" } else { "template" },
    ])
}

/// As `plan_hash`, over everything the request will send: its query and body too.
fn once_hash(principal: &str, resource: &str, f: &PlanFacts, plan: &RequestPlan) -> String {
    let mut hasher = Sha256::new();
    hasher.update(plan.body().unwrap_or_default());
    let body: [u8; 32] = hasher.finalize().into();
    sha_hex(&[
        "rightpass-agent-once/1",
        &plan_hash(principal, resource, f),
        plan.query(),
        &hex(&body),
    ])
}

/// Text for the owner's eyes, and whether it is all there: nothing cut and nothing invisible taken out.
fn shown(text: &str) -> (String, bool) {
    let clean = clean_text(text, SHOWN_CHARS);
    let whole = clean == text;
    (clean, whole)
}

/// The exact query and body of a one-time request as the owner sees them, and whether that is all of them.
fn shown_once(plan: &RequestPlan) -> (String, String, bool) {
    let (query, all_query) = shown(plan.query());
    let (body, all_body) = shown(&String::from_utf8_lossy(plan.body().unwrap_or_default()));
    (query, body, all_query && all_body)
}

fn rate_take(inner: &mut Inner, key: String, now: u64, max: usize) -> bool {
    let queue = inner.rate.entry(key).or_default();
    while queue
        .front()
        .is_some_and(|t| now.saturating_sub(*t) >= RATE_WINDOW_SECS)
    {
        queue.pop_front();
    }
    if queue.len() >= max {
        return false;
    }
    queue.push_back(now);
    true
}

fn sweep(inner: &mut Inner, now: u64) {
    for p in inner.pending.iter_mut() {
        if p.state == ReqState::Pending && now >= p.expires_at {
            p.state = ReqState::Expired;
            p.settled_at = now;
        }
    }
    inner.pending.retain(|p| {
        p.state == ReqState::Pending || now.saturating_sub(p.settled_at) < SETTLED_KEEP_SECS
    });
}

fn settle(
    inner: &mut Inner,
    request_id: &str,
    state: ReqState,
    now: u64,
    grant_expires_at: Option<u64>,
) {
    if let Some(p) = inner
        .pending
        .iter_mut()
        .find(|p| p.request_id == request_id)
    {
        p.state = state;
        p.settled_at = now;
        p.grant_expires_at = grant_expires_at;
    }
}

struct ReceiptSeed<'a> {
    principal_id: &'a str,
    request_id: &'a str,
    task_id: &'a str,
    service: &'a str,
    connector: &'a str,
    action: &'a str,
    target: &'a str,
    method: &'a str,
    path: &'a str,
    decision: Option<String>,
    status: RStatus,
}

fn add_receipt(inner: &mut Inner, now: u64, seed: ReceiptSeed<'_>) -> JobResult<String> {
    let receipt_id = random_hex("rc_", 16)?;
    inner.receipts.push(ReceiptRecord {
        receipt_id: receipt_id.clone(),
        request_id: clean_text(seed.request_id, 128),
        task_id: clean_text(seed.task_id, 128),
        principal_id: clean_text(seed.principal_id, 128),
        service: clean_text(seed.service, 64),
        connector: sanitise(seed.connector),
        action: sanitise(seed.action),
        target: clean_text(seed.target, 253),
        method: clean_text(seed.method, 16),
        path: clean_text(seed.path, 512),
        decision: seed.decision,
        status: seed.status,
        http_status: None,
        at: now,
        prev: inner
            .receipts
            .last()
            .map(|r| r.chain.clone())
            .unwrap_or_default(),
        chain: String::new(),
    });
    if let Some(r) = inner.receipts.last_mut() {
        r.chain = chain_of(r);
    }
    inner
        .receipts
        .retain(|r| now.saturating_sub(r.at) < RECEIPT_RETENTION_SECS);
    if inner.receipts.len() > RECEIPT_CAP {
        let excess = inner.receipts.len() - RECEIPT_CAP;
        inner.receipts.drain(0..excess);
    }
    inner.dirty_receipts = true;
    Ok(receipt_id)
}

/// A receipt's chain value: over the one before it and everything about it that never changes. The outcome
/// (`status`, `http_status`) is written after the fact and is not part of it.
fn chain_of(r: &ReceiptRecord) -> String {
    sha_hex(&[
        "receipt",
        &r.prev,
        &r.receipt_id,
        &r.request_id,
        &r.task_id,
        &r.principal_id,
        &r.service,
        &r.connector,
        &r.action,
        &r.target,
        &r.method,
        &r.path,
        r.decision.as_deref().unwrap_or(""),
        &r.at.to_string(),
    ])
}

/// Whether no receipt was changed, removed from the middle or moved. The oldest ones leave as the log fills, so the
/// first one kept is taken at its word; receipts written before there was a chain are passed over.
fn chain_holds(receipts: &[ReceiptRecord]) -> bool {
    let chained: Vec<&ReceiptRecord> = receipts.iter().skip_while(|r| r.chain.is_empty()).collect();
    chained.iter().all(|r| r.chain == chain_of(r))
        && chained.windows(2).all(|w| match w {
            [before, after] => after.prev == before.chain,
            _ => true,
        })
}

/// Drops the oldest receipts until the encoded log fits in one vault item.
fn trim_receipts(receipts: &mut Vec<ReceiptRecord>) {
    let mut room = RECEIPT_LOG_BYTES;
    let keep = receipts
        .iter()
        .rev()
        .take_while(|r| {
            let size = serde_json::to_vec(r).map_or(RECEIPT_LOG_BYTES, |v| v.len() + 1);
            let fits = size <= room;
            room = room.saturating_sub(size);
            fits
        })
        .count();
    receipts.drain(..receipts.len() - keep);
}

fn update_receipt(inner: &mut Inner, receipt_id: &str, status: RStatus, http_status: Option<u16>) {
    if let Some(r) = inner
        .receipts
        .iter_mut()
        .find(|r| r.receipt_id == receipt_id)
    {
        r.status = status;
        r.http_status = http_status;
        inner.dirty_receipts = true;
    }
}

fn decision_text(decision: &Decision) -> String {
    match decision {
        Decision::Allow { .. } => "allow".to_string(),
        Decision::ApprovalRequired => "approval_required".to_string(),
        Decision::Deny { reason } => {
            let name = serde_json::to_value(reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            format!("deny:{name}")
        }
    }
}

fn receipt_json(r: &ReceiptRecord, for_agent: bool) -> Value {
    json!({
        "receipt_id": r.receipt_id,
        "request_id": r.request_id,
        "task_id": r.task_id,
        "principal_id": r.principal_id,
        "service": r.service,
        "connector": r.connector,
        "action": r.action,
        "target": r.target,
        "method": r.method,
        "path": r.path,
        "decision": r.decision,
        "status": if for_agent { r.status.agent_name() } else { r.status.name() },
        "http_status": r.http_status,
        "at": r.at,
    })
}

// ---------------------------------------------------------------------------------------------------
// Persistence through the vault's own items.
// ---------------------------------------------------------------------------------------------------

fn corrupt() -> JobError {
    refuse(
        "agent_state",
        "the agent state could not be read; agent access is refused",
    )
}

/// A collection named like the agent collection but not exactly (case or surrounding spaces) would make `store`
/// fail later; it is refused here, by name only, before anything else is read.
fn lookalike_collection(names: &[(String, String)]) -> bool {
    let wanted = AGENT_COLLECTION.to_lowercase();
    names
        .iter()
        .any(|(_, name)| name.as_str() != AGENT_COLLECTION && name.trim().to_lowercase() == wanted)
}

/// Bring a loaded state up to `FORMAT_VERSION`. Format 1 lacks `halted`, `pruned_keys` and `last_used_at`; all three
/// default in serde, so the migration removes nothing: every principal, grant and key record is kept. Returns whether
/// the stored version changed, so the caller writes it back.
fn migrate(data: &mut Persisted) -> bool {
    if data.version >= FORMAT_VERSION {
        return false;
    }
    data.version = FORMAT_VERSION;
    true
}

/// A receipt still `started` at a load was open when the process stopped: its call may or may not have reached the
/// service. It becomes `unknown_outcome`, never `failed` and never `done`. Returns whether any changed.
fn recover_open_receipts(receipts: &mut [ReceiptRecord]) -> bool {
    let mut changed = false;
    for r in receipts.iter_mut() {
        if r.status == RStatus::Started {
            r.status = RStatus::UnknownOutcome;
            changed = true;
        }
    }
    changed
}

fn load(vault: &Vault, inner: &mut Inner) -> JobResult<()> {
    let names = vault.collection_names().map_err(ve)?;
    if lookalike_collection(&names) {
        return Err(refuse(
            "collection_conflict",
            "a vault collection is named like the agent collection but not exactly; rename it",
        ));
    }
    let collection = names
        .iter()
        .find(|(_, name)| name.as_str() == AGENT_COLLECTION)
        .map(|(id, _)| id.clone());
    let mut data = Persisted::default();
    let mut log = ReceiptLog::default();
    let mut state_item = None;
    let mut receipts_item = None;
    if let Some(col) = &collection {
        for item in vault.list().map_err(ve)? {
            if &item.collection != col {
                continue;
            }
            if item.title == STATE_TITLE {
                if state_item.is_some() {
                    return Err(corrupt());
                }
                let raw = vault.reveal(&item.id, "state").map_err(ve)?;
                data = serde_json::from_str(raw.expose()).map_err(|_| corrupt())?;
                if data.version > FORMAT_VERSION {
                    return Err(corrupt());
                }
                state_item = Some(item.id);
            } else if item.title == RECEIPTS_TITLE {
                if receipts_item.is_some() {
                    return Err(corrupt());
                }
                let raw = vault.reveal(&item.id, "state").map_err(ve)?;
                log = serde_json::from_str(raw.expose()).map_err(|_| corrupt())?;
                if log.version > FORMAT_VERSION {
                    return Err(corrupt());
                }
                receipts_item = Some(item.id);
            }
        }
    }
    // Both checks mark the loaded copy dirty, so the next write stores the migrated state and the recovered
    // receipts. Nothing is written by a load itself.
    let migrated = migrate(&mut data);
    if migrated && state_item.is_some() {
        inner.dirty_state = true;
    }
    if recover_open_receipts(&mut log.receipts) {
        inner.dirty_receipts = true;
    }
    inner.collection = collection;
    inner.state_item = state_item;
    inner.receipts_item = receipts_item;
    inner.data = data;
    inner.receipts = log.receipts;
    Ok(())
}

/// Write one sealed `Note` through `Vault::save`: a new revision under a fresh item key. The JSON is in a
/// secret field, so no summary shows it.
fn store(
    vault: &mut Vault,
    collection: &mut Option<String>,
    item: &mut Option<String>,
    title: &str,
    json: String,
    now: u64,
) -> JobResult<()> {
    let col = match collection {
        Some(id) => id.clone(),
        None => {
            let created = vault.add_collection(AGENT_COLLECTION).map_err(ve)?;
            *collection = Some(created.id.clone());
            created.id
        }
    };
    let mut secrets = BTreeMap::new();
    secrets.insert("state".to_string(), SecretString::new(json));
    let draft = ItemDraft {
        id: item.clone(),
        collection: col,
        kind: ItemKind::Note,
        title: title.to_string(),
        username: None,
        origins: Vec::new(),
        fields: BTreeMap::new(),
        secrets,
        meta: None,
        keep_history: false,
    };
    let saved = vault.save(draft, now).map_err(ve)?;
    *item = Some(saved.id);
    Ok(())
}

fn persist(vault: &mut Vault, inner: &mut Inner, now: u64) -> JobResult<()> {
    if inner.dirty_state {
        inner.data.version = FORMAT_VERSION;
        let json = serde_json::to_string(&inner.data)
            .map_err(|_| refuse("agent_state", "the agent state could not be written"))?;
        store(
            vault,
            &mut inner.collection,
            &mut inner.state_item,
            STATE_TITLE,
            json,
            now,
        )?;
        inner.dirty_state = false;
    }
    if inner.dirty_receipts {
        trim_receipts(&mut inner.receipts);
        let log = ReceiptLog {
            version: FORMAT_VERSION,
            receipts: inner.receipts.clone(),
        };
        let json = serde_json::to_string(&log)
            .map_err(|_| refuse("agent_state", "the receipts could not be written"))?;
        store(
            vault,
            &mut inner.collection,
            &mut inner.receipts_item,
            RECEIPTS_TITLE,
            json,
            now,
        )?;
        inner.dirty_receipts = false;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------
// The engine.
// ---------------------------------------------------------------------------------------------------

/// What the host gives the module: how connector requests are sent, the owner-approved custom connector
/// definitions (`load_custom` JSON, loaded by the host from its trusted store), and optionally a clock.
pub struct AgentConfig {
    pub transport: Arc<dyn Transport>,
    pub custom_connectors: Vec<String>,
    pub clock: Option<Clock>,
    /// An absolute path beside the vault for the halt marker: an empty file that exists while a halt is in force.
    pub halt_marker: Option<PathBuf>,
}

/// The engine. It is shared with the proxies it starts, which is why its state sits behind one `Arc`.
pub struct AgentEngine(Arc<Core>);

impl Deref for AgentEngine {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.0
    }
}

/// The state of [`AgentEngine`]; its public methods are called on the engine.
pub struct Core {
    /// What the host set after construction.
    hosts: Mutex<Hosts>,
    /// The system SSH agent while the owner's switch is on.
    system_ssh: Mutex<Option<SystemAgent>>,
    /// Minted tokens still alive: the grant, and the sender whose drop revokes the token.
    tokens: Mutex<Vec<(String, std::sync::mpsc::Sender<()>)>>,
    /// Running loopback proxies by grant id.
    proxies: Mutex<BTreeMap<String, Proxy>>,
    gateway: Arc<Gateway>,
    clock: Clock,
    /// Bumped by a lock, a revocation and a halt. A call that began before a bump cannot read its secret.
    epoch: Arc<AtomicU64>,
    /// The owner's halt, in memory: set at once, even while the vault is locked.
    halted: AtomicBool,
    /// Set while `halted` may differ from the sealed copy. Cleared by a write that stored it. Only written under the
    /// state lock, so a write sees a stable value.
    halt_unsynced: AtomicBool,
    /// Set once `halted` reflects a known state: an owner halt or resume, or the sealed state read at an unlock. A
    /// process that starts locked does not know the stored halt until the next unlock.
    halt_known: AtomicBool,
    /// Set once persisted minted-token leases from an earlier process run have been reconciled on unlock (ISS-16).
    leases_reconciled: AtomicBool,
    halt_marker: Option<PathBuf>,
    skipped_definitions: usize,
    inner: Mutex<Inner>,
    /// Wakes an SSH signer that waits for the owner's decision. Paired with `inner`: the waiter holds that lock
    /// only to read the queue, never the vault lock. Notified by every window method and by `on_lock`.
    decided: Condvar,
    /// The vault, as the command set gave it in `attach_vault`. `None` until then: the SSH side lists nothing.
    vault: Mutex<Option<VaultHandle>>,
}

impl AgentEngine {
    /// The standard connectors (GitHub, Stripe) plus the owner's custom ones. A custom definition that
    /// fails its own validation is skipped: its actions simply do not exist.
    pub fn new(config: AgentConfig) -> Result<AgentEngine, ConnectorError> {
        let mut gateway = Gateway::standard(Arc::clone(&config.transport))?;
        let mut skipped = 0usize;
        for definition in config.custom_connectors.iter().take(MAX_CUSTOM) {
            match load_custom(definition, Arc::clone(&config.transport)) {
                Ok(connector) => {
                    if gateway.register(Box::new(connector)).is_err() {
                        skipped += 1;
                    }
                }
                Err(_) => skipped += 1,
            }
        }
        let clock: Clock = config.clock.unwrap_or_else(|| Arc::new(system_now));
        // A marker that cannot be checked counts as present.
        let marked = config
            .halt_marker
            .as_ref()
            .is_some_and(|path| path.try_exists().unwrap_or(true));
        Ok(AgentEngine(Arc::new(Core {
            hosts: Mutex::new(Hosts::default()),
            proxies: Mutex::new(BTreeMap::new()),
            tokens: Mutex::new(Vec::new()),
            system_ssh: Mutex::new(None),
            gateway: Arc::new(gateway),
            clock,
            epoch: Arc::new(AtomicU64::new(0)),
            halted: AtomicBool::new(marked),
            halt_unsynced: AtomicBool::new(marked),
            halt_known: AtomicBool::new(marked),
            leases_reconciled: AtomicBool::new(false),
            halt_marker: config.halt_marker,
            skipped_definitions: skipped,
            inner: Mutex::new(Inner::default()),
            decided: Condvar::new(),
            vault: Mutex::new(None),
        })))
    }

    /// How the owner is checked before a request is approved or an agent paired. The default is
    /// [`SystemOwnerCheck`] with no password check, which refuses on a system without an OS prompt.
    pub fn with_owner_check(self, check: Arc<dyn OwnerCheck>) -> Self {
        lock(&self.hosts).owner = Some(check);
        self
    }

    /// How `vault.grant.fill` types a value. Without one it answers `no_filler`.
    pub fn with_fill_sink(self, sink: Arc<dyn FillSink>) -> Self {
        lock(&self.hosts).fill = Some(sink);
        self
    }

    /// Where the proxy and token minting send. The default is HTTPS to public addresses.
    pub fn with_upstream(self, upstream: Arc<dyn Upstream>) -> Self {
        lock(&self.hosts).upstream = Some(upstream);
        self
    }

    /// Revoke minted tokens sooner than the 15 minutes they are capped at.
    pub fn with_token_life(self, life: Duration) -> Self {
        lock(&self.hosts).token_life = Some(life);
        self
    }

    /// For a host that identifies its agents itself (the workload broker: OS user, executable and OIDC token):
    /// a principal paired without a key is used on its OS identity.
    pub fn trusting_peer_identity(self) -> Self {
        lock(&self.hosts).trust_peer = true;
        self
    }
}

impl Core {
    fn may_hold_grants(&self, rec: &PrincipalRecord) -> bool {
        rec.peer.user.is_some() && (rec.public_key.is_some() || lock(&self.hosts).trust_peer)
    }

    fn upstream(&self) -> Arc<dyn Upstream> {
        lock(&self.hosts)
            .upstream
            .clone()
            .unwrap_or_else(|| Arc::new(HttpUpstream))
    }

    fn token_life(&self) -> Duration {
        lock(&self.hosts)
            .token_life
            .unwrap_or(Duration::from_secs(TOKEN_LIFE_SECS))
            .min(Duration::from_secs(TOKEN_LIFE_SECS))
    }

    fn fill_sink(&self) -> Option<Arc<dyn FillSink>> {
        lock(&self.hosts).fill.clone()
    }

    /// The host's check, or the system's with the vault's own master password check.
    fn owner_check(&self, access: &VaultAccess<'_>, password: Option<&str>) -> OwnerAnswer {
        if let Some(host) = lock(&self.hosts).owner.clone() {
            return OwnerAnswer::Ask(host);
        }
        let Some(password) = password else {
            return OwnerAnswer::Ask(Arc::new(SystemOwnerCheck::with_password(Arc::new(|_| {
                false
            }))));
        };
        // The vault checks its own password; the vault lock is held for the derivation, as at an unlock.
        let right = access.with(|vault| match vault.confirm_password(password) {
            Ok(()) => Ok(true),
            Err(VaultError::UnlockFailed) => Ok(false),
            Err(e) => Err(ve(e)),
        });
        OwnerAnswer::Password(right)
    }

    /// How many custom connector definitions were not loaded.
    pub fn skipped_definitions(&self) -> usize {
        self.skipped_definitions
    }

    /// Run `f` with the vault locked, this module's state loaded and the clock read once. State is
    /// written back, through the vault, only if `f` marked it dirty and returned `Ok`. A failed write
    /// forces a reload from the vault and restores the pending queue.
    fn write<R>(
        &self,
        access: &VaultAccess<'_>,
        f: impl FnOnce(&Vault, &mut Inner, u64) -> JobResult<R>,
    ) -> JobResult<R> {
        access.with(|vault| {
            let now = (self.clock)();
            if now == 0 {
                return Err(refuse("unavailable", "the clock is not available"));
            }
            if !vault.is_unlocked() {
                lock(&self.inner).loaded = false;
                return Err(refuse("locked", "the vault is locked"));
            }
            if !self.leases_reconciled.swap(true, Ordering::AcqRel) {
                self.reconcile_leases_in_vault(vault);
            }
            let mut guard = lock(&self.inner);
            let inner = &mut *guard;
            // The dirty flags are cleared before the load, which may set them (a migrated state, recovered receipts).
            inner.dirty_state = false;
            inner.dirty_receipts = false;
            if !inner.loaded {
                load(vault, inner)?;
                inner.loaded = true;
            }
            self.sync_halt(inner);
            // A halt (or resume) set while the vault was locked is stored at this unlock, whatever `f` answers.
            if self.halt_unsynced.load(Ordering::SeqCst) {
                persist(vault, inner, now)?;
                self.halt_unsynced.store(false, Ordering::SeqCst);
            }
            sweep(inner, now);
            let deferred = std::mem::take(&mut inner.deferred);
            for d in deferred {
                update_receipt(inner, &d.receipt_id, d.status, d.http_status);
            }
            let pending_before = inner.pending.clone();
            let out = f(&*vault, inner, now);
            let dirty = inner.dirty_state || inner.dirty_receipts;
            match out {
                Ok(value) => {
                    if dirty {
                        if let Err(e) = persist(vault, inner, now) {
                            inner.pending = pending_before;
                            inner.loaded = false;
                            return Err(e);
                        }
                    }
                    Ok(value)
                }
                Err(e) => {
                    if dirty {
                        inner.pending = pending_before;
                        inner.loaded = false;
                    }
                    Err(e)
                }
            }
        })
    }

    /// As `write`, for the window's methods: the connection must never have said `hello`.
    fn window<R>(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        f: impl FnOnce(&Vault, &mut Inner, u64) -> JobResult<R>,
    ) -> JobResult<R> {
        self.write(access, |vault, inner, now| {
            if inner.bindings.contains_key(&caller.conn) {
                return Err(forbidden());
            }
            f(vault, inner, now)
        })
    }
}

impl Core {
    /// The owner's global kill switch. Every agent method is refused until [`AgentEngine::resume`]; queued
    /// approvals, live bindings and queued SSH waits are cleared, and an in-flight call cannot read its secret.
    /// Owner-side only: call it from the host's owner path, never from an agent method. It takes the vault lock
    /// (through the handle `attach_vault` gave) after the state lock is released, so it must not be called with the
    /// vault lock held. Answers whether the halt is on disk (in the vault or as the marker), so that a restart keeps it.
    pub fn halt(&self) -> bool {
        {
            let mut guard = lock(&self.inner);
            self.halted.store(true, Ordering::SeqCst);
            self.halt_unsynced.store(true, Ordering::SeqCst);
            self.halt_known.store(true, Ordering::SeqCst);
            guard.pending.clear();
            guard.bindings.clear();
        }
        self.drop_proxies(|_| false);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.decided.notify_all();
        let marked = self.halt_marker.as_ref().is_some_and(|path| {
            std::fs::File::create(path)
                .and_then(|f| f.sync_all())
                .is_ok()
        });
        self.persist_halt();
        marked || !self.halt_unsynced.load(Ordering::SeqCst)
    }

    /// Lift the halt. Principals must say hello again: the bindings were cleared by the halt.
    /// Owner-side only, with the same locking rule as [`AgentEngine::halt`]. Answers `false`, and stays halted, when the
    /// halt marker cannot be removed.
    pub fn resume(&self) -> bool {
        if let Some(path) = &self.halt_marker {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return false,
            }
        }
        {
            let _guard = lock(&self.inner);
            self.halted.store(false, Ordering::SeqCst);
            self.halt_unsynced.store(true, Ordering::SeqCst);
            self.halt_known.store(true, Ordering::SeqCst);
        }
        self.persist_halt();
        true
    }

    /// Is the owner's halt in force? While the vault is open this first syncs the sealed state, so a halt persisted by
    /// an earlier run is seen after a restart. If the stored halt is not known yet (the process started locked and
    /// has not unlocked since) this answers `true`: it fails closed, and [`AgentEngine::halt_state`] says `None`.
    /// Agent methods are refused while locked anyway. Must not be called with the vault lock held.
    pub fn is_halted(&self) -> bool {
        self.persist_halt();
        !self.halt_known.load(Ordering::SeqCst) || self.halted.load(Ordering::SeqCst)
    }

    /// The owner's halt as known now: `Some(true)` halted, `Some(false)` running, and `None` when a process that
    /// started locked has not unlocked since, so the stored halt has not been read. Same locking rule as
    /// [`AgentEngine::is_halted`].
    pub fn halt_state(&self) -> Option<bool> {
        self.persist_halt();
        if self.halt_known.load(Ordering::SeqCst) {
            Some(self.halted.load(Ordering::SeqCst))
        } else {
            None
        }
    }

    /// Store an unsynced halt or resume now, if the vault is open. A failure leaves the flag unsynced: the next
    /// successful write stores it.
    fn persist_halt(&self) {
        if let Some(handle) = self.vault_handle() {
            let access = handle.access();
            let _stored = self.write(&access, |_vault, _inner, _now| Ok(()));
        }
    }

    /// The loaded state's `halted` follows the memory flag while a change is unsynced, and the memory flag follows
    /// the loaded state otherwise. Runs under the state lock, inside `write`, after any load.
    fn sync_halt(&self, inner: &mut Inner) {
        if self.halt_unsynced.load(Ordering::SeqCst) {
            inner.data.halted = self.halted.load(Ordering::SeqCst);
            inner.dirty_state = true;
        } else {
            self.halted.store(inner.data.halted, Ordering::SeqCst);
            self.halt_known.store(true, Ordering::SeqCst);
        }
    }

    /// `vault.agent.grants`: the owner's list of grants. The grant ID is left out, and so is every secret.
    fn grant_list(&self, access: &VaultAccess<'_>, caller: &Caller<'_>) -> JobResult<Value> {
        self.window(access, caller, |_vault, inner, now| {
            let grants: Vec<Value> = inner
                .data
                .grants
                .iter()
                .map(|g| {
                    let who = inner
                        .data
                        .principals
                        .iter()
                        .find(|r| r.id == g.grant.principal_id);
                    json!({
                        "principal_id": g.grant.principal_id,
                        "display_name": who.map(|r| r.display_name.clone()),
                        "service": g.alias,
                        "host": g.grant.audience,
                        "methods": g.grant.allowed_methods,
                        "paths": g.grant.path_templates,
                        "uses_left": g.grant.use_budget,
                        "expires_at": g.grant.expires_at,
                        "last_used_at": g.last_used_at,
                        "active": g.grant.expires_at > now && g.grant.use_budget > 0,
                    })
                })
                .collect();
            Ok(json!({ "grants": grants, "halted": inner.data.halted }))
        })
    }
}

fn suspended() -> JobError {
    refuse(
        "suspended",
        "the agent is suspended until the owner pairs it again",
    )
}

fn key_required() -> JobError {
    refuse("key_required", "a pairing needs the agent's public key")
}

/// SHA-256 of what an approval of `p` approves.
fn statement_of(p: &Pending) -> String {
    sha_hex(&[
        "approve",
        &p.request_id,
        &p.principal_id,
        &p.resource_id,
        &p.plan_hash,
        &p.host,
        &p.method,
        &p.path,
    ])
}

/// Cut to at most `max` bytes, on a character.
fn cut(text: &mut String, max: usize) {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

/// The halt refusal, for every agent method.
fn halted() -> JobError {
    refuse("halted", "agent access is halted by the owner")
}

/// A principal paired without an OS user. Its grants are not used until it is paired again with one.
fn repair_required() -> JobError {
    refuse(
        "repair_required",
        "the principal must be paired again with its OS user before its grants are used",
    )
}

/// The part of a key's hash that a pruned key keeps. Two keys that share it only refuse a call, never run one twice.
fn tomb_hash(key_hash: &str) -> &str {
    key_hash.get(..TOMB_HASH_CHARS).unwrap_or(key_hash)
}

fn tomb_day(at: u64) -> u64 {
    (at / (24 * 60 * 60)).min(0xffff)
}

/// The pruned keys of one principal, as (hash, day).
fn tombs(stored: &str) -> impl Iterator<Item = (&str, u64)> {
    (0..stored.len() / TOMB_CHARS).filter_map(move |n| {
        let one = stored.get(n * TOMB_CHARS..(n + 1) * TOMB_CHARS)?;
        let (hash, day) = one.split_at_checked(TOMB_HASH_CHARS)?;
        Some((hash, u64::from_str_radix(day, 16).ok()?))
    })
}

fn bury(data: &mut Persisted, record: &IdemRecord) {
    let entry = data
        .pruned_keys
        .entry(record.principal_id.clone())
        .or_default();
    entry.push_str(&format!("{:0<16}", tomb_hash(&record.key_hash)));
    entry.push_str(&format!("{:04x}", tomb_day(record.at)));
}

/// Moves every record older than the retention to the pruned keys, and forgets those older than `TOMB_DAYS`.
fn idem_prune(inner: &mut Inner, now: u64) {
    let (old, live): (Vec<IdemRecord>, Vec<IdemRecord>) =
        std::mem::take(&mut inner.data.idempotency)
            .into_iter()
            .partition(|i| now.saturating_sub(i.at) >= IDEM_RETENTION_SECS);
    inner.data.idempotency = live;
    old.iter().for_each(|record| bury(&mut inner.data, record));
    let before: usize = inner.data.pruned_keys.values().map(String::len).sum();
    let today = tomb_day(now);
    for stored in inner.data.pruned_keys.values_mut() {
        *stored = tombs(stored)
            .filter(|(_, day)| day + TOMB_DAYS >= today)
            .map(|(hash, day)| format!("{hash}{day:04x}"))
            .collect();
    }
    inner
        .data
        .pruned_keys
        .retain(|_, stored| !stored.is_empty());
    let after: usize = inner.data.pruned_keys.values().map(String::len).sum();
    if !old.is_empty() || before != after {
        inner.dirty_state = true;
    }
}

/// The caller's principal: bound by `hello` to this connection, still active, and the OS still says the
/// peer is the paired program. A failure drops the binding.
fn authenticate(inner: &mut Inner, caller: &Caller<'_>) -> JobResult<PrincipalRecord> {
    if inner.data.halted {
        return Err(halted());
    }
    let id = inner
        .bindings
        .get(&caller.conn)
        .map(|b| b.principal.clone())
        .ok_or_else(|| refuse("no_session", "say hello first"))?;
    let record = inner
        .data
        .principals
        .iter()
        .find(|p| p.id == id && p.status == PrincipalStatus::Active)
        .cloned();
    match record {
        Some(rec)
            if caller
                .peer
                .is(&rec.peer.executable, rec.peer.user.as_deref()) =>
        {
            if rec.strikes >= SUSPEND_AFTER {
                return Err(suspended());
            }
            Ok(rec)
        }
        _ => {
            inner.bindings.remove(&caller.conn);
            Err(denied())
        }
    }
}

fn bind(inner: &mut Inner, conn: u64, principal_id: &str) -> JobResult<String> {
    if !inner.bindings.contains_key(&conn) && inner.bindings.len() >= MAX_BINDINGS {
        return Err(denied());
    }
    let challenge = random_hex("ch_", 16)?;
    inner.bindings.insert(
        conn,
        Binding {
            principal: principal_id.to_string(),
            challenge: challenge.clone(),
            seq: 0,
        },
    );
    Ok(challenge)
}

fn light_limit(inner: &mut Inner, rec: &PrincipalRecord, now: u64) -> JobResult<()> {
    if rate_take(inner, format!("{}:light", rec.id), now, LIGHT_PER_WINDOW) {
        Ok(())
    } else {
        Err(refuse("rate_limited", "too many requests"))
    }
}

struct Filing<'a> {
    rec: &'a PrincipalRecord,
    binding: &'a AliasBinding,
    facts: PlanFacts,
    claimed_target: Option<String>,
    reason: String,
    task_id: &'a str,
    requested_seconds: Option<u64>,
    hash: String,
    once: Option<RequestPlan>,
    asked: Option<Asked>,
}

/// Queue a request for the owner, or return the one already queued for the same plan (de-dup).
fn file_pending(inner: &mut Inner, now: u64, f: Filing<'_>) -> Result<(String, u64), &'static str> {
    let hash = f.hash;
    if let Some(p) = inner
        .pending
        .iter()
        .find(|p| p.state == ReqState::Pending && p.principal_id == f.rec.id && p.plan_hash == hash)
    {
        return Ok((p.request_id.clone(), p.expires_at));
    }
    let mine = inner
        .pending
        .iter()
        .filter(|p| p.state == ReqState::Pending && p.principal_id == f.rec.id)
        .count();
    let total = inner
        .pending
        .iter()
        .filter(|p| p.state == ReqState::Pending)
        .count();
    if mine >= PENDING_PER_PRINCIPAL || total >= PENDING_TOTAL {
        return Err("too_many_pending");
    }
    let request_id = random_hex("rq_", 16).map_err(|_| "unavailable")?;
    let expires_at = now.saturating_add(PENDING_TTL_SECS);
    inner.pending.push(Pending {
        request_id: request_id.clone(),
        principal_id: f.rec.id.clone(),
        alias: f.binding.alias.clone(),
        resource_id: f.binding.item_id.clone(),
        connector: f.facts.connector,
        action: f.facts.action,
        host: f.facts.host,
        method: f.facts.method,
        path: f.facts.path,
        exact: f.facts.exact,
        claimed_target: f.claimed_target,
        reason: f.reason,
        task_id: f.task_id.to_string(),
        requested_seconds: f.requested_seconds,
        plan_hash: hash,
        created_at: now,
        expires_at,
        state: ReqState::Pending,
        settled_at: 0,
        grant_expires_at: None,
        once: f.once.map(|plan| Box::new(Once { plan, spent: false })),
        ssh: false,
        asked: f.asked.map(Box::new),
        grant_id: None,
        lines: Vec::new(),
        write: None,
    });
    Ok((request_id, expires_at))
}

/// Spends the owner's approval of exactly this request, if there is one. The approval comes back if the write that
/// records it fails (`write` restores the queue).
fn take_once(inner: &mut Inner, principal: &str, hash: &str, now: u64) -> Option<RequestPlan> {
    let once = inner
        .pending
        .iter_mut()
        .filter(|p| p.state == ReqState::Approved && p.principal_id == principal)
        .filter(|p| p.plan_hash == hash && p.grant_expires_at.is_some_and(|at| now < at))
        .filter_map(|p| p.once.as_mut())
        .find(|once| !once.spent)?;
    once.spent = true;
    Some(once.plan.clone())
}

// ---------------------------------------------------------------------------------------------------
// `vault.agent.call`: the one place a secret is read.
// ---------------------------------------------------------------------------------------------------

struct CallArgs {
    service: String,
    action: String,
    task_id: String,
    key: Option<String>,
    args: Params,
}

/// Everything the network phase needs, taken under the lock. It holds no secret.
struct Ticket {
    call: CallRequest,
    principal: Principal,
    grants: Vec<Grant>,
    resource_id: String,
    field: String,
    grant_id: String,
    receipt_id: String,
    epoch: u64,
    now: u64,
    confirmed: Option<RequestPlan>,
}

enum Step {
    Done(Value),
    Run(Box<Ticket>),
}

/// The only `SecretProvider`. It reads one field out of the unlocked vault, after the gateway's own allow,
/// refuses if a lock or a revocation happened since the decision, and keeps a copy of what it read only to
/// search the outgoing answer for it. The copy is zeroed on drop.
struct EngineSecrets<'a> {
    access: &'a VaultAccess<'a>,
    item_id: &'a str,
    field: &'a str,
    epoch: &'a AtomicU64,
    epoch_at: u64,
    released: Mutex<Vec<Zeroizing<String>>>,
}

impl SecretProvider for EngineSecrets<'_> {
    fn secret(&self, resource_id: &str) -> Result<SecretString, ConnectorError> {
        if resource_id != self.item_id {
            return Err(ConnectorError::SecretUnavailable);
        }
        let secret = self
            .access
            .with(|vault| {
                // Under the vault lock, which a revocation also holds: it lands before this check or after the read.
                if self.epoch.load(Ordering::SeqCst) != self.epoch_at {
                    return Err(denied());
                }
                vault.reveal(self.item_id, self.field).map_err(ve)
            })
            .map_err(|_| ConnectorError::SecretUnavailable)?;
        lock(&self.released).push(Zeroizing::new(secret.expose().to_string()));
        Ok(secret)
    }
}

impl EngineSecrets<'_> {
    /// Does `haystack` hold what was read, raw or percent-encoded?
    fn leaks(&self, haystack: &str) -> bool {
        let lowered = haystack.to_ascii_lowercase();
        lock(&self.released).iter().any(|secret| {
            let s = secret.as_str();
            !s.is_empty()
                && (haystack.contains(s)
                    || haystack.contains(percent_encode(s, true).as_str())
                    || lowered.contains(percent_encode(s, false).as_str()))
        })
    }
}

impl Core {
    fn run_call(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let a = CallArgs {
            service: ident(params, "service", 64)?.to_string(),
            action: ident(params, "action", 64)?.to_string(),
            task_id: ident(params, "task_id", 128)?.to_string(),
            key: opt_ident(params, "idempotency_key", 128)?,
            args: args_from(params.get("args"))?,
        };

        // Phase 1, under the locks: who, how often, which grant, then spend the use and write the receipt
        // before anything is sent. A crash after this point leaves a `started` receipt and a spent use.
        let step = self.write(access, |vault, inner, now| {
            // A grant whose item now points somewhere else is gone before it can be used.
            let before = inner.data.grants.len();
            inner
                .data
                .grants
                .retain(|g| destination_of(vault, &g.grant.resource_id) == g.destination);
            inner.dirty_state |= inner.data.grants.len() != before;
            self.decide_call(inner, caller, now, &a)
        })?;
        let ticket = match step {
            Step::Done(value) => return Ok(value),
            Step::Run(ticket) => ticket,
        };

        // Phase 2, no lock held: the gateway authorizes again on the same snapshot, asks for the secret only
        // after an allow, sends, and shapes the response.
        let provider = EngineSecrets {
            access,
            item_id: &ticket.resource_id,
            field: &ticket.field,
            epoch: &self.epoch,
            epoch_at: ticket.epoch,
            released: Mutex::new(Vec::new()),
        };
        let ctx = PolicyContext {
            now: ticket.now,
            resource_id: &ticket.resource_id,
            principal: &ticket.principal,
            grants: &ticket.grants,
            confirmed: ticket.confirmed.as_ref(),
        };
        let outcome = self.gateway.call(&ticket.call, &ctx, &provider);

        // Phase 3: build the answer from typed fields only, then search it for the secret.
        let mut status = RStatus::from_receipt(outcome.receipt.status);
        let mut body = answer(
            status.agent_name(),
            Some(&ticket.call.request_id),
            Some(&ticket.receipt_id),
            status.code(),
            None,
        );
        if let (Ok(redacted), Some(map)) = (&outcome.result, body.as_object_mut()) {
            map.insert(
                "result".into(),
                json!({
                    "value": redacted.value(),
                    "truncated": redacted.truncated(),
                    "http_status": redacted.http_status(),
                }),
            );
        }
        if provider.leaks(&body.to_string()) || provider.leaks(&outcome.receipt.to_json()) {
            status = RStatus::ResponseRejected;
            body = answer(
                status.agent_name(),
                Some(&ticket.call.request_id),
                Some(&ticket.receipt_id),
                Some("withheld"),
                None,
            );
        }

        // Nothing was sent when the secret was unavailable or the request was malformed: give the use back.
        let unsent = matches!(status, RStatus::Unavailable | RStatus::InvalidRequest);
        let http_status = outcome.receipt.http_status;
        let receipt_id = ticket.receipt_id.clone();
        let grant_id = ticket.grant_id.clone();
        let finished = self.write(access, |_vault, inner, now| {
            update_receipt(inner, &receipt_id, status, http_status);
            if !unsent {
                // The use reached the service (or failed after it was sent): it is the grant's last use.
                if let Some(g) = inner
                    .data
                    .grants
                    .iter_mut()
                    .find(|g| g.grant.id == grant_id)
                {
                    g.last_used_at = Some(now);
                    inner.dirty_state = true;
                }
            }
            if unsent {
                if let Some(g) = inner
                    .data
                    .grants
                    .iter_mut()
                    .find(|g| g.grant.id == grant_id)
                {
                    g.grant.use_budget = g.grant.use_budget.saturating_add(1);
                }
                inner
                    .data
                    .idempotency
                    .retain(|i| i.receipt_id != receipt_id);
                inner.dirty_state = true;
            }
            Ok(())
        });
        if finished.is_err() {
            // Locked or the disk refused. The `started` receipt is already stored; the outcome follows at
            // the next write. No refund: an unwritten refund is never assumed.
            lock(&self.inner).deferred.push(Deferred {
                receipt_id: ticket.receipt_id.clone(),
                status,
                http_status,
            });
        }
        Ok(body)
    }

    fn decide_call(
        &self,
        inner: &mut Inner,
        caller: &Caller<'_>,
        now: u64,
        a: &CallArgs,
    ) -> JobResult<Step> {
        let rec = authenticate(inner, caller)?;
        if !self.may_hold_grants(&rec) {
            return Ok(Step::Done(answer(
                "denied",
                None,
                None,
                Some("repair_required"),
                None,
            )));
        }
        if !rate_take(inner, format!("{}:heavy", rec.id), now, HEAVY_PER_WINDOW) {
            return Ok(Step::Done(answer(
                "unavailable",
                None,
                None,
                Some("rate_limited"),
                None,
            )));
        }
        let request_id = random_hex("rq_", 16)?;

        let Some(binding) = rec.aliases.iter().find(|b| b.alias == a.service).cloned() else {
            let receipt = add_receipt(
                inner,
                now,
                ReceiptSeed {
                    principal_id: &rec.id,
                    request_id: &request_id,
                    task_id: &a.task_id,
                    service: &a.service,
                    connector: "",
                    action: &a.action,
                    target: "",
                    method: "",
                    path: "",
                    decision: None,
                    status: RStatus::Denied,
                },
            )?;
            return Ok(Step::Done(answer(
                "denied",
                Some(&request_id),
                Some(&receipt),
                Some("denied"),
                None,
            )));
        };

        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| refuse("random", "no randomness is available"))?;
        let call = CallRequest {
            request_id: request_id.clone(),
            task_id: a.task_id.clone(),
            principal_id: rec.id.clone(),
            resource_alias: a.service.clone(),
            connector: binding.connector.clone(),
            action: a.action.clone(),
            params: a.args.clone(),
            // Fixed text built from validated names: the agent's own words never reach the owner here.
            reason: format!("service_call {} {}", a.service, a.action),
            nonce,
            deadline: now.saturating_add(REQUEST_VALIDITY_SECS),
        };
        let (plan, request) = match self.gateway.plan(&call) {
            Ok(planned) => planned,
            Err(_) => {
                let receipt = add_receipt(
                    inner,
                    now,
                    ReceiptSeed {
                        principal_id: &rec.id,
                        request_id: &request_id,
                        task_id: &a.task_id,
                        service: &a.service,
                        connector: &binding.connector,
                        action: &a.action,
                        target: "",
                        method: "",
                        path: "",
                        decision: None,
                        status: RStatus::InvalidRequest,
                    },
                )?;
                return Ok(Step::Done(answer(
                    "invalid_request",
                    Some(&request_id),
                    Some(&receipt),
                    Some("invalid"),
                    None,
                )));
            }
        };
        let facts = PlanFacts {
            connector: binding.connector.clone(),
            action: a.action.clone(),
            host: plan.host().to_string(),
            method: plan.method().as_str().to_string(),
            path: plan.path().to_string(),
            exact: true,
        };
        let each_use = plan.owner_confirms_each_use();
        let hash = if each_use {
            once_hash(&rec.id, &binding.item_id, &facts, &plan)
        } else {
            plan_hash(&rec.id, &binding.item_id, &facts)
        };

        // At-most-once per (principal, key): a repeated key never runs the call again.
        let key_hash = a.key.as_ref().map(|k| sha_hex(&[&rec.id, k]));
        // A pruned key (its record aged out or was evicted) is refused like a live one, and is never run again.
        // A new key is refused while the pruned list is full: a bounded memory that fails closed.
        if let Some(kh) = &key_hash {
            idem_prune(inner, now);
            let seen = inner
                .data
                .idempotency
                .iter()
                .find(|i| i.principal_id == rec.id && &i.key_hash == kh)
                .map(|i| (i.plan_hash == hash, i.receipt_id.clone()));
            if let Some((same_plan, previous)) = seen {
                let code = if same_plan {
                    "duplicate_key"
                } else {
                    "key_reuse"
                };
                return Ok(Step::Done(answer(
                    "invalid_request",
                    Some(&request_id),
                    Some(&previous),
                    Some(code),
                    None,
                )));
            }
            let own = inner
                .data
                .pruned_keys
                .get(&rec.id)
                .map_or("", String::as_str);
            if tombs(own).any(|(hash, _)| hash == tomb_hash(kh)) {
                return Ok(Step::Done(answer(
                    "invalid_request",
                    Some(&request_id),
                    None,
                    Some("duplicate_key"),
                    None,
                )));
            }
            let mine = inner
                .data
                .idempotency
                .iter()
                .filter(|i| i.principal_id == rec.id)
                .count();
            let all: usize = inner.data.pruned_keys.values().map(String::len).sum();
            if mine + own.len() / TOMB_CHARS >= TOMB_PRINCIPAL_CAP
                || inner.data.idempotency.len() + all / TOMB_CHARS >= TOMB_CAP
            {
                return Ok(Step::Done(answer(
                    "unavailable",
                    Some(&request_id),
                    None,
                    Some("too_many_keys"),
                    None,
                )));
            }
        }

        let principal = Principal {
            id: rec.id.clone(),
            kind: PrincipalType::LocalAgent,
            device_key: Vec::new(),
            harness: Some(rec.harness.clone()).filter(|h| !h.is_empty()),
            tenant: None,
            status: rec.status,
        };
        let confirmed = each_use
            .then(|| take_once(inner, &rec.id, &hash, now))
            .flatten();
        let grants: Vec<Grant> = if each_use {
            // No stored grant runs this action. A confirmed request gets one that lives for this call only.
            let mut own = Vec::new();
            if confirmed.is_some() {
                own.push(Grant {
                    id: random_hex("gr_", 16)?,
                    principal_id: rec.id.clone(),
                    resource_id: binding.item_id.clone(),
                    operation: Operation::ConnectorCall,
                    audience: facts.host.clone(),
                    allowed_methods: vec![facts.method.clone()],
                    path_templates: vec![facts.path.clone()],
                    expires_at: now.saturating_add(REQUEST_VALIDITY_SECS),
                    use_budget: 1,
                    approval_mode: ApprovalMode::Standing,
                    policy_version: POLICY_VERSION,
                    max_response_bytes: GRANT_MAX_RESPONSE_BYTES,
                    network_profile: "public-https".to_string(),
                });
            }
            own
        } else {
            inner
                .data
                .grants
                .iter()
                .filter(|g| g.grant.principal_id == rec.id && g.terms.kind == UseKind::Call)
                .filter(|g| {
                    g.terms.idle_seconds.is_none_or(|idle| {
                        now.saturating_sub(g.last_used_at.unwrap_or(g.created_at)) <= idle
                    })
                })
                .map(|g| g.grant.clone())
                .collect()
        };
        let decision = authorize(now, &request, &binding.item_id, &principal, &grants);
        let decision_label = decision_text(&decision);

        match decision {
            Decision::Allow { grant_id } => {
                let spent = match inner
                    .data
                    .grants
                    .iter_mut()
                    .find(|g| g.grant.id == grant_id)
                {
                    Some(g) if g.grant.use_budget > 0 => {
                        g.grant.use_budget -= 1;
                        true
                    }
                    _ => confirmed.is_some(),
                };
                if !spent {
                    return Ok(Step::Done(answer(
                        "denied",
                        Some(&request_id),
                        None,
                        Some("denied"),
                        None,
                    )));
                }
                let receipt_id = add_receipt(
                    inner,
                    now,
                    ReceiptSeed {
                        principal_id: &rec.id,
                        request_id: &request_id,
                        task_id: &a.task_id,
                        service: &a.service,
                        connector: &facts.connector,
                        action: &facts.action,
                        target: &facts.host,
                        method: &facts.method,
                        path: &facts.path,
                        decision: Some(decision_label),
                        status: RStatus::Started,
                    },
                )?;
                if let Some(kh) = key_hash {
                    inner.data.idempotency.push(IdemRecord {
                        principal_id: rec.id.clone(),
                        key_hash: kh,
                        plan_hash: hash,
                        receipt_id: receipt_id.clone(),
                        at: now,
                    });
                    if inner.data.idempotency.len() > IDEM_CAP {
                        // Evicted, not forgotten: its key moves to the pruned list.
                        let evicted = inner.data.idempotency.remove(0);
                        bury(&mut inner.data, &evicted);
                    }
                }
                inner
                    .data
                    .grants
                    .retain(|g| g.grant.expires_at.saturating_add(GRANT_KEEP_SECS) > now);
                inner.dirty_state = true;
                Ok(Step::Run(Box::new(Ticket {
                    call,
                    principal,
                    grants,
                    resource_id: binding.item_id.clone(),
                    field: binding.secret_field.clone(),
                    grant_id,
                    receipt_id,
                    epoch: self.epoch.load(Ordering::SeqCst),
                    now,
                    confirmed,
                })))
            }
            Decision::ApprovalRequired => {
                let filed = file_pending(
                    inner,
                    now,
                    Filing {
                        rec: &rec,
                        binding: &binding,
                        facts: facts.clone(),
                        claimed_target: None,
                        reason: call.reason.clone(),
                        task_id: &a.task_id,
                        requested_seconds: None,
                        hash,
                        once: each_use.then_some(plan),
                        asked: None,
                    },
                );
                match filed {
                    Ok((pending_id, expires_at)) => {
                        let receipt = add_receipt(
                            inner,
                            now,
                            ReceiptSeed {
                                principal_id: &rec.id,
                                request_id: &pending_id,
                                task_id: &a.task_id,
                                service: &a.service,
                                connector: &facts.connector,
                                action: &facts.action,
                                target: &facts.host,
                                method: &facts.method,
                                path: &facts.path,
                                decision: Some(decision_label),
                                status: RStatus::ApprovalRequired,
                            },
                        )?;
                        Ok(Step::Done(answer(
                            "approval_required",
                            Some(&pending_id),
                            Some(&receipt),
                            None,
                            Some(expires_at),
                        )))
                    }
                    Err(code) => Ok(Step::Done(answer(
                        "unavailable",
                        None,
                        None,
                        Some(code),
                        None,
                    ))),
                }
            }
            Decision::Deny { reason } => {
                let status = match reason {
                    DenyReason::DeadlinePassed => RStatus::Expired,
                    DenyReason::IncompleteRequest => RStatus::InvalidRequest,
                    _ => RStatus::Denied,
                };
                let receipt = add_receipt(
                    inner,
                    now,
                    ReceiptSeed {
                        principal_id: &rec.id,
                        request_id: &request_id,
                        task_id: &a.task_id,
                        service: &a.service,
                        connector: &facts.connector,
                        action: &facts.action,
                        target: &facts.host,
                        method: &facts.method,
                        path: &facts.path,
                        decision: Some(decision_label),
                        status,
                    },
                )?;
                Ok(Step::Done(answer(
                    status.agent_name(),
                    Some(&request_id),
                    Some(&receipt),
                    status.code(),
                    None,
                )))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// The other agent methods.
// ---------------------------------------------------------------------------------------------------

impl Core {
    fn hello(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        // By id, or by the public key the agent holds: a client that registered a key does not know its id.
        let id = opt_ident(params, "principal_id", 128)?;
        let key = text(params, "public_key").filter(|k| wire::is_public_key(k));
        if id.is_none() == key.is_none() {
            return Err(invalid());
        }
        let token = text(params, "principal_token");
        self.write(access, |_vault, inner, _now| {
            if inner.data.halted {
                return Err(halted());
            }
            let record = inner
                .data
                .principals
                .iter()
                .filter(|p| p.status == PrincipalStatus::Active)
                .find(|p| match &id {
                    Some(id) => &p.id == id,
                    None => p.public_key.as_deref() == key,
                })
                .cloned();
            let Some(rec) = record else {
                return Err(denied());
            };
            if !caller
                .peer
                .is(&rec.peer.executable, rec.peer.user.as_deref())
            {
                return Err(denied());
            }
            // Principals without a per-agent signing key must prove the pairing's capability token.
            // Principals with a public_key prove ownership on every subsequent call via `signed()`,
            // and if they also supply a capability token we verify it too.
            if rec.public_key.is_none() || token.is_some() {
                check_token(rec.token_sha256.as_deref(), token)?;
            }
            if rec.strikes >= SUSPEND_AFTER {
                return Err(suspended());
            }
            let challenge = bind(inner, caller.conn, &rec.id)?;
            Ok(json!({
                "challenge": challenge,
                "principal_id": rec.id,
                "display_name": rec.display_name,
                "status": "active",
            }))
        })
    }

    /// Bind `conn` to a principal for a host that runs this engine in its own process and paired the principal
    /// itself (the workload broker renewing standing grants). No wire method reaches this, so no token is asked.
    pub fn bind_in_process(
        &self,
        access: &VaultAccess<'_>,
        conn: u64,
        principal_id: &str,
    ) -> JobResult<()> {
        self.write(access, |_vault, inner, _now| {
            if inner.data.halted {
                return Err(halted());
            }
            if !inner
                .data
                .principals
                .iter()
                .any(|p| p.id == principal_id && p.status == PrincipalStatus::Active)
            {
                return Err(denied());
            }
            let _ = bind(inner, conn, principal_id)?;
            Ok(())
        })
    }

    /// Refuses a request on a paired key's connection unless that key signed it, with a `seq` not used before.
    /// A connection that has not said hello, and a principal without a key, pass here: what comes next refuses them.
    fn signed(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> JobResult<()> {
        self.write(access, |_vault, inner, _now| {
            let Some(binding) = inner.bindings.get_mut(&caller.conn) else {
                return Ok(());
            };
            let key = inner
                .data
                .principals
                .iter()
                .find(|p| p.id == binding.principal)
                .and_then(|p| p.public_key.as_deref());
            let Some(key) = key else {
                return Ok(());
            };
            match wire::verify(key, &binding.principal, &binding.challenge, method, params) {
                Some(seq) if seq > binding.seq => {
                    binding.seq = seq;
                    Ok(())
                }
                _ => Err(refuse(
                    "unsigned",
                    "the request is not signed by this agent",
                )),
            }
        })
    }

    fn services(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let filter = opt_ident(params, "filter", 64)?;
        self.write(access, |_vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            let mut services = Vec::new();
            for b in &rec.aliases {
                if filter.as_deref().is_some_and(|f| !b.alias.starts_with(f)) {
                    continue;
                }
                let connector = self.gateway.connector(&b.connector);
                if connector.is_none() && !b.connector.is_empty() {
                    continue;
                }
                let actions: Vec<String> = connector
                    .map(|c| c.actions().iter().map(|a| a.name.clone()).collect())
                    .unwrap_or_default();
                let expires_at = inner
                    .data
                    .grants
                    .iter()
                    .map(|g| &g.grant)
                    .filter(|g| {
                        g.principal_id == rec.id
                            && g.resource_id == b.item_id
                            && g.expires_at > now
                            && g.use_budget > 0
                    })
                    .map(|g| g.expires_at)
                    .min();
                let mut entry = Map::new();
                entry.insert("alias".into(), json!(b.alias));
                entry.insert("connector".into(), json!(b.connector));
                entry.insert("actions".into(), json!(actions));
                if let Some(e) = expires_at {
                    entry.insert("expires_at".into(), json!(e));
                }
                services.push(Value::Object(entry));
            }
            Ok(json!({ "services": services }))
        })
    }

    fn request(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        // An agent-sent `plan` is ignored: the engine builds the plan from its own connector table.
        let service = ident(params, "service", 64)?.to_string();
        let operation = ident(params, "operation", 64)?.to_string();
        let task_id = ident(params, "task_id", 128)?.to_string();
        let target = match text(params, "target") {
            Some(t) if is_target(t) => Some(t.to_string()),
            Some(_) => return Err(invalid()),
            None => None,
        };
        let reason = clean_text(text(params, "reason").ok_or_else(invalid)?, 300);
        let reason = if reason.is_empty() {
            "(no reason given)".to_string()
        } else {
            reason
        };
        let requested =
            opt_u64(params, "duration_seconds")?.map(|s| s.clamp(1, DEFAULT_GRANT_SECONDS));
        let budget = UseKind::Call.default_uses();
        let uses = opt_u64(params, "uses")?.map_or(budget, |n| n.clamp(1, budget));
        let idle_seconds = opt_u64(params, "idle_seconds")?.filter(|s| *s > 0);
        self.write(access, |vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            if !self.may_hold_grants(&rec) {
                return Ok(answer("denied", None, None, Some("repair_required"), None));
            }
            if !rate_take(inner, format!("{}:heavy", rec.id), now, HEAVY_PER_WINDOW) {
                return Ok(answer(
                    "unavailable",
                    None,
                    None,
                    Some("rate_limited"),
                    None,
                ));
            }
            let Some(binding) = rec.aliases.iter().find(|b| b.alias == service).cloned() else {
                return Ok(answer("denied", None, None, Some("denied"), None));
            };
            let spec = self
                .gateway
                .connector(&binding.connector)
                .and_then(|c| c.action(&operation));
            let Some(spec) = spec else {
                return Ok(answer("invalid_request", None, None, Some("invalid"), None));
            };
            if spec.owner_confirms_each_use {
                // Nothing to approve ahead: the owner confirms the exact request when it is made with `call`.
                return Ok(answer(
                    "invalid_request",
                    None,
                    None,
                    Some("confirmed_per_call"),
                    None,
                ));
            }
            let facts = PlanFacts {
                connector: binding.connector.clone(),
                action: operation.clone(),
                host: spec.host.clone(),
                method: spec.method.as_str().to_string(),
                path: spec.path.clone(),
                exact: false,
            };
            let existing = inner
                .data
                .grants
                .iter()
                .filter(|g| g.terms.kind == UseKind::Call && grants::live(g, now))
                .filter(|g| destination_of(vault, &g.grant.resource_id) == g.destination)
                .map(|g| &g.grant)
                .find(|g| {
                    g.principal_id == rec.id
                        && g.operation == Operation::ConnectorCall
                        && g.resource_id == binding.item_id
                        && g.audience == facts.host
                        && g.expires_at > now
                        && g.use_budget > 0
                        && g.allowed_methods.iter().any(|m| m == &facts.method)
                        && g.path_templates.iter().any(|t| t == &facts.path)
                })
                .map(|g| (g.expires_at, g.id.clone()));
            if let Some((expires_at, grant_id)) = existing {
                let receipt = add_receipt(
                    inner,
                    now,
                    ReceiptSeed {
                        principal_id: &rec.id,
                        request_id: "",
                        task_id: &task_id,
                        service: &service,
                        connector: &facts.connector,
                        action: &facts.action,
                        target: &facts.host,
                        method: &facts.method,
                        path: &facts.path,
                        decision: Some("existing_grant".to_string()),
                        status: RStatus::Ok,
                    },
                )?;
                let mut out = answer("ok", None, Some(&receipt), None, Some(expires_at));
                out["grant_id"] = json!(grant_id);
                return Ok(out);
            }
            let filed = file_pending(
                inner,
                now,
                Filing {
                    rec: &rec,
                    binding: &binding,
                    facts: facts.clone(),
                    claimed_target: target.clone(),
                    reason: reason.clone(),
                    task_id: &task_id,
                    requested_seconds: requested,
                    hash: plan_hash(&rec.id, &binding.item_id, &facts),
                    once: None,
                    asked: Some(Asked {
                        terms: Terms {
                            field: binding.secret_field.clone(),
                            idle_seconds,
                            ..Terms::default()
                        },
                        host: facts.host.clone(),
                        methods: vec![facts.method.clone()],
                        paths: vec![facts.path.clone()],
                        uses,
                    }),
                },
            );
            match filed {
                Ok((pending_id, expires_at)) => {
                    let receipt = add_receipt(
                        inner,
                        now,
                        ReceiptSeed {
                            principal_id: &rec.id,
                            request_id: &pending_id,
                            task_id: &task_id,
                            service: &service,
                            connector: &facts.connector,
                            action: &facts.action,
                            target: &facts.host,
                            method: &facts.method,
                            path: &facts.path,
                            decision: Some("approval_required".to_string()),
                            status: RStatus::ApprovalRequired,
                        },
                    )?;
                    let mut out = answer(
                        "approval_required",
                        Some(&pending_id),
                        Some(&receipt),
                        None,
                        Some(expires_at),
                    );
                    out["code"] = json!(matching_code(
                        &pending_id,
                        &plan_hash(&rec.id, &binding.item_id, &facts)
                    ));
                    Ok(out)
                }
                Err(code) => Ok(answer("unavailable", None, None, Some(code), None)),
            }
        })
    }

    fn request_status(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let request_id = ident(params, "request_id", 128)?.to_string();
        self.write(access, |_vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            let p = inner
                .pending
                .iter()
                .find(|p| p.request_id == request_id && p.principal_id == rec.id)
                .ok_or_else(|| refuse("unknown_request", "no such request"))?;
            Ok(state_answer(p))
        })
    }

    fn request_cancel(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let request_id = ident(params, "request_id", 128)?.to_string();
        self.write(access, |_vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            let owned = inner
                .pending
                .iter()
                .any(|p| p.request_id == request_id && p.principal_id == rec.id);
            if !owned {
                return Err(refuse("unknown_request", "no such request"));
            }
            // Only a pending request can be withdrawn; a decided one keeps its decision and reports it.
            let is_pending = inner
                .pending
                .iter()
                .any(|p| p.request_id == request_id && p.state == ReqState::Pending);
            if is_pending {
                settle(inner, &request_id, ReqState::Cancelled, now, None);
            }
            let p = inner
                .pending
                .iter()
                .find(|p| p.request_id == request_id)
                .ok_or_else(|| refuse("unknown_request", "no such request"))?;
            Ok(state_answer(p))
        })
    }

    fn receipt(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let receipt_id = ident(params, "receipt_id", 128)?.to_string();
        self.write(access, |_vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            inner
                .receipts
                .iter()
                .find(|r| r.receipt_id == receipt_id && r.principal_id == rec.id)
                .map(|r| receipt_json(r, true))
                .ok_or_else(|| refuse("unknown_request", "no such receipt"))
        })
    }

    /// Browser login is not built yet (W4-07); `ssh_sign` is status-only by decision (signing runs on the
    /// per-principal SSH endpoints, `ssh_signer`): both fail closed, after the caller proved who it is.
    fn unavailable(&self, access: &VaultAccess<'_>, caller: &Caller<'_>) -> JobResult<Value> {
        self.write(access, |_vault, inner, now| {
            let rec = authenticate(inner, caller)?;
            light_limit(inner, &rec, now)?;
            Ok(answer("unavailable", None, None, Some("unavailable"), None))
        })
    }
}

/// The agent's view of a request's state.
fn state_answer(p: &Pending) -> Value {
    match p.state {
        ReqState::Pending => {
            let mut out = answer(
                "approval_required",
                Some(&p.request_id),
                None,
                None,
                Some(p.expires_at),
            );
            out["code"] = json!(matching_code(&p.request_id, &p.plan_hash));
            out
        }
        ReqState::Approved => {
            let mut out = answer("ok", Some(&p.request_id), None, None, p.grant_expires_at);
            if let Some(id) = &p.grant_id {
                out["grant_id"] = json!(id);
            }
            out
        }
        ReqState::Denied => answer("denied", Some(&p.request_id), None, Some("denied"), None),
        ReqState::Cancelled => answer("cancelled", Some(&p.request_id), None, None, None),
        ReqState::Expired => answer("expired", Some(&p.request_id), None, Some("expired"), None),
    }
}

// ---------------------------------------------------------------------------------------------------
// The window's methods.
// ---------------------------------------------------------------------------------------------------

struct AliasSpec {
    alias: String,
    connector: String,
    item_id: String,
    secret_field: String,
}

fn parse_aliases(value: Option<&Value>) -> JobResult<Option<Vec<AliasSpec>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let list = value.as_array().ok_or_else(invalid)?;
    if list.len() > MAX_ALIASES {
        return Err(invalid());
    }
    let mut out: Vec<AliasSpec> = Vec::new();
    for entry in list {
        let spec = AliasSpec {
            alias: ident(entry, "alias", 64)?.to_string(),
            connector: opt_ident(entry, "connector", 64)?.unwrap_or_default(),
            item_id: ident(entry, "item_id", 128)?.to_string(),
            secret_field: opt_ident(entry, "secret_field", 64)?
                .unwrap_or_else(|| "token".to_string()),
        };
        if out.iter().any(|s| s.alias == spec.alias) {
            return Err(invalid());
        }
        out.push(spec);
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------------------------------------------
// SSH signing: the per-principal signer behind the host's SSH endpoints.
// ---------------------------------------------------------------------------------------------------

/// `pair`'s `ssh_keys`: up to `MAX_SSH_KEYS` distinct vault item ids. Absent: leave the pairing as it is.
fn parse_ssh_keys(value: Option<&Value>) -> JobResult<Option<Vec<String>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let list = value.as_array().ok_or_else(invalid)?;
    if list.len() > MAX_SSH_KEYS {
        return Err(invalid());
    }
    let mut out: Vec<String> = Vec::new();
    for entry in list {
        let id = entry
            .as_str()
            .filter(|s| is_ident(s, 128))
            .ok_or_else(invalid)?;
        if out.iter().any(|k| k == id) {
            return Err(invalid());
        }
        out.push(id.to_string());
    }
    Ok(Some(out))
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Lowercase hex to bytes, into a buffer that is zeroed on drop and never reallocated while it fills.
fn unhex(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len() / 2));
    for &[high, low] in bytes.as_chunks::<2>().0 {
        let hi = nibble(high)?;
        let lo = nibble(low)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// The key's `constraints` field. Missing, unparsable or not an object: the strict default. A field of the wrong
/// type keeps its strict value; a `hosts` that is not a list of strings allows no host; an `expires_at` that is
/// not a number is already past.
fn parse_constraints(raw: Option<&String>) -> KeyConstraints {
    let mut c = KeyConstraints::default();
    let Some(Ok(Value::Object(o))) = raw.map(|r| serde_json::from_str::<Value>(r)) else {
        return c;
    };
    match o.get("hosts") {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            c.allowed_host_key_fingerprints = Some(
                list.iter()
                    .filter_map(|h| h.as_str().map(str::to_string))
                    .collect(),
            );
        }
        Some(_) => c.allowed_host_key_fingerprints = Some(Vec::new()),
    }
    if let Some(Value::Bool(b)) = o.get("require_bind") {
        c.require_session_bind = *b;
    }
    if let Some(Value::Bool(b)) = o.get("confirm") {
        c.confirm_each_use = *b;
    }
    if let Some(Value::Bool(b)) = o.get("allow_forwarded") {
        c.allow_forwarded = *b;
    }
    match o.get("expires_at") {
        None | Some(Value::Null) => {}
        Some(v) => c.expires_at = Some(v.as_u64().unwrap_or(0)),
    }
    // Namespaces the owner allowed to sign without a prompt. Anything unreadable allows none.
    if let Some(Value::Array(list)) = o.get("sshsig_namespaces") {
        c.sshsig_namespaces = list
            .iter()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect();
    }
    c
}

/// One `SshKey` item as the signer sees it: public parts and policy, never the seed. `None` for any other kind
/// of item, a missing or unparsable public key (RSA among them), or an item that is gone.
fn ssh_entry(vault: &Vault, item_id: &str) -> Option<KeyEntry> {
    let item = vault.get(item_id).ok()?;
    if item.kind != ItemKind::SshKey {
        return None;
    }
    let public_blob = public_blob_from_authorized_key(item.fields.get(SSH_FIELD_PUBLIC)?)?;
    let comment = item
        .fields
        .get(SSH_FIELD_COMMENT)
        .cloned()
        .unwrap_or_else(|| item.title.clone());
    let exposable = item
        .fields
        .get(SSH_FIELD_EXPOSABLE)
        .is_some_and(|v| v == "true");
    Some(KeyEntry {
        key_id: item_id.to_string(),
        public_blob,
        comment,
        exposable,
        constraints: parse_constraints(item.fields.get(SSH_FIELD_CONSTRAINTS)),
    })
}

/// The key, if and only if this principal is active, the owner paired it to this key, and the key is exposable.
/// Another principal's key, a key not in the pairing and a hidden key all answer `UnknownKey`.
fn bound_entry(
    vault: &Vault,
    inner: &Inner,
    principal: &str,
    key_id: &str,
) -> Result<KeyEntry, Refusal> {
    // Halted reads as locked to the signer: nothing is signed while the owner has halted agent access.
    if inner.data.halted {
        return Err(Refusal::Locked);
    }
    // A pairing without an OS user must be paired again before it signs (`repair_required`, as for calls). The
    // SSH refusal set has no repair variant, so it answers like an unpaired key: nothing is signed.
    let paired = inner.data.principals.iter().any(|p| {
        p.id == principal
            && p.status == PrincipalStatus::Active
            && p.strikes < SUSPEND_AFTER
            && p.peer.user.is_some()
            && p.ssh_keys.iter().any(|k| k == key_id)
    });
    if !paired {
        return Err(Refusal::UnknownKey);
    }
    let entry = ssh_entry(vault, key_id).ok_or(Refusal::UnknownKey)?;
    if !entry.exposable {
        return Err(Refusal::UnknownKey);
    }
    Ok(entry)
}

/// The seed of an `SshKey` item as bytes. The `SecretString` is gone when this returns; the bytes are zeroed on
/// drop.
fn read_seed(vault: &Vault, key_id: &str) -> Option<Zeroizing<Vec<u8>>> {
    let secret = vault.reveal(key_id, SSH_SECRET_SEED).ok()?;
    unhex(secret.expose())
}

fn refusal_status(r: Refusal) -> RStatus {
    match r {
        Refusal::Expired | Refusal::ApprovalTimedOut => RStatus::Expired,
        Refusal::Locked
        | Refusal::KeyMaterial
        | Refusal::Internal
        | Refusal::ApprovalUnavailable
        | Refusal::UnsupportedAlgorithm => RStatus::Unavailable,
        _ => RStatus::Denied,
    }
}

/// What one sign request is, for receipts and the approval entry.
struct SshUse<'a> {
    principal: &'a str,
    entry: &'a KeyEntry,
    ctx: &'a SignContext,
    request_id: &'a str,
}

/// What the data is, as the action, and what it is for: the verified host of a login (`no_host` when there is none), or
/// the namespace of a signature, which the requesting program chose.
fn ssh_purpose(ctx: &SignContext, no_host: &str) -> (&'static str, String) {
    match &ctx.kind {
        RequestKind::SessionAuth => {
            let host = ctx.host_key_fingerprint.clone();
            ("login", host.unwrap_or_else(|| no_host.to_string()))
        }
        RequestKind::SshSig { namespace } => (
            "signature",
            format!("namespace {}", clean_text(namespace, 64)),
        ),
        RequestKind::Unknown => ("unknown_data", "unknown".to_string()),
    }
}

/// One receipt for a sign decision: what was signed as the action, its purpose as the target and the key fingerprint as
/// the path. Never the data, the signature or a key.
fn ssh_note(
    inner: &mut Inner,
    now: u64,
    u: &SshUse<'_>,
    decision: &str,
    status: RStatus,
) -> JobResult<String> {
    let key_fp = ssh_fingerprint(&u.entry.public_blob);
    let (action, target) = ssh_purpose(u.ctx, "unbound");
    add_receipt(
        inner,
        now,
        ReceiptSeed {
            principal_id: u.principal,
            request_id: u.request_id,
            task_id: "ssh",
            service: &u.entry.comment,
            connector: "ssh",
            action,
            target: &target,
            method: "SIGN",
            path: &key_fp,
            decision: Some(decision.to_string()),
            status,
        },
    )
}

/// Record a refusal and hand it back. If the receipt cannot be made, the answer is `Internal`: a decision is not
/// left unrecorded and then reported as made.
fn ssh_deny(inner: &mut Inner, now: u64, u: &SshUse<'_>, reason: Refusal) -> Refusal {
    match ssh_note(inner, now, u, reason.code(), refusal_status(reason)) {
        Ok(_) => reason,
        Err(_) => Refusal::Internal,
    }
}

/// Queue one confirmation for the owner. The plan hash covers what the data is, the principal, the key, the verified host and the
/// SHA-256 of the exact data, plus a fresh nonce, so an approval releases this one request and no other.
fn file_ssh_pending(
    inner: &mut Inner,
    now: u64,
    u: &SshUse<'_>,
    data_sha256: &[u8; 32],
) -> Result<(), Refusal> {
    let mine = inner
        .pending
        .iter()
        .filter(|p| p.state == ReqState::Pending && p.principal_id == u.principal)
        .count();
    let total = inner
        .pending
        .iter()
        .filter(|p| p.state == ReqState::Pending)
        .count();
    if mine >= PENDING_PER_PRINCIPAL || total >= PENDING_TOTAL {
        return Err(Refusal::RateLimited);
    }
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| Refusal::Internal)?;
    let key_fp = ssh_fingerprint(&u.entry.public_blob);
    let (action, host) = ssh_purpose(u.ctx, "unverified");
    let data_hex = hex(data_sha256);
    let plan = sha_hex(&[
        "rightpass-ssh-plan/2",
        action,
        u.principal,
        &u.entry.key_id,
        &key_fp,
        &host,
        &data_hex,
        &hex(&nonce),
    ]);
    let pid = u
        .ctx
        .client
        .pid
        .map(|p| p.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let claimed = u
        .ctx
        .claimed
        .as_ref()
        .map(|c| clean_text(&format!("{}@{} ({})", c.username, c.service, c.method), 120));
    inner.pending.push(Pending {
        request_id: u.request_id.to_string(),
        principal_id: u.principal.to_string(),
        alias: clean_text(&u.entry.comment, 64),
        resource_id: u.entry.key_id.clone(),
        connector: "ssh".to_string(),
        action: action.to_string(),
        host,
        method: "SIGN".to_string(),
        path: key_fp,
        exact: true,
        claimed_target: claimed,
        reason: clean_text(
            &format!(
                "ssh {action}; client pid {pid}; data sha256 {}",
                data_hex.get(..16).unwrap_or("")
            ),
            200,
        ),
        task_id: "ssh".to_string(),
        requested_seconds: None,
        plan_hash: plan,
        created_at: now,
        expires_at: now.saturating_add(SSH_APPROVAL_SECS),
        state: ReqState::Pending,
        settled_at: 0,
        grant_expires_at: None,
        once: None,
        ssh: true,
        asked: None,
        grant_id: None,
        lines: Vec::new(),
        write: None,
    });
    Ok(())
}

impl Core {
    fn vault_handle(&self) -> Option<VaultHandle> {
        lock(&self.vault).clone()
    }

    /// `write`, for the SSH side: the vault comes from the handle the command set gave the hook, and a refusal of
    /// the signer's own kind travels out as `Err(Refusal)` after the closure's receipts were still written. Any
    /// failure of the vault or the state (locked, no handle, corrupt record, disk) is `Locked`: nothing is listed
    /// and nothing is signed.
    fn ssh_write<R>(
        &self,
        f: impl FnOnce(&Vault, &mut Inner, u64) -> Result<R, Refusal>,
    ) -> Result<R, Refusal> {
        let handle = self.vault_handle().ok_or(Refusal::Locked)?;
        let access = handle.access();
        match self.write(&access, |vault, inner, now| Ok(f(vault, inner, now))) {
            Ok(outcome) => outcome,
            Err(_) => Err(Refusal::Locked),
        }
    }

    /// Principals that have an SSH endpoint now: active, paired to at least one `SshKey` item that is exposable,
    /// not expired and signable. Empty while the vault is locked or before `attach_vault`. Takes the vault lock for
    /// one short read, so it must not be called with that lock held (the host's reconcile thread calls it).
    pub fn ssh_principals(&self) -> Vec<String> {
        self.ssh_write(|vault, inner, now| {
            if inner.data.halted {
                return Ok(Vec::new());
            }
            Ok(inner
                .data
                .principals
                .iter()
                .filter(|p| p.status == PrincipalStatus::Active && p.peer.user.is_some())
                .filter(|p| {
                    p.ssh_keys.iter().any(|k| {
                        ssh_entry(vault, k)
                            .is_some_and(|e| e.exposable && !e.constraints.is_expired(now))
                    })
                })
                .map(|p| p.id.clone())
                .collect())
        })
        .unwrap_or_default()
    }

    /// Block until the owner decides the queued SSH confirmation `request_id`, its deadline passes, or a lock or
    /// revocation removes it. Holds only the state lock, and only to read the queue: the `Condvar` releases it
    /// while waiting. The entry is removed whatever the outcome.
    fn await_ssh_decision(&self, request_id: &str) -> ApprovalOutcome {
        let mut guard = lock(&self.inner);
        loop {
            let now = (self.clock)();
            let state = guard
                .pending
                .iter()
                .find(|p| p.request_id == request_id)
                .map(|p| (p.state, p.expires_at));
            let outcome = match state {
                None | Some((ReqState::Cancelled, _)) => Some(ApprovalOutcome::Unavailable),
                Some((ReqState::Approved, _)) => Some(ApprovalOutcome::Approved),
                Some((ReqState::Denied, _)) => Some(ApprovalOutcome::Denied),
                Some((ReqState::Expired, _)) => Some(ApprovalOutcome::TimedOut),
                Some((ReqState::Pending, expires_at)) if now == 0 || now >= expires_at => {
                    settle(&mut guard, request_id, ReqState::Expired, now, None);
                    Some(ApprovalOutcome::TimedOut)
                }
                Some((ReqState::Pending, _)) => None,
            };
            if let Some(outcome) = outcome {
                guard.pending.retain(|p| p.request_id != request_id);
                return outcome;
            }
            guard = match self.decided.wait_timeout(guard, SSH_WAIT_SLICE) {
                Ok((g, _timed_out)) => g,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

impl AgentEngine {
    /// The signer for one active principal: it lists and signs only the keys paired to that principal, and
    /// re-checks the pairing on every call. `None` for an unknown or revoked principal, or a locked vault.
    pub fn ssh_signer(self: &Arc<Self>, principal: &str) -> Option<Arc<dyn SshSigner>> {
        let active = self
            .ssh_write(|_vault, inner, _now| {
                Ok(inner.data.principals.iter().any(|p| {
                    p.id == principal
                        && p.status == PrincipalStatus::Active
                        && p.peer.user.is_some()
                }))
            })
            .ok()?;
        if !active {
            return None;
        }
        let signer: Arc<dyn SshSigner> = Arc::new(PrincipalSigner {
            engine: Arc::clone(self),
            principal: principal.to_string(),
        });
        Some(signer)
    }
}

/// The `SshSigner` of one principal. It holds no key and no vault lock: every call goes through
/// `AgentEngine::ssh_write`, which takes the vault lock for the closure only.
struct PrincipalSigner {
    engine: Arc<AgentEngine>,
    principal: String,
}

impl SshSigner for PrincipalSigner {
    fn identities(&self) -> Vec<Identity> {
        self.engine
            .ssh_write(|vault, inner, now| {
                if inner.data.halted {
                    return Err(Refusal::Locked);
                }
                let rec = inner
                    .data
                    .principals
                    .iter()
                    .find(|p| {
                        p.id == self.principal
                            && p.status == PrincipalStatus::Active
                            && p.strikes < SUSPEND_AFTER
                            && p.peer.user.is_some()
                    })
                    .ok_or(Refusal::UnknownKey)?;
                Ok(rec
                    .ssh_keys
                    .iter()
                    .filter_map(|k| ssh_entry(vault, k))
                    .filter(|e| e.exposable && !e.constraints.is_expired(now))
                    .map(|e| Identity {
                        key_id: e.key_id,
                        public_blob: e.public_blob,
                        comment: e.comment,
                    })
                    .collect())
            })
            .unwrap_or_default()
    }

    fn sign(
        &self,
        key_id: &str,
        data: &[u8],
        flags: u32,
        context: &SignContext,
    ) -> Result<Signature, Refusal> {
        if flags != 0 {
            return Err(Refusal::UnsupportedFlags);
        }
        let engine = &self.engine;
        let request_id = random_hex("rq_", 16).map_err(|_| Refusal::Internal)?;
        let data_sha256 = ssh_sha256(data);

        // Step A, under the locks: pairing, rate, policy; if the key says confirm, queue the confirmation.
        let confirm = engine.ssh_write(|vault, inner, now| {
            let entry = bound_entry(vault, inner, &self.principal, key_id)?;
            let u = SshUse {
                principal: &self.principal,
                entry: &entry,
                ctx: context,
                request_id: &request_id,
            };
            if !rate_take(
                inner,
                format!("{}:ssh", self.principal),
                now,
                HEAVY_PER_WINDOW,
            ) {
                return Err(Refusal::RateLimited);
            }
            match ssh_decide(&entry.constraints, context, now) {
                SshDecision::Refuse(reason) => Err(ssh_deny(inner, now, &u, reason)),
                SshDecision::Allow => Ok(false),
                SshDecision::Confirm => {
                    file_ssh_pending(inner, now, &u, &data_sha256)?;
                    Ok(true)
                }
            }
        })?;

        // The wait, with no lock held but the state lock inside the Condvar.
        let outcome = confirm.then(|| engine.await_ssh_decision(&request_id));

        // Step B, one critical section: everything is checked again (the wait can be long), then the seed is
        // read, used and zeroized, and the receipt is written. If the receipt cannot be persisted, `write`
        // fails and the signature is dropped with it.
        engine.ssh_write(|vault, inner, now| {
            let entry = bound_entry(vault, inner, &self.principal, key_id)?;
            let u = SshUse {
                principal: &self.principal,
                entry: &entry,
                ctx: context,
                request_id: &request_id,
            };
            match outcome {
                None | Some(ApprovalOutcome::Approved) => {}
                Some(ApprovalOutcome::Denied) => {
                    return Err(ssh_deny(inner, now, &u, Refusal::ApprovalDenied));
                }
                Some(ApprovalOutcome::TimedOut) => {
                    return Err(ssh_deny(inner, now, &u, Refusal::ApprovalTimedOut));
                }
                Some(ApprovalOutcome::Unavailable) => {
                    return Err(ssh_deny(inner, now, &u, Refusal::ApprovalUnavailable));
                }
            }
            let approved = outcome == Some(ApprovalOutcome::Approved);
            match ssh_decide(&entry.constraints, context, now) {
                SshDecision::Refuse(reason) => return Err(ssh_deny(inner, now, &u, reason)),
                // The key now asks for confirmation that nobody gave: constraints changed during the wait.
                SshDecision::Confirm if !approved => {
                    return Err(ssh_deny(inner, now, &u, Refusal::ApprovalUnavailable));
                }
                SshDecision::Confirm | SshDecision::Allow => {}
            }
            let Some(seed) = read_seed(vault, key_id) else {
                return Err(ssh_deny(inner, now, &u, Refusal::KeyMaterial));
            };
            let signed = sign_with(&entry.public_blob, &seed, data);
            drop(seed);
            match signed {
                Ok(signature) => {
                    let label = if approved {
                        "approved_by_owner"
                    } else {
                        "allowed_by_key_policy"
                    };
                    ssh_note(inner, now, &u, label, RStatus::Ok).map_err(|_| Refusal::Internal)?;
                    Ok(signature)
                }
                Err(reason) => Err(ssh_deny(inner, now, &u, reason)),
            }
        })
    }
}

impl Core {
    fn approvals(&self, access: &VaultAccess<'_>, caller: &Caller<'_>) -> JobResult<Value> {
        self.window(access, caller, |vault, inner, _now| {
            let items: Vec<Value> = inner
                .pending
                .iter()
                .filter(|p| p.state == ReqState::Pending)
                .map(|p| {
                    let who = inner
                        .data
                        .principals
                        .iter()
                        .find(|r| r.id == p.principal_id);
                    let once = p.once.as_ref().map(|once| {
                        let (query, body, complete) = shown_once(&once.plan);
                        json!({ "query": query, "body": body, "complete": complete })
                    });
                    let item = vault.get(&p.resource_id).ok().map(|i| i.title);
                    let asked = p.asked.as_deref();
                    let kind = asked.map_or(UseKind::Call, |a| a.terms.kind);
                    let code = matching_code(&p.request_id, &p.plan_hash);
                    // What the engine knows, apart from what the agent says.
                    let checked = json!({
                        "agent": who.map(|r| r.display_name.clone()),
                        "prompt": p.lines,
                        "item": item,
                        "field": asked.map(|a| a.terms.field.clone()),
                        "use": if p.ssh { "ssh_sign" } else { kind.name() },
                        "tier": kind.tier(),
                        "host": p.host,
                        "methods": asked.map_or_else(|| vec![p.method.clone()], |a| a.methods.clone()),
                        "paths": asked.map_or_else(|| vec![p.path.clone()], |a| a.paths.clone()),
                        "command": asked.and_then(|a| a.terms.command.as_ref()).map(|c| c.line()),
                        "command_directory": asked.and_then(|a| a.terms.command.as_ref()).map(|c| c.cwd.clone()),
                        "command_variable": asked.and_then(|a| a.terms.command.as_ref()).map(|c| c.variable.clone()),
                        "command_sha256": asked.and_then(|a| a.terms.command.as_ref()).map(|c| c.sha256.clone()),
                        "auth_header": asked.filter(|a| a.terms.kind == UseKind::Proxy).map(|a| a.terms.auth_header.clone()),
                        "auth_prefix": asked.filter(|a| a.terms.kind == UseKind::Proxy).map(|a| a.terms.auth_prefix.clone()),
                        "fill_target": asked.and_then(|a| a.terms.fill_target.clone()),
                        "permissions": asked.map(|a| a.terms.permissions.clone()),
                        "repositories": asked.map(|a| a.terms.repositories.clone()),
                        "idle_seconds": asked.and_then(|a| a.terms.idle_seconds),
                        "duration_seconds": if p.ssh || p.once.is_some() {
                            None
                        } else {
                            Some(p.requested_seconds.unwrap_or(DEFAULT_GRANT_SECONDS))
                        },
                        "uses": if p.ssh || p.once.is_some() {
                            1
                        } else {
                            asked.map_or(kind.default_uses(), |a| a.uses)
                        },
                    });
                    json!({
                        "code": code,
                        "checked": checked,
                        "stated": { "reason": p.reason, "claimed_target": p.claimed_target },
                        "default": "deny",
                        "once": once.or_else(|| p.write.as_ref().map(|w| json!({
                            "query": w.query, "body": w.body, "complete": w.complete,
                            "content_type": w.content_type,
                        }))),
                        "request_id": p.request_id,
                        "plan_hash": p.plan_hash,
                        "principal_id": p.principal_id,
                        "display_name": who.map(|r| r.display_name.clone()),
                        "harness": who.map(|r| r.harness.clone()),
                        "service": p.alias,
                        "operation": if p.ssh { "ssh_sign" } else { "connector_call" },
                        "connector": p.connector,
                        "action": p.action,
                        "host": p.host,
                        "method": p.method,
                        "path": p.path,
                        "exact": p.exact,
                        "claimed_target": p.claimed_target,
                        "reason": p.reason,
                        "task_id": p.task_id,
                        "requested_duration_seconds": p.requested_seconds,
                        "created_at": p.created_at,
                        "expires_at": p.expires_at,
                    })
                })
                .collect();
            Ok(json!({ "approvals": items }))
        })
    }

    fn decide(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
        approval: Option<(Approval, String)>,
    ) -> JobResult<Value> {
        let request_id = ident(params, "request_id", 128)?.to_string();
        let approve = match text(params, "decision") {
            Some("approve") => true,
            Some("deny") => false,
            _ => return Err(invalid()),
        };
        let plan_hash_given = text(params, "plan_hash").map(str::to_string);
        let duration = opt_u64(params, "duration_seconds")?;
        let uses = opt_u64(params, "uses")?;
        let allow_output = params.get("allow_output").and_then(Value::as_bool) == Some(true);
        self.window(access, caller, move |vault, inner, now| {
            let p = inner
                .pending
                .iter()
                .find(|p| p.request_id == request_id)
                .cloned()
                .ok_or_else(|| refuse("unknown_request", "no such request"))?;
            if p.state != ReqState::Pending {
                return Err(refuse("already_decided", "the request is already decided"));
            }
            if now >= p.expires_at {
                settle(inner, &request_id, ReqState::Expired, now, None);
                return Err(refuse("expired", "the request has expired"));
            }
            let seed = |status: RStatus, label: &str| ReceiptSeed {
                principal_id: &p.principal_id,
                request_id: &p.request_id,
                task_id: &p.task_id,
                service: &p.alias,
                connector: &p.connector,
                action: &p.action,
                target: &p.host,
                method: &p.method,
                path: &p.path,
                decision: Some(label.to_string()),
                status,
            };
            if !approve {
                settle(inner, &request_id, ReqState::Denied, now, None);
                add_receipt(inner, now, seed(RStatus::Denied, "denied_by_owner"))?;
                strike(inner, &p.principal_id);
                self.end_if_suspended(inner, &p.principal_id);
                return Ok(json!({ "request_id": request_id, "status": "denied" }));
            }
            // The approval is bound to the exact plan the owner was shown.
            if plan_hash_given.as_deref() != Some(p.plan_hash.as_str()) {
                return Err(refuse(
                    "plan_mismatch",
                    "the approval does not match the request",
                ));
            }
            // The owner was checked for this exact plan, and nothing was locked or revoked while they answered.
            let Some((approval, statement)) = approval.clone() else {
                return Err(refuse("owner_refused", "the owner was not checked"));
            };
            if statement != statement_of(&p) {
                return Err(refuse("plan_mismatch", "the approval does not match the request"));
            }
            if p.ssh {
                // An SSH confirmation: no grant. It releases the one waiting signer, and only while the
                // principal is still active and still paired to this key.
                let live = p.principal_id == system_ssh::SYSTEM_PRINCIPAL
                    && lock(&self.system_ssh).is_some()
                    || inner.data.principals.iter().any(|r| {
                    r.id == p.principal_id
                        && r.status == PrincipalStatus::Active
                        && r.ssh_keys.iter().any(|k| k == &p.resource_id)
                });
                if !live {
                    return Err(refuse(
                        "revoked",
                        "the principal or the key is no longer paired",
                    ));
                }
                settle(inner, &request_id, ReqState::Approved, now, None);
                add_receipt(inner, now, seed(RStatus::Ok, "approved_by_owner"))?;
                return Ok(json!({
                    "request_id": request_id,
                    "status": "approved",
                    "expires_at": p.expires_at,
                    "uses": 1,
                }));
            }
            // A principal paired without an OS user gets no new grant until it is paired again.
            if inner
                .data
                .principals
                .iter()
                .any(|r| r.id == p.principal_id && r.peer.user.is_none())
            {
                return Err(repair_required());
            }
            let still_paired = inner.data.principals.iter().any(|r| {
                r.id == p.principal_id
                    && r.status == PrincipalStatus::Active
                    && r.aliases.iter().any(|b| {
                        b.alias == p.alias
                            && b.item_id == p.resource_id
                            && b.connector == p.connector
                    })
            });
            // A write through a proxy rides on a grant, which is checked again when it is sent.
            if p.write.is_none() && !still_paired {
                return Err(refuse(
                    "revoked",
                    "the principal or the alias is no longer paired",
                ));
            }
            if let Some(write) = &p.write {
                if !write.complete {
                    return Err(refuse(
                        "not_shown_in_full",
                        "the request is too long or has hidden characters, so it cannot be approved",
                    ));
                }
                if uses.is_some_and(|n| n != 1) {
                    return Err(invalid());
                }
                let expires_at = now.saturating_add(SETTLED_KEEP_SECS);
                settle(inner, &request_id, ReqState::Approved, now, Some(expires_at));
                add_receipt(inner, now, seed(RStatus::Ok, "approved_by_owner"))?;
                return Ok(json!({
                    "request_id": request_id,
                    "status": "approved",
                    "expires_at": expires_at,
                    "uses": 1,
                }));
            }
            if let Some(once) = &p.once {
                // The owner cannot approve text the window could not show in full, whatever the window sends.
                if !shown_once(&once.plan).2 {
                    return Err(refuse(
                        "not_shown_in_full",
                        "the request is too long or has hidden characters, so it cannot be approved",
                    ));
                }
                if uses.is_some_and(|n| n != 1) {
                    return Err(invalid());
                }
                let expires_at = now.saturating_add(SETTLED_KEEP_SECS);
                settle(
                    inner,
                    &request_id,
                    ReqState::Approved,
                    now,
                    Some(expires_at),
                );
                add_receipt(inner, now, seed(RStatus::Ok, "approved_by_owner"))?;
                return Ok(json!({
                    "request_id": request_id,
                    "status": "approved",
                    "expires_at": expires_at,
                    "uses": 1,
                }));
            }
            let kind = p.asked.as_ref().map_or(UseKind::Call, |a| a.terms.kind);
            let seconds = duration
                .or(p.requested_seconds)
                .unwrap_or(DEFAULT_GRANT_SECONDS);
            let budget = uses.unwrap_or_else(|| {
                p.asked
                    .as_ref()
                    .map_or_else(|| kind.default_uses(), |a| a.uses)
            });
            if seconds == 0 || seconds > MAX_GRANT_SECONDS || budget == 0 || budget > MAX_USES {
                return Err(invalid());
            }
            let expires_at = now.saturating_add(seconds);
            let id = random_hex("gr_", 16)?;
            let mut asked = p.asked.as_deref().cloned().unwrap_or_else(|| Asked {
                terms: Terms {
                    field: inner
                        .data
                        .principals
                        .iter()
                        .filter(|r| r.id == p.principal_id)
                        .flat_map(|r| &r.aliases)
                        .find(|b| b.alias == p.alias)
                        .map(|b| b.secret_field.clone())
                        .unwrap_or_default(),
                    ..Terms::default()
                },
                host: p.host.clone(),
                methods: vec![p.method.clone()],
                paths: vec![p.path.clone()],
                uses: budget,
            });
            asked.terms.show_output = asked.terms.kind == UseKind::Run && allow_output;
            let stored = grant_from(
                &p,
                &asked,
                GrantIssue {
                    id: id.clone(),
                    expires_at,
                    uses: budget,
                    now,
                    destination: destination_of(vault, &p.resource_id),
                    approval: StoredApproval::new(
                        approval,
                        now,
                        matching_code(&p.request_id, &p.plan_hash),
                        statement,
                    ),
                },
            )?;
            inner.data.grants.push(stored);
            inner
                .data
                .grants
                .retain(|g| g.grant.expires_at.saturating_add(GRANT_KEEP_SECS) > now);
            inner.dirty_state = true;
            settle(
                inner,
                &request_id,
                ReqState::Approved,
                now,
                Some(expires_at),
            );
            if let Some(entry) = inner.pending.iter_mut().find(|e| e.request_id == request_id) {
                entry.grant_id = Some(id.clone());
            }
            add_receipt(inner, now, seed(RStatus::Ok, "approved_by_owner"))?;
            Ok(json!({
                "request_id": request_id,
                "status": "approved",
                "grant_id": id,
                "expires_at": expires_at,
                "uses": budget,
            }))
        })
    }

    /// An approval asks the owner first, with no lock held, then decides. A denial needs no check.
    fn decide_checked(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        if text(params, "decision") != Some("approve") {
            return self.decide(access, caller, params, None);
        }
        let request_id = ident(params, "request_id", 128)?.to_string();
        let shown = text(params, "plan_hash").map(str::to_string);
        let found = self.window(access, caller, |_vault, inner, now| {
            Ok(inner
                .pending
                .iter()
                .find(|p| p.request_id == request_id && p.state == ReqState::Pending)
                .filter(|p| now < p.expires_at && shown.as_deref() == Some(p.plan_hash.as_str()))
                .map(|p| {
                    let who = inner
                        .data
                        .principals
                        .iter()
                        .find(|r| r.id == p.principal_id)
                        .map_or("the system SSH agent", |r| r.display_name.as_str());
                    let mut reason = format!(
                        "Approve {who}: {} {}, code {}",
                        if p.ssh { "SSH sign" } else { &p.action },
                        p.host,
                        matching_code(&p.request_id, &p.plan_hash)
                    );
                    cut(&mut reason, 200);
                    (reason, statement_of(p))
                }))
        })?;
        // Nothing to approve: `decide` says why.
        let Some((reason, statement)) = found else {
            return self.decide(access, caller, params, None);
        };
        let epoch = self.epoch.load(Ordering::SeqCst);
        let approval = self.confirm_owner(access, &reason, &statement, params)?;
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return Err(refuse(
                "locked",
                "the vault locked or access changed while you were asked",
            ));
        }
        self.decide(access, caller, params, Some((approval, statement)))
    }

    fn confirm_owner(
        &self,
        access: &VaultAccess<'_>,
        reason: &str,
        statement: &str,
        params: &Value,
    ) -> JobResult<Approval> {
        let password = text(params, "password");
        let answer = match self.owner_check(access, password) {
            OwnerAnswer::Ask(check) => check.confirm(reason, statement, password),
            OwnerAnswer::Password(right) => {
                if right? {
                    Ok(Approval {
                        method: "password".to_string(),
                        signature: None,
                    })
                } else {
                    Err(OwnerRefusal::PasswordWrong)
                }
            }
        };
        answer.map_err(|e| refuse(e.code(), "the owner check did not pass"))
    }

    /// Pairing gives an agent a way in, so the owner is checked for it too.
    fn pair_checked(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        // Locked, or an agent's connection: refused before any prompt.
        self.window(access, caller, |_vault, _inner, _now| Ok(()))?;
        let mut asked = params.clone();
        if let Some(object) = asked.as_object_mut() {
            object.remove("password");
        }
        let statement = sha_hex(&["pair", &wire::canonical(&asked)]);
        let mut reason = format!(
            "Pair the agent {} with Ward",
            clean_text(text(params, "display_name").unwrap_or(""), 80)
        );
        cut(&mut reason, 200);
        let epoch = self.epoch.load(Ordering::SeqCst);
        self.confirm_owner(access, &reason, &statement, params)?;
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return Err(refuse(
                "locked",
                "the vault locked or access changed while you were asked",
            ));
        }
        self.pair(access, caller, params)
    }

    fn principals(&self, access: &VaultAccess<'_>, caller: &Caller<'_>) -> JobResult<Value> {
        self.window(access, caller, |_vault, inner, now| {
            let list: Vec<Value> = inner
                .data
                .principals
                .iter()
                .map(|r| {
                    let grants: Vec<Value> = inner
                        .data
                        .grants
                        .iter()
                        .filter(|g| g.grant.principal_id == r.id)
                        .map(|g| {
                            json!({
                                "service": g.alias,
                                "host": g.grant.audience,
                                "methods": g.grant.allowed_methods,
                                "paths": g.grant.path_templates,
                                "expires_at": g.grant.expires_at,
                                "uses_left": g.grant.use_budget,
                                "active": g.grant.expires_at > now && g.grant.use_budget > 0,
                            })
                        })
                        .collect();
                    json!({
                        "id": r.id,
                        "display_name": r.display_name,
                        "harness": r.harness,
                        "status": match r.status {
                            PrincipalStatus::Active => "active",
                            PrincipalStatus::Revoked => "revoked",
                        },
                        "peer": { "executable": r.peer.executable, "user": r.peer.user },
                        "aliases": r.aliases.iter().map(|b| json!({
                            "alias": b.alias,
                            "connector": b.connector,
                            "item_id": b.item_id,
                            "secret_field": b.secret_field,
                        })).collect::<Vec<_>>(),
                        "ssh_keys": r.ssh_keys,
                        "paired_at": r.paired_at,
                        "re_pair_required": r.status == PrincipalStatus::Active && r.token_sha256.is_none() && r.public_key.is_none(),
                        "revoked_at": r.revoked_at,
                        "connected": inner.bindings.values().any(|b| b.principal == r.id),
                        "public_key": r.public_key,
                        "suspended": r.strikes >= SUSPEND_AFTER,
                        "grants": grants,
                    })
                })
                .collect();
            Ok(json!({ "principals": list }))
        })
    }

    fn pair(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let display_name = clean_text(text(params, "display_name").ok_or_else(invalid)?, 80);
        if display_name.is_empty() {
            return Err(invalid());
        }
        let harness = text(params, "harness")
            .map(|h| clean_text(h, 64))
            .unwrap_or_default();
        let peer = params
            .get("peer")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let executable = match peer.get("executable").and_then(Value::as_str) {
            Some(e) if valid_exe(e) => e.to_string(),
            _ => return Err(invalid()),
        };
        // A pairing names the OS user the peer runs as. Without one it is refused, new or repaired; a stored pairing
        // without one is repaired by pairing it again with one.
        let user = match peer.get("user") {
            None | Some(Value::Null) => {
                return Err(refuse(
                    "user_required",
                    "a pairing needs the OS user the peer runs as",
                ))
            }
            Some(Value::String(u)) if valid_user(u) => u.clone(),
            Some(_) => return Err(invalid()),
        };
        let public_key = match text(params, "public_key") {
            Some(k) if wire::is_public_key(k) => Some(k.to_string()),
            Some(_) => return Err(invalid()),
            None => None,
        };
        let aliases = parse_aliases(params.get("aliases"))?;
        let ssh_keys = parse_ssh_keys(params.get("ssh_keys"))?;
        let existing = opt_ident(params, "principal_id", 128)?;
        let rotate = match params.get("rotate_token") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(rotate)) => *rotate,
            Some(_) => return Err(invalid()),
        };
        self.window(access, caller, move |vault, inner, now| {
            // Only an `SshKey` item that has a seed and a public key this agent can sign for. Whether the key is
            // exposable is not checked here: it is checked at every list and every signature.
            if let Some(ids) = &ssh_keys {
                for id in ids {
                    let has_seed = vault
                        .get(id)
                        .is_ok_and(|item| item.secret_fields.iter().any(|f| f == SSH_SECRET_SEED));
                    if !has_seed || ssh_entry(vault, id).is_none() {
                        return Err(invalid());
                    }
                }
            }
            let mut bindings = Vec::new();
            if let Some(specs) = &aliases {
                for s in specs {
                    let generic = s.connector.is_empty();
                    if !generic && self.gateway.connector(&s.connector).is_none() {
                        return Err(invalid());
                    }
                    // Only an API credential item (or, with no connector, a login), and only a field it really has.
                    let item = vault.get(&s.item_id).map_err(|_| invalid())?;
                    if !(item.kind == ItemKind::ApiCredential
                        || generic && item.kind == ItemKind::Login)
                        || !item.secret_fields.iter().any(|f| f == &s.secret_field)
                    {
                        return Err(invalid());
                    }
                    bindings.push(AliasBinding {
                        alias: s.alias.clone(),
                        connector: s.connector.clone(),
                        item_id: s.item_id.clone(),
                        secret_field: s.secret_field.clone(),
                    });
                }
            }
            let peer = PeerExpectation {
                executable,
                user: Some(user),
            };
            // Made before the record is touched, so a failure to make one changes nothing. Kept only when it is
            // issued: a new pairing, a record without one, or `rotate_token`.
            let token = Zeroizing::new(random_hex("at_", 32)?);
            let mut issued = true;
            let id = match existing {
                Some(id) => {
                    let rec = inner
                        .data
                        .principals
                        .iter_mut()
                        .find(|r| r.id == id && r.status == PrincipalStatus::Active)
                        .ok_or_else(invalid)?;
                    if public_key.is_some() {
                        rec.public_key = public_key;
                    }
                    if rec.public_key.is_none() && !lock(&self.hosts).trust_peer {
                        return Err(key_required());
                    }
                    rec.strikes = 0;
                    rec.display_name = display_name;
                    rec.harness = harness;
                    rec.peer = peer;
                    if aliases.is_some() {
                        rec.aliases = bindings;
                    }
                    if let Some(ids) = ssh_keys {
                        rec.ssh_keys = ids;
                    }
                    issued = rotate || rec.token_sha256.is_none();
                    if issued {
                        rec.token_sha256 = Some(token_digest(&token));
                    }
                    // A changed pairing is a new identity check: every connection says hello again.
                    inner.bindings.retain(|_, b| b.principal != id);
                    id
                }
                None => {
                    if public_key.is_none() && !lock(&self.hosts).trust_peer {
                        return Err(key_required());
                    }
                    if inner.data.principals.len() >= MAX_PRINCIPALS {
                        return Err(refuse("limit", "too many paired principals"));
                    }
                    let id = random_hex("ag_", 12)?;
                    inner.data.principals.push(PrincipalRecord {
                        id: id.clone(),
                        display_name,
                        harness,
                        peer,
                        status: PrincipalStatus::Active,
                        aliases: bindings,
                        public_key,
                        strikes: 0,
                        ssh_keys: ssh_keys.unwrap_or_default(),
                        paired_at: now,
                        revoked_at: None,
                        token_sha256: Some(token_digest(&token)),
                    });
                    id
                }
            };
            inner.dirty_state = true;
            let mut answer = json!({ "principal_id": id, "status": "active" });
            if issued {
                // The only time the token leaves: the state keeps its digest.
                answer["principal_token"] = json!(token.as_str());
            }
            Ok(answer)
        })
    }

    fn revoke(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let id = ident(params, "principal_id", 128)?.to_string();
        self.window(access, caller, |_vault, inner, now| {
            let rec = inner
                .data
                .principals
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or_else(invalid)?;
            // First, so a call that already decided cannot read its secret from here on.
            self.epoch.fetch_add(1, Ordering::SeqCst);
            rec.status = PrincipalStatus::Revoked;
            rec.revoked_at = Some(now);
            let before = inner.data.grants.len();
            inner.data.grants.retain(|g| g.grant.principal_id != id);
            let removed = before - inner.data.grants.len();
            inner.data.idempotency.retain(|i| i.principal_id != id);
            // A revoked principal is refused before any key is read, so its pruned keys are of no use.
            inner.data.pruned_keys.remove(&id);
            for p in inner.pending.iter_mut() {
                let open = p.state == ReqState::Pending || p.once.is_some();
                if p.principal_id == id && open {
                    p.state = ReqState::Cancelled;
                    p.settled_at = now;
                }
            }
            inner.bindings.retain(|_, b| b.principal != id);
            self.drop_proxies(|grant| inner.data.grants.iter().any(|g| g.grant.id == grant));
            inner.dirty_state = true;
            Ok(json!({ "principal_id": id, "status": "revoked", "grants_removed": removed }))
        })
    }

    fn receipts(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        params: &Value,
    ) -> JobResult<Value> {
        let principal = opt_ident(params, "principal_id", 128)?;
        let limit = opt_u64(params, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
        self.window(access, caller, move |_vault, inner, _now| {
            let list: Vec<Value> = inner
                .receipts
                .iter()
                .rev()
                .filter(|r| principal.as_deref().is_none_or(|p| r.principal_id == p))
                .take(limit)
                .map(|r| receipt_json(r, false))
                .collect();
            Ok(json!({ "receipts": list }))
        })
    }
}

impl AgentHook for AgentEngine {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        // The system SSH agent's switch, which the host routes here (C6).
        if method == system_ssh::GET || method == system_ssh::SET {
            let out = self.0.system_ssh_method(vault, caller, method, params);
            self.decided.notify_all();
            return out;
        }
        // The grant methods (C6). The engine routes them here whichever endpoint they came in on.
        if method.starts_with("vault.grant.") {
            return self.0.grant_method(vault, caller, method, params);
        }
        // Defence in depth: the broker's method table already keeps the agent label off the window's
        // methods, and a connection that said hello is refused them again inside the window methods.
        if AGENT_WINDOW_METHODS.contains(&method) {
            if caller.channel != Channel::Window {
                return Err(forbidden());
            }
            let out = match method {
                "vault.agent.approvals" => self.approvals(vault, caller),
                "vault.agent.decide" => self.decide_checked(vault, caller, params),
                "vault.agent.principals" => self.principals(vault, caller),
                "vault.agent.pair" => self.pair_checked(vault, caller, params),
                "vault.agent.revoke" => self.revoke(vault, caller, params),
                "vault.agent.receipts" => self.receipts(vault, caller, params),
                "vault.agent.grants" => self.grant_list(vault, caller),
                "vault.agent.halt" | "vault.agent.resume" => {
                    if lock(&self.inner).bindings.contains_key(&caller.conn) {
                        return Err(forbidden());
                    }
                    // Lifting a halt gives every agent back what it had: the owner is checked. Halting is not.
                    if method == "vault.agent.resume" {
                        self.confirm_owner(
                            vault,
                            "Let agents use Ward again",
                            &sha_hex(&["resume"]),
                            params,
                        )?;
                    }
                    let stored = if method == "vault.agent.halt" {
                        self.halt()
                    } else {
                        self.resume()
                    };
                    Ok(json!({ "halted": self.is_halted(), "stored": stored }))
                }
                _ => Err(refuse("unknown_method", "unknown method")),
            };
            // A decision, a revocation or a changed pairing may release or cancel a waiting SSH signer. The
            // state is already written; the waiter re-reads the queue under the state lock.
            self.decided.notify_all();
            return out;
        }
        if AGENT_METHODS.contains(&method) {
            if caller.channel != Channel::Agent {
                return Err(forbidden());
            }
            if method != "vault.agent.hello" {
                self.signed(vault, caller, method, params)?;
            }
            return match method {
                "vault.agent.hello" => self.hello(vault, caller, params),
                "vault.agent.services" => self.services(vault, caller, params),
                "vault.agent.call" => self.run_call(vault, caller, params),
                "vault.agent.request" => self.request(vault, caller, params),
                "vault.agent.request.status" => self.request_status(vault, caller, params),
                "vault.agent.request.cancel" => self.request_cancel(vault, caller, params),
                "vault.agent.receipt" => self.receipt(vault, caller, params),
                "vault.agent.browser_login" | "vault.agent.ssh_sign" => {
                    self.unavailable(vault, caller)
                }
                _ => Err(refuse("unknown_method", "unknown method")),
            };
        }
        Err(refuse("unknown_method", "unknown method"))
    }

    /// The vault locked: drop the decrypted state, cancel queued requests, drop every binding and make an
    /// in-flight call unable to read its secret. Called by the engine with the vault lock held.
    fn on_lock(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        // Waiting SSH signers see their queue entry gone and answer "unavailable"; their next vault read fails.
        let mut inner = lock(&self.inner);
        inner.loaded = false;
        inner.data = Persisted::default();
        inner.receipts.clear();
        inner.collection = None;
        inner.state_item = None;
        inner.receipts_item = None;
        inner.dirty_state = false;
        inner.dirty_receipts = false;
        inner.pending.clear();
        inner.bindings.clear();
        drop(inner);
        self.drop_proxies(|_| false);
        self.decided.notify_all();
    }

    fn connection_closed(&self, conn: u64) {
        lock(&self.inner).bindings.remove(&conn);
    }

    /// The command set gives the hook its vault once, when the hook is installed (`VaultCommands::with_agent`).
    /// Only the SSH side uses it, and only inside `ssh_write`.
    fn attach_vault(&self, handle: VaultHandle) {
        *lock(&self.vault) = Some(handle);
        self.0.restore_system_ssh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn used(principal: &str, key: &str, at: u64) -> IdemRecord {
        IdemRecord {
            principal_id: principal.into(),
            key_hash: sha_hex(&[principal, key]),
            plan_hash: String::new(),
            receipt_id: String::new(),
            at,
        }
    }

    #[test]
    fn a_pruned_key_is_remembered_for_thirty_days_and_no_longer() {
        let mut inner = Inner::default();
        let start = 20_000 * DAY;
        inner.data.idempotency = vec![used("pr_a", "one", start), used("pr_b", "two", start + DAY)];
        idem_prune(&mut inner, start + DAY);
        assert_eq!(inner.data.idempotency.len(), 1);
        let hash = sha_hex(&["pr_a", "one"]);
        let known = |inner: &Inner| {
            inner
                .data
                .pruned_keys
                .get("pr_a")
                .is_some_and(|keys| tombs(keys).any(|(h, _)| h == tomb_hash(&hash)))
        };
        assert!(known(&inner));
        idem_prune(&mut inner, start + TOMB_DAYS * DAY);
        assert!(known(&inner));
        idem_prune(&mut inner, start + (TOMB_DAYS + 1) * DAY);
        assert!(!known(&inner));
    }

    #[test]
    fn a_full_receipts_log_drops_the_oldest_and_still_fits() {
        let long = ReceiptRecord {
            receipt_id: "rc_0".into(),
            request_id: "r".repeat(35),
            task_id: "t".repeat(128),
            principal_id: "p".repeat(27),
            service: "s".repeat(64),
            connector: "github".into(),
            action: "a".repeat(64),
            target: "h".repeat(253),
            method: "GET".into(),
            path: "/".repeat(512),
            decision: None,
            status: RStatus::Denied,
            http_status: None,
            at: 1,
            prev: String::new(),
            chain: String::new(),
        };
        let mut log = vec![long.clone(); RECEIPT_CAP];
        log.push(ReceiptRecord {
            receipt_id: "rc_new".into(),
            ..long
        });
        trim_receipts(&mut log);
        assert!(log.len() < RECEIPT_CAP);
        assert_eq!(log.last().map(|r| r.receipt_id.as_str()), Some("rc_new"));
        let size = serde_json::to_vec(&log)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        assert!(size <= RECEIPT_LOG_BYTES + 2);
    }

    #[test]
    fn an_ssh_approval_says_what_is_signed() {
        let mut ctx = SignContext {
            host_key_fingerprint: Some("SHA256:host".into()),
            session_id: None,
            forwarded: false,
            client: Default::default(),
            claimed: None,
            kind: RequestKind::SessionAuth,
        };
        assert_eq!(ssh_purpose(&ctx, "-"), ("login", "SHA256:host".into()));
        ctx.kind = RequestKind::SshSig {
            namespace: "git".into(),
        };
        assert_eq!(
            ssh_purpose(&ctx, "-"),
            ("signature", "namespace git".into())
        );
        ctx.kind = RequestKind::Unknown;
        assert_eq!(ssh_purpose(&ctx, "-"), ("unknown_data", "unknown".into()));
    }

    #[test]
    fn the_most_pruned_keys_leave_room_in_the_state_item() {
        let mut data = Persisted::default();
        for n in 0..TOMB_CAP {
            bury(
                &mut data,
                &used(&format!("pr_{}", n % 3), &n.to_string(), DAY),
            );
        }
        let kept: usize = data.pruned_keys.values().map(String::len).sum();
        assert_eq!(kept, TOMB_CAP * TOMB_CHARS);
        assert!(kept < 300 * 1024);
    }

    #[test]
    fn a_record_from_before_tokens_loads_and_has_no_digest() -> Result<(), serde_json::Error> {
        let old: PrincipalRecord = serde_json::from_value(json!({
            "id": "ag_1",
            "display_name": "agent",
            "harness": "h",
            "peer": { "executable": "/bin/mcp", "user": "501" },
            "status": "active",
            "aliases": [],
            "paired_at": 1,
        }))?;
        assert_eq!(old.token_sha256, None);
        assert!(serde_json::to_value(&old)?.get("token_sha256").is_none());
        Ok(())
    }

    #[test]
    fn hello_refuses_a_missing_or_wrong_token_and_a_pairing_without_one() {
        let digest = token_digest("at_right");
        let code = |digest: Option<&str>, token| check_token(digest, token).map_err(|e| e.code);
        assert_eq!(code(Some(&digest), None), Err("token_required".to_string()));
        assert_eq!(
            code(Some(&digest), Some("at_wrong")),
            Err("denied".to_string())
        );
        for token in [None, Some("at_right")] {
            assert_eq!(code(None, token), Err("re_pair_required".to_string()));
        }
        assert_eq!(code(Some(&digest), Some("at_right")), Ok(()));
    }

    #[test]
    fn a_token_matches_only_its_own_digest() {
        let digest = token_digest("at_aaaa");
        assert!(token_matches("at_aaaa", &digest));
        assert!(!token_matches("at_aaab", &digest));
        assert!(!token_matches("", &digest));
        assert!(!token_matches("at_aaaa", ""));
    }
}
