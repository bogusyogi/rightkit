//! The broker that serves agents on an enrolled machine.
//!
//! ```text
//!   agent (an MCP server, an SDK client) --local socket / pipe--> Handler
//!        admission: credential not expired, not revoked, revocation list fresh enough (gate)
//!        job sign-in, for an agent the owner bound to one (oidc)
//!        standing grants renewed under the owner's credential
//!        --> AgentEngine (rightkit-vault-agent): hello, services, call, request, status, cancel, receipt, ...
//!        --> the agent-only vault: only the shares the owner sealed to this machine
//! ```
//!
//! The agent module is the very one the owner's app runs, over a vault file of this machine's own. Nothing the app owns
//! is here: the vault holds the shares the owner chose and the module's sealed state (principals, grants, receipts).
//! `vault.agent.call` runs the connector gateway inside this process, so a secret is read after an allow and never leaves.
//!
//! What this process holds in memory: the machine's seeds, the unlocked agent-only vault, and the shares in it. What it
//! never has: a key of the owner's vault, or any way to approve a request: it serves no window endpoint, so
//! `approval_required` cannot be turned into an approval here.
//!
//! ## Its own user (finding S22)
//!
//! On Unix the broker starts only if no other user could read or replace its state and key files (`isolation`), and no
//! program it serves may run as its user or as root. Server programs are served on the broker's own sockets
//! (`programs`, Linux). The agent endpoint is `rightkit-daemon`'s, which admits only the service's own user, so an agent
//! would be able to read the machine key: a credential with agents is refused unless the host sets
//! [`Options::same_user_agents`].
//!
//! The vault's password is derived from the machine's encryption seed and its Secret Key is stored wrapped under a key
//! derived from the same seed, so the vault file is useless without the key file.
//!
//! ## Job sign-in
//!
//! An agent whose credential carries an [`OidcSpec`](crate::oidc::OidcSpec) must call [`IDENTIFY`] with
//! `{principal_id, token}` before its `vault.agent.hello`. The identity belongs to that connection and ends with the token.
//! From the first hello for such an agent, every call on the connection needs a live identity, and its standing grants are
//! given only while one is live and never past its end.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::{
    Allowlist, CallContext, Emit, Handler, HostExpectation, HostOptions, Service, ServiceConfig,
    ServiceError, Suite, ERROR_FORBIDDEN,
};
use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, CommandSet, DeviceKeyStore, JobError, JobResult, PeerCheck, Sink,
    VaultAccess, VaultCommands, VaultHandle, AGENT_METHODS,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_agent::{AgentConfig, AgentEngine, Approval, OwnerCheck, OwnerRefusal};
use rightkit_vault_connectors::HttpTransport;
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

pub use args::{flags, read_document};
pub use enroll::{enroll_interactive, EnrollPrompts, Enrolled, Enrollment, MAX_MESSAGE_BYTES};
pub use fetch::Source;
pub use rightkit_vault_sync::MAX_WRONG_CODES;
pub use state::StateDir;

use identity::Identities;
use revocations::Revocations;
use state::Keys;

use crate::credential::{Body, PrincipalSpec};
use crate::gate::{admit, Admission};
use crate::package::Package;
use crate::seal;
use crate::text::hex_encode;

mod args;
pub mod cli;
mod enroll;
mod fetch;
mod identity;
#[cfg(unix)]
mod isolation;
#[cfg(target_os = "linux")]
mod programs;
#[cfg(target_os = "linux")]
mod protect;
mod revocations;
mod state;

#[cfg(target_os = "linux")]
pub use programs::{fetch_key, issue_token};
#[cfg(target_os = "linux")]
pub use protect::{protect_key, Protected, MACHINE_KEY_CREDENTIAL};

/// The method that takes a job's OIDC token: `{principal_id, token}` to `{status, expires_at}`.
pub const IDENTIFY: &str = "vault.workload.identify";

/// The collection the shares live in.
const COLLECTION: &str = "Workload";
const VAULT_PASSWORD_INFO: &str = "rightpass-workload/vault-password/1";
const VAULT_WRAP_INFO: &str = "rightpass-workload/vault-wrap/1";
const VAULT_WRAP_AAD: &[u8] = b"rightpass-workload/vault-device-key/1";
/// Item titles of shares: `rpshare:<share id>`.
const SHARE_TITLE_PREFIX: &str = "rpshare:";

/// The task id of grants the broker renews under the owner's credential.
const STANDING_TASK: &str = "standing";
/// How long one renewed grant lasts (the agent module allows 24 hours).
const GRANT_SECS: u64 = 6 * 60 * 60;
/// The shortest gap between two renewal passes.
const RENEW_MIN_SECS: u64 = 30;
/// Connection ids the broker uses for its own renewals. Real connections count up from zero.
const INTERNAL_CONN_BASE: u64 = u64::MAX - 1024;

/// Why the broker stopped. A `Final` stop will not be cured by starting again (the credential is dead or is not this
/// machine's), so the exit code says so and a service manager can be told not to restart it.
#[derive(Debug)]
pub enum Failure {
    /// Do not start again.
    Final(String),
    /// Starting again may help.
    Retry(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure::Retry(message)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Final(message) | Failure::Retry(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Failure {}

/// What the broker tells its host while it runs. Only [`Event::AgentToken`] carries a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// An agent of the credential, and the id it must be started with.
    AgentReady { name: String, principal_id: String },
    /// The capability token of a newly paired agent, which starts with it in `RIGHTKIT_VAULT_MCP_TOKEN`. Reported
    /// once: the broker keeps only its digest. The host shows it to the operator and logs it nowhere.
    AgentToken {
        name: String,
        principal_id: String,
        token: AgentSecret,
    },
    /// A job signed in for an agent.
    SignedIn { name: String, subject: String },
    /// A standing grant could not be renewed.
    RenewalFailed { name: String, reason: String },
    /// A file that holds shared credentials, or opens them, is still there.
    FileLeft { path: PathBuf, reason: String },
    /// A server program was given one of its keys. Names only, never a value.
    Delivered { program: String, key: String },
    /// A request on a program socket was refused.
    Refused { uid: u32, reason: String },
}

/// An agent's capability token. Its `Debug` form is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentSecret(Zeroizing<String>);

impl AgentSecret {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for AgentSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AgentSecret(<redacted>)")
    }
}

/// Where the host receives [`Event`]s. Called on the broker's threads.
pub type Report = Arc<dyn Fn(Event) + Send + Sync>;

/// Removes files that hold shared credentials (or what opens them). A file that is not there is fine; one that cannot be
/// removed is reported, because the secrets are then still on the machine. The files are removed, not overwritten: a file
/// system keeps no promise about that.
fn erase(files: &[PathBuf], report: &Report) {
    for file in files {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => report(Event::FileLeft {
                path: file.clone(),
                reason: e.to_string(),
            }),
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The device key of the agent-only vault's lookup index (it opens nothing), wrapped under a key derived from the
/// workload's encryption seed.
struct WrappedKeyStore {
    file: PathBuf,
    wrap: Zeroizing<[u8; 32]>,
}

impl DeviceKeyStore for WrappedKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        match std::fs::read(&self.file) {
            Ok(bytes) => seal::decrypt(&self.wrap, VAULT_WRAP_AAD, &bytes)
                .map(Some)
                .map_err(str::to_string),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("the wrapped vault key could not be read: {e}")),
        }
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        let wrapped = seal::encrypt(&self.wrap, VAULT_WRAP_AAD, key).map_err(str::to_string)?;
        state::write_private(&self.file, &wrapped)
    }
}

/// The owner check of a broker: the only decisions it makes are the standing grants of the owner's signed package.
struct PackageApproved;

impl OwnerCheck for PackageApproved {
    fn confirm(&self, _: &str, _: &str, _: Option<&str>) -> Result<Approval, OwnerRefusal> {
        Ok(Approval {
            method: "owner_signed_package".to_string(),
            signature: None,
        })
    }
}

/// The agent module, installed as the vault command set's hook. It also keeps the vault handle the command set gives it,
/// which is what lets this process call the module on the agent channel (the command set's own dispatch is the window's).
struct BrokerHook {
    engine: Arc<AgentEngine>,
    handle: Mutex<Option<VaultHandle>>,
}

impl BrokerHook {
    /// Binds one of the broker's own renewal connections. They are in this process, so they carry no agent token.
    fn bind(&self, conn: u64, principal_id: &str) -> JobResult<()> {
        let handle = lock(&self.handle)
            .clone()
            .ok_or_else(|| JobError::new("unavailable", "the vault is not attached"))?;
        self.engine
            .bind_in_process(&handle.access(), conn, principal_id)
    }

    /// One agent-module call on the channel `caller` names.
    fn dispatch(&self, caller: &Caller<'_>, method: &str, params: &Value) -> JobResult<Value> {
        let handle = lock(&self.handle)
            .clone()
            .ok_or_else(|| JobError::new("unavailable", "the vault is not attached"))?;
        self.engine.call(caller, method, params, &handle.access())
    }
}

impl AgentHook for BrokerHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        self.engine.call(caller, method, params, vault)
    }

    fn on_lock(&self) {
        self.engine.on_lock();
    }

    fn connection_closed(&self, conn: u64) {
        self.engine.connection_closed(conn);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        *lock(&self.handle) = Some(handle.clone());
        self.engine.attach_vault(handle);
    }
}

/// One window-channel call into the vault command set, in this process. Only the broker itself reaches it: no endpoint
/// serves it. Errors are the vault's own text, which carries no secret.
fn local(commands: &VaultCommands, method: &str, params: Value) -> Result<Value, String> {
    let sink: Sink = Arc::new(|_event: Value| {});
    commands
        .call(method, &params, false, &sink)
        .map_err(|e| format!("{method}: {}: {}", e.code, e.message))
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A peer check that says yes. Only the broker's own renewal connections use it, and each is bound to a principal the
/// owner's credential defines.
struct InternalPeer;

impl PeerCheck for InternalPeer {
    fn is(&self, _executable: &str, _user: Option<&str>) -> bool {
        true
    }
}

/// What the OS verified about the caller's process, for the agent module's pairing check.
struct DaemonPeer<'a>(&'a CallContext);

impl PeerCheck for DaemonPeer<'_> {
    fn is(&self, executable: &str, user: Option<&str>) -> bool {
        if self
            .0
            .verify_peer_executable(&HostExpectation::executable(executable))
            .is_err()
        {
            return false;
        }
        match user {
            None => true,
            Some(want) => self.0.peer().is_some_and(|p| {
                p.sid.as_deref() == Some(want) || p.uid.is_some_and(|uid| uid.to_string() == want)
            }),
        }
    }
}

/// Creates the agent-only vault on the first run, unlocks it on every later one.
fn open_vault(commands: &VaultCommands, password: &str) -> Result<(), String> {
    let status = local(commands, "vault.status", json!({}))?;
    if status.get("exists").and_then(Value::as_bool) == Some(true) {
        let _status = local(commands, "vault.unlock", json!({ "password": password }))?;
    } else {
        let _created = local(
            commands,
            "vault.create",
            json!({ "password": password, "collection": COLLECTION }),
        )?;
    }
    Ok(())
}

/// Puts every share the credential names into the vault (those already there are left alone) and returns share id to
/// vault item id.
fn import_shares(
    commands: &VaultCommands,
    keys: &Keys,
    body: &Body,
    package: &Package,
) -> Result<BTreeMap<String, String>, String> {
    let collections = local(commands, "vault.collections", json!({}))?;
    let collection = collections
        .get("collections")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|c| text_of(c, "id"))
        .ok_or("the vault has no collection")?
        .to_string();
    let listed = local(commands, "vault.list", json!({}))?;
    let items = listed
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut map = BTreeMap::new();
    let used = |share: &str| {
        body.principals
            .iter()
            .any(|p| p.aliases.iter().any(|a| a.share == share))
    };
    for spec in body.shares.iter().filter(|s| used(&s.id)) {
        let title = format!("{SHARE_TITLE_PREFIX}{}", spec.id);
        let present = items
            .iter()
            .find(|item| text_of(item, "title") == Some(title.as_str()))
            .and_then(|item| text_of(item, "id"));
        if let Some(id) = present {
            map.insert(spec.id.clone(), id.to_string());
            continue;
        }
        let (field, value) = package
            .open_share(body, spec, &keys.enc_seed)
            .map_err(str::to_string)?;
        // Every alias that names this share must name the field the share carries.
        let consistent = body
            .principals
            .iter()
            .flat_map(|p| p.aliases.iter())
            .filter(|a| a.share == spec.id)
            .all(|a| a.secret_field == field);
        if !consistent {
            return Err(format!(
                "share {} carries another field than its aliases name",
                spec.id
            ));
        }
        let mut secrets = Map::new();
        secrets.insert(field, Value::String(value.as_str().to_string()));
        let saved = local(
            commands,
            "vault.save",
            json!({
                "collection": collection,
                "kind": "api_credential",
                "title": title,
                "secrets": Value::Object(secrets),
            }),
        )?;
        let id = text_of(&saved, "id").ok_or("the vault did not name the saved share")?;
        map.insert(spec.id.clone(), id.to_string());
    }
    Ok(map)
}

/// Pairs every agent the credential names. A principal of an earlier run (same name, still active) is updated in place, so
/// its id and token, which the agent was started with, stay the same. Returns, in the credential's order, each
/// principal id and the token if this pairing issued one.
fn pair_principals(
    commands: &VaultCommands,
    body: &Body,
    items: &BTreeMap<String, String>,
) -> Result<Vec<(String, Option<AgentSecret>)>, String> {
    let existing = local(commands, "vault.agent.principals", json!({}))?;
    let known = existing
        .get("principals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut ids = Vec::new();
    for spec in &body.principals {
        let mut aliases = Vec::new();
        for alias in &spec.aliases {
            let item = items
                .get(&alias.share)
                .ok_or("an alias names a share that was not imported")?;
            aliases.push(json!({
                "alias": alias.alias,
                "connector": alias.connector,
                "item_id": item,
                "secret_field": alias.secret_field,
            }));
        }
        let mut params = Map::new();
        params.insert("display_name".into(), json!(spec.name));
        params.insert("harness".into(), json!(spec.harness));
        params.insert(
            "peer".into(),
            json!({ "executable": spec.executable, "user": spec.user }),
        );
        params.insert("aliases".into(), Value::Array(aliases));
        let previous = known
            .iter()
            .find(|p| {
                text_of(p, "display_name") == Some(spec.name.as_str())
                    && text_of(p, "status") == Some("active")
            })
            .and_then(|p| text_of(p, "id"));
        if let Some(id) = previous {
            params.insert("principal_id".into(), json!(id));
        }
        let paired = local(commands, "vault.agent.pair", Value::Object(params))?;
        let id = text_of(&paired, "principal_id").ok_or("the pairing did not name the agent")?;
        let token =
            text_of(&paired, "principal_token").map(|t| AgentSecret(Zeroizing::new(t.to_string())));
        ids.push((id.to_string(), token));
    }
    Ok(ids)
}

/// What the broker keeps after the vault is ready: the credential's scope bound to the agent module's own ids.
struct Provision {
    commands: Arc<VaultCommands>,
    hook: Arc<BrokerHook>,
    body: Body,
    principal_ids: Vec<String>,
    item_ids: Vec<String>,
    /// The vault, its wrapped Secret Key and the package: what holds the shared credentials at rest.
    erase: Vec<PathBuf>,
    last_renewal: Mutex<u64>,
    report: Report,
}

impl Provision {
    /// Renews the standing grants that are missing, at most once per [`RENEW_MIN_SECS`]. The authority is the owner's
    /// credential, not an agent: each grant is the one the credential names, for the action's whole path template, for
    /// at most [`GRANT_SECS`] and never past the credential's expiry. The agent module still decides every call.
    ///
    /// An agent that needs a job sign-in gets grants only while one is live, and none that outlives it.
    fn renew(&self, identities: &Identities, now: u64) {
        {
            let mut last = lock(&self.last_renewal);
            if *last != 0 && now.saturating_sub(*last) < RENEW_MIN_SECS {
                return;
            }
            *last = now;
        }
        for index in 0..self.body.principals.len() {
            self.renew_one(index, identities, now);
        }
    }

    fn renew_one(&self, index: usize, identities: &Identities, now: u64) {
        let (Some(id), Some(spec)) = (
            self.principal_ids.get(index),
            self.body.principals.get(index),
        ) else {
            return;
        };
        let mut until = self.body.expires_at;
        if spec.oidc.is_some() {
            match identities.live_until(id, now) {
                Some(end) => until = until.min(end),
                None => return,
            }
        }
        let conn = INTERNAL_CONN_BASE.saturating_add(u64::try_from(index).unwrap_or(0));
        if let Err(reason) = self.renew_principal(conn, id, spec, until, now) {
            (self.report)(Event::RenewalFailed {
                name: spec.name.clone(),
                reason,
            });
        }
    }

    fn renew_principal(
        &self,
        conn: u64,
        id: &str,
        spec: &PrincipalSpec,
        until: u64,
        now: u64,
    ) -> Result<(), String> {
        let seconds = until.saturating_sub(now).min(GRANT_SECS);
        if seconds == 0 || spec.grants.is_empty() {
            return Ok(());
        }
        let listing = local(&self.commands, "vault.agent.principals", json!({}))?;
        let grants = listing
            .get("principals")
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|p| text_of(p, "id") == Some(id)))
            .and_then(|p| p.get("grants"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let caller = Caller {
            channel: Channel::Agent,
            conn,
            peer: &InternalPeer,
        };
        let mut bound = false;
        for alias in &spec.aliases {
            let wanted: Vec<_> = spec
                .grants
                .iter()
                .filter(|g| g.alias == alias.alias)
                .collect();
            let active = grants
                .iter()
                .filter(|g| {
                    text_of(g, "service") == Some(alias.alias.as_str())
                        && g.get("active").and_then(Value::as_bool) == Some(true)
                })
                .count();
            if wanted.is_empty() || active >= wanted.len() {
                continue;
            }
            if !bound {
                self.hook
                    .bind(conn, id)
                    .map_err(|e| format!("bind: {}", e.code))?;
                bound = true;
            }
            for grant in wanted {
                let filed = self
                    .hook
                    .dispatch(
                        &caller,
                        "vault.agent.request",
                        &json!({
                            "service": grant.alias,
                            "operation": grant.operation,
                            "task_id": STANDING_TASK,
                            "reason": format!("standing grant from workload credential {}", self.body.id),
                            "duration_seconds": seconds,
                        }),
                    )
                    .map_err(|e| format!("request: {}", e.code))?;
                if text_of(&filed, "status") != Some("approval_required") {
                    continue;
                }
                let request_id = text_of(&filed, "request_id").ok_or("the request has no id")?;
                self.approve(request_id, seconds, grant.uses)?;
            }
        }
        Ok(())
    }

    /// The owner's credential approves the request it named, bound to the plan the module built for it.
    fn approve(&self, request_id: &str, seconds: u64, uses: u32) -> Result<(), String> {
        let pending = local(&self.commands, "vault.agent.approvals", json!({}))?;
        let plan_hash = pending
            .get("approvals")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|a| text_of(a, "request_id") == Some(request_id))
            })
            .and_then(|a| text_of(a, "plan_hash"))
            .ok_or("the request is not waiting")?;
        let _decided = local(
            &self.commands,
            "vault.agent.decide",
            json!({
                "request_id": request_id,
                "decision": "approve",
                "plan_hash": plan_hash,
                "duration_seconds": seconds,
                "uses": uses,
            }),
        )?;
        Ok(())
    }

    /// Revokes every agent, deletes every share, locks the vault and removes the files that hold the shares. Called once,
    /// when the credential is found revoked or expired: the secrets have no further use on this machine. The deletes come
    /// first so that nothing a running call is about to read is left; the files go last because a deleted item's earlier
    /// revisions stay in the vault file until it is gone.
    fn wipe(&self) {
        for id in &self.principal_ids {
            let _revoked = local(
                &self.commands,
                "vault.agent.revoke",
                json!({ "principal_id": id }),
            )
            .is_ok();
        }
        for id in &self.item_ids {
            let _deleted = local(&self.commands, "vault.delete", json!({ "id": id })).is_ok();
        }
        let _locked = local(&self.commands, "vault.lock", json!({})).is_ok();
        erase(&self.erase, &self.report);
    }
}

/// The answer to a call that needs a job sign-in and has none. It does not say what was wrong with a token.
fn identity_required() -> Value {
    json!({ "status": "denied", "error_code": "identity_required" })
}

/// The answer an agent gets when admission refuses: the output contract's status and a fixed error code.
fn refusal(admission: Admission) -> Value {
    json!({ "status": admission.status(), "error_code": admission.code() })
}

/// Whether the machine's credential still counts, asked before anything is done with a shared credential.
struct Lease {
    revocations: Revocations,
    id: String,
    expires_at: u64,
    grace_secs: u64,
    wiped: AtomicBool,
    /// The agent side, when the credential has agents: it holds the shares in its vault.
    agents: Option<Arc<Provision>>,
    erase: Vec<PathBuf>,
    report: Report,
}

impl Lease {
    /// The first revoked or expired answer removes the shared credentials from this machine.
    fn admit(&self, now: u64) -> Admission {
        let (revoked, check) = self.revocations.standing(&self.id, self.grace_secs, now);
        let admission = admit(now, self.expires_at, revoked, check);
        if matches!(admission, Admission::Revoked | Admission::Expired)
            && !self.wiped.swap(true, Ordering::SeqCst)
        {
            match &self.agents {
                Some(agents) => agents.wipe(),
                None => erase(&self.erase, &self.report),
            }
        }
        admission
    }

    #[cfg(target_os = "linux")]
    fn tell(&self, event: Event) {
        (self.report)(event);
    }
}

struct WorkloadHandler {
    hook: Arc<BrokerHook>,
    provision: Arc<Provision>,
    lease: Arc<Lease>,
    identities: Identities,
}

impl WorkloadHandler {
    /// A job presents its token for one agent of the credential.
    fn identify(&self, conn: u64, params: &Value, now: u64) -> Value {
        let found = text_of(params, "principal_id").and_then(|id| {
            let index = self.provision.principal_ids.iter().position(|p| p == id)?;
            let spec = self.provision.body.principals.get(index)?;
            Some((index, id, spec, spec.oidc.as_ref()?))
        });
        let (Some((index, id, spec, policy)), Some(token)) = (found, text_of(params, "token"))
        else {
            return identity_required();
        };
        match self.identities.sign_in(conn, id, policy, token, now) {
            Ok(expires_at) => {
                (self.provision.report)(Event::SignedIn {
                    name: spec.name.clone(),
                    subject: policy.subject.clone(),
                });
                self.provision.renew_one(index, &self.identities, now);
                json!({ "status": "ok", "expires_at": expires_at })
            }
            Err(_) => identity_required(),
        }
    }

    /// Whether this connection may go on: a hello for an agent that needs a sign-in marks the connection, and a marked one
    /// needs a live identity for the agent it named.
    fn identity_ok(&self, conn: u64, method: &str, params: &Value, now: u64) -> bool {
        if method == "vault.agent.hello" {
            let bound = text_of(params, "principal_id").filter(|id| {
                self.provision
                    .principal_ids
                    .iter()
                    .zip(&self.provision.body.principals)
                    .any(|(known, spec)| known == id && spec.oidc.is_some())
            });
            if let Some(id) = bound {
                return self.identities.mark(conn, id, now);
            }
        }
        self.identities.ok(conn, now)
    }
}

fn service_error(e: JobError) -> ServiceError {
    if e.retryable {
        ServiceError::retryable(e.code, e.message)
    } else {
        ServiceError::new(e.code, e.message)
    }
}

impl Handler for WorkloadHandler {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        // The method table already limits this connection to the agent methods; this is the second check.
        if method != IDENTIFY && !AGENT_METHODS.contains(&method) {
            return Err(ServiceError::new(
                ERROR_FORBIDDEN,
                "this endpoint serves the agent methods only",
            ));
        }
        let now = unix_now();
        let admission = self.lease.admit(now);
        if admission != Admission::Admit {
            return Ok(refusal(admission));
        }
        if method == IDENTIFY {
            return Ok(self.identify(cx.conn_id(), params, now));
        }
        if !self.identity_ok(cx.conn_id(), method, params, now) {
            return Ok(identity_required());
        }
        if matches!(
            method,
            "vault.agent.call" | "vault.agent.request" | "vault.agent.services"
        ) {
            self.provision.renew(&self.identities, now);
        }
        let peer = DaemonPeer(cx);
        let caller = Caller {
            channel: Channel::Agent,
            conn: cx.conn_id(),
            peer: &peer,
        };
        self.hook
            .dispatch(&caller, method, params)
            .map_err(service_error)
    }

    fn connection_closed(&self, conn: u64) {
        self.identities.forget(conn);
        self.hook.connection_closed(conn);
    }
}

/// How the host runs the broker.
pub struct Options {
    /// The state directory the machine was enrolled into.
    pub state: StateDir,
    /// The machine's keys ([`StateDir::default_key_file`] unless the host moved them).
    pub key_file: PathBuf,
    /// Where the owner publishes the signed revocation list, if anywhere.
    pub revocations: Option<Source>,
    /// The local service name agents connect to.
    pub service: String,
    /// The app label agents say hello with.
    pub agent_app: String,
    /// The host's version, as the service reports it.
    pub version: String,
    /// Where events go.
    pub report: Report,
    /// Serve a credential's agents although they run as this process's user, and so can read the machine key (S22).
    /// The broker program never sets this.
    pub same_user_agents: bool,
    /// Where server programs ask for their keys with their token. Linux only.
    pub programs_socket: Option<PathBuf>,
    /// The listening, root-only socket systemd asks for credentials. Linux only.
    #[cfg(unix)]
    pub systemd_socket: Option<std::os::unix::net::UnixListener>,
}

/// A running broker. It serves until this is dropped.
pub struct Broker {
    _service: Option<Service>,
    #[cfg(target_os = "linux")]
    _sockets: Vec<programs::Listening>,
    credential: String,
    expires_at: u64,
}

/// Builds the method table and allowlist of the agent endpoint: the agent methods, for the agent label, and nothing else.
fn agent_endpoint(agent_app: &str) -> Result<(MethodTable, Allowlist), String> {
    let mut table = MethodTable::new();
    for method in AGENT_METHODS.iter().copied().chain([IDENTIFY]) {
        table = table
            .try_method(method, MethodPolicy::local(vec![agent_app.to_string()]))
            .map_err(|e| format!("method table: {e}"))?;
    }
    let allowlist =
        Allowlist::new().allow(agent_app, AGENT_METHODS.iter().copied().chain([IDENTIFY]));
    Ok((table, allowlist))
}

impl Broker {
    /// The credential this machine runs under.
    pub fn credential(&self) -> &str {
        &self.credential
    }

    /// When that credential ends, in unix seconds.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}

/// Starts the broker. A [`Failure::Final`] means the shared credentials were removed or never belonged to this machine.
pub fn start(options: Options) -> Result<Broker, Failure> {
    let report = Arc::clone(&options.report);
    let now = unix_now();
    let keys = state::load_keys(&options.key_file)?;
    let issuer = state::load_issuer(&options.state.issuer_file())?;
    let package = state::load_package(&options.state.package_file())?;
    let body = Body::open(&package.credential, &issuer.sign_key).map_err(str::to_string)?;
    if body.workload != keys.device.id().as_str() {
        return Err(Failure::Final(
            "the key file is not the key this credential was issued to".to_string(),
        ));
    }
    let erase_list = vec![
        options.state.vault_file(),
        options.state.wrapped_key_file(),
        options.state.package_file(),
        options.state.tokens_file(),
    ];
    if now >= body.expires_at {
        erase(&erase_list, &report);
        return Err(Failure::Final(
            "the credential has expired: its shared credentials were removed. Ask the owner to enroll this machine again"
                .to_string(),
        ));
    }
    let revocations = Revocations::load(
        options.state.revocations_file(),
        issuer.sign_key,
        issuer.id.as_str().to_string(),
        options.revocations.clone(),
        body.issued_at,
    );
    // A credential that is already on a list this machine holds is never started.
    let (revoked, _check) = revocations.standing(&body.id, body.offline_grace_secs, now);
    if revoked {
        erase(&erase_list, &report);
        return Err(Failure::Final(
            "the owner has revoked this workload: its shared credentials were removed".to_string(),
        ));
    }

    // Before anything is tightened or written: a state that was open to others is reported, not quietly repaired.
    #[cfg(unix)]
    isolation::check(
        &options.state,
        &options.key_file,
        rustix::process::geteuid().as_raw(),
    )
    .map_err(Failure::Final)?;
    if !body.principals.is_empty() && !options.same_user_agents {
        return Err(Failure::Final(
            "this credential has agents, and the agent endpoint admits only the broker's own user: an agent could read the machine key. Enroll with server programs only"
                .to_string(),
        ));
    }
    options.state.ensure()?;

    let agents = match body.principals.is_empty() {
        true => None,
        false => Some(start_agents(&options, &keys, &body, &package, &erase_list)?),
    };
    let lease = Arc::new(Lease {
        revocations,
        id: body.id.clone(),
        expires_at: body.expires_at,
        grace_secs: body.offline_grace_secs,
        wiped: AtomicBool::new(false),
        agents: agents.as_ref().map(|a| Arc::clone(&a.provision)),
        erase: erase_list,
        report,
    });
    let id = body.id.clone();
    let expires_at = body.expires_at;
    #[cfg(not(target_os = "linux"))]
    if !body.programs.is_empty() {
        return Err(Failure::Final(
            "server programs are served on Linux only".to_string(),
        ));
    }
    #[cfg(target_os = "linux")]
    let sockets = serve_programs(
        options.programs_socket.as_deref(),
        options.systemd_socket,
        &lease,
        body,
        package,
        keys,
        options.state.tokens_file(),
    )?;

    let service = match agents {
        None => None,
        Some(Agents {
            hook,
            provision,
            identities,
        }) => {
            let handler = Arc::new(WorkloadHandler {
                hook,
                provision,
                lease,
                identities,
            });
            let suite = Suite::at(options.state.suite_dir()).map_err(|e| e.to_string())?;
            state::ensure_private(&options.state.suite_dir())?;
            let (table, allowlist) = agent_endpoint(&options.agent_app)?;
            let service = Service::builder()
                .methods(table)
                .handler(handler)
                .local(
                    &suite,
                    ServiceConfig::new(&options.service, "vault", 1, &options.version, allowlist),
                    HostOptions::new(),
                )
                .start()
                .map_err(|e| e.to_string())?;
            Some(service)
        }
    };
    Ok(Broker {
        _service: service,
        #[cfg(target_os = "linux")]
        _sockets: sockets,
        credential: id,
        expires_at,
    })
}

/// Serves the credential's server programs on the sockets the host named.
#[cfg(target_os = "linux")]
fn serve_programs(
    tokens_socket: Option<&std::path::Path>,
    systemd_socket: Option<std::os::unix::net::UnixListener>,
    lease: &Arc<Lease>,
    body: Body,
    package: Package,
    keys: Keys,
    tokens_file: PathBuf,
) -> Result<Vec<programs::Listening>, Failure> {
    if body.programs.is_empty() {
        return Ok(Vec::new());
    }
    if tokens_socket.is_none() && systemd_socket.is_none() {
        return Err(Failure::Retry(
            "the credential has programs: name a socket to serve them on".to_string(),
        ));
    }
    let vendor = Arc::new(programs::Vendor::new(
        Arc::clone(lease),
        body,
        package,
        keys.enc_seed,
        tokens_file,
    )?);
    let mut sockets = Vec::new();
    if let Some(path) = tokens_socket {
        sockets.push(programs::serve_tokens(path, Arc::clone(&vendor))?);
    }
    if let Some(listener) = systemd_socket {
        sockets.push(programs::serve_systemd(listener, vendor)?);
    }
    Ok(sockets)
}

/// The agent side of a running broker.
struct Agents {
    hook: Arc<BrokerHook>,
    provision: Arc<Provision>,
    identities: Identities,
}

/// Opens the agent-only vault, imports the agents' shares, pairs the agents and gives their standing grants.
fn start_agents(
    options: &Options,
    keys: &Keys,
    body: &Body,
    package: &Package,
    erase_list: &[PathBuf],
) -> Result<Agents, Failure> {
    let report = Arc::clone(&options.report);
    let now = unix_now();
    let engine = AgentEngine::new(AgentConfig {
        transport: Arc::new(HttpTransport::new()),
        custom_connectors: Vec::new(),
        clock: None,
        halt_marker: None,
    })
    .map_err(|e| format!("agent engine: {e}"))?
    // No one sits at this machine: the broker identifies an agent itself (OS user, executable, OIDC token), and the
    // owner approved its standing grants by signing the package they came in.
    .trusting_peer_identity()
    .with_owner_check(Arc::new(PackageApproved));
    let hook = Arc::new(BrokerHook {
        engine: Arc::new(engine),
        handle: Mutex::new(None),
    });
    let wrap = seal::derive(&keys.enc_seed, VAULT_WRAP_INFO).map_err(str::to_string)?;
    let password = Zeroizing::new(hex_encode(
        seal::derive(&keys.enc_seed, VAULT_PASSWORD_INFO)
            .map_err(str::to_string)?
            .as_slice(),
    ));
    let store = WrappedKeyStore {
        file: options.state.wrapped_key_file(),
        wrap,
    };
    let commands = Arc::new(
        VaultCommands::new(
            options.state.vault_file(),
            KdfParams::recommended(),
            Box::new(store),
        )
        .with_agent(hook.clone()),
    );
    open_vault(&commands, password.as_str())?;
    let items = import_shares(&commands, keys, body, package)?;
    let paired = pair_principals(&commands, body, &items)?;
    for (spec, (id, token)) in body.principals.iter().zip(paired.iter()) {
        report(Event::AgentReady {
            name: spec.name.clone(),
            principal_id: id.clone(),
        });
        if let Some(token) = token {
            report(Event::AgentToken {
                name: spec.name.clone(),
                principal_id: id.clone(),
                token: token.clone(),
            });
        }
    }
    let principal_ids: Vec<String> = paired.into_iter().map(|(id, _)| id).collect();
    let identities = Identities::load(options.state.seen_tokens_file())?;
    let provision = Arc::new(Provision {
        commands: Arc::clone(&commands),
        hook: Arc::clone(&hook),
        item_ids: items.values().cloned().collect(),
        principal_ids,
        erase: erase_list.to_vec(),
        last_renewal: Mutex::new(0),
        body: body.clone(),
        report,
    });
    provision.renew(&identities, now);

    Ok(Agents {
        hook,
        provision,
        identities,
    })
}

/// Whether the credential a machine holds still counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// In force.
    Valid,
    /// Past its end.
    Expired,
    /// On the owner's revocation list.
    Revoked,
}

impl Verdict {
    /// The verdict as one lower-case word.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Valid => "valid",
            Verdict::Expired => "expired",
            Verdict::Revoked => "revoked",
        }
    }
}

/// What a machine is enrolled for, from its own files.
#[derive(Debug, Clone)]
pub struct Standing {
    /// The credential, which names no secret.
    pub body: Body,
    /// Whether it still counts.
    pub verdict: Verdict,
    /// The sequence number of the revocation list held, if any.
    pub revocation_seq: Option<u64>,
}

fn enrolled(dir: &StateDir) -> Result<(Body, Revocations), String> {
    let issuer = state::load_issuer(&dir.issuer_file())?;
    let package = state::load_package(&dir.package_file())?;
    let body = Body::open(&package.credential, &issuer.sign_key).map_err(str::to_string)?;
    let revocations = Revocations::load(
        dir.revocations_file(),
        issuer.sign_key,
        issuer.id.as_str().to_string(),
        None,
        body.issued_at,
    );
    Ok((body, revocations))
}

/// Reads what this machine is enrolled for. Reads no secret and changes nothing.
pub fn standing(dir: &StateDir, now: u64) -> Result<Standing, String> {
    let (body, revocations) = enrolled(dir)?;
    let (revoked, _check) = revocations.standing(&body.id, body.offline_grace_secs, now);
    let verdict = if revoked {
        Verdict::Revoked
    } else if now >= body.expires_at {
        Verdict::Expired
    } else {
        Verdict::Valid
    };
    Ok(Standing {
        verdict,
        revocation_seq: revocations.held_seq(),
        body,
    })
}

/// Keeps a signed revocation list if it verifies and is not older than the one held. A running broker sees it at once.
/// Returns its sequence number.
pub fn apply_revocations(dir: &StateDir, document: &str, now: u64) -> Result<u64, String> {
    // A list written by another user is one the broker cannot read.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let owner = std::fs::metadata(dir.root())
            .map_err(|e| format!("{}: {e}", dir.root().display()))?
            .uid();
        if owner != rustix::process::geteuid().as_raw() {
            return Err(
                "run this as the user the broker runs as, which owns the state directory"
                    .to_string(),
            );
        }
    }
    let (_body, revocations) = enrolled(dir)?;
    revocations.apply(document, now)
}

#[cfg(all(test, unix))]
mod peer_tests {
    use super::*;
    use rightkit_daemon::{Client, ClientConfig, Emit};

    /// Answers the real peer check for the caller of a real connection.
    struct Probe;

    impl Handler for Probe {
        fn call(
            &self,
            cx: &CallContext,
            _method: &str,
            params: &Value,
            _emit: &Emit,
        ) -> Result<Value, ServiceError> {
            let executable = params["executable"].as_str().unwrap_or_default();
            let user = params["user"].as_str();
            Ok(json!(DaemonPeer(cx).is(executable, user)))
        }
    }

    #[test]
    fn the_os_names_the_program_and_user_on_the_other_end() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("rkvw-peer-{}", std::process::id()));
        state::ensure_private(&dir)?;
        let suite = Suite::at(dir.clone())?;
        let table = MethodTable::new()
            .try_method("peer.check", MethodPolicy::local(vec!["probe".to_string()]))?;
        let allowlist = Allowlist::new().allow("probe", ["peer.check"]);
        let _service = Service::builder()
            .methods(table)
            .handler(Arc::new(Probe))
            .local(
                &suite,
                ServiceConfig::new("peer-probe", "vault", 1, "1", allowlist),
                HostOptions::new(),
            )
            .start()?;
        let me = std::env::current_exe()?;
        let client = Client::connect_expecting(
            &ClientConfig::new("peer-probe", "probe").suite(suite),
            &HostExpectation::executable(&me),
        )?;
        let uid = rustix::process::geteuid().as_raw().to_string();
        let ask = |executable: &str, user: Option<&str>| {
            client.call(
                "peer.check",
                json!({ "executable": executable, "user": user }),
            )
        };
        let me = me.to_str().ok_or("path")?;
        assert_eq!(ask(me, Some(&uid))?, json!(true));
        assert_eq!(ask("/bin/sh", Some(&uid))?, json!(false), "another program");
        assert_eq!(ask(me, Some("4294000000"))?, json!(false), "another user");
        let _left = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
