//! Offline proofs for the engine's owner controls and call guards: the global halt (live, pending and across a
//! restart while locked), idempotency replay after a prune, receipts left open by a stop, the OS-user rule for
//! pairings, the grant list and the collection look-alike refusal.
//!
//! Each test drives the real `AgentEngine` through a real `VaultCommands` over a synthetic vault file in the
//! system temp directory. The transport is a counting fake: nothing leaves the process.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, DeviceKeyStore, JobError, JobResult, NoPeer, PeerCheck,
    VaultAccess, VaultCommands, VaultHandle, AGENT_COLLECTION,
};
use rightkit_password_vault::{
    Error as VaultError, ItemDraft, ItemKind, KdfParams, SecretString, Vault,
};
use rightkit_vault_agent::agent::{AgentConfig, AgentEngine, Clock, RECEIPTS_TITLE, STATE_TITLE};
use rightkit_vault_agent::wire::AgentKey;
use rightkit_vault_agent::{Approval, OwnerCheck, OwnerRefusal, SystemOwnerCheck};
#[cfg(unix)]
use rightkit_vault_agent::{FillRequest, FillSink};
use rightkit_vault_connectors::{
    ConnectorError, Forward, PreparedRequest, RawResponse, Reply, Transport, Upstream,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

type TestResult<T = ()> = Result<T, String>;

const PASSWORD: &str = "synthetic-password-for-tests";
/// An absolute path on this system: pairing refuses any other.
#[cfg(not(windows))]
const EXE: &str = "/opt/synthetic/agent-bin";
#[cfg(windows)]
const EXE: &str = r"C:\synthetic\agent.exe";
const USER: &str = "1000";
const TOKEN: &str = "synthetic-token-0123456789";
/// An owner-defined write that the owner confirms on each use.
const CUSTOM: &str = r#"{"connector": "custom.acme", "actions": [{"name": "order.write", "host": "api.acme.example", "method": "PUT", "path": "/v1/orders/{order_id}", "params": [{"name": "order_id", "place": "path", "kind": {"type": "token"}}, {"name": "note", "place": "body", "kind": {"type": "text", "max": 200}}], "auth": {"header": "X-Api-Key", "prefix": ""}, "response": {"fields": ["id"]}, "owner_confirms_each_use": true}]}"#;
/// One day plus one second: past the idempotency retention.
const PAST_RETENTION: u64 = 24 * 60 * 60 + 1;

fn check<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> TestResult<T> {
    result.map_err(|e| format!("{what}: {e:?}"))
}

fn vfail(_e: VaultError) -> JobError {
    JobError::new("test", "a vault step failed")
}

fn code_of(result: JobResult<Value>) -> TestResult<String> {
    match result {
        Ok(v) => Err(format!("expected a refusal, got {v}")),
        Err(e) => Ok(e.code),
    }
}

fn kdf() -> KdfParams {
    KdfParams::minimum()
}

fn temp_vault(_tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rk-{}-{n}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir.join("v.rkpv")
}

/// The fake network: counts the requests it is asked to send and answers an empty list.
#[derive(Default)]
struct Counting {
    sent: AtomicUsize,
}

impl Transport for Counting {
    fn send(&self, _request: &PreparedRequest) -> Result<RawResponse, ConnectorError> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        Ok(RawResponse {
            status: 200,
            body: b"[]".to_vec(),
        })
    }
}

/// The OS peer of the paired program. A stored pairing without a user matches the program alone.
struct Peer;

impl PeerCheck for Peer {
    fn is(&self, executable: &str, user: Option<&str>) -> bool {
        executable == EXE && user.is_none_or(|u| u == USER)
    }
}

/// The one key the synthetic agent signs with, for every process of a test.
fn agent_key() -> &'static AgentKey {
    static KEY: OnceLock<AgentKey> = OnceLock::new();
    KEY.get_or_init(|| AgentKey::generate().expect("a test key"))
}

/// An owner who passes every check: the tests of the check itself use another.
struct Present;

impl OwnerCheck for Present {
    fn confirm(&self, _: &str, _: &str, _: Option<&str>) -> Result<Approval, OwnerRefusal> {
        Ok(Approval {
            method: "test".to_string(),
            signature: None,
        })
    }
}

/// The device key is not used by these tests.
struct NoKeys;

impl DeviceKeyStore for NoKeys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(None)
    }
    fn save(&self, _key: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// The hook the vault command set installs. It forwards to the engine and keeps the handle the set gives it, so a
/// test can open the vault the way the engine does.
struct Wrap {
    engine: Arc<AgentEngine>,
    handle: Arc<Mutex<Option<VaultHandle>>>,
}

impl AgentHook for Wrap {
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
        self.engine.attach_vault(handle.clone());
        if let Ok(mut slot) = self.handle.lock() {
            *slot = Some(handle);
        }
    }
}

struct Harness {
    engine: Arc<AgentEngine>,
    handle: VaultHandle,
    _commands: VaultCommands,
    clock: Arc<AtomicU64>,
    /// What connection 7 signs: the principal and challenge of its last hello, and the next `seq`.
    session: Mutex<(String, String, u64)>,
}

impl Harness {
    /// Start an engine over the vault file at `path` and unlock it.
    fn boot(path: &Path, clock: &Arc<AtomicU64>, transport: &Arc<Counting>) -> TestResult<Harness> {
        let harness = Harness::boot_locked(path, clock, transport)?;
        harness.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
        Ok(harness)
    }

    /// Start an engine over the vault file at `path`, as a fresh process would: the vault stays locked.
    fn boot_locked(
        path: &Path,
        clock: &Arc<AtomicU64>,
        transport: &Arc<Counting>,
    ) -> TestResult<Harness> {
        Harness::boot_hosted(path, clock, transport, |engine| {
            engine.with_owner_check(Arc::new(Present))
        })
    }

    /// As `boot_locked`, with what the host sets on the engine.
    fn boot_hosted(
        path: &Path,
        clock: &Arc<AtomicU64>,
        transport: &Arc<Counting>,
        host: impl FnOnce(AgentEngine) -> AgentEngine,
    ) -> TestResult<Harness> {
        let shared: Arc<dyn Transport> = transport.clone();
        let source = Arc::clone(clock);
        let now: Clock = Arc::new(move || source.load(Ordering::SeqCst));
        let engine = Arc::new(host(check(
            AgentEngine::new(AgentConfig {
                transport: shared,
                custom_connectors: vec![CUSTOM.to_string()],
                clock: Some(now),
                halt_marker: Some(path.with_extension("halt")),
            }),
            "engine",
        )?));
        let slot: Arc<Mutex<Option<VaultHandle>>> = Arc::new(Mutex::new(None));
        let wrap = Arc::new(Wrap {
            engine: Arc::clone(&engine),
            handle: Arc::clone(&slot),
        });
        let commands =
            VaultCommands::new(path.to_path_buf(), kdf(), Box::new(NoKeys)).with_agent(wrap);
        let handle = slot
            .lock()
            .map_err(|_| "handle slot poisoned".to_string())?
            .clone()
            .ok_or_else(|| "the vault handle was not attached".to_string())?;
        let harness = Harness {
            engine,
            handle,
            _commands: commands,
            clock: Arc::clone(clock),
            session: Mutex::new((String::new(), String::new(), 1)),
        };
        Ok(harness)
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }

    fn with_vault<R>(&self, f: impl FnOnce(&mut Vault) -> JobResult<R>) -> TestResult<R> {
        let access = self.handle.access();
        check(access.with(f), "vault access")
    }

    fn send(&self, caller: &Caller<'_>, method: &str, params: &Value) -> JobResult<Value> {
        let access = self.handle.access();
        self.engine.call(caller, method, params, &access)
    }

    /// The owner's window: a connection that never said hello, on the window channel.
    fn owner(&self, method: &str, params: Value) -> JobResult<Value> {
        let caller = Caller {
            channel: Channel::Window,
            conn: 1,
            peer: &NoPeer,
        };
        self.send(&caller, method, &params)
    }

    /// The agent endpoint, on connection 7 as the given peer.
    fn agent(&self, peer: &dyn PeerCheck, method: &str, params: Value) -> JobResult<Value> {
        let caller = Caller {
            channel: Channel::Agent,
            conn: 7,
            peer,
        };
        let mut params = params;
        if method != "vault.agent.hello" {
            let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
            let (principal, challenge, seq) = &mut *session;
            agent_key().sign(principal, challenge, *seq, method, &mut params);
            *seq += 1;
        }
        let answer = self.send(&caller, method, &params)?;
        if method == "vault.agent.hello" {
            let text = |key: &str| answer[key].as_str().unwrap_or_default().to_string();
            *self.session.lock().unwrap_or_else(|e| e.into_inner()) =
                (text("principal_id"), text("challenge"), 1);
        }
        Ok(answer)
    }

    /// Store a synthetic API credential and return its item id.
    fn add_credential(&self) -> TestResult<String> {
        let now = self.now();
        self.with_vault(|v| {
            let names = v.collection_names().map_err(vfail)?;
            let (collection, _) = names
                .first()
                .cloned()
                .ok_or_else(|| JobError::new("test", "no collection"))?;
            let mut secrets = BTreeMap::new();
            secrets.insert("token".to_string(), SecretString::new(TOKEN.to_string()));
            let draft = ItemDraft {
                id: None,
                collection,
                kind: ItemKind::ApiCredential,
                title: "synthetic github".to_string(),
                username: None,
                origins: Vec::new(),
                fields: BTreeMap::new(),
                secrets,
                meta: None,
                keep_history: false,
            };
            let saved = v.save(draft, now).map_err(vfail)?;
            Ok(saved.id)
        })
    }
}

fn pair_params(item_id: &str, user: Value, principal: Option<&str>) -> Value {
    let mut params = json!({
        "display_name": "Synthetic agent",
        "harness": "synthetic",
        "peer": { "executable": EXE, "user": user },
        "public_key": agent_key().public_key(),
        "aliases": [{
            "alias": "gh",
            "connector": "github",
            "item_id": item_id,
            "secret_field": "token",
        }],
    });
    if let Some(id) = principal {
        params["principal_id"] = json!(id);
    }
    params
}

fn pair_params_without_key(item_id: &str, user: Value, principal: Option<&str>) -> Value {
    let mut params = pair_params(item_id, user, principal);
    if let Some(map) = params.as_object_mut() {
        map.remove("public_key");
    }
    params
}

/// Pair a token-only synthetic agent (no Ed25519 public key) and return its principal id.
fn pair_without_key(h: &Harness, item_id: &str) -> TestResult<String> {
    let answer = check(
        h.owner(
            "vault.agent.pair",
            pair_params_without_key(item_id, json!(USER), None),
        ),
        "pair",
    )?;
    remember_token(&answer);
    answer["principal_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "no principal id".to_string())
}

/// Pair the synthetic agent with an OS user and return its principal id.
fn pair(h: &Harness, item_id: &str) -> TestResult<String> {
    let answer = check(
        h.owner("vault.agent.pair", pair_params(item_id, json!(USER), None)),
        "pair",
    )?;
    remember_token(&answer);
    answer["principal_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "no principal id".to_string())
}

/// The capability token each pairing issued, by principal id (ids are random, so tests do not collide).
static TOKENS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn remember_token(paired: &Value) {
    if let (Some(id), Some(token)) = (
        paired["principal_id"].as_str(),
        paired["principal_token"].as_str(),
    ) {
        TOKENS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), token.to_string());
    }
}

fn token_of(principal: &str) -> Option<String> {
    TOKENS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(principal)
        .cloned()
}

fn hello(h: &Harness, principal: &str) -> JobResult<Value> {
    h.agent(
        &Peer,
        "vault.agent.hello",
        json!({ "principal_id": principal, "principal_token": token_of(principal) }),
    )
}

#[test]
fn hello_needs_the_token_of_that_principal() -> TestResult {
    let path = temp_vault("capability-token");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot_hosted(&path, &clock, &transport, |engine| {
        engine
            .with_owner_check(Arc::new(Present))
            .trusting_peer_identity()
    })?;
    h.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    let item = h.add_credential()?;
    let victim = pair_without_key(&h, &item)?;
    let other = pair_without_key(&h, &item)?;
    let say = |params: Value| h.agent(&Peer, "vault.agent.hello", params);

    // Same program and OS user as the victim: only the token tells them apart.
    let cases = [
        (json!({ "principal_id": victim }), "token_required"),
        (
            json!({ "principal_id": victim, "principal_token": token_of(&other) }),
            "denied",
        ),
        (
            json!({ "principal_id": victim, "principal_token": "at_wrong" }),
            "denied",
        ),
    ];
    for (params, expected) in cases {
        let code = code_of(say(params))?;
        if code != expected {
            return Err(format!("expected {expected}, got {code}"));
        }
        let code = code_of(h.agent(&Peer, "vault.agent.call", call_params(None)))?;
        if code != "no_session" {
            return Err(format!("a refused hello left a session: {code}"));
        }
    }
    hello(&h, &victim).map_err(|e| format!("hello with the token: {}", e.code))?;

    // Pairing again keeps the token; rotating replaces it.
    let again = check(
        h.owner(
            "vault.agent.pair",
            pair_params_without_key(&item, json!(USER), Some(&victim)),
        ),
        "pair again",
    )?;
    if !again["principal_token"].is_null() {
        return Err("a token was issued twice".to_string());
    }
    let old = token_of(&victim);
    let mut rotate = pair_params_without_key(&item, json!(USER), Some(&victim));
    rotate["rotate_token"] = json!(true);
    remember_token(&check(h.owner("vault.agent.pair", rotate), "rotate")?);
    let code = code_of(say(
        json!({ "principal_id": victim, "principal_token": old }),
    ))?;
    if code != "denied" {
        return Err(format!("the old token still works: {code}"));
    }
    hello(&h, &victim).map_err(|e| format!("hello after rotation: {}", e.code))?;
    Ok(())
}

fn call_params(key: Option<&str>) -> Value {
    let mut params = json!({
        "service": "gh",
        "action": "pr.list",
        "args": { "owner": "acme", "repo": "widgets" },
        "task_id": "task-1",
    });
    if let Some(k) = key {
        params["idempotency_key"] = json!(k);
    }
    params
}

/// The request id of an `approval_required` answer.
fn pending_id(answer: &Value) -> TestResult<String> {
    if answer["status"] != "approval_required" {
        return Err(format!("expected approval_required, got {answer}"));
    }
    answer["request_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "no request id".to_string())
}

/// The owner approves a pending request for five uses, against the plan the owner was shown.
fn approve(h: &Harness, request_id: &str) -> TestResult<()> {
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let plan_hash = list["approvals"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["request_id"] == request_id))
        .and_then(|i| i["plan_hash"].as_str())
        .map(str::to_string)
        .ok_or_else(|| "the request is not pending".to_string())?;
    check(
        h.owner(
            "vault.agent.decide",
            json!({
                "request_id": request_id,
                "decision": "approve",
                "plan_hash": plan_hash,
                "uses": 5,
            }),
        ),
        "decide",
    )?;
    Ok(())
}

/// The state item's JSON, edited by `edit` and stored back as the same item: a migration or a legacy shape.
fn rewrite_state(h: &Harness, edit: impl FnOnce(&mut Value)) -> TestResult<()> {
    let now = h.now();
    h.with_vault(|v| {
        let names = v.collection_names().map_err(vfail)?;
        let (collection, _) = names
            .iter()
            .find(|(_, name)| name.as_str() == AGENT_COLLECTION)
            .cloned()
            .ok_or_else(|| JobError::new("test", "no agent collection"))?;
        let items = v.list().map_err(vfail)?;
        let state = items
            .iter()
            .find(|i| i.collection == collection && i.title == STATE_TITLE)
            .ok_or_else(|| JobError::new("test", "no state item"))?;
        let raw = v.reveal(&state.id, "state").map_err(vfail)?;
        let mut value: Value = serde_json::from_str(raw.expose())
            .map_err(|_| JobError::new("test", "state is not JSON"))?;
        edit(&mut value);
        let mut secrets = BTreeMap::new();
        secrets.insert("state".to_string(), SecretString::new(value.to_string()));
        let draft = ItemDraft {
            id: Some(state.id.clone()),
            collection,
            kind: ItemKind::Note,
            title: STATE_TITLE.to_string(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets,
            meta: None,
            keep_history: false,
        };
        v.save(draft, now).map_err(vfail)?;
        Ok(())
    })
}

#[test]
fn collection_lookalike_is_refused_before_any_write() -> TestResult {
    let path = temp_vault("lookalike");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    h.with_vault(|v| {
        // The same name in another case: `store` would fail later, so the load refuses first.
        v.add_collection("rightpass agent access (managed)")
            .map(|_| ())
            .map_err(vfail)
    })?;
    let refused = code_of(h.owner("vault.agent.principals", json!({})))?;
    if refused != "collection_conflict" {
        return Err(format!("expected collection_conflict, got {refused}"));
    }
    Ok(())
}

#[test]
fn halt_refuses_every_agent_method_and_cancels_the_pending_approval() -> TestResult {
    let path = temp_vault("halt-pending");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    hello(&h, &principal).map_err(|e| format!("hello: {}", e.code))?;
    let request = pending_id(&check(
        h.agent(&Peer, "vault.agent.call", call_params(None)),
        "call",
    )?)?;

    h.engine.halt();
    if !h.engine.is_halted() {
        return Err("the engine does not report the halt".to_string());
    }
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    if list["approvals"].as_array().map_or(1, Vec::len) != 0 {
        return Err("a halt must clear the pending approvals".to_string());
    }
    let decided = code_of(h.owner(
        "vault.agent.decide",
        json!({ "request_id": request, "decision": "approve", "plan_hash": "x" }),
    ))?;
    if decided != "unknown_request" {
        return Err(format!(
            "a decision after a halt: expected unknown_request, got {decided}"
        ));
    }
    for method in ["vault.agent.services", "vault.agent.request.status"] {
        let params = json!({ "request_id": request });
        let code = code_of(h.agent(&Peer, method, params))?;
        if code != "halted" {
            return Err(format!(
                "{method} while halted: expected halted, got {code}"
            ));
        }
    }
    let code = code_of(h.agent(&Peer, "vault.agent.call", call_params(None)))?;
    if code != "halted" {
        return Err(format!("call while halted: expected halted, got {code}"));
    }
    let code = code_of(hello(&h, &principal))?;
    if code != "halted" {
        return Err(format!("hello while halted: expected halted, got {code}"));
    }
    if transport.sent.load(Ordering::SeqCst) != 0 {
        return Err("a halted call reached the network".to_string());
    }

    h.engine.resume();
    hello(&h, &principal).map_err(|e| format!("hello after resume: {}", e.code))?;
    let again = h
        .agent(&Peer, "vault.agent.call", call_params(None))
        .map_err(|e| format!("call after resume: {}", e.code))?;
    if again["status"] != "approval_required" {
        return Err(format!(
            "after resume, expected a fresh approval, got {again}"
        ));
    }
    Ok(())
}

#[test]
fn restart_while_halted_stays_halted_and_resume_holds_after_restart() -> TestResult {
    let path = temp_vault("restart");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let first = Harness::boot(&path, &clock, &transport)?;
    let item = first.add_credential()?;
    let principal = pair(&first, &item)?;
    first.engine.halt();
    drop(first);

    // A new process: nothing in memory, the halt comes from the sealed state.
    let second = Harness::boot(&path, &clock, &transport)?;
    if !second.engine.is_halted() {
        return Err("a restart lost the halt".to_string());
    }
    let code = code_of(hello(&second, &principal))?;
    if code != "halted" {
        return Err(format!("hello after restart: expected halted, got {code}"));
    }
    second.engine.resume();
    drop(second);

    // Resumed before the restart: the third process is not halted.
    let third = Harness::boot(&path, &clock, &transport)?;
    if third.engine.is_halted() {
        return Err("a resume did not persist".to_string());
    }
    hello(&third, &principal).map_err(|e| format!("hello after resume: {}", e.code))?;
    Ok(())
}

#[test]
fn halt_while_the_vault_is_locked_holds_in_memory_and_is_stored_at_unlock() -> TestResult {
    let path = temp_vault("halt-locked");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    h.with_vault(|v| {
        v.lock();
        Ok(())
    })?;
    h.engine.halt();
    if !h.engine.is_halted() {
        return Err("a halt while locked is not in memory at once".to_string());
    }
    h.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    let code = code_of(hello(&h, &principal))?;
    if code != "halted" {
        return Err(format!("hello after unlock: expected halted, got {code}"));
    }
    // The stored halt survives a restart: a fresh engine reads it at its first unlocked access.
    drop(h);
    let restarted = Harness::boot(&path, &clock, &transport)?;
    if !restarted.engine.is_halted() {
        return Err("the halt stored at unlock did not survive a restart".to_string());
    }
    let code = code_of(hello(&restarted, &principal))?;
    if code != "halted" {
        return Err(format!("hello after restart: expected halted, got {code}"));
    }
    Ok(())
}

#[test]
fn restart_while_locked_reports_the_halt_as_unknown_and_fails_closed() -> TestResult {
    let path = temp_vault("restart-locked");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    h.engine.halt();
    drop(h);
    // As for a host that keeps no marker file: only the sealed state knows.
    std::fs::remove_file(path.with_extension("halt")).map_err(|e| e.to_string())?;
    let locked = Harness::boot_locked(&path, &clock, &transport)?;
    if locked.engine.halt_state().is_some() {
        return Err("a locked restart claims to know the stored halt".to_string());
    }
    if !locked.engine.is_halted() {
        return Err("a locked restart with an unknown halt must fail closed".to_string());
    }
    locked.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    let known = locked.engine.halt_state();
    if known != Some(true) {
        return Err(format!(
            "after unlock the stored halt must be known: {known:?}"
        ));
    }
    Ok(())
}

#[test]
fn replay_of_a_pruned_key_is_refused_and_never_runs_again() -> TestResult {
    let path = temp_vault("replay");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    let peer = Peer;
    hello(&h, &principal).map_err(|e| format!("hello: {}", e.code))?;
    let request = pending_id(&check(
        h.agent(&peer, "vault.agent.call", call_params(Some("key-1"))),
        "first call",
    )?)?;
    approve(&h, &request)?;
    let ran = check(
        h.agent(&peer, "vault.agent.call", call_params(Some("key-1"))),
        "run",
    )?;
    if ran["status"] != "ok" || transport.sent.load(Ordering::SeqCst) != 1 {
        return Err(format!("the approved call did not run once: {ran}"));
    }
    let again = check(
        h.agent(&peer, "vault.agent.call", call_params(Some("key-1"))),
        "live replay",
    )?;
    if again["error_code"] != "duplicate_key" {
        return Err(format!(
            "a live replay: expected duplicate_key, got {again}"
        ));
    }

    // Past the retention the record is pruned. The key must still be refused, and must not run.
    clock.fetch_add(PAST_RETENTION, Ordering::SeqCst);
    let replay = check(
        h.agent(&peer, "vault.agent.call", call_params(Some("key-1"))),
        "pruned replay",
    )?;
    if replay["error_code"] != "duplicate_key" || replay["status"] != "invalid_request" {
        return Err(format!(
            "a pruned replay: expected duplicate_key, got {replay}"
        ));
    }
    if replay.get("result").is_some() {
        return Err("a pruned replay carried a result".to_string());
    }
    if transport.sent.load(Ordering::SeqCst) != 1 {
        return Err("a pruned key ran again".to_string());
    }

    // A new key is not refused: pruning forgets nothing that was not used, and new keys still work.
    let fresh = check(
        h.agent(&peer, "vault.agent.call", call_params(Some("key-2"))),
        "fresh key",
    )?;
    if fresh["status"] != "approval_required" {
        return Err(format!(
            "a new key: expected approval_required, got {fresh}"
        ));
    }
    Ok(())
}

#[test]
fn open_receipt_at_load_becomes_unknown_outcome() -> TestResult {
    let path = temp_vault("receipts");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    // A receipts log as a process stopped mid-call leaves it: one receipt still `started`.
    let log = json!({
        "version": 2,
        "receipts": [{
            "receipt_id": "rc_open",
            "request_id": "rq_open",
            "task_id": "task-1",
            "principal_id": "ag_none",
            "service": "gh",
            "connector": "github",
            "action": "pr.list",
            "target": "api.github.com",
            "method": "GET",
            "path": "/repos/acme/widgets/pulls",
            "decision": "allow",
            "status": "started",
            "http_status": null,
            "at": 900,
        }],
    });
    h.with_vault(|v| {
        v.add_collection(AGENT_COLLECTION).map_err(vfail)?;
        let names = v.collection_names().map_err(vfail)?;
        let (collection, _) = names
            .iter()
            .find(|(_, name)| name.as_str() == AGENT_COLLECTION)
            .cloned()
            .ok_or_else(|| JobError::new("test", "no agent collection"))?;
        let mut secrets = BTreeMap::new();
        secrets.insert("state".to_string(), SecretString::new(log.to_string()));
        let draft = ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Note,
            title: RECEIPTS_TITLE.to_string(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets,
            meta: None,
            keep_history: false,
        };
        v.save(draft, 1_000).map_err(vfail)?;
        Ok(())
    })?;
    // A fresh engine loads the log: the open receipt is an unknown outcome, never failed and never done.
    drop(h);
    let restarted = Harness::boot(&path, &clock, &transport)?;
    let list = check(
        restarted.owner("vault.agent.receipts", json!({ "limit": 10 })),
        "receipts",
    )?;
    let status = list["receipts"]
        .as_array()
        .and_then(|r| r.first())
        .map(|r| r["status"].clone())
        .ok_or_else(|| "no receipt".to_string())?;
    if status != "unknown_outcome" {
        return Err(format!("expected unknown_outcome, got {status}"));
    }
    Ok(())
}

#[test]
fn pairing_without_an_os_user_is_refused_and_a_stored_one_must_be_repaired() -> TestResult {
    let path = temp_vault("repair");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;

    let refused = code_of(h.owner("vault.agent.pair", pair_params(&item, Value::Null, None)))?;
    if refused != "user_required" {
        return Err(format!("a new pairing without a user: got {refused}"));
    }
    let principal = pair(&h, &item)?;
    let peer = Peer;
    hello(&h, &principal).map_err(|e| format!("hello: {}", e.code))?;
    let request = pending_id(&check(
        h.agent(&peer, "vault.agent.call", call_params(None)),
        "call",
    )?)?;
    approve(&h, &request)?;
    let used = check(h.agent(&peer, "vault.agent.call", call_params(None)), "use")?;
    if used["status"] != "ok" {
        return Err(format!(
            "the grant did not work before the migration: {used}"
        ));
    }

    // Stored as format 1 with no OS user on the pairing: the grant record must survive, the use must be refused.
    rewrite_state(&h, |state| {
        state["version"] = json!(1);
        if let Some(p) = state.get_mut("principals").and_then(|l| l.get_mut(0)) {
            p["peer"]["user"] = Value::Null;
        }
    })?;
    drop(h);
    let restarted = Harness::boot(&path, &clock, &transport)?;
    hello(&restarted, &principal).map_err(|e| format!("hello after migration: {}", e.code))?;
    let blocked = check(
        restarted.agent(&peer, "vault.agent.call", call_params(None)),
        "blocked use",
    )?;
    if blocked["error_code"] != "repair_required" || blocked["status"] != "denied" {
        return Err(format!(
            "expected repair_required before repair, got {blocked}"
        ));
    }
    if transport.sent.load(Ordering::SeqCst) != 1 {
        return Err("a principal that must be repaired reached the network".to_string());
    }
    let grants = check(restarted.owner("vault.agent.grants", json!({})), "grants")?;
    let rows = grants["grants"].as_array().map(Vec::len).unwrap_or(0);
    if rows != 1 {
        return Err(format!("the migration lost a grant: {rows} left"));
    }

    // Paired again with its OS user: the same principal and the same grant work again.
    check(
        restarted.owner(
            "vault.agent.pair",
            pair_params(&item, json!(USER), Some(&principal)),
        ),
        "repair",
    )?;
    hello(&restarted, &principal).map_err(|e| format!("hello after repair: {}", e.code))?;
    let repaired = check(
        restarted.agent(&peer, "vault.agent.call", call_params(None)),
        "use after repair",
    )?;
    if repaired["status"] != "ok" {
        return Err(format!("after repair, expected ok, got {repaired}"));
    }
    Ok(())
}

#[test]
fn a_pairing_stored_without_a_token_refuses_hello_until_paired_again() -> TestResult {
    let path = temp_vault("legacy-token");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot_hosted(&path, &clock, &transport, |engine| {
        engine
            .with_owner_check(Arc::new(Present))
            .trusting_peer_identity()
    })?;
    h.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    let item = h.add_credential()?;
    let principal = pair_without_key(&h, &item)?;
    rewrite_state(&h, |state| {
        if let Some(p) = state["principals"][0].as_object_mut() {
            p.remove("token_sha256");
        }
    })?;
    drop(h);
    let restarted = Harness::boot_hosted(&path, &clock, &transport, |engine| {
        engine
            .with_owner_check(Arc::new(Present))
            .trusting_peer_identity()
    })?;
    restarted.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    for params in [
        json!({ "principal_id": principal }),
        json!({ "principal_id": principal, "principal_token": token_of(&principal) }),
    ] {
        let code = code_of(restarted.agent(&Peer, "vault.agent.hello", params))?;
        if code != "re_pair_required" {
            return Err(format!("expected re_pair_required, got {code}"));
        }
    }
    let repaired = check(
        restarted.owner(
            "vault.agent.pair",
            pair_params_without_key(&item, json!(USER), Some(&principal)),
        ),
        "pair again",
    )?;
    if repaired["principal_token"].is_null() {
        return Err("pairing again issued no token".to_string());
    }
    remember_token(&repaired);
    hello(&restarted, &principal).map_err(|e| format!("hello after pairing: {}", e.code))?;
    Ok(())
}

#[test]
fn grant_list_gives_scope_uses_and_last_use_and_no_secret() -> TestResult {
    let path = temp_vault("grants");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    let peer = Peer;
    hello(&h, &principal).map_err(|e| format!("hello: {}", e.code))?;
    let request = pending_id(&check(
        h.agent(&peer, "vault.agent.call", call_params(None)),
        "call",
    )?)?;
    approve(&h, &request)?;
    check(h.agent(&peer, "vault.agent.call", call_params(None)), "use")?;

    // The agent endpoint cannot list grants.
    let agent_code = code_of(h.agent(&peer, "vault.agent.grants", json!({})))?;
    if agent_code != "forbidden" {
        return Err(format!("the agent endpoint listed grants: {agent_code}"));
    }
    let list = check(h.owner("vault.agent.grants", json!({})), "grants")?;
    let rows = list["grants"].as_array().cloned().unwrap_or_default();
    let row = rows.first().ok_or_else(|| "no grant row".to_string())?;
    if row["principal_id"] != principal.as_str()
        || row["service"] != "gh"
        || row["host"] != "api.github.com"
        || row["uses_left"] != 4
        || row["active"] != true
    {
        return Err(format!("grant row does not match the approval: {row}"));
    }
    if row["last_used_at"].as_u64().is_none() {
        return Err(format!("no last use recorded: {row}"));
    }
    let text = list.to_string();
    if text.contains(TOKEN) || row.get("id").is_some() || row.get("grant_id").is_some() {
        return Err("the grant list carries a secret or a grant id".to_string());
    }
    Ok(())
}

#[test]
fn halt_then_resume_keeps_the_principal_and_its_pairing() -> TestResult {
    // A halt clears bindings and queues, never a pairing: resume brings the principal back unchanged.
    let path = temp_vault("resume");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    h.engine.halt();
    h.engine.resume();
    hello(&h, &principal).map_err(|e| format!("hello after halt and resume: {}", e.code))?;
    let principals = check(h.owner("vault.agent.principals", json!({})), "principals")?;
    let count = principals["principals"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    if count != 1 {
        return Err(format!("a halt lost a principal: {count} left"));
    }
    Ok(())
}

fn write_params(note: &str) -> Value {
    json!({
        "service": "orders",
        "action": "order.write",
        "args": { "order_id": "o1", "note": note },
        "task_id": "task-1",
    })
}

/// The owner approves a request that is confirmed on each use.
fn approve_once(h: &Harness, request_id: &str) -> TestResult<Value> {
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let entry = list["approvals"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["request_id"] == request_id))
        .cloned()
        .ok_or_else(|| "the request is not pending".to_string())?;
    check(
        h.owner(
            "vault.agent.decide",
            json!({ "request_id": request_id, "decision": "approve", "plan_hash": entry["plan_hash"] }),
        ),
        "decide",
    )?;
    Ok(entry)
}

#[test]
fn a_write_runs_once_for_the_exact_request_the_owner_saw() -> TestResult {
    let path = temp_vault("once");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let mut pairing = pair_params(&item, json!(USER), None);
    pairing["aliases"][0]["alias"] = json!("orders");
    pairing["aliases"][0]["connector"] = json!("custom.acme");
    let paired = check(h.owner("vault.agent.pair", pairing), "pair")?;
    remember_token(&paired);
    let principal = paired["principal_id"].as_str().unwrap_or_default();
    hello(&h, principal).map_err(|e| format!("hello: {}", e.code))?;
    let call = |note: &str| {
        check(
            h.agent(&Peer, "vault.agent.call", write_params(note)),
            "call",
        )
    };
    let sent = || transport.sent.load(Ordering::SeqCst);

    let request = pending_id(&call("first")?)?;
    let seen = approve_once(&h, &request)?;
    let body = seen["once"]["body"].as_str().unwrap_or_default();
    if !body.contains("first") || seen["once"]["complete"] != true {
        return Err(format!("the owner did not see the request: {seen}"));
    }
    // Another body is another request: the approval does not cover it.
    pending_id(&call("second")?)?;
    assert_eq!(sent(), 0);
    call("first")?;
    assert_eq!(sent(), 1);
    // The approval is spent.
    let again = pending_id(&call("first")?)?;
    assert_eq!(sent(), 1);
    // A request the owner cannot see in full is not approved, even when the window asks for it.
    // (The connector itself refuses the commonest hidden characters; this one reaches the owner.)
    let hidden = pending_id(&call("fir\u{200d}st")?)?;
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let entry = list["approvals"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["request_id"] == hidden.as_str()))
        .ok_or_else(|| "the request with a hidden character is not pending".to_string())?;
    assert_eq!(entry["once"]["complete"], false);
    let refused = code_of(h.owner(
        "vault.agent.decide",
        json!({ "request_id": hidden, "decision": "approve", "plan_hash": entry["plan_hash"] }),
    ))?;
    assert_eq!(refused, "not_shown_in_full");
    assert_eq!(sent(), 1);
    // An approval that is not used in time does nothing.
    approve_once(&h, &again)?;
    clock.fetch_add(601, Ordering::SeqCst);
    pending_id(&call("first")?)?;
    assert_eq!(sent(), 1);
    Ok(())
}

#[test]
fn a_halt_while_locked_survives_a_restart_before_the_next_unlock() -> TestResult {
    let path = temp_vault("halt-marker");
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    h.with_vault(|v| {
        v.lock();
        Ok(())
    })?;
    if !h.engine.halt() {
        return Err("the halt says it was not stored".to_string());
    }
    drop(h);
    let restarted = Harness::boot(&path, &clock, &transport)?;
    let code = code_of(hello(&restarted, &principal))?;
    if code != "halted" {
        return Err(format!("hello after restart: expected halted, got {code}"));
    }
    if !restarted.engine.resume() {
        return Err("the resume did not happen".to_string());
    }
    drop(restarted);
    let resumed = Harness::boot(&path, &clock, &transport)?;
    hello(&resumed, &principal).map_err(|e| format!("hello after resume: {}", e.code))?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------------
// The owner check (S13), an agent's own key (S4) and grants version 2 (P6.2).
// ---------------------------------------------------------------------------------------------------

/// An owner who cancels every prompt.
struct Away;

impl OwnerCheck for Away {
    fn confirm(&self, _: &str, _: &str, _: Option<&str>) -> Result<Approval, OwnerRefusal> {
        Err(OwnerRefusal::Refused)
    }
}

type SeenRequest = (String, String, Vec<(String, String)>);

/// Stands where the network is: records what reached it.
#[derive(Default)]
struct Far {
    seen: Mutex<Vec<SeenRequest>>,
}

impl Upstream for Far {
    fn send(&self, request: &Forward) -> Result<Reply, ConnectorError> {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((
                request.host.clone(),
                request.target.clone(),
                request.headers.clone(),
            ));
        }
        Ok(Reply {
            status: 200,
            headers: Vec::new(),
            body: b"ok".to_vec(),
        })
    }
}

/// A new synthetic vault and the engine over it, with `host` applied.
fn booted_as(
    tag: &str,
    host: impl FnOnce(AgentEngine) -> AgentEngine,
) -> TestResult<(Harness, PathBuf)> {
    let path = temp_vault(tag);
    check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot_hosted(&path, &clock, &transport, host)?;
    h.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    Ok((h, path))
}

fn booted(tag: &str, far: &Arc<Far>) -> TestResult<Harness> {
    let far: Arc<dyn Upstream> = far.clone();
    Ok(booted_as(tag, |engine| {
        engine
            .with_owner_check(Arc::new(Present))
            .with_upstream(far)
    })?
    .0)
}

/// A synthetic API credential whose destination is `url`.
fn credential_at(h: &Harness, url: &str, id: Option<String>) -> TestResult<String> {
    let now = h.now();
    h.with_vault(|v| {
        let names = v.collection_names().map_err(vfail)?;
        let (collection, _) = names
            .first()
            .cloned()
            .ok_or_else(|| JobError::new("test", "no collection"))?;
        let mut secrets = BTreeMap::new();
        secrets.insert("token".to_string(), SecretString::new(TOKEN.to_string()));
        let draft = ItemDraft {
            id,
            collection,
            kind: ItemKind::ApiCredential,
            title: "synthetic acme".to_string(),
            username: None,
            origins: vec![url.to_string()],
            fields: BTreeMap::new(),
            secrets,
            meta: None,
            keep_history: false,
        };
        Ok(v.save(draft, now).map_err(vfail)?.id)
    })
}

/// Pair an agent to `item` with no connector, and say hello.
fn pair_generic(h: &Harness, item: &str) -> TestResult<String> {
    let mut params = pair_params(item, json!(USER), None);
    params["aliases"] = json!([{ "alias": "acme", "item_id": item }]);
    let answer = check(h.owner("vault.agent.pair", params), "pair")?;
    let principal = answer["principal_id"]
        .as_str()
        .ok_or("no principal id")?
        .to_string();
    check(hello(h, &principal), "hello")?;
    Ok(principal)
}

fn ask(h: &Harness, mut asked: Value) -> JobResult<Value> {
    asked["service"] = json!("acme");
    asked["task_id"] = json!("task-1");
    asked["reason"] = json!("synthetic work");
    h.agent(&Peer, "vault.grant.request", asked)
}

/// Ask for a grant, have the owner approve it, and answer its id.
fn granted(h: &Harness, asked: Value) -> TestResult<String> {
    let answer = check(ask(h, asked), "request")?;
    let request = pending_id(&answer)?;
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let shown = list["approvals"]
        .as_array()
        .and_then(|a| a.iter().find(|i| i["request_id"] == request.as_str()))
        .ok_or("not pending")?;
    if shown["code"] != answer["code"] || shown["default"] != "deny" {
        return Err(format!("the prompt does not match the request: {shown}"));
    }
    if shown["checked"]["item"] != "synthetic acme"
        || shown["stated"]["reason"] != "synthetic work"
        || shown["checked"].get("reason").is_some()
    {
        return Err(format!("checked and stated facts are mixed: {shown}"));
    }
    let decided = check(
        h.owner(
            "vault.agent.decide",
            json!({ "request_id": request, "decision": "approve", "plan_hash": shown["plan_hash"] }),
        ),
        "decide",
    )?;
    let status = check(
        h.agent(
            &Peer,
            "vault.agent.request.status",
            json!({ "request_id": request }),
        ),
        "status",
    )?;
    if status["grant_id"] != decided["grant_id"] {
        return Err(format!("the agent was not told its grant: {status}"));
    }
    decided["grant_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "no grant id".to_string())
}

fn proxy_ask(started: &Value, path: &str) -> TestResult<String> {
    let address = started["address"]
        .as_str()
        .and_then(|a| a.strip_prefix("http://"))
        .ok_or("no address")?;
    let token = started["token"].as_str().ok_or("no token")?;
    let mut stream = check(std::net::TcpStream::connect(address), "connect")?;
    check(
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))),
        "timeout",
    )?;
    let head = format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n");
    check(stream.write_all(head.as_bytes()), "write")?;
    let mut answer = String::new();
    check(stream.read_to_string(&mut answer), "read")?;
    Ok(answer)
}

fn expect(result: JobResult<Value>, code: &str) -> TestResult {
    let got = code_of(result)?;
    if got != code {
        return Err(format!("expected {code}, got {got}"));
    }
    Ok(())
}

fn lock_vault(h: &Harness) -> TestResult {
    h.with_vault(|v| {
        v.lock();
        Ok(())
    })?;
    h.engine.on_lock();
    Ok(())
}

#[test]
fn without_the_owners_presence_nothing_is_paired_or_approved() -> TestResult {
    let (h, path) = booted_as("owner-check", |e| e.with_owner_check(Arc::new(Present)))?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    drop(h);

    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let away = Harness::boot_hosted(&path, &clock, &transport, |e| {
        e.with_owner_check(Arc::new(Away))
    })?;
    away.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    expect(
        away.owner("vault.agent.pair", pair_params(&item, json!(USER), None)),
        "owner_refused",
    )?;
    check(hello(&away, &principal), "hello")?;
    let request = pending_id(&check(
        away.agent(&Peer, "vault.agent.call", call_params(None)),
        "call",
    )?)?;
    let list = check(away.owner("vault.agent.approvals", json!({})), "approvals")?;
    let plan_hash = list["approvals"][0]["plan_hash"].clone();
    expect(
        away.owner(
            "vault.agent.decide",
            json!({ "request_id": request, "decision": "approve", "plan_hash": plan_hash }),
        ),
        "owner_refused",
    )?;
    let still = check(
        away.agent(&Peer, "vault.agent.call", call_params(None)),
        "call",
    )?;
    if still["status"] != "approval_required" || transport.sent.load(Ordering::SeqCst) != 0 {
        return Err("a click without the owner check gave a grant".to_string());
    }
    // Saying no needs no proof.
    check(
        away.owner(
            "vault.agent.decide",
            json!({ "request_id": request, "decision": "deny" }),
        ),
        "deny",
    )?;
    Ok(())
}

#[test]
fn the_default_owner_check_takes_the_master_password_where_there_is_no_prompt() -> TestResult {
    // This system has no Touch ID or Hello: without a password check nothing can be approved.
    if cfg!(any(windows, target_os = "macos")) {
        return Ok(());
    }
    let none = SystemOwnerCheck::new();
    if none.confirm("Approve", "00", None) != Err(OwnerRefusal::Unavailable)
        || none.confirm("Approve", "00", Some(PASSWORD)) != Err(OwnerRefusal::Unavailable)
    {
        return Err("approved with nothing to check the owner".to_string());
    }
    let checked = SystemOwnerCheck::with_password(Arc::new(|p| p == PASSWORD));
    if checked.confirm("Approve", "00", None) != Err(OwnerRefusal::PasswordNeeded)
        || checked.confirm("Approve", "00", Some("wrong")) != Err(OwnerRefusal::PasswordWrong)
        || checked
            .confirm("Approve", "00", Some(PASSWORD))
            .map(|a| a.method)
            != Ok("password".to_string())
    {
        return Err("the password check is wrong".to_string());
    }
    Ok(())
}

#[test]
fn two_agents_run_by_one_program_and_user_cannot_use_each_others_grants() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("two-agents", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    let first = pair_generic(&h, &item)?;
    let grant = granted(&h, json!({ "use": "proxy", "paths": ["/v1/*"] }))?;

    // The second agent: its own key, the same executable and user.
    let other = AgentKey::generate().map_err(|e| e.to_string())?;
    let mut params = pair_params(&item, json!(USER), None);
    params["aliases"] = json!([{ "alias": "acme", "item_id": item }]);
    params["public_key"] = json!(other.public_key());
    check(h.owner("vault.agent.pair", params), "pair the second")?;

    // It claims to be the first on its own connection, which hello allows: nothing it then asks is signed for it.
    let caller = Caller {
        channel: Channel::Agent,
        conn: 9,
        peer: &Peer,
    };
    let answer = check(
        h.send(
            &caller,
            "vault.agent.hello",
            &json!({ "principal_id": first }),
        ),
        "hello",
    )?;
    let challenge = answer["challenge"].as_str().ok_or("no challenge")?;
    let mut claim = json!({ "grant_id": grant });
    expect(h.send(&caller, "vault.grant.proxy", &claim), "unsigned")?;
    other.sign(&first, challenge, 1, "vault.grant.proxy", &mut claim);
    expect(h.send(&caller, "vault.grant.proxy", &claim), "unsigned")?;

    // The first agent's own signed request cannot be sent twice.
    check(hello(&h, &first), "hello again")?;
    let mine = h
        .session
        .lock()
        .map(|s| s.clone())
        .map_err(|_| "poisoned")?;
    let mut once = json!({ "grant_id": grant });
    agent_key().sign(&mine.0, &mine.1, 5, "vault.grant.show", &mut once);
    let caller = Caller {
        channel: Channel::Agent,
        conn: 7,
        peer: &Peer,
    };
    check(h.send(&caller, "vault.grant.show", &once), "show")?;
    expect(h.send(&caller, "vault.grant.show", &once), "unsigned")?;

    // A pairing without a key is refused.
    let mut keyless = pair_params(&item, json!(USER), None);
    keyless["aliases"] = json!([]);
    keyless
        .as_object_mut()
        .ok_or("not an object")?
        .remove("public_key");
    expect(h.owner("vault.agent.pair", keyless), "key_required")?;
    Ok(())
}

#[test]
fn a_proxy_grant_sends_the_secret_to_the_granted_host_only_and_stops_with_the_lock() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("proxy", &far)?;
    let item = credential_at(&h, "https://api.acme.example/base", None)?;
    pair_generic(&h, &item)?;
    let grant = granted(&h, json!({ "use": "proxy", "paths": ["/v1/*"], "uses": 2 }))?;
    // The same ask again is the same grant: no second prompt.
    let again = check(
        ask(&h, json!({ "use": "proxy", "paths": ["/v1/*"], "uses": 2 })),
        "again",
    )?;
    if again["grant_id"] != grant.as_str() {
        return Err(format!("asked twice: {again}"));
    }
    let started = check(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": grant })),
        "proxy",
    )?;
    if started.to_string().contains(TOKEN) {
        return Err("the proxy answer holds the secret".to_string());
    }
    let outside = proxy_ask(&started, "/admin")?;
    if !outside.starts_with("HTTP/1.1 403") {
        return Err(format!("outside the grant: {outside}"));
    }
    let inside = proxy_ask(&started, "/v1/things")?;
    if !inside.starts_with("HTTP/1.1 200") || inside.contains(TOKEN) {
        return Err(format!("inside the grant: {inside}"));
    }
    {
        let seen = far.seen.lock().map_err(|_| "poisoned")?;
        let [(host, target, headers)] = seen.as_slice() else {
            return Err(format!("{} requests left", seen.len()));
        };
        if host != "api.acme.example"
            || target != "/v1/things"
            || !headers.contains(&("authorization".to_string(), format!("Bearer {TOKEN}")))
        {
            return Err("the request was not the granted one".to_string());
        }
    }
    check(proxy_ask(&started, "/v1/two"), "second use")?;
    let spent = proxy_ask(&started, "/v1/three")?;
    if !spent.starts_with("HTTP/1.1 403") {
        return Err(format!("a third use of two: {spent}"));
    }
    let log = check(h.owner("vault.grant.log", json!({ "verify": true })), "log")?;
    if log["verified"] != true || log.to_string().contains(TOKEN) {
        return Err(format!("the log: {log}"));
    }

    lock_vault(&h)?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    if proxy_ask(&started, "/v1/four").is_ok_and(|a| a.starts_with("HTTP/1.1 200")) {
        return Err("the proxy outlived the lock".to_string());
    }
    expect(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": grant })),
        "locked",
    )?;
    Ok(())
}

#[test]
fn one_grant_is_revoked_alone_and_a_changed_destination_voids_the_rest() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("revoke", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    let reads = granted(&h, json!({ "use": "proxy", "paths": ["/v1/a"] }))?;
    let others = granted(&h, json!({ "use": "proxy", "paths": ["/v1/b"] }))?;
    check(
        h.owner("vault.grant.revoke", json!({ "grant_id": reads })),
        "revoke",
    )?;
    expect(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": reads })),
        "denied",
    )?;
    check(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": others })),
        "the other grant",
    )?;
    credential_at(&h, "https://api.other.example", Some(item))?;
    expect(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": others })),
        "denied",
    )?;
    Ok(())
}

#[test]
fn five_unexpected_destinations_suspend_the_agent_until_it_is_paired_again() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("suspend", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    let principal = pair_generic(&h, &item)?;
    for _ in 0..5 {
        let answer = check(
            ask(
                &h,
                json!({ "use": "proxy", "host": "evil.example", "paths": ["/x"] }),
            ),
            "request",
        )?;
        if answer["status"] != "denied" {
            return Err(format!("another host was not denied: {answer}"));
        }
    }
    expect(
        ask(&h, json!({ "use": "proxy", "paths": ["/v1/a"] })),
        "suspended",
    )?;
    expect(hello(&h, &principal), "suspended")?;
    let mut again = pair_params(&item, json!(USER), Some(&principal));
    again["aliases"] = json!([{ "alias": "acme", "item_id": item }]);
    check(h.owner("vault.agent.pair", again), "pair again")?;
    check(hello(&h, &principal), "hello")?;
    Ok(())
}

/// A filler that records that it was called and with how long a value.
#[cfg(unix)]
#[derive(Default)]
struct Filled(Mutex<Vec<(String, String, bool)>>);

#[cfg(unix)]
impl FillSink for Filled {
    fn fill(&self, request: FillRequest<'_>) -> Result<(), &'static str> {
        if let Ok(mut seen) = self.0.lock() {
            seen.push((
                request.host.to_string(),
                request.target.to_string(),
                request.secret.expose() == TOKEN,
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
#[test]
fn a_run_and_a_fill_grant_answer_no_secret() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let filled = Arc::new(Filled::default());
    let sink: Arc<dyn FillSink> = filled.clone();
    let (h, path) = booted_as("run-fill", |e| {
        e.with_owner_check(Arc::new(Present)).with_fill_sink(sink)
    })?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    let dir = path.with_extension("work");
    check(std::fs::create_dir_all(&dir), "dir")?;
    let program = dir.join("tool.sh");
    check(
        std::fs::write(&program, "#!/bin/sh\necho \"got $API_TOKEN\"\n"),
        "script",
    )?;
    check(
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)),
        "mode",
    )?;
    let run = granted(
        &h,
        json!({ "use": "run", "command": {
            "program": program, "args": [], "cwd": dir, "variable": "API_TOKEN" } }),
    )?;
    let out = check(
        h.agent(&Peer, "vault.grant.run", json!({ "grant_id": run })),
        "run",
    )?;
    if out != json!({ "status": "ok", "exit_code": 0, "timed_out": false }) {
        return Err(format!("run: {out}"));
    }
    // The program changes: the grant no longer runs it.
    check(std::fs::write(&program, "#!/bin/sh\nenv\n"), "rewrite")?;
    expect(
        h.agent(&Peer, "vault.grant.run", json!({ "grant_id": run })),
        "denied",
    )?;

    let fill = granted(&h, json!({ "use": "fill", "target": "password" }))?;
    expect(
        h.agent(
            &Peer,
            "vault.grant.fill",
            json!({ "grant_id": fill, "target": "username" }),
        ),
        "denied",
    )?;
    let done = check(
        h.agent(
            &Peer,
            "vault.grant.fill",
            json!({ "grant_id": fill, "target": "password" }),
        ),
        "fill",
    )?;
    if done != json!({ "status": "filled" }) {
        return Err(format!("fill: {done}"));
    }
    let seen = filled.0.lock().map_err(|_| "poisoned")?;
    if seen.as_slice() != [("api.acme.example".to_string(), "password".to_string(), true)] {
        return Err(format!("the filler got {seen:?}"));
    }
    // No grant method answers the stored secret, and `vault.reveal` is not one of them.
    expect(
        h.agent(&Peer, "vault.grant.reveal", json!({ "grant_id": fill })),
        "unknown_method",
    )?;
    let _left = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The real `ssh-add` and `ssh-keygen`, where they exist, against the system socket.
#[cfg(unix)]
#[test]
fn the_system_ssh_agent_is_off_until_the_owner_switches_it_on_and_asks_for_every_signature(
) -> TestResult {
    use base64::Engine as _;
    use std::process::Command;
    if Command::new("ssh-add").arg("-h").output().is_err() {
        return Ok(());
    }
    let (h, path) = booted_as("system-ssh", |e| e.with_owner_check(Arc::new(Present)))?;
    let seed = [7u8; 32];
    let public = ed25519_dalek::SigningKey::from_bytes(&seed).verifying_key();
    let mut blob = Vec::new();
    for part in [b"ssh-ed25519".as_slice(), public.as_bytes()] {
        blob.extend_from_slice(&u32::try_from(part.len()).unwrap_or(0).to_be_bytes());
        blob.extend_from_slice(part);
    }
    let line = format!(
        "ssh-ed25519 {}",
        base64::engine::general_purpose::STANDARD.encode(&blob)
    );
    let now = h.now();
    h.with_vault(|v| {
        let (collection, _) = v
            .collection_names()
            .map_err(vfail)?
            .first()
            .cloned()
            .ok_or_else(|| JobError::new("test", "no collection"))?;
        let draft = ItemDraft {
            id: None,
            collection,
            kind: ItemKind::SshKey,
            title: "synthetic key".to_string(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::from([
                ("public_key".to_string(), line.clone()),
                ("exposable".to_string(), "true".to_string()),
            ]),
            secrets: BTreeMap::from([(
                "seed".to_string(),
                SecretString::new(rightkit_vault_agent::wire::hex(&seed)),
            )]),
            meta: None,
            keep_history: false,
        };
        v.save(draft, now).map_err(vfail)?;
        Ok(())
    })?;

    let off = check(h.owner("vault.agent.ssh_system", json!({})), "get")?;
    if off["enabled"] != false || !off["socket"].is_null() {
        return Err(format!("on before the owner said so: {off}"));
    }
    let on = check(
        h.owner("vault.agent.ssh_system.set", json!({ "enabled": true })),
        "set",
    )?;
    let socket = on["socket"].as_str().ok_or("no socket")?.to_string();
    let listed = check(
        Command::new("ssh-add")
            .arg("-L")
            .env("SSH_AUTH_SOCK", &socket)
            .output(),
        "ssh-add",
    )?;
    if !String::from_utf8_lossy(&listed.stdout).contains(line.split(' ').nth(1).unwrap_or("?")) {
        return Err(format!("the key is not listed: {listed:?}"));
    }

    let work = path.with_extension("sign");
    check(std::fs::create_dir_all(&work), "dir")?;
    check(std::fs::write(work.join("key.pub"), &line), "pub")?;
    check(std::fs::write(work.join("data"), "synthetic"), "data")?;
    let signing = check(
        Command::new("ssh-keygen")
            .args(["-Y", "sign", "-n", "file", "-f"])
            .arg(work.join("key.pub"))
            .arg(work.join("data"))
            .env("SSH_AUTH_SOCK", &socket)
            .spawn(),
        "ssh-keygen",
    )?;
    let mut approved = false;
    for _ in 0..200 {
        let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
        if let Some(pending) = list["approvals"].as_array().and_then(|a| a.first()) {
            check(
                h.owner(
                    "vault.agent.decide",
                    json!({ "request_id": pending["request_id"], "decision": "approve",
                            "plan_hash": pending["plan_hash"] }),
                ),
                "decide",
            )?;
            approved = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let signed = check(signing.wait_with_output(), "wait")?;
    if !approved || !signed.status.success() || !work.join("data.sig").exists() {
        return Err(format!("approved {approved}, {signed:?}"));
    }

    // A marker without the owner's sealed switch lists nothing: here the switch goes off and a marker is put back.
    check(
        h.owner("vault.agent.ssh_system.set", json!({ "enabled": false })),
        "off",
    )?;
    let restored = check(
        h.owner("vault.agent.ssh_system.set", json!({ "enabled": true })),
        "on",
    )?;
    if restored["enabled"] != true {
        return Err(format!("not on again: {restored}"));
    }
    lock_vault(&h)?;
    let locked = check(
        Command::new("ssh-add")
            .arg("-L")
            .env("SSH_AUTH_SOCK", &socket)
            .output(),
        "ssh-add",
    )?;
    if String::from_utf8_lossy(&locked.stdout).contains("ssh-ed25519") {
        return Err("a locked vault listed a key".to_string());
    }
    let _left = std::fs::remove_dir_all(&work);
    Ok(())
}

/// The command line's own client, on connection 7 of the harness.
struct Wire<'a>(&'a Harness);

impl rightkit_vault_cli::agent::Link for Wire<'_> {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let caller = Caller {
            channel: Channel::Agent,
            conn: 7,
            peer: &Peer,
        };
        self.0.send(&caller, method, &params).map_err(|e| e.code)
    }
}

#[test]
fn the_command_lines_signed_requests_are_the_ones_the_engine_takes() -> TestResult {
    use rightkit_vault_cli::agent::{act, parse, Session};
    let far = Arc::new(Far::default());
    let h = booted("cli-engine", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    let key = AgentKey::generate().map_err(|e| e.to_string())?;
    let mut params = pair_params(&item, json!(USER), None);
    params["aliases"] = json!([{ "alias": "acme", "item_id": item }]);
    params["public_key"] = json!(key.public_key());
    check(h.owner("vault.agent.pair", params), "pair")?;
    let session = check(Session::open(Wire(&h), key), "hello by public key")?;

    let run = |line: &str, pause: &mut dyn FnMut() -> bool| -> TestResult<Value> {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        let command = parse(&words).ok_or("not a command")?.command;
        check(
            act(&session, &command, Path::new("/"), pause),
            "the command",
        )
    };
    // The owner approves while the command waits.
    let mut approve_while_waiting = || approve_first(&h).is_ok();
    let asked = run(
        "request --needs acme:proxy --path /v1/* --reason synthetic --wait",
        &mut approve_while_waiting,
    )?;
    let grant = asked["requests"][0]["grant_id"]
        .as_str()
        .ok_or_else(|| format!("no grant: {asked}"))?
        .to_string();
    let started = run(&format!("proxy --grant {grant}"), &mut || false)?;
    let answer = proxy_ask(&started, "/v1/things")?;
    if !answer.starts_with("HTTP/1.1 200") || answer.contains(TOKEN) {
        return Err(format!("proxy: {answer}"));
    }
    let log = run("log --verify", &mut || false)?;
    if log["verified"] != true || log.to_string().contains(TOKEN) {
        return Err(format!("log: {log}"));
    }
    run("grant revoke --all", &mut || false)?;
    let left = run("grant list", &mut || false)?;
    if left["grants"] != json!([]) {
        return Err(format!("still granted: {left}"));
    }
    Ok(())
}

fn approve_first(h: &Harness) -> TestResult {
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let pending = list["approvals"].get(0).ok_or("nothing to approve")?;
    check(
        h.owner(
            "vault.agent.decide",
            json!({ "request_id": pending["request_id"], "decision": "approve",
                    "plan_hash": pending["plan_hash"] }),
        ),
        "decide",
    )?;
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn with_no_host_check_the_vaults_own_master_password_approves() -> TestResult {
    let (h, _) = booted_as("vault-password", |e| e)?;
    let item = h.add_credential()?;
    let params = |password: Option<&str>| {
        let mut params = pair_params(&item, json!(USER), None);
        if let Some(password) = password {
            params["password"] = json!(password);
        }
        params
    };
    expect(h.owner("vault.agent.pair", params(None)), "password_needed")?;
    expect(
        h.owner("vault.agent.pair", params(Some("not-the-password-at-all"))),
        "password_wrong",
    )?;
    check(h.owner("vault.agent.pair", params(Some(PASSWORD))), "pair")?;
    Ok(())
}

#[test]
fn a_grant_ends_with_its_time_its_idle_limit_and_the_alias_it_was_made_for() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("expiry", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    let principal = pair_generic(&h, &item)?;
    let proxy = |id: &str| h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": id }));

    let short = granted(
        &h,
        json!({ "use": "proxy", "paths": ["/v1/a"], "duration_seconds": 60 }),
    )?;
    let idle = granted(
        &h,
        json!({ "use": "proxy", "paths": ["/v1/b"], "idle_seconds": 30 }),
    )?;
    let kept = granted(&h, json!({ "use": "proxy", "paths": ["/v1/c"] }))?;
    check(proxy(&short), "live")?;
    check(proxy(&idle), "live")?;
    h.clock.fetch_add(31, Ordering::SeqCst);
    expect(proxy(&idle), "denied")?;
    check(proxy(&short), "not yet expired")?;
    h.clock.fetch_add(30, Ordering::SeqCst);
    expect(proxy(&short), "denied")?;
    check(proxy(&kept), "the default is eight hours")?;

    // The owner takes the alias away: what was granted through it goes too.
    let mut without = pair_params(&item, json!(USER), Some(&principal));
    without["aliases"] = json!([]);
    check(h.owner("vault.agent.pair", without), "pair again")?;
    check(hello(&h, &principal), "hello")?;
    expect(proxy(&kept), "denied")?;
    Ok(())
}

#[test]
fn a_proxy_grant_takes_no_other_header_and_shows_its_header() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("narrow", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    for header in ["host", "x-debug", "user-agent"] {
        expect(
            ask(
                &h,
                json!({ "use": "proxy", "paths": ["/v1/a"], "auth_header": header }),
            ),
            "invalid",
        )?;
    }
    check(
        ask(
            &h,
            json!({ "use": "proxy", "paths": ["/v1/a"], "auth_header": "X-API-Key" }),
        ),
        "ask",
    )?;
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    if list["approvals"][0]["checked"]["auth_header"] != "x-api-key" {
        return Err(format!("the header is not shown: {list}"));
    }
    Ok(())
}

#[test]
fn asking_the_proxy_for_another_host_counts_against_the_agent() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("foreign", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    let grant = granted(&h, json!({ "use": "proxy", "paths": ["/v1/*"] }))?;
    let started = check(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": grant })),
        "proxy",
    )?;
    for _ in 0..5 {
        let refused = proxy_ask(&started, "https://evil.example/v1/a")?;
        if !refused.starts_with("HTTP/1.1 400") {
            return Err(refused);
        }
    }
    expect(h.agent(&Peer, "vault.grant.list", json!({})), "suspended")?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    // The proxy is stopped with the suspension, so nothing answers.
    if proxy_ask(&started, "/v1/a").is_ok_and(|a| a.starts_with("HTTP/1.1 200")) {
        return Err("a suspended agent's proxy still sends".to_string());
    }
    Ok(())
}

#[test]
fn a_connector_grant_keeps_its_idle_limit_and_is_named_when_asked_again() -> TestResult {
    let (h, _) = booted_as("call-terms", |e| e.with_owner_check(Arc::new(Present)))?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    check(hello(&h, &principal), "hello")?;
    let ask = json!({ "service": "gh", "use": "call", "operation": "pr.list",
                      "task_id": "task-1", "reason": "r", "idle_seconds": 30 });
    let request = pending_id(&check(
        h.agent(&Peer, "vault.grant.request", ask.clone()),
        "request",
    )?)?;
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let checked = list["approvals"][0]["checked"].clone();
    if checked["methods"] != json!(["GET"]) || checked["idle_seconds"] != 30 {
        return Err(format!("the prompt does not show the terms: {checked}"));
    }
    approve(&h, &request)?;
    let again = check(h.agent(&Peer, "vault.grant.request", ask.clone()), "again")?;
    if again["status"] != "ok" || !again["grant_id"].is_string() {
        return Err(format!("no grant named: {again}"));
    }
    h.clock.fetch_add(31, Ordering::SeqCst);
    let late = check(h.agent(&Peer, "vault.grant.request", ask), "after idle")?;
    if late["status"] != "approval_required" {
        return Err(format!("an idle grant still answers: {late}"));
    }
    Ok(())
}

fn proxy_send(started: &Value, method: &str, path: &str, body: &str) -> TestResult<String> {
    let address = started["address"]
        .as_str()
        .and_then(|a| a.strip_prefix("http://"))
        .ok_or("no address")?;
    let token = started["token"].as_str().ok_or("no token")?;
    let mut stream = check(std::net::TcpStream::connect(address), "connect")?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    check(stream.write_all(head.as_bytes()), "write")?;
    let mut answer = String::new();
    check(stream.read_to_string(&mut answer), "read")?;
    Ok(answer)
}

#[test]
fn every_write_through_a_proxy_is_approved_by_itself() -> TestResult {
    let far = Arc::new(Far::default());
    let h = booted("writes", &far)?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    let grant = granted(
        &h,
        json!({ "use": "proxy", "paths": ["/v1/*"], "methods": ["GET", "POST", "DELETE"] }),
    )?;
    let started = check(
        h.agent(&Peer, "vault.grant.proxy", json!({ "grant_id": grant })),
        "proxy",
    )?;
    let sent = || far.seen.lock().map(|s| s.len()).unwrap_or(usize::MAX);
    check(
        proxy_ask(&started, "/v1/a"),
        "a read needs no second prompt",
    )?;
    let body = "{\"name\":\"one\"}";
    let first = proxy_send(&started, "POST", "/v1/orders", body)?;
    if !first.starts_with("HTTP/1.1 403") || !first.contains("approval_required") {
        return Err(format!("a silent write: {first}"));
    }
    if sent() != 1 {
        return Err("the write left before the owner was asked".to_string());
    }
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let shown = &list["approvals"][0];
    let code = shown["code"].as_str().ok_or("no code")?;
    if shown["once"]["body"] != body || !first.contains(code) {
        return Err(format!("the prompt: {shown}"));
    }
    approve_first(&h)?;
    // The approval is of those bytes: another body asks again.
    let other = proxy_send(&started, "POST", "/v1/orders", "{\"name\":\"two\"}")?;
    if !other.contains("approval_required") {
        return Err(format!("another write rode on the approval: {other}"));
    }
    if !proxy_send(&started, "POST", "/v1/orders", body)?.starts_with("HTTP/1.1 200") {
        return Err("the approved write did not go".to_string());
    }
    if !proxy_send(&started, "POST", "/v1/orders", body)?.contains("approval_required") {
        return Err("the second identical write went without asking".to_string());
    }
    if !proxy_send(&started, "DELETE", "/v1/orders", "")?.contains("approval_required") {
        return Err("a delete went without asking".to_string());
    }
    if sent() != 2 {
        return Err(format!("{} requests left", sent()));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_pinned_command_that_transforms_the_value_returns_only_its_status() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (h, path) = booted_as("transform", |e| e.with_owner_check(Arc::new(Present)))?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    pair_generic(&h, &item)?;
    let dir = path.with_extension("work");
    check(std::fs::create_dir_all(&dir), "dir")?;
    let program = dir.join("tool.sh");
    check(
        std::fs::write(
            &program,
            "#!/bin/sh\nprintf %s \"$API_TOKEN\" | rev\nexit 4\n",
        ),
        "script",
    )?;
    check(
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)),
        "mode",
    )?;
    let ask_run = json!({ "use": "run", "command": {
        "program": program, "args": [], "cwd": dir, "variable": "API_TOKEN" } });
    let grant = granted(&h, ask_run.clone())?;
    let out = check(
        h.agent(&Peer, "vault.grant.run", json!({ "grant_id": grant })),
        "run",
    )?;
    let reversed: String = TOKEN.chars().rev().collect();
    if out.to_string().contains(&reversed) || out.get("stdout").is_some() || out["exit_code"] != 4 {
        return Err(format!("the command was a way to read the value: {out}"));
    }

    // The owner may allow the output of one command, at its approval; the filter still runs.
    check(
        h.owner("vault.grant.revoke", json!({ "all": true })),
        "revoke",
    )?;
    let request = pending_id(&check(ask(&h, ask_run), "ask")?)?;
    let list = check(h.owner("vault.agent.approvals", json!({})), "approvals")?;
    let decided = check(
        h.owner(
            "vault.agent.decide",
            json!({ "request_id": request, "decision": "approve", "allow_output": true,
                    "plan_hash": list["approvals"][0]["plan_hash"] }),
        ),
        "decide",
    )?;
    let allowed = check(
        h.agent(
            &Peer,
            "vault.grant.run",
            json!({ "grant_id": decided["grant_id"] }),
        ),
        "run",
    )?;
    // `rev` ends a line that had no end on macOS, and not on Linux.
    if allowed["stdout"].as_str().map(str::trim_end) != Some(reversed.as_str()) {
        return Err(format!("allowed output did not come back: {allowed}"));
    }
    let _left = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// GitHub's two token routes.
#[derive(Default)]
struct Github(Mutex<Vec<String>>);

impl Upstream for Github {
    fn send(&self, request: &Forward) -> Result<Reply, ConnectorError> {
        if let Ok(mut seen) = self.0.lock() {
            seen.push(request.method.clone());
        }
        let (status, body) = match request.method.as_str() {
            "POST" => (
                201,
                br#"{"token":"ghs_synthetic","expires_at":"1970-01-01T00:30:00Z"}"#.to_vec(),
            ),
            _ => (204, Vec::new()),
        };
        Ok(Reply {
            status,
            headers: Vec::new(),
            body,
        })
    }
}

#[cfg(unix)]
#[test]
fn a_minted_token_is_revoked_at_its_cap_and_at_a_lock() -> TestResult {
    let key = check(
        std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .output(),
        "openssl",
    )?;
    let key = String::from_utf8(key.stdout).map_err(|e| e.to_string())?;
    for (tag, life, lock_it) in [("token-cap", 1, false), ("token-lock", 900, true)] {
        let github = Arc::new(Github::default());
        let far: Arc<dyn Upstream> = github.clone();
        let (h, _) = booted_as(tag, |e| {
            e.with_owner_check(Arc::new(Present))
                .with_upstream(far)
                .with_token_life(std::time::Duration::from_secs(life))
        })?;
        let now = h.now();
        let item = h.with_vault(|v| {
            let (collection, _) = v
                .collection_names()
                .map_err(vfail)?
                .first()
                .cloned()
                .ok_or_else(|| JobError::new("test", "no collection"))?;
            let draft = ItemDraft {
                id: None,
                collection,
                kind: ItemKind::ApiCredential,
                title: "synthetic acme".to_string(),
                username: None,
                origins: Vec::new(),
                fields: BTreeMap::from([
                    ("app_id".to_string(), "1".to_string()),
                    ("installation_id".to_string(), "2".to_string()),
                ]),
                secrets: BTreeMap::from([("token".to_string(), SecretString::new(key.clone()))]),
                meta: None,
                keep_history: false,
            };
            Ok(v.save(draft, now).map_err(vfail)?.id)
        })?;
        let mut params = pair_params(&item, json!(USER), None);
        params["aliases"] = json!([{ "alias": "acme", "connector": "github", "item_id": item }]);
        let principal = check(h.owner("vault.agent.pair", params), "pair")?;
        check(
            hello(&h, principal["principal_id"].as_str().ok_or("no id")?),
            "hello",
        )?;
        let grant = granted(
            &h,
            json!({ "use": "token", "permissions": { "contents": "read" } }),
        )?;
        let minted = check(
            h.agent(&Peer, "vault.grant.token", json!({ "grant_id": grant })),
            "mint",
        )?;
        if minted["token_lifetime_seconds"] != life || minted.to_string().contains("PRIVATE") {
            return Err(format!("mint: {minted}"));
        }
        if lock_it {
            lock_vault(&h)?;
        }
        let revoked = || {
            github
                .0
                .lock()
                .is_ok_and(|s| s.iter().any(|m| m == "DELETE"))
        };
        for _ in 0..100 {
            if revoked() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !revoked() {
            return Err(format!("{tag}: the token was left alive"));
        }
    }
    Ok(())
}

#[test]
fn lifting_a_halt_needs_the_owner_and_an_agent_may_end_its_own_pairing() -> TestResult {
    let (h, path) = booted_as("resume", |e| e.with_owner_check(Arc::new(Present)))?;
    let item = credential_at(&h, "https://api.acme.example", None)?;
    let principal = pair_generic(&h, &item)?;
    check(h.owner("vault.agent.halt", json!({})), "halt")?;
    drop(h);
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let away = Harness::boot_hosted(&path, &clock, &transport, |e| {
        e.with_owner_check(Arc::new(Away))
    })?;
    away.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    expect(away.owner("vault.agent.resume", json!({})), "owner_refused")?;
    expect(hello(&away, &principal), "halted")?;
    drop(away);

    let h = Harness::boot(&path, &clock, &transport)?;
    check(h.owner("vault.agent.resume", json!({})), "resume")?;
    check(hello(&h, &principal), "hello")?;
    let gone = check(
        h.agent(
            &Peer,
            "vault.grant.revoke",
            json!({ "all": true, "pairing": true }),
        ),
        "unpair",
    )?;
    if gone["pairing_removed"] != true {
        return Err(format!("not removed: {gone}"));
    }
    expect(hello(&h, &principal), "denied")?;
    Ok(())
}

#[test]
fn persisted_token_leases_are_revoked_and_cleared_on_restart() -> TestResult {
    let (h, path) = booted_as("token-restart", |e| e.with_owner_check(Arc::new(Present)))?;
    h.with_vault(|v| {
        let payload = br#"[{"grant_id":"gr_crashed","token":"ghs_leftover_restart","expires_at":9999999999}]"#;
        v.set_local_record("agent-token-leases", Some(payload))
            .map_err(vfail)
    })?;
    drop(h);

    let github = Arc::new(Github::default());
    let far: Arc<dyn Upstream> = github.clone();
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let rebooted = Harness::boot_hosted(&path, &clock, &transport, |e| {
        e.with_owner_check(Arc::new(Present)).with_upstream(far)
    })?;
    rebooted.with_vault(|v| v.unlock(PASSWORD).map_err(vfail))?;
    // First unlocked access triggers restart reconciliation of leftover token leases.
    check(rebooted.owner("vault.agent.grants", json!({})), "grants")?;

    let revoked = || {
        github
            .0
            .lock()
            .is_ok_and(|seen| seen.iter().any(|m| m == "DELETE"))
    };
    for _ in 0..100 {
        if revoked() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if !revoked() {
        return Err("leftover token lease was not revoked after restart".to_string());
    }
    let remaining = rebooted.with_vault(|v| v.local_record("agent-token-leases").map_err(vfail))?;
    if remaining.is_some() {
        return Err("agent-token-leases record was not cleared after reconciliation".to_string());
    }
    Ok(())
}
