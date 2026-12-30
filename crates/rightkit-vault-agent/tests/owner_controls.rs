//! Offline proofs for the engine's owner controls and call guards: the global halt (live, pending and across a
//! restart while locked), idempotency replay after a prune, receipts left open by a stop, the OS-user rule for
//! pairings, the grant list and the collection look-alike refusal.
//!
//! Each test drives the real `AgentEngine` through a real `VaultCommands` over a synthetic vault file in the
//! system temp directory. The transport is a counting fake: nothing leaves the process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, JobError, JobResult, NoPeer, PeerCheck, SecretKeyStore,
    VaultAccess, VaultCommands, VaultHandle, AGENT_COLLECTION,
};
use rightkit_password_vault::{
    Error as VaultError, ItemDraft, ItemKind, KdfParams, SecretKey, SecretString, Vault,
};
use rightkit_vault_agent::agent::{AgentConfig, AgentEngine, Clock, RECEIPTS_TITLE, STATE_TITLE};
use rightkit_vault_connectors::{ConnectorError, PreparedRequest, RawResponse, Transport};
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
    KdfParams {
        memory_kib: 19 * 1024,
        iterations: 2,
        lanes: 1,
    }
}

fn temp_vault(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("rkva-{tag}-{}-{nanos}.rkpv", std::process::id()))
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

/// The device key is not used by these tests: the vault is unlocked with its Secret Key directly.
struct NoKeys;

impl SecretKeyStore for NoKeys {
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
}

impl Harness {
    /// Start an engine over the vault file at `path` and unlock it with its Secret Key.
    fn boot(
        path: &Path,
        key: &SecretKey,
        clock: &Arc<AtomicU64>,
        transport: &Arc<Counting>,
    ) -> TestResult<Harness> {
        let harness = Harness::boot_locked(path, clock, transport)?;
        harness.with_vault(|v| v.unlock(PASSWORD, key).map_err(vfail))?;
        Ok(harness)
    }

    /// Start an engine over the vault file at `path`, as a fresh process would: the vault stays locked.
    fn boot_locked(
        path: &Path,
        clock: &Arc<AtomicU64>,
        transport: &Arc<Counting>,
    ) -> TestResult<Harness> {
        let shared: Arc<dyn Transport> = transport.clone();
        let source = Arc::clone(clock);
        let now: Clock = Arc::new(move || source.load(Ordering::SeqCst));
        let engine = Arc::new(check(
            AgentEngine::new(AgentConfig {
                transport: shared,
                custom_connectors: vec![CUSTOM.to_string()],
                clock: Some(now),
                halt_marker: Some(path.with_extension("halt")),
            }),
            "engine",
        )?);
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
        self.send(&caller, method, &params)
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    let item = h.add_credential()?;
    let victim = pair(&h, &item)?;
    let other = pair(&h, &item)?;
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
            pair_params(&item, json!(USER), Some(&victim)),
        ),
        "pair again",
    )?;
    if !again["principal_token"].is_null() {
        return Err("a token was issued twice".to_string());
    }
    let old = token_of(&victim);
    let mut rotate = pair_params(&item, json!(USER), Some(&victim));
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let first = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    let item = first.add_credential()?;
    let principal = pair(&first, &item)?;
    first.engine.halt();
    drop(first);

    // A new process: nothing in memory, the halt comes from the sealed state.
    let second = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let third = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    if third.engine.is_halted() {
        return Err("a resume did not persist".to_string());
    }
    hello(&third, &principal).map_err(|e| format!("hello after resume: {}", e.code))?;
    Ok(())
}

#[test]
fn halt_while_the_vault_is_locked_holds_in_memory_and_is_stored_at_unlock() -> TestResult {
    let path = temp_vault("halt-locked");
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    h.with_vault(|v| v.unlock(PASSWORD, &kit.secret_key).map_err(vfail))?;
    let code = code_of(hello(&h, &principal))?;
    if code != "halted" {
        return Err(format!("hello after unlock: expected halted, got {code}"));
    }
    // The stored halt survives a restart: a fresh engine reads it at its first unlocked access.
    drop(h);
    let restarted = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    locked.with_vault(|v| v.unlock(PASSWORD, &kit.secret_key).map_err(vfail))?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let restarted = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let restarted = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    let item = h.add_credential()?;
    let principal = pair(&h, &item)?;
    rewrite_state(&h, |state| {
        if let Some(p) = state["principals"][0].as_object_mut() {
            p.remove("token_sha256");
        }
    })?;
    drop(h);
    let restarted = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
            pair_params(&item, json!(USER), Some(&principal)),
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let (_, kit) = check(
        Vault::create(&path, PASSWORD, "Personal", kdf()),
        "create vault",
    )?;
    let clock = Arc::new(AtomicU64::new(1_000));
    let transport = Arc::new(Counting::default());
    let h = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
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
    let restarted = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    let code = code_of(hello(&restarted, &principal))?;
    if code != "halted" {
        return Err(format!("hello after restart: expected halted, got {code}"));
    }
    if !restarted.engine.resume() {
        return Err("the resume did not happen".to_string());
    }
    drop(restarted);
    let resumed = Harness::boot(&path, &kit.secret_key, &clock, &transport)?;
    hello(&resumed, &principal).map_err(|e| format!("hello after resume: {}", e.code))?;
    Ok(())
}
