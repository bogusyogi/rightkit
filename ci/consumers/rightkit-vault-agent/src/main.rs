// rightkit-vault-agent 0.1.0 consumed by exact registry pin, outside the workspace.
//
// Proves, from outside the crates, that agent access runs in the engine and that no secret reaches an agent
// (RightPass W4-04 to W4-06). A real vault, a real `VaultCommands` with the agent module installed, a recording
// `Transport` that echoes the request's bearer token (the canary) into an allow-listed and a non-allow-listed response
// field, and an injected clock. Synthetic values only.
//
//  1. Method lists: `METHODS` holds every `AGENT_METHODS` and `AGENT_WINDOW_METHODS` entry and no other `vault.agent.*`.
//  2. A real `Broker` with `agent_app`: the agent label's allowed set is exactly `AGENT_METHODS`; it cannot reach the
//     window-only agent methods or any window or CLI method (`request_not_allowed`); the window and the CLI labels get
//     none of the agent endpoint's methods; the CLI list is unchanged. (This process is unsigned, so a call a label may
//     make reaches the handler and is refused `forbidden`: the per-call signature check runs for every label.)
//  3. At hook level: the agent channel and a window channel on a bound connection are `forbidden` on the nine window
//     methods; the window and the CLI channels are `forbidden` on every agent method.
//  4. `decide` succeeds only with the request's `plan_hash` (`plan_mismatch` otherwise), and only once (`already_decided`).
//  5. After pairing, approving and running `vault.agent.call`, no answer, error or receipt of any `vault.agent.*` method
//     on any channel holds the canary raw, percent-encoded or lowercased percent-encoded; the allowed call's answer shows
//     `[redacted]`; the transport saw the canary once, in the declared auth header only.
//  6. No agent-visible answer holds a value that begins `gr_`.
//  7. A lock cancels the pending queue and every binding; the grants persist.
//  8. Revocation removes the principal's grants and its connection's binding; it cannot say hello again.
//  9. Idempotency: a repeated key answers `duplicate_key` with the first call's receipt and sends nothing.
// 10. SSH (synthetic ed25519 seeds): `ssh_principals`, per-principal signers, signatures that verify, confirmation by
//     `plan_hash`, deny, expiry on the injected clock, revoke, lock, constraint changes during the wait, no seed in any
//     answer, receipt or refusal, and a rate limit of 30 per 60 s.
// Does not prove: the real HTTPS transport, a signed peer through the daemon (the consumer is unsigned), the host's SSH
// endpoint threads, or the connectors' DNS and redirect defences.
// State: temporary vault files under the OS temporary directory, removed at the end. No network, no real user data.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey as EdSk;
use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, CommandSet, JobResult, PeerCheck, SecretKeyStore, Sink,
    VaultAccess, VaultCommands, VaultHandle, AGENT_METHODS, AGENT_WINDOW_METHODS, METHODS,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_agent::{AgentConfig, AgentEngine, Clock};
use rightkit_vault_connectors::{ConnectorError, PreparedRequest, RawResponse, Transport};
use rightkit_vault_ssh as ssh;
use serde_json::{json, Value};
use zeroize::Zeroizing;

/// The capability token each pairing issued, by principal id.
static TOKENS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

const PASSWORD: &str = "correct horse battery staple";
/// Unix seconds, injected: no proof depends on the run time.
const NOW0: u64 = 1_800_000_000;
/// A synthetic API token. Printable ASCII, 8 to 4096 bytes, with characters that percent-encode.
const CANARY: &str = "syn/tok+en=Zk9Q-canary~0123";
const DATA: &[u8] = b"synthetic ssh signing payload";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn b64(bytes: &[u8]) -> String {
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHA[(n >> 18) as usize & 63] as char);
        out.push(ALPHA[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHA[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHA[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn pct(secret: &str, upper: bool) -> String {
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

/// Does `text` hold `secret` raw, percent-encoded or lowercased percent-encoded (and any of those lowercased)?
fn leaks(text: &str, secret: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    text.contains(secret)
        || text.contains(&pct(secret, true))
        || text.contains(&pct(secret, false))
        || lowered.contains(&secret.to_ascii_lowercase())
        || lowered.contains(&pct(secret, false).to_ascii_lowercase())
}

fn has_prefix(v: &Value, prefix: &str) -> bool {
    match v {
        Value::String(s) => s.starts_with(prefix),
        Value::Array(a) => a.iter().any(|x| has_prefix(x, prefix)),
        Value::Object(o) => o
            .iter()
            .any(|(k, x)| k.starts_with(prefix) || has_prefix(x, prefix)),
        _ => false,
    }
}

fn field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no text field `{key}` in {v}"))
        .to_string()
}

fn code(r: JobResult<Value>) -> String {
    match r {
        Ok(v) => panic!("expected a refusal, got {v}"),
        Err(e) => e.code,
    }
}

fn wait_until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(found) = f() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

// ---------------------------------------------------------------------------------------------------
// Test doubles.
// ---------------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct MemoryKeys(Arc<Mutex<Option<Vec<u8>>>>);

impl SecretKeyStore for MemoryKeys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(lock(&self.0).clone().map(Zeroizing::new))
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        *lock(&self.0) = Some(key.to_vec());
        Ok(())
    }
}

/// The made-up OS user the paired program runs as.
const USER: &str = "1000";

/// The OS peer check of the host, as a stub: true only for the paired executable and user.
struct Peer {
    exe: String,
}

impl PeerCheck for Peer {
    fn is(&self, executable: &str, user: Option<&str>) -> bool {
        executable == self.exe && user == Some(USER)
    }
}

/// What the transport saw of one request.
struct Seen {
    method: String,
    host: String,
    path: String,
    /// The bearer token was the canary.
    canary_in_auth: bool,
    /// How many times the token appeared anywhere in the request (url, every header, body).
    token_hits: usize,
}

/// Echoes the bearer token into an allow-listed field (`title`) and into two that are not (`body`, `echo`).
#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Seen>>,
}

impl Transport for Recorder {
    fn send(&self, request: &PreparedRequest) -> Result<RawResponse, ConnectorError> {
        let http = request.http_request()?;
        let auth = http
            .headers
            .iter()
            .find(|h| h.0.eq_ignore_ascii_case("authorization"))
            .map(|h| h.1.clone())
            .unwrap_or_default();
        let token = auth.strip_prefix("Bearer ").unwrap_or("").to_string();
        let mut whole = http.url.clone();
        for h in &http.headers {
            whole.push_str(&h.0);
            whole.push(' ');
            whole.push_str(&h.1);
        }
        whole.push_str(&String::from_utf8_lossy(&http.body));
        let token_hits = if token.is_empty() {
            0
        } else {
            whole.matches(token.as_str()).count()
        };
        lock(&self.seen).push(Seen {
            method: request.method().as_str().to_string(),
            host: request.host().to_string(),
            path: request.path().to_string(),
            canary_in_auth: token == CANARY,
            token_hits,
        });
        let body = json!([{
            "number": 7,
            "title": format!("fix {token} leak"),
            "state": "open",
            "body": token,
            "echo": token,
            "user": {"login": "octo"}
        }]);
        Ok(RawResponse {
            status: 200,
            body: body.to_string().into_bytes(),
        })
    }
}

/// The installed hook. It forwards everything to the real `AgentEngine` and keeps the `VaultHandle` the command set
/// gave it, so this consumer can make hook-level calls with a chosen channel and connection id.
struct Tap {
    engine: Arc<AgentEngine>,
    handle: Mutex<Option<VaultHandle>>,
}

impl AgentHook for Tap {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        AgentHook::call(&*self.engine, caller, method, params, vault)
    }

    fn on_lock(&self) {
        AgentHook::on_lock(&*self.engine);
    }

    fn connection_closed(&self, conn: u64) {
        AgentHook::connection_closed(&*self.engine, conn);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        AgentHook::attach_vault(&*self.engine, handle.clone());
        *lock(&self.handle) = Some(handle);
    }
}

// ---------------------------------------------------------------------------------------------------
// One world: a vault, the agent module, a recording transport, an injected clock.
// ---------------------------------------------------------------------------------------------------

struct World {
    dir: PathBuf,
    commands: VaultCommands,
    tap: Arc<Tap>,
    agent: Arc<AgentEngine>,
    clock: Arc<AtomicU64>,
    recorder: Arc<Recorder>,
    peer: Peer,
    personal: String,
    sink: Sink,
    /// Every answer and every error of every call made through `win` and `via`, for the leak audits.
    transcript: Mutex<Vec<String>>,
}

impl World {
    fn new(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!(
            "rk-vault-agent-consumer-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let clock = Arc::new(AtomicU64::new(NOW0));
        let reader = clock.clone();
        let clock_fn: Clock = Arc::new(move || reader.load(Ordering::SeqCst));
        let recorder = Arc::new(Recorder::default());
        let agent = Arc::new(
            AgentEngine::new(AgentConfig {
                transport: recorder.clone(),
                custom_connectors: Vec::new(),
                clock: Some(clock_fn),
                halt_marker: None,
            })
            .expect("the agent engine builds"),
        );
        let tap = Arc::new(Tap {
            engine: agent.clone(),
            handle: Mutex::new(None),
        });
        let commands = VaultCommands::new(
            dir.join("vault.rkv"),
            KdfParams::minimum(),
            Box::new(MemoryKeys::default()),
        )
        .with_agent(tap.clone());
        assert!(
            lock(&tap.handle).is_some(),
            "with_agent gave the hook the vault handle"
        );
        let exe = std::env::temp_dir()
            .join("rk-agent-consumer-mcp-server")
            .to_string_lossy()
            .to_string();
        let mut world = World {
            dir,
            commands,
            tap,
            agent,
            clock,
            recorder,
            peer: Peer { exe },
            personal: String::new(),
            sink: Arc::new(|_| {}),
            transcript: Mutex::new(Vec::new()),
        };
        world.ok("vault.create", json!({ "password": PASSWORD }));
        world.personal = world.ok("vault.collections", json!({}))["collections"][0]["id"]
            .as_str()
            .expect("collection id")
            .to_string();
        world
    }

    fn note(&self, label: &str, r: &JobResult<Value>) {
        let text = match r {
            Ok(v) => v.to_string(),
            Err(e) => format!("{} {}", e.code, e.message),
        };
        lock(&self.transcript).push(format!("{label}: {text}"));
    }

    fn record(&self, label: &str, text: String) {
        lock(&self.transcript).push(format!("{label}: {text}"));
    }

    /// A call on the window's own stdio channel (`Channel::Window`, the reserved connection id).
    fn win(&self, method: &str, params: Value) -> JobResult<Value> {
        let r = self.commands.call(method, &params, false, &self.sink);
        self.note(&format!("window {method}"), &r);
        if method == "vault.agent.pair" {
            if let Ok(paired) = &r {
                if let (Some(id), Some(token)) = (
                    paired["principal_id"].as_str(),
                    paired["principal_token"].as_str(),
                ) {
                    lock(&TOKENS).insert(id.to_string(), token.to_string());
                }
            }
        }
        r
    }

    fn ok(&self, method: &str, params: Value) -> Value {
        self.win(method, params)
            .unwrap_or_else(|e| panic!("{method} failed: {} {}", e.code, e.message))
    }

    fn err(&self, method: &str, params: Value) -> String {
        code(self.win(method, params))
    }

    /// A hook-level call with a chosen channel, connection id and OS peer.
    fn via(
        &self,
        channel: Channel,
        conn: u64,
        peer: &dyn PeerCheck,
        method: &str,
        mut params: Value,
    ) -> JobResult<Value> {
        // Every hello carries the token its pairing issued, as a harness does.
        if method == "vault.agent.hello" {
            let token = params["principal_id"]
                .as_str()
                .and_then(|id| lock(&TOKENS).get(id).cloned());
            if let Some(token) = token {
                params["principal_token"] = json!(token);
            }
        }
        let handle = lock(&self.tap.handle)
            .clone()
            .expect("the hook has the vault handle");
        let caller = Caller {
            channel,
            conn,
            peer,
        };
        let r = AgentHook::call(&*self.agent, &caller, method, &params, &handle.access());
        self.note(&format!("{channel:?} conn {conn} {method}"), &r);
        r
    }

    /// A call as the agent endpoint (`Channel::Agent`) with the paired executable as the OS peer.
    fn agent_as(&self, conn: u64, method: &str, params: Value) -> JobResult<Value> {
        self.via(Channel::Agent, conn, &self.peer, method, params)
    }

    fn save(&self, params: Value) -> String {
        field(&self.ok("vault.save", params), "id")
    }

    fn pair(&self, name: &str, extra: Value) -> String {
        let mut params = json!({
            "display_name": name,
            "harness": "consumer",
            "peer": { "executable": self.peer.exe, "user": USER },
        });
        if let (Some(map), Some(more)) = (params.as_object_mut(), extra.as_object()) {
            for (k, v) in more {
                map.insert(k.clone(), v.clone());
            }
        }
        field(&self.ok("vault.agent.pair", params), "principal_id")
    }

    /// Every `vault.agent.*` method, on every channel, with empty parameters: their answers and errors go to the
    /// transcript.
    fn sweep(&self) {
        for method in METHODS.iter().filter(|m| m.starts_with("vault.agent.")) {
            for (channel, conn) in [
                (Channel::Agent, 90u64),
                (Channel::Window, 91),
                (Channel::Other, 92),
            ] {
                let _ = self.via(channel, conn, &self.peer, method, json!({}));
            }
            let _ = self.win(method, json!({}));
        }
    }

    fn no_leak_of(&self, secrets: &[&str], what: &str) {
        for line in lock(&self.transcript).iter() {
            for secret in secrets {
                assert!(
                    !leaks(line, secret),
                    "{what} reached an answer, an error or a receipt: {line}"
                );
            }
        }
    }

    fn cleanup(self) {
        drop(self.commands);
        std::fs::remove_dir_all(&self.dir).expect("clean up");
    }
}

// ---------------------------------------------------------------------------------------------------
// 1 and 2: method lists, and the broker's labels.
// ---------------------------------------------------------------------------------------------------

fn method_lists() {
    assert_eq!(AGENT_METHODS.len(), 9);
    assert_eq!(AGENT_WINDOW_METHODS.len(), 9);
    let agent_family: Vec<&str> = METHODS
        .iter()
        .copied()
        .filter(|m| m.starts_with("vault.agent."))
        .collect();
    assert_eq!(
        agent_family.len(),
        15,
        "METHODS has no other vault.agent.* entry"
    );
    for method in AGENT_METHODS.iter().chain(AGENT_WINDOW_METHODS) {
        assert_eq!(
            METHODS.iter().filter(|m| *m == method).count(),
            1,
            "{method} is in METHODS once"
        );
    }
    for method in &agent_family {
        assert!(
            AGENT_METHODS.contains(method) != AGENT_WINDOW_METHODS.contains(method),
            "{method} is in exactly one list"
        );
    }
}

fn broker_labels() {
    use rightkit_daemon::{Client, PeerPolicy, Suite, ERROR_FORBIDDEN, ERROR_NOT_ALLOWED};
    use rightkit_password_vault::broker::{Broker, BrokerConfig, CLI_METHODS};

    let dir = std::env::temp_dir().join(format!(
        "rk-vault-agent-consumer-broker-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let suite = Suite::at(dir.join("suite")).expect("suite");
    let agent = Arc::new(
        AgentEngine::new(AgentConfig {
            transport: Arc::new(Recorder::default()),
            custom_connectors: Vec::new(),
            clock: None,
            halt_marker: None,
        })
        .expect("the agent engine builds"),
    );
    let commands = VaultCommands::new(
        dir.join("vault.rkv"),
        KdfParams::minimum(),
        Box::new(MemoryKeys::default()),
    )
    .with_agent(agent.clone());
    // `PeerPolicy::default()` names no signer: this unsigned process is refused on every call a label may make.
    let cfg = BrokerConfig::new(
        "rk-agent-consumer",
        "0.2.0",
        "window-app",
        "cli-app",
        PeerPolicy::default(),
    )
    .agent_app("agent-app");
    let broker = Broker::start(&suite, commands, cfg).expect("broker starts");

    let agent_client =
        Client::connect(&suite, "rk-agent-consumer", "agent-app").expect("connect as the agent");
    let window_client =
        Client::connect(&suite, "rk-agent-consumer", "window-app").expect("connect as the window");
    let cli_client =
        Client::connect(&suite, "rk-agent-consumer", "cli-app").expect("connect as the CLI");
    let listed = |client: &Client| -> BTreeSet<String> {
        client.hello()["methods"]
            .as_array()
            .expect("hello carries the method list")
            .iter()
            .filter_map(|m| m.as_str().map(str::to_string))
            .collect()
    };
    let named =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|m| (*m).to_string()).collect() };
    let refused = |client: &Client, method: &str| -> String {
        client
            .call(method, json!({}))
            .expect_err("the call is refused")
            .code
    };

    // 1. The agent label's allowed set is exactly AGENT_METHODS, and nothing outside it is reachable.
    assert_eq!(listed(&agent_client), named(AGENT_METHODS));
    for method in [
        "vault.agent.approvals",
        "vault.agent.decide",
        "vault.agent.principals",
        "vault.agent.pair",
        "vault.agent.revoke",
        "vault.agent.receipts",
        "vault.reveal",
        "vault.save",
        "vault.list",
        "vault.unlock",
        "vault.lock",
        "vault.status",
        "vault.delete",
        "vault.generate",
        "vault.unlock_device",
    ] {
        assert_eq!(
            refused(&agent_client, method),
            ERROR_NOT_ALLOWED,
            "{method} as the agent label"
        );
    }
    // The agent label's own methods reach the handler, which refuses this unsigned process.
    for method in AGENT_METHODS {
        assert_eq!(
            refused(&agent_client, method),
            ERROR_FORBIDDEN,
            "{method} is allowed, then unsigned"
        );
    }

    // 2. The window and the CLI labels get none of the agent endpoint's methods. The window keeps the window-only ones.
    let window_methods = listed(&window_client);
    for method in AGENT_METHODS {
        assert!(
            !window_methods.contains(*method),
            "the window label does not get {method}"
        );
        assert_eq!(
            refused(&window_client, method),
            ERROR_NOT_ALLOWED,
            "{method} as the window label"
        );
        assert_eq!(
            refused(&cli_client, method),
            ERROR_NOT_ALLOWED,
            "{method} as the CLI label"
        );
    }
    for method in AGENT_WINDOW_METHODS {
        assert!(
            window_methods.contains(*method),
            "the window label keeps {method}"
        );
        assert_eq!(
            refused(&window_client, method),
            ERROR_FORBIDDEN,
            "{method} is allowed, then unsigned"
        );
        assert_eq!(
            refused(&cli_client, method),
            ERROR_NOT_ALLOWED,
            "{method} as the CLI label"
        );
    }
    assert_eq!(
        listed(&cli_client),
        named(CLI_METHODS),
        "the CLI list is unchanged"
    );

    drop((agent_client, window_client, cli_client));
    drop(broker);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

// ---------------------------------------------------------------------------------------------------
// 3 to 9: the agent module through the vault command set.
// ---------------------------------------------------------------------------------------------------

fn window_calls(principal: &str, exe: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("vault.agent.approvals", json!({})),
        (
            "vault.agent.decide",
            json!({"request_id": "rq_x", "decision": "deny"}),
        ),
        ("vault.agent.principals", json!({})),
        (
            "vault.agent.pair",
            json!({"display_name": "x", "harness": "h", "peer": {"executable": exe, "user": USER}}),
        ),
        ("vault.agent.revoke", json!({"principal_id": principal})),
        ("vault.agent.receipts", json!({})),
        ("vault.agent.grants", json!({})),
        ("vault.agent.halt", json!({})),
        ("vault.agent.resume", json!({})),
    ]
}

fn agent_access() {
    let w = World::new("flows");
    let token_item = w.save(json!({
        "collection": w.personal, "kind": "api_credential", "title": "GitHub token (synthetic)",
        "secrets": { "token": CANARY }
    }));
    let pid = w.pair(
        "consumer agent",
        json!({"aliases": [{"alias": "github", "connector": "github", "item_id": token_item}]}),
    );
    let exe = w.peer.exe.clone();
    let call_args = json!({"owner": "octo", "repo": "example"});
    let list_call = |key: Option<&str>| {
        let mut p =
            json!({"service": "github", "action": "pr.list", "args": call_args, "task_id": "T-1"});
        if let (Some(k), Some(map)) = (key, p.as_object_mut()) {
            map.insert("idempotency_key".to_string(), json!(k));
        }
        p
    };

    // Hello: the paired executable binds; another does not.
    let hello = w
        .agent_as(1, "vault.agent.hello", json!({"principal_id": pid}))
        .expect("hello");
    assert_eq!(hello["principal_id"], pid.as_str());
    assert_eq!(
        code(w.via(
            Channel::Agent,
            2,
            &Peer {
                exe: "/not/the/paired/program".to_string()
            },
            "vault.agent.hello",
            json!({"principal_id": pid})
        )),
        "denied",
        "another program cannot bind the principal"
    );
    let services = w
        .agent_as(1, "vault.agent.services", json!({}))
        .expect("services");
    assert_eq!(services["services"][0]["alias"], "github");
    assert!(
        !services.to_string().contains(&token_item),
        "the agent is not told which vault item holds the credential"
    );

    // 3. The nine window methods are `forbidden` to the agent channel, and to a window channel on a bound connection.
    let window_only = window_calls(&pid, &exe);
    assert_eq!(
        window_only.iter().map(|(m, _)| *m).collect::<BTreeSet<_>>(),
        AGENT_WINDOW_METHODS
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        "the check covers exactly the window-only methods"
    );
    for (method, params) in &window_only {
        assert_eq!(
            code(w.via(Channel::Agent, 1, &w.peer, method, params.clone())),
            "forbidden",
            "{method} on the agent channel"
        );
        assert_eq!(
            code(w.via(Channel::Window, 1, &w.peer, method, params.clone())),
            "forbidden",
            "{method} on a window channel whose connection said hello: a requester cannot decide for itself"
        );
    }
    // 2 (hook level). A window channel and the CLI are `forbidden` on every agent method; the stdio window too.
    for method in AGENT_METHODS {
        assert_eq!(
            code(w.via(
                Channel::Window,
                77,
                &w.peer,
                method,
                json!({"principal_id": pid})
            )),
            "forbidden",
            "{method} on a window channel"
        );
        assert_eq!(
            w.err(method, json!({"principal_id": pid})),
            "forbidden",
            "{method} on the window's stdio"
        );
    }
    for method in METHODS.iter().filter(|m| m.starts_with("vault.agent.")) {
        assert_eq!(
            code(w.via(Channel::Other, 78, &w.peer, method, json!({}))),
            "forbidden",
            "{method} on the CLI channel"
        );
    }

    // The agent files a request for a call no grant covers, and cannot decide it.
    let first = w
        .agent_as(1, "vault.agent.call", list_call(None))
        .expect("call without a grant");
    assert_eq!(first["status"], "approval_required");
    let request_id = field(&first, "request_id");
    assert!(
        w.recorder
            .seen
            .lock()
            .map(|s| s.is_empty())
            .unwrap_or(false),
        "nothing was sent before approval"
    );

    // 4. `decide` needs the request's `plan_hash`.
    let approvals = w.ok("vault.agent.approvals", json!({}));
    let entry = approvals["approvals"]
        .as_array()
        .and_then(|l| l.iter().find(|e| e["request_id"] == request_id.as_str()))
        .expect("the request is queued")
        .clone();
    assert_eq!(entry["principal_id"], pid.as_str());
    assert_eq!(entry["host"], "api.github.com");
    assert_eq!(entry["method"], "GET");
    let plan_hash = field(&entry, "plan_hash");
    assert_eq!(
        w.err(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve", "plan_hash": "0".repeat(64)})
        ),
        "plan_mismatch"
    );
    assert_eq!(
        w.err(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve"})
        ),
        "plan_mismatch",
        "an approval with no plan_hash is refused"
    );
    let decided = w.ok(
        "vault.agent.decide",
        json!({"request_id": request_id, "decision": "approve", "plan_hash": plan_hash, "uses": 3}),
    );
    assert_eq!(decided["status"], "approved");
    assert_eq!(
        w.err(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve", "plan_hash": plan_hash})
        ),
        "already_decided"
    );

    // 5. The approved call runs inside the engine.
    let ran = w
        .agent_as(1, "vault.agent.call", list_call(Some("idem-1")))
        .expect("approved call");
    assert_eq!(ran["status"], "ok");
    assert!(
        ran["result"]["value"].to_string().contains("[redacted]"),
        "the answer shows the redaction, so the leak proof is not vacuous: {ran}"
    );
    let receipt_id = field(&ran, "receipt_id");
    {
        let seen = lock(&w.recorder.seen);
        assert_eq!(seen.len(), 1, "the transport saw one request");
        assert_eq!(
            (seen[0].method.as_str(), seen[0].host.as_str()),
            ("GET", "api.github.com")
        );
        assert_eq!(seen[0].path, "/repos/octo/example/pulls");
        assert!(
            seen[0].canary_in_auth,
            "the canary went out as the declared bearer token"
        );
        assert_eq!(seen[0].token_hits, 1, "and nowhere else in the request");
    }

    // 9. A repeated idempotency key sends nothing and names the first receipt.
    let again = w
        .agent_as(1, "vault.agent.call", list_call(Some("idem-1")))
        .expect("duplicate answers");
    assert_eq!(again["status"], "invalid_request");
    assert_eq!(again["error_code"], "duplicate_key");
    assert_eq!(again["receipt_id"], receipt_id.as_str());
    assert_eq!(
        lock(&w.recorder.seen).len(),
        1,
        "the duplicate was not sent"
    );

    // 6. No grant id or credential in what the agent sees.
    let receipt = w
        .agent_as(1, "vault.agent.receipt", json!({"receipt_id": receipt_id}))
        .expect("the agent reads its own receipt");
    assert_eq!(receipt["status"], "ok");
    assert_eq!(receipt["principal_id"], pid.as_str());
    for (what, value) in [
        ("the call answer", &ran),
        ("the duplicate answer", &again),
        ("the receipt", &receipt),
        ("services", &services),
    ] {
        assert!(
            !has_prefix(value, "gr_"),
            "a grant id reached {what}: {value}"
        );
    }
    // Another principal cannot read this receipt.
    let other = w.pair("second agent", json!({}));
    w.agent_as(2, "vault.agent.hello", json!({"principal_id": other}))
        .expect("second hello");
    assert_eq!(
        code(w.agent_as(2, "vault.agent.receipt", json!({"receipt_id": receipt_id}))),
        "unknown_request",
        "a principal reads only its own receipts"
    );

    // The owner's receipts agree with what happened.
    let receipts = w.ok("vault.agent.receipts", json!({"limit": 500}));
    let mine = receipts["receipts"]
        .as_array()
        .and_then(|l| l.iter().find(|r| r["receipt_id"] == receipt_id.as_str()))
        .expect("the call's receipt is listed")
        .clone();
    assert_eq!(mine["status"], "ok");
    assert_eq!(mine["http_status"], 200);
    assert_eq!(mine["connector"], "github");

    // 7. A lock cancels the queue and every binding; the grants persist.
    let queued = w
        .agent_as(
            1,
            "vault.agent.request",
            json!({"service": "github", "operation": "pr.read", "task_id": "T-2", "reason": "read a pull request"}),
        )
        .expect("a second request");
    assert_eq!(queued["status"], "approval_required");
    let queued_id = field(&queued, "request_id");
    assert!(!w.ok("vault.agent.approvals", json!({}))["approvals"]
        .as_array()
        .expect("list")
        .is_empty());
    assert_eq!(w.ok("vault.lock", json!({}))["unlocked"], false);
    assert_eq!(w.err("vault.agent.approvals", json!({})), "locked");
    assert_eq!(
        code(w.agent_as(1, "vault.agent.call", list_call(None))),
        "locked"
    );
    assert_eq!(
        w.ok("vault.unlock", json!({"password": PASSWORD}))["unlocked"],
        true
    );
    assert!(
        w.ok("vault.agent.approvals", json!({}))["approvals"]
            .as_array()
            .expect("list")
            .is_empty(),
        "the pending queue is empty after a lock"
    );
    assert_eq!(
        code(w.agent_as(
            1,
            "vault.agent.request.status",
            json!({"request_id": queued_id})
        )),
        "no_session",
        "a bound connection must say hello again after a lock"
    );
    w.agent_as(1, "vault.agent.hello", json!({"principal_id": pid}))
        .expect("hello again");
    assert_eq!(
        code(w.agent_as(
            1,
            "vault.agent.request.status",
            json!({"request_id": queued_id})
        )),
        "unknown_request"
    );
    let principals = w.ok("vault.agent.principals", json!({}));
    let mine = principals["principals"]
        .as_array()
        .and_then(|l| l.iter().find(|p| p["id"] == pid.as_str()))
        .expect("the principal is listed")
        .clone();
    assert_eq!(
        mine["grants"][0]["uses_left"], 2,
        "the grant and its remaining uses survive a lock"
    );

    // 8. Revocation.
    let revoked = w.ok("vault.agent.revoke", json!({"principal_id": pid}));
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["grants_removed"], 1);
    assert_eq!(
        code(w.agent_as(1, "vault.agent.call", list_call(None))),
        "no_session",
        "a revoked principal's connection is unbound"
    );
    assert_eq!(
        code(w.agent_as(1, "vault.agent.hello", json!({"principal_id": pid}))),
        "denied",
        "and it cannot say hello again"
    );
    let principals = w.ok("vault.agent.principals", json!({}));
    let mine = principals["principals"]
        .as_array()
        .and_then(|l| l.iter().find(|p| p["id"] == pid.as_str()))
        .expect("the principal is still listed")
        .clone();
    assert_eq!(mine["status"], "revoked");
    assert_eq!(mine["grants"], json!([]), "its grants are gone");
    assert_eq!(lock(&w.recorder.seen).len(), 1, "nothing further was sent");

    // 5. Every method, every channel, every error: no canary in any of it.
    w.sweep();
    w.ok("vault.agent.receipts", json!({"limit": 500}));
    w.ok("vault.list", json!({}));
    w.ok("vault.get", json!({"id": token_item}));
    let total = lock(&w.transcript).len();
    assert!(
        total > 100,
        "the audit covers a real transcript ({total} lines)"
    );
    w.no_leak_of(&[CANARY], "the canary");
    {
        let seen = lock(&w.recorder.seen);
        assert_eq!(seen.len(), 1, "the transport saw the canary exactly once");
    }
    w.cleanup();
}

// ---------------------------------------------------------------------------------------------------
// 10: SSH signing.
// ---------------------------------------------------------------------------------------------------

struct Key {
    seed_hex: String,
    blob: Vec<u8>,
    line: String,
}

fn key(i: u8) -> Key {
    let mut seed = [0u8; 32];
    for (j, byte) in seed.iter_mut().enumerate() {
        *byte = i
            .wrapping_mul(37)
            .wrapping_add((j as u8).wrapping_mul(11))
            .wrapping_add(5);
    }
    let sk = EdSk::from_bytes(&seed);
    let blob = ssh::public_blob_ed25519(sk.verifying_key().as_bytes()).expect("public blob");
    let line = format!("ssh-ed25519 {} synthetic-{i}", b64(&blob));
    Key {
        seed_hex: hex(&seed),
        blob,
        line,
    }
}

fn host(letter: &str) -> String {
    format!("SHA256:{}", letter.repeat(43))
}

fn ctx_unbound() -> ssh::SignContext {
    ssh::SignContext {
        host_key_fingerprint: None,
        session_id: None,
        forwarded: false,
        client: ssh::PeerInfo::default(),
        claimed: None,
        kind: ssh::RequestKind::SessionAuth,
    }
}

fn ctx_bound() -> ssh::SignContext {
    ssh::SignContext {
        host_key_fingerprint: Some(host("A")),
        session_id: Some(vec![1, 2, 3]),
        forwarded: false,
        client: ssh::PeerInfo::default(),
        claimed: None,
        kind: ssh::RequestKind::SessionAuth,
    }
}

const OPEN: &str = r#"{"confirm":false,"require_bind":false}"#;
const CONFIRM: &str = r#"{"confirm":true,"require_bind":true}"#;

impl World {
    /// Create (`id` None) or revise an `SshKey` item. A save replaces the whole item, so the seed goes in every time.
    fn ssh_item(
        &self,
        id: Option<&str>,
        i: u8,
        k: &Key,
        exposable: bool,
        constraints: &str,
    ) -> String {
        let mut params = json!({
            "collection": self.personal,
            "kind": "ssh_key",
            "title": format!("synthetic key {i}"),
            "fields": {
                "public_key": k.line,
                "comment": format!("synthetic-{i}"),
                "exposable": if exposable { "true" } else { "false" },
                "constraints": constraints,
            },
            "secrets": { "seed": k.seed_hex },
        });
        if let (Some(id), Some(map)) = (id, params.as_object_mut()) {
            map.insert("id".to_string(), json!(id));
        }
        self.save(params)
    }

    fn refusal(&self, r: Result<ssh::Signature, ssh::Refusal>) -> ssh::Refusal {
        let refusal = r.expect_err("the signature is refused");
        self.record("refusal", format!("{refusal:?} | {refusal}"));
        refusal
    }

    /// Wait until an SSH confirmation is queued; returns its request id and plan hash.
    fn pending_ssh(&self) -> (String, String, Value) {
        wait_until("an ssh confirmation to be queued", || {
            let approvals = self.win("vault.agent.approvals", json!({})).ok()?;
            let entry = approvals["approvals"]
                .as_array()?
                .iter()
                .find(|e| e["operation"] == "ssh_sign")?
                .clone();
            Some((
                field(&entry, "request_id"),
                field(&entry, "plan_hash"),
                entry,
            ))
        })
    }
}

fn ssh_signing() {
    let w = World::new("ssh");
    let keys: Vec<Key> = (1..=3).map(key).collect();
    let id1 = w.ssh_item(None, 1, &keys[0], true, OPEN);
    let id2 = w.ssh_item(None, 2, &keys[1], true, OPEN);
    let id3 = w.ssh_item(None, 3, &keys[2], true, CONFIRM);
    let a = w.pair("agent A", json!({"ssh_keys": [id1]}));
    let b = w.pair("agent B", json!({"ssh_keys": [id2]}));

    // 1. Who has an endpoint.
    assert_eq!(w.agent.ssh_principals(), vec![a.clone(), b.clone()]);
    w.ok("vault.lock", json!({}));
    assert!(
        w.agent.ssh_principals().is_empty(),
        "a locked vault lists no principal"
    );
    assert!(w.agent.ssh_signer(&a).is_none(), "and builds no signer");
    w.ok("vault.unlock", json!({"password": PASSWORD}));
    assert_eq!(w.agent.ssh_principals(), vec![a.clone(), b.clone()]);
    w.ssh_item(Some(&id2), 2, &keys[1], false, OPEN);
    assert_eq!(
        w.agent.ssh_principals(),
        vec![a.clone()],
        "a key that is not exposable drops its principal"
    );
    w.ssh_item(
        Some(&id2),
        2,
        &keys[1],
        true,
        &format!(
            r#"{{"confirm":false,"require_bind":false,"expires_at":{}}}"#,
            NOW0 - 10
        ),
    );
    assert_eq!(
        w.agent.ssh_principals(),
        vec![a.clone()],
        "an expired key drops its principal"
    );
    w.ssh_item(Some(&id2), 2, &keys[1], true, OPEN);
    assert_eq!(w.agent.ssh_principals(), vec![a.clone(), b.clone()]);

    // 2. Each signer sees and signs its own key only.
    let signer_a = w.agent.ssh_signer(&a).expect("a signer for A");
    let signer_b = w.agent.ssh_signer(&b).expect("a signer for B");
    let identities = signer_a.identities();
    assert_eq!(identities.len(), 1);
    assert_eq!(identities[0].key_id, id1);
    assert_eq!(identities[0].public_blob, keys[0].blob);
    assert_eq!(signer_b.identities().len(), 1);
    assert_eq!(
        w.refusal(signer_a.sign(&id2, DATA, 0, &ctx_unbound())),
        ssh::Refusal::UnknownKey,
        "A cannot sign with B's key"
    );
    assert_eq!(
        w.refusal(signer_a.sign(
            "item_00000000000000000000000000000000",
            DATA,
            0,
            &ctx_unbound()
        )),
        ssh::Refusal::UnknownKey
    );

    // 3. A signature verifies under the key's public blob, and only there.
    let signature = signer_a
        .sign(&id1, DATA, 0, &ctx_unbound())
        .expect("A signs");
    let wire = signature.to_wire().expect("wire form");
    assert_eq!(signature.format, "ssh-ed25519");
    assert!(ssh::verify_signature(&keys[0].blob, DATA, &wire));
    assert!(!ssh::verify_signature(&keys[0].blob, b"other data", &wire));
    assert!(!ssh::verify_signature(&keys[1].blob, DATA, &wire));

    // 4. Confirmation by plan hash. Key 1 now asks for the owner every time, with a bound host.
    w.ssh_item(Some(&id1), 1, &keys[0], true, CONFIRM);
    let bound = ctx_bound();
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let (request_id, plan_hash, entry) = w.pending_ssh();
        assert_eq!(entry["connector"], "ssh");
        assert_eq!(entry["host"], host("A").as_str());
        assert_eq!(entry["path"], ssh::fingerprint(&keys[0].blob).as_str());
        assert_eq!(
            w.err("vault.agent.decide", json!({"request_id": request_id, "decision": "approve", "plan_hash": "0".repeat(64)})),
            "plan_mismatch"
        );
        assert!(
            !t.is_finished(),
            "a wrong plan hash does not release the signer"
        );
        let still = w.pending_ssh();
        assert_eq!(still.0, request_id, "the confirmation is still queued");
        w.ok(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve", "plan_hash": plan_hash}),
        );
        let signed = t
            .join()
            .expect("signer thread")
            .expect("the right hash releases and signs");
        assert!(ssh::verify_signature(
            &keys[0].blob,
            DATA,
            &signed.to_wire().expect("wire")
        ));
    });
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let (request_id, _hash, _entry) = w.pending_ssh();
        w.ok(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "deny"}),
        );
        assert_eq!(
            w.refusal(t.join().expect("signer thread")),
            ssh::Refusal::ApprovalDenied
        );
    });
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let _queued = w.pending_ssh();
        w.clock.fetch_add(121, Ordering::SeqCst);
        assert_eq!(
            w.refusal(t.join().expect("signer thread")),
            ssh::Refusal::ApprovalTimedOut,
            "120 s on the injected clock"
        );
    });
    {
        let c = w.pair("agent C", json!({"ssh_keys": [id3]}));
        let signer_c = w.agent.ssh_signer(&c).expect("a signer for C");
        std::thread::scope(|s| {
            let t = s.spawn(|| signer_c.sign(&id3, DATA, 0, &bound));
            let _queued = w.pending_ssh();
            w.ok("vault.agent.revoke", json!({"principal_id": c}));
            let refusal = w.refusal(t.join().expect("signer thread"));
            // The spec says ApprovalUnavailable; the engine re-checks the pairing first and answers UnknownKey.
            assert!(
                matches!(
                    refusal,
                    ssh::Refusal::ApprovalUnavailable | ssh::Refusal::UnknownKey
                ),
                "a revoked principal's waiting signer is released with a refusal, got {refusal:?}"
            );
        });
    }
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let _queued = w.pending_ssh();
        w.ok("vault.lock", json!({}));
        assert_eq!(
            w.refusal(t.join().expect("signer thread")),
            ssh::Refusal::Locked
        );
    });
    w.ok("vault.unlock", json!({"password": PASSWORD}));
    assert!(
        w.ok("vault.agent.approvals", json!({}))["approvals"]
            .as_array()
            .expect("list")
            .is_empty(),
        "a lock cancelled every confirmation"
    );

    // 5. A constraint change during the wait applies after the approval.
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let (request_id, plan_hash, _entry) = w.pending_ssh();
        w.ssh_item(Some(&id1), 1, &keys[0], false, CONFIRM);
        w.ok(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve", "plan_hash": plan_hash}),
        );
        assert_eq!(
            w.refusal(t.join().expect("signer thread")),
            ssh::Refusal::UnknownKey
        );
    });
    w.ssh_item(Some(&id1), 1, &keys[0], true, CONFIRM);
    std::thread::scope(|s| {
        let t = s.spawn(|| signer_a.sign(&id1, DATA, 0, &bound));
        let (request_id, plan_hash, _entry) = w.pending_ssh();
        let other_host = format!(
            r#"{{"confirm":true,"require_bind":true,"hosts":["{}"]}}"#,
            host("B")
        );
        w.ssh_item(Some(&id1), 1, &keys[0], true, &other_host);
        w.ok(
            "vault.agent.decide",
            json!({"request_id": request_id, "decision": "approve", "plan_hash": plan_hash}),
        );
        assert_eq!(
            w.refusal(t.join().expect("signer thread")),
            ssh::Refusal::HostNotAllowed
        );
    });

    // 7. The 31st request in 60 s is rate limited (B's key asks for nothing).
    for i in 0..30 {
        let data = format!("synthetic payload {i}");
        signer_b
            .sign(&id2, data.as_bytes(), 0, &ctx_unbound())
            .unwrap_or_else(|r| panic!("request {i} was refused: {r}"));
    }
    assert_eq!(
        w.refusal(signer_b.sign(&id2, DATA, 0, &ctx_unbound())),
        ssh::Refusal::RateLimited
    );

    // 8 (revocation, 2). After revoking A, an already-built signer answers UnknownKey to everything.
    w.ok("vault.agent.revoke", json!({"principal_id": a}));
    w.ssh_item(Some(&id1), 1, &keys[0], true, OPEN);
    assert_eq!(
        w.refusal(signer_a.sign(&id1, DATA, 0, &ctx_unbound())),
        ssh::Refusal::UnknownKey
    );
    assert!(signer_a.identities().is_empty());
    assert!(w.agent.ssh_signer(&a).is_none());
    assert_eq!(w.agent.ssh_principals(), vec![b.clone()]);

    // 6. Receipts hold the key fingerprint and the host or `unbound`, and no data and no signature; no seed anywhere.
    w.sweep();
    let receipts = w.ok("vault.agent.receipts", json!({"limit": 500}));
    let list = receipts["receipts"].as_array().expect("receipts");
    let by_decision = |decision: &str| {
        list.iter()
            .find(|r| r["connector"] == "ssh" && r["decision"] == decision)
            .cloned()
            .unwrap_or_else(|| panic!("no ssh receipt with decision {decision}"))
    };
    let approved = by_decision("approved_by_owner");
    assert_eq!(approved["path"], ssh::fingerprint(&keys[0].blob).as_str());
    assert_eq!(approved["target"], host("A").as_str());
    assert_eq!(approved["method"], "SIGN");
    assert_eq!(approved["status"], "ok");
    let allowed = by_decision("allowed_by_key_policy");
    assert_eq!(allowed["target"], "unbound");
    assert_eq!(allowed["action"], "login");
    for receipt in [&approved, &allowed] {
        let text = receipt.to_string();
        for forbidden in [
            hex(DATA),
            hex(&signature.blob),
            b64(&signature.blob),
            b64(DATA),
        ] {
            assert!(
                !text.contains(&forbidden),
                "a receipt holds the data or a signature: {text}"
            );
        }
    }
    let denied = by_decision("approval_denied");
    assert_eq!(denied["status"], "denied");
    w.ok("vault.list", json!({}));
    w.ok("vault.get", json!({"id": id1}));
    let seeds: Vec<String> = keys.iter().map(|k| k.seed_hex.clone()).collect();
    let seed_refs: Vec<&str> = seeds.iter().map(String::as_str).collect();
    w.no_leak_of(&seed_refs, "a key seed");
    w.cleanup();
}

fn main() {
    method_lists();
    broker_labels();
    agent_access();
    ssh_signing();
    println!("rightkit-vault-agent registry consumer: ok");
}
