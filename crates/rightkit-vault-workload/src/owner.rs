//! The owner's half of enrolling an unattended machine and of revoking it, as vault commands. Window-only methods: never
//! register them for an agent or a command line.
//!
//! ```text
//! vault.workload.catalog                                   -> {connectors: [{id, actions: [name]}]}
//! vault.workload.list                                      -> {workloads: [{id, label, status, ...}], revocation_seq}
//! vault.workload.begin   {request}                         -> {session, offer, label, expires_in}
//! vault.workload.reveal  {session, reveal}                 -> {session, code, label}
//! vault.workload.issue   {session, code, days, grace_minutes?, principals?, programs?}
//!                                                          -> {id, package, expires_at}
//! vault.workload.revoke  {id}                              -> {id, seq, document}
//! vault.workload.revocations                               -> {seq, document}
//! ```
//!
//! * The machine runs the enrolment of feature `broker` and the owner moves four messages between it and the app (request,
//!   offer, reveal, and finally the package). The six-digit code is the `rk-pair/1` short code of `rightkit-vault-sync`
//!   (`ApproverSession`), bound to the machine's keys and to this engine's issuer id. It authenticates two things: that the
//!   keys the credential is issued to are the keys on that machine, and that the machine pins this issuer.
//! * A workload is NOT a roster device. The roster's devices receive collection keys and the account root key; a workload
//!   must receive neither. It receives a credential (scope, expiry, revocation id) signed by this engine's issuer key and
//!   individual shares: single secrets read from vault items the owner named, each sealed to the machine's own key.
//! * The issuer key is a random Ed25519 and X25519 pair kept in the OS credential store. It is not derived from the vault,
//!   the Secret Key or any roster key, and it signs only credentials and revocation lists.
//! * Revocation is a signed list with a rising sequence number. The engine keeps it in `<data>/workload/registry.json`
//!   and returns the signed document; the owner publishes it to the machine's revocation address, or hands it to the
//!   machine. The broker enforces it.
//! * An agent may be bound to a job ([`OidcSpec`]): its broker then also asks for the token the job's platform signed.
//!
//! * `programs` are server programs that are given their keys:
//!   `[{name, user, unit?, keys: [{name, item_id, secret_field}]}]`. At least one agent or one program is needed.
//!
//! The vault is read only inside `issue`, one field per share, and the value goes straight into a sealed blob. No method
//! here returns a secret.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rightkit_credentials::Store;
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobError, JobResult, Sink, VaultAccess, VaultHandle,
};
use rightkit_password_vault::{Error as VaultError, ItemKind, Vault};
use rightkit_vault_connectors::{github, stripe, Gateway, HttpTransport};
use rightkit_vault_sync::{
    ApproverSession, DeviceId, DeviceKeys, Error as SyncError, PairingRequest, PairingReveal,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::credential::{
    AliasSpec, Body, GrantSpec, KeySpec, PrincipalSpec, ProgramSpec, ShareSpec, DEFAULT_GRACE_SECS,
    MAX_GRACE_SECS, MAX_VALIDITY_SECS,
};
use crate::oidc::OidcSpec;
use crate::package::{share_plaintext, Package, SealedShare, PACKAGE_FORMAT};
use crate::revocation::{Entry, List};
use crate::text::{hex_encode, is_display_name, random_id, sha256};
use crate::{seal, OFFER_FORMAT, PAIRING_ACCOUNT, REQUEST_FORMAT, REVEAL_FORMAT};

/// Window-only methods. They are registered on the window's stdio command set only.
pub const WORKLOAD_METHODS: &[&str] = &[
    "vault.workload.catalog",
    "vault.workload.list",
    "vault.workload.begin",
    "vault.workload.reveal",
    "vault.workload.issue",
    "vault.workload.revoke",
    "vault.workload.revocations",
];

/// The OS credential store account of the issuer key (64 random bytes: two seeds).
const ISSUER_ACCOUNT: &str = "issuer-keys";

const REGISTRY_FILE: &str = "registry.json";
/// The longest registry read. It holds at most [`MAX_WORKLOADS`] short records.
const MAX_REGISTRY_BYTES: u64 = 4 * 1024 * 1024;

/// An enrollment that is not finished in this time is dropped.
const SESSION_TTL: Duration = Duration::from_secs(600);
const MAX_SESSIONS: usize = 8;
const MAX_WORKLOADS: usize = 256;
/// An expired workload stays listed this long.
const RECORD_KEEP_SECS: u64 = 30 * DAY_SECS;
const DAY_SECS: u64 = 24 * 60 * 60;
const MAX_DAYS: u64 = MAX_VALIDITY_SECS / DAY_SECS;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn refuse(code: &str, message: impl Into<String>) -> JobError {
    JobError::new(code, message)
}

fn invalid(message: &str) -> JobError {
    refuse("invalid", message)
}

fn text<'a>(params: &'a Value, name: &str) -> JobResult<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(&format!("missing text parameter `{name}`")))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn pairing_error(error: SyncError) -> JobError {
    refuse("pairing", error.to_string())
}

fn vault_error(error: VaultError) -> JobError {
    match error {
        VaultError::Locked => refuse("locked", "the vault is locked"),
        VaultError::Unknown(_) => refuse("unknown_item", "no such item"),
        _ => refuse("vault_error", "the vault could not complete the request"),
    }
}

/// One credential this engine issued. The registry keeps what the Workloads list shows, never a secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    label: String,
    workload: String,
    issued_at: u64,
    expires_at: u64,
    agents: Vec<String>,
    services: usize,
    #[serde(default)]
    programs: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Registry {
    #[serde(default)]
    workloads: Vec<Record>,
    /// The sequence number of the revocation list. It only goes up.
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    revoked: Vec<Entry>,
}

/// One enrollment in progress: the approver half of the short-code ceremony.
struct Session {
    approver: ApproverSession,
    label: String,
    started: Instant,
}

/// The engine-wide workload state. Cheap and inert until a method is called.
pub struct WorkloadHost {
    dir: PathBuf,
    store: Store,
    handle: Mutex<Option<VaultHandle>>,
    sessions: Mutex<BTreeMap<String, Session>>,
    /// One read-modify-write of the registry at a time.
    registry_lock: Mutex<()>,
    /// The standard connectors and their actions, for the owner's choice and for checking it.
    connectors: Vec<(String, Vec<String>)>,
}

fn standard_connectors() -> Result<Vec<(String, Vec<String>)>, String> {
    let gateway = Gateway::standard(Arc::new(HttpTransport::new()))
        .map_err(|e| format!("connectors: {e}"))?;
    let mut out = Vec::new();
    for id in [github::ID, stripe::ID] {
        if let Some(connector) = gateway.connector(id) {
            let actions = connector.actions().iter().map(|a| a.name.clone()).collect();
            out.push((id.to_string(), actions));
        }
    }
    Ok(out)
}

impl WorkloadHost {
    /// `dir` is this feature's own directory in the app's data; it holds the registry. `store` is a credential store
    /// opened on a namespace of its own; it holds the issuer key.
    pub fn new(dir: PathBuf, store: Store) -> Result<Arc<WorkloadHost>, String> {
        Ok(Arc::new(WorkloadHost {
            dir,
            store,
            handle: Mutex::new(None),
            sessions: Mutex::new(BTreeMap::new()),
            registry_lock: Mutex::new(()),
            connectors: standard_connectors()?,
        }))
    }

    /// Wraps the hook the vault command set is given, so the host sees the vault handle and every lock.
    pub fn hook(self: &Arc<Self>, inner: Arc<dyn AgentHook>) -> Arc<dyn AgentHook> {
        Arc::new(WorkloadHook {
            inner,
            host: Arc::clone(self),
        })
    }

    /// Wraps the window's command set: adds the `vault.workload.*` methods.
    pub fn commands(self: &Arc<Self>, inner: Arc<dyn CommandSet>) -> Arc<dyn CommandSet> {
        Arc::new(WorkloadCommands {
            inner,
            host: Arc::clone(self),
        })
    }

    fn attach(&self, handle: VaultHandle) {
        *lock(&self.handle) = Some(handle);
    }

    fn vault_handle(&self) -> Option<VaultHandle> {
        lock(&self.handle).clone()
    }

    /// Runs with the vault lock held (`AgentHook::on_lock`): takes no vault lock. Open enrollments go with the unlock.
    fn locked(&self) {
        lock(&self.sessions).clear();
    }

    /// The issuer keys, from the OS credential store (created on first use).
    fn issuer(&self) -> JobResult<DeviceKeys> {
        let store_error = |e: String| refuse("key_store", e);
        let (secret, _created) = self
            .store
            .get_or_create_key(ISSUER_ACCOUNT, 64)
            .map_err(|e| store_error(e.to_string()))?;
        let encoded = secret
            .expose_str()
            .map_err(|e| store_error(e.to_string()))?;
        let raw = Zeroizing::new(
            STANDARD
                .decode(encoded)
                .map_err(|_| store_error("the stored issuer key is not readable".to_string()))?,
        );
        let wrong = || store_error("the stored issuer key has the wrong length".to_string());
        let (sign, enc) = match (raw.get(..32), raw.get(32..64)) {
            (Some(sign), Some(enc)) => {
                match (<[u8; 32]>::try_from(sign), <[u8; 32]>::try_from(enc)) {
                    (Ok(sign), Ok(enc)) => (Zeroizing::new(sign), Zeroizing::new(enc)),
                    _ => return Err(wrong()),
                }
            }
            _ => return Err(wrong()),
        };
        DeviceKeys::from_seeds(&sign, &enc).map_err(|e| store_error(e.to_string()))
    }

    fn registry_path(&self) -> PathBuf {
        self.dir.join(REGISTRY_FILE)
    }

    fn read_registry(&self) -> JobResult<Registry> {
        let path = self.registry_path();
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_REGISTRY_BYTES) {
            return Err(refuse("workload_state", "the workload registry is damaged"));
        }
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| refuse("workload_state", "the workload registry is damaged")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(refuse(
                "workload_state",
                format!("the workload registry could not be read: {e}"),
            )),
        }
    }

    fn write_registry(&self, registry: &Registry) -> JobResult<()> {
        rightkit_fs::ensure_private_dir(&self.dir)
            .map_err(|e| refuse("workload_state", e.to_string()))?;
        let bytes = serde_json::to_vec(registry).map_err(|_| {
            refuse(
                "workload_state",
                "the workload registry could not be encoded",
            )
        })?;
        rightkit_fs::atomic::atomic_write_private(&self.registry_path(), &bytes).map_err(|e| {
            refuse(
                "workload_state",
                format!("the workload registry could not be written: {e}"),
            )
        })
    }

    /// The signed revocation list for `registry`, as one line of JSON.
    fn signed_list(&self, registry: &Registry, issuer: &DeviceKeys, now: u64) -> JobResult<String> {
        let list = List {
            issuer: issuer.id().as_str().to_string(),
            seq: registry.seq,
            issued_at: now,
            revoked: registry.revoked.clone(),
        };
        list.to_signed(issuer)
            .and_then(|signed| signed.to_text())
            .map_err(|m| refuse("workload_state", m))
    }

    pub fn window_call(&self, method: &str, params: &Value) -> JobResult<Value> {
        match method {
            "vault.workload.catalog" => Ok(self.catalog()),
            "vault.workload.list" => self.list(),
            "vault.workload.begin" => self.begin(params),
            "vault.workload.reveal" => self.reveal(params),
            "vault.workload.issue" => self.issue(params),
            "vault.workload.revoke" => self.revoke(params),
            "vault.workload.revocations" => self.revocations(),
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }

    fn catalog(&self) -> Value {
        let connectors: Vec<Value> = self
            .connectors
            .iter()
            .map(|(id, actions)| json!({ "id": id, "actions": actions }))
            .collect();
        json!({ "connectors": connectors })
    }

    fn list(&self) -> JobResult<Value> {
        let registry = self.read_registry()?;
        let now = now_secs();
        let workloads: Vec<Value> = registry
            .workloads
            .iter()
            .map(|record| {
                let revoked = registry.revoked.iter().find(|e| e.id == record.id);
                let status = if revoked.is_some() {
                    "revoked"
                } else if now >= record.expires_at {
                    "expired"
                } else {
                    "active"
                };
                json!({
                    "id": record.id,
                    "label": record.label,
                    "workload": record.workload,
                    "status": status,
                    "issued_at": record.issued_at,
                    "expires_at": record.expires_at,
                    "revoked_at": revoked.map(|e| e.at),
                    "agents": record.agents,
                    "services": record.services,
                    "programs": record.programs,
                })
            })
            .collect();
        Ok(json!({ "workloads": workloads, "revocation_seq": registry.seq }))
    }

    /// Step 1: the machine's request in, the offer to carry back out.
    fn begin(&self, params: &Value) -> JobResult<Value> {
        let message = params
            .get("request")
            .ok_or_else(|| invalid("missing parameter `request`"))?;
        if message.get("format").and_then(Value::as_str) != Some(REQUEST_FORMAT) {
            return Err(invalid("that is not an enrolment request from a machine"));
        }
        let label = message
            .get("label")
            .and_then(Value::as_str)
            .filter(|l| is_display_name(l, 80))
            .ok_or_else(|| invalid("the request names no valid machine"))?
            .to_string();
        let request: PairingRequest = message
            .get("request")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or_else(|| invalid("the request is not readable"))?;
        if request.account != PAIRING_ACCOUNT {
            return Err(invalid("that request is not for a workload"));
        }
        let issuer = self.issuer()?;
        // The issuer is both the approver and the root the machine will pin: the code authenticates this id.
        let (approver, offer) =
            ApproverSession::begin(issuer.id(), issuer.id(), &request).map_err(pairing_error)?;
        let id = random_id("ws_", 16).map_err(|m| refuse("random", m))?;
        let mut sessions = lock(&self.sessions);
        sessions.retain(|_, s| s.started.elapsed() < SESSION_TTL);
        if sessions.len() >= MAX_SESSIONS {
            return Err(refuse(
                "busy",
                "too many enrollments are open: finish or wait",
            ));
        }
        sessions.insert(
            id.clone(),
            Session {
                approver,
                label: label.clone(),
                started: Instant::now(),
            },
        );
        Ok(json!({
            "session": id,
            "offer": { "format": OFFER_FORMAT, "offer": offer },
            "label": label,
            "expires_in": SESSION_TTL.as_secs(),
        }))
    }

    /// Step 2: the machine's reveal in, the six digits to show out.
    fn reveal(&self, params: &Value) -> JobResult<Value> {
        let session_id = text(params, "session")?;
        let message = params
            .get("reveal")
            .ok_or_else(|| invalid("missing parameter `reveal`"))?;
        if message.get("format").and_then(Value::as_str) != Some(REVEAL_FORMAT) {
            return Err(invalid("that is not an enrolment reveal from a machine"));
        }
        let reveal: PairingReveal = message
            .get("reveal")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or_else(|| invalid("the reveal is not readable"))?;
        let mut sessions = lock(&self.sessions);
        sessions.retain(|_, s| s.started.elapsed() < SESSION_TTL);
        let Some(session) = sessions.get_mut(session_id) else {
            return Err(refuse(
                "pairing_unknown",
                "no such enrollment, or it expired",
            ));
        };
        let outcome = session.approver.receive_reveal(&reveal);
        let label = session.label.clone();
        match outcome {
            Ok(code) => Ok(json!({ "session": session_id, "code": code, "label": label })),
            Err(e) => {
                // A reveal that does not match its commitment is not retried: start again.
                sessions.remove(session_id);
                Err(pairing_error(e))
            }
        }
    }

    /// The code the owner typed, against the one the session computed. A session that used its three tries is dropped, and
    /// one that matched is spent: it answers once.
    fn confirm(&self, session_id: &str, typed: &str) -> JobResult<(String, PairingRequest)> {
        let mut sessions = lock(&self.sessions);
        sessions.retain(|_, s| s.started.elapsed() < SESSION_TTL);
        let Some(session) = sessions.get_mut(session_id) else {
            return Err(refuse(
                "pairing_unknown",
                "no such enrollment, or it expired",
            ));
        };
        match session.approver.confirm_code(typed) {
            Ok(()) => {
                let found = (session.label.clone(), session.approver.request().clone());
                sessions.remove(session_id);
                Ok(found)
            }
            Err(e) => {
                if matches!(e, SyncError::Pairing(m) if m.starts_with("too many")) {
                    sessions.remove(session_id);
                }
                Err(pairing_error(e))
            }
        }
    }

    /// Step 3: the code the owner read off the machine, the scope the owner chose, and the package out.
    fn issue(&self, params: &Value) -> JobResult<Value> {
        let session_id = text(params, "session")?;
        let typed = text(params, "code")?;
        let days = params
            .get("days")
            .and_then(Value::as_u64)
            .filter(|d| (1..=MAX_DAYS).contains(d))
            .ok_or_else(|| invalid("`days` must be 1 to 90"))?;
        let grace_secs = match params.get("grace_minutes") {
            None | Some(Value::Null) => DEFAULT_GRACE_SECS,
            Some(v) => v
                .as_u64()
                .and_then(|m| m.checked_mul(60))
                .filter(|s| (60..=MAX_GRACE_SECS).contains(s))
                .ok_or_else(|| invalid("`grace_minutes` must be 1 to 1440"))?,
        };
        let plan = parse_plan(
            params.get("principals"),
            params.get("programs"),
            &self.connectors,
        )?;
        // Nothing is read from the vault, and nothing is signed, until the codes matched.
        let handle = self
            .vault_handle()
            .ok_or_else(|| refuse("locked", "the vault is locked"))?;
        // The choice is checked against the vault first, without reading a secret, so a typo does not spend the session.
        handle.access().with(|vault| {
            plan.shares
                .iter()
                .try_for_each(|draft| check_share(vault, &draft.item_id, &draft.field))
        })?;
        let (label, request) = self.confirm(session_id, typed)?;
        let issuer = self.issuer()?;
        let now = now_secs();
        let id = random_id("wl_", 16).map_err(|m| refuse("random", m))?;
        let workload = DeviceId::derive(&request.sign_key, &request.enc_key);

        let mut shares = Vec::new();
        let mut sealed_shares = Vec::new();
        for draft in &plan.shares {
            let plain = read_share(&handle, &draft.item_id, &draft.field)?;
            let aad = seal::share_aad(&id, &draft.id, workload.as_str());
            let sealed =
                seal::seal(&request.enc_key, &aad, &plain).map_err(|m| refuse("share", m))?;
            shares.push(ShareSpec {
                id: draft.id.clone(),
                sealed_sha256: hex_encode(&sha256(&sealed)),
            });
            sealed_shares.push(SealedShare {
                id: draft.id.clone(),
                sealed: hex_encode(&sealed),
            });
        }
        let body = Body {
            id: id.clone(),
            label: label.clone(),
            workload: workload.as_str().to_string(),
            workload_sign_key: hex_encode(&request.sign_key),
            workload_enc_key: hex_encode(request.enc_key.as_bytes()),
            issuer: issuer.id().as_str().to_string(),
            issued_at: now,
            expires_at: now.saturating_add(days.saturating_mul(DAY_SECS)),
            offline_grace_secs: grace_secs,
            principals: plan.principals,
            programs: plan.programs,
            shares,
        };
        let credential = body.to_signed(&issuer).map_err(invalid)?;
        let package = Package {
            format: PACKAGE_FORMAT.to_string(),
            credential,
            issuer_sign_key: hex_encode(&issuer.sign_public()),
            issuer_enc_key: hex_encode(issuer.enc_public().as_bytes()),
            shares: sealed_shares,
        }
        .to_text()
        .map_err(|m| refuse("workload_state", m))?;

        {
            let _guard = lock(&self.registry_lock);
            let mut registry = self.read_registry()?;
            registry
                .workloads
                .retain(|w| w.expires_at.saturating_add(RECORD_KEEP_SECS) > now);
            if registry.workloads.len() >= MAX_WORKLOADS {
                return Err(refuse("limit", "too many workloads are recorded"));
            }
            registry.workloads.push(Record {
                id: id.clone(),
                label,
                workload: body.workload.clone(),
                issued_at: body.issued_at,
                expires_at: body.expires_at,
                agents: body.principals.iter().map(|p| p.name.clone()).collect(),
                services: body.principals.iter().map(|p| p.aliases.len()).sum(),
                programs: body.programs.iter().map(|p| p.name.clone()).collect(),
            });
            self.write_registry(&registry)?;
        }
        Ok(json!({ "id": id, "package": package, "expires_at": body.expires_at }))
    }

    /// Revokes a workload: the registry gains an entry, the sequence number rises, and the signed list comes back for the
    /// owner to publish. The broker enforces it as soon as it sees the list.
    fn revoke(&self, params: &Value) -> JobResult<Value> {
        let id = text(params, "id")?;
        let issuer = self.issuer()?;
        let now = now_secs();
        let _guard = lock(&self.registry_lock);
        let mut registry = self.read_registry()?;
        let record = registry
            .workloads
            .iter()
            .find(|r| r.id == id)
            .cloned()
            .ok_or_else(|| refuse("unknown_workload", "no such workload"))?;
        if !registry.revoked.iter().any(|e| e.id == id) {
            registry.revoked.push(Entry {
                id: id.to_string(),
                at: now,
                until: record.expires_at.saturating_add(DAY_SECS),
            });
            registry.seq = registry.seq.saturating_add(1);
        }
        registry.revoked.retain(|e| e.until > now);
        self.write_registry(&registry)?;
        let document = self.signed_list(&registry, &issuer, now)?;
        Ok(json!({ "id": id, "seq": registry.seq, "document": document }))
    }

    fn revocations(&self) -> JobResult<Value> {
        let issuer = self.issuer()?;
        let _guard = lock(&self.registry_lock);
        let registry = self.read_registry()?;
        let document = self.signed_list(&registry, &issuer, now_secs())?;
        Ok(json!({ "seq": registry.seq, "document": document }))
    }
}

/// One secret to share: which vault item and field, and the id the share gets in the credential.
struct ShareDraft {
    id: String,
    item_id: String,
    field: String,
}

/// What the owner chose, as the credential will carry it.
struct Plan {
    principals: Vec<PrincipalSpec>,
    programs: Vec<ProgramSpec>,
    shares: Vec<ShareDraft>,
}

/// The share for one item and field: one sealed secret however many names point at it.
fn share_of(shares: &mut Vec<ShareDraft>, item_id: String, field: &str) -> JobResult<String> {
    if let Some(found) = shares
        .iter()
        .find(|s| s.item_id == item_id && s.field == field)
    {
        return Ok(found.id.clone());
    }
    let id = random_id("sh_", 8).map_err(|m| refuse("random", m))?;
    shares.push(ShareDraft {
        id: id.clone(),
        item_id,
        field: field.to_string(),
    });
    Ok(id)
}

/// The server programs the owner chose, and the keys each is given.
fn parse_programs(
    value: Option<&Value>,
    shares: &mut Vec<ShareDraft>,
) -> JobResult<Vec<ProgramSpec>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .ok_or_else(|| invalid("`programs` must be a list"))?;
    let mut programs = Vec::new();
    for entry in list {
        let mut keys = Vec::new();
        let key_list = entry
            .get("keys")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("a program needs a list `keys`"))?;
        for key in key_list {
            let field = string_of(key, "secret_field")?;
            keys.push(KeySpec {
                name: string_of(key, "name")?,
                share: share_of(shares, string_of(key, "item_id")?, &field)?,
            });
        }
        programs.push(ProgramSpec {
            name: string_of(entry, "name")?,
            user: string_of(entry, "user")?,
            unit: string_of(entry, "unit").ok().filter(|u| !u.is_empty()),
            keys,
        });
    }
    Ok(programs)
}

fn string_of(value: &Value, key: &str) -> JobResult<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| invalid(&format!("missing text `{key}`")))
}

/// The owner's choice (agents, the services each may use, the standing grants) checked against the standard connectors.
/// Two aliases that name one item and field share one sealed secret.
fn parse_plan(
    value: Option<&Value>,
    programs: Option<&Value>,
    connectors: &[(String, Vec<String>)],
) -> JobResult<Plan> {
    let mut shares: Vec<ShareDraft> = Vec::new();
    let programs = parse_programs(programs, &mut shares)?;
    let none = Vec::new();
    let list = match value.filter(|v| !v.is_null()) {
        None if !programs.is_empty() => &none,
        value => value
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("missing list `principals`"))?,
    };
    let mut principals = Vec::new();
    for entry in list {
        let mut aliases = Vec::new();
        let alias_list = entry
            .get("aliases")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("an agent needs a list `aliases`"))?;
        for alias in alias_list {
            let connector = string_of(alias, "connector")?;
            if !connectors.iter().any(|(id, _)| *id == connector) {
                return Err(invalid("that connector does not exist"));
            }
            let item_id = string_of(alias, "item_id")?;
            let field = string_of(alias, "secret_field")?;
            let share = share_of(&mut shares, item_id, &field)?;
            aliases.push(AliasSpec {
                alias: string_of(alias, "alias")?,
                connector,
                share,
                secret_field: field,
            });
        }
        let mut grants = Vec::new();
        let grant_list = entry
            .get("grants")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("an agent needs a list `grants`"))?;
        for grant in grant_list {
            let alias_name = string_of(grant, "alias")?;
            let operation = string_of(grant, "operation")?;
            let connector = aliases
                .iter()
                .find(|a: &&AliasSpec| a.alias == alias_name)
                .map(|a| a.connector.as_str())
                .ok_or_else(|| invalid("a grant names a service the agent does not have"))?;
            let known = connectors
                .iter()
                .find(|(id, _)| id == connector)
                .is_some_and(|(_, actions)| actions.contains(&operation));
            if !known {
                return Err(invalid("that action does not exist for that connector"));
            }
            let uses = match grant.get("uses") {
                None | Some(Value::Null) => 100,
                Some(v) => v
                    .as_u64()
                    .and_then(|u| u32::try_from(u).ok())
                    .ok_or_else(|| invalid("`uses` is not a number"))?,
            };
            grants.push(GrantSpec {
                alias: alias_name,
                operation,
                uses,
            });
        }
        principals.push(PrincipalSpec {
            name: string_of(entry, "name")?,
            harness: entry
                .get("harness")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            executable: string_of(entry, "executable")?,
            // The broker pairs a program with the system user that runs it. Without one, any user could run the program.
            user: Some(
                string_of(entry, "user")
                    .ok()
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| invalid("an agent needs the system user that runs it"))?,
            ),
            aliases,
            grants,
            oidc: parse_oidc(entry.get("oidc"))?,
        });
    }
    Ok(Plan {
        principals,
        programs,
        shares,
    })
}

/// The job an agent is bound to, if the owner named one.
fn parse_oidc(value: Option<&Value>) -> JobResult<Option<OidcSpec>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let spec: OidcSpec = serde_json::from_value(value.clone()).map_err(|_| {
        invalid("the job sign-in needs `issuer`, `keys_url`, `audience` and `subject`")
    })?;
    spec.check().map_err(invalid)?;
    Ok(Some(spec))
}

/// Only a secret field of an API credential item can be shared. Reads no secret.
fn check_share(vault: &Vault, item_id: &str, field: &str) -> JobResult<()> {
    let item = vault.get(item_id).map_err(vault_error)?;
    if item.kind != ItemKind::ApiCredential || !item.secret_fields.iter().any(|f| f == field) {
        return Err(invalid(
            "only a secret field of an API credential can be shared",
        ));
    }
    Ok(())
}

/// The plaintext of one share, read from the owner's vault.
fn read_share(handle: &VaultHandle, item_id: &str, field: &str) -> JobResult<Zeroizing<Vec<u8>>> {
    handle.access().with(|vault| {
        check_share(vault, item_id, field)?;
        let secret = vault.reveal(item_id, field).map_err(vault_error)?;
        share_plaintext(field, secret.expose()).map_err(|m| refuse("share", m))
    })
}

/// Forwards to the engine's own hook and tells the host about the vault handle and every lock.
struct WorkloadHook {
    inner: Arc<dyn AgentHook>,
    host: Arc<WorkloadHost>,
}

impl AgentHook for WorkloadHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        self.inner.call(caller, method, params, vault)
    }

    /// Runs with the vault lock held: signal only.
    fn on_lock(&self) {
        self.inner.on_lock();
        self.host.locked();
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        self.host.attach(handle.clone());
        self.inner.attach_vault(handle);
    }
}

/// The window's command set plus the `vault.workload.*` methods.
struct WorkloadCommands {
    inner: Arc<dyn CommandSet>,
    host: Arc<WorkloadHost>,
}

impl CommandSet for WorkloadCommands {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.inner.methods();
        methods.extend(WORKLOAD_METHODS.iter().map(|m| (*m).to_string()));
        methods
    }

    fn is_long(&self, method: &str, params: &Value) -> bool {
        self.inner.is_long(method, params)
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if WORKLOAD_METHODS.contains(&method) {
            if dry_run {
                return Ok(json!({ "dry_run": true, "method": method }));
            }
            return self.host.window_call(method, params);
        }
        self.inner.call(method, params, dry_run, emit)
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connectors() -> Vec<(String, Vec<String>)> {
        vec![("github".to_string(), vec!["pr.list".to_string()])]
    }

    fn agent() -> Value {
        json!({
            "name": "Build agent",
            "executable": "/usr/local/bin/agent",
            "user": "501",
            "aliases": [
                { "alias": "github.main", "connector": "github", "item_id": "i1", "secret_field": "token" },
                { "alias": "github.docs", "connector": "github", "item_id": "i1", "secret_field": "token" },
            ],
            "grants": [{ "alias": "github.main", "operation": "pr.list" }],
        })
    }

    fn with(name: &str, value: Value) -> Value {
        let mut one = agent();
        if let Some(map) = one.as_object_mut() {
            map.insert(name.to_string(), value);
        }
        json!([one])
    }

    #[test]
    fn two_names_for_one_secret_share_it_once() -> Result<(), JobError> {
        let plan = parse_plan(Some(&json!([agent()])), None, &connectors())?;
        assert_eq!(plan.shares.len(), 1);
        assert_eq!(plan.principals.len(), 1);
        assert!(plan.principals.iter().all(|p| p.oidc.is_none()
            && p.user.as_deref() == Some("501")
            && p.grants.iter().all(|g| g.uses == 100)));
        Ok(())
    }

    #[test]
    fn an_agent_without_a_user_or_with_an_unknown_action_is_refused() {
        let refused = |value: Value| parse_plan(Some(&value), None, &connectors()).is_err();
        assert!(refused(with("user", Value::Null)));
        assert!(refused(with("user", json!(""))));
        let grant = |alias: &str, action: &str| json!([{ "alias": alias, "operation": action }]);
        assert!(refused(with("grants", grant("github.main", "repo.delete"))));
        assert!(refused(with("grants", grant("stripe.main", "pr.list"))));
        assert!(parse_plan(None, None, &connectors()).is_err());
    }

    #[test]
    fn programs_need_no_agent_and_share_one_secret_once() -> Result<(), JobError> {
        let program = |name: &str| {
            json!({
                "name": name, "user": name, "unit": format!("{name}.service"),
                "keys": [{ "name": "stripe_key", "item_id": "i1", "secret_field": "key" }],
            })
        };
        let programs = json!([program("shop"), program("mail")]);
        let plan = parse_plan(None, Some(&programs), &connectors())?;
        assert_eq!((plan.principals.len(), plan.programs.len()), (0, 2));
        assert_eq!(plan.shares.len(), 1);
        assert!(parse_plan(None, Some(&json!([])), &connectors()).is_err());
        assert!(parse_plan(None, Some(&json!([{ "name": "shop" }])), &connectors()).is_err());
        Ok(())
    }

    #[test]
    fn a_job_policy_is_checked_before_anything_is_signed() -> Result<(), JobError> {
        let policy = |subject: &str| {
            json!({
                "issuer": "https://token.actions.githubusercontent.com",
                "keys_url": "https://token.actions.githubusercontent.com/.well-known/jwks",
                "audience": "vault-runner-1",
                "subject": subject,
            })
        };
        let good = with("oidc", policy("repo:acme/app:ref:refs/heads/main"));
        let plan = parse_plan(Some(&good), None, &connectors())?;
        assert!(plan.principals.iter().all(|p| p.oidc.is_some()));
        for bad in [policy("repo:acme/*"), json!({}), json!("main")] {
            assert!(parse_plan(Some(&with("oidc", bad)), None, &connectors()).is_err());
        }
        Ok(())
    }
}
