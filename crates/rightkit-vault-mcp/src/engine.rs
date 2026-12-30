//! The link to the engine, the one process that holds the vault's keys, the grants, the owner's
//! approval queue and the connector gateway.
//!
//! This crate decides nothing about a credential on its own and never holds one: the engine
//! authorizes each call, reads the credential inside its own process, sends the request and answers
//! with a redacted result (see README, "Engine methods"). The link:
//!
//! * connects to the engine with the host verified as the expected executable, before the first
//!   byte is written (`rightkit_daemon::Client::connect_expecting`), as the CLI does;
//! * speaks only [`AGENT_METHODS`]: a method outside the list is refused here, so no approval,
//!   reveal, release, unlock, save or delete method can be named by any code path of this crate;
//! * keeps no message of the engine: a failure is one of [`EngineFailure`] and nothing more;
//! * ties the engine's session to one connection. A reconnect is a new generation, and a call made
//!   for an older generation is refused, so a session never silently moves to a new connection.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use rightkit_daemon::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite,
    ERROR_CONNECTION_CLOSED, ERROR_FORBIDDEN, ERROR_NOT_ALLOWED, ERROR_RATE_LIMITED,
    ERROR_UNAUTHENTICATED, ERROR_UNAVAILABLE,
};
use serde_json::Value;

pub const METHOD_HELLO: &str = "vault.agent.hello";
pub const METHOD_SERVICES: &str = "vault.agent.services";
pub const METHOD_CALL: &str = "vault.agent.call";
pub const METHOD_REQUEST: &str = "vault.agent.request";
pub const METHOD_REQUEST_STATUS: &str = "vault.agent.request.status";
pub const METHOD_REQUEST_CANCEL: &str = "vault.agent.request.cancel";
pub const METHOD_RECEIPT: &str = "vault.agent.receipt";
pub const METHOD_GRANT_REQUEST: &str = "vault.grant.request";
pub const METHOD_GRANT_LIST: &str = "vault.grant.list";
pub const METHOD_GRANT_SHOW: &str = "vault.grant.show";
pub const METHOD_GRANT_PROXY: &str = "vault.grant.proxy";
pub const METHOD_GRANT_TOKEN: &str = "vault.grant.token";
pub const METHOD_GRANT_RUN: &str = "vault.grant.run";
pub const METHOD_GRANT_FILL: &str = "vault.grant.fill";

/// How long `vault.grant.run` may take: the engine gives the command five minutes.
const RUN_DEADLINE: Duration = Duration::from_secs(330);

/// Every method this crate can send. The engine's agent endpoint must allow these. None approves a request, and none returns a credential: there is no release method.
pub const AGENT_METHODS: &[&str] = &[
    METHOD_HELLO,
    METHOD_SERVICES,
    METHOD_CALL,
    METHOD_REQUEST,
    METHOD_REQUEST_STATUS,
    METHOD_REQUEST_CANCEL,
    METHOD_RECEIPT,
    METHOD_GRANT_REQUEST,
    METHOD_GRANT_LIST,
    METHOD_GRANT_SHOW,
    METHOD_GRANT_PROXY,
    METHOD_GRANT_TOKEN,
    METHOD_GRANT_RUN,
    METHOD_GRANT_FILL,
];

/// Why an engine call did not give an answer. The engine's own message is dropped, never echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineFailure {
    ApprovalRequired,
    Denied,
    Expired,
    /// Locked, no vault, or the engine is not running.
    Unavailable,
    Invalid,
    /// A request ID the principal does not own, or none that exists. The two look the same.
    UnknownRequest,
    /// An alias outside this principal's discoverable set. It looks like `Denied` to the agent.
    NotGranted,
    /// Something answered at the endpoint and it was not the expected program. Nothing was sent.
    HostIdentity,
    Transport,
    /// The connection closed or was replaced, so the engine's session is gone.
    SessionLost,
    /// The owner has halted agent access. Retrying does not help until the owner resumes it.
    Halted,
    /// Too many requests; nothing was done.
    RateLimited,
    /// The engine needs the pairing's capability token and none was given.
    TokenRequired,
    /// The pairing has no capability token. The owner pairs it again.
    RePairRequired,
    /// The engine wanted this agent's signature and did not get a good one.
    Unsigned,
    /// The agent is suspended until the owner pairs it again.
    Suspended,
    /// The pairing must be made again before its grants are used.
    RepairRequired,
    /// A request the grant does not cover.
    OutsideGrant,
    /// Nothing on this machine can fill a field.
    NoFiller,
    /// The service did not give what was asked of it.
    Upstream,
}

/// The engine as the tools see it.
pub trait EngineLink: Send + Sync {
    /// Make sure there is a live connection and return its generation. A generation names one
    /// connection: it changes whenever the connection is replaced.
    fn open(&self) -> Result<u64, EngineFailure>;

    /// Call one of [`AGENT_METHODS`] on the connection of `generation`. A connection that closed
    /// or was replaced since is `SessionLost`: this never reconnects on its own.
    fn call(&self, generation: u64, method: &str, params: Value) -> Result<Value, EngineFailure>;
}

/// Map a wire error to a failure. The host's code selects; its message is dropped.
pub(crate) fn classify(error: &ServiceError) -> EngineFailure {
    match error.code.as_str() {
        ERROR_FORBIDDEN | ERROR_NOT_ALLOWED | ERROR_UNAUTHENTICATED | "denied" => {
            EngineFailure::Denied
        }
        ERROR_RATE_LIMITED => EngineFailure::RateLimited,
        "halted" => EngineFailure::Halted,
        "token_required" => EngineFailure::TokenRequired,
        "re_pair_required" => EngineFailure::RePairRequired,
        "unsigned" => EngineFailure::Unsigned,
        "suspended" => EngineFailure::Suspended,
        "repair_required" => EngineFailure::RepairRequired,
        "outside_grant" => EngineFailure::OutsideGrant,
        "no_filler" => EngineFailure::NoFiller,
        "upstream_error" => EngineFailure::Upstream,
        "approval_required" => EngineFailure::ApprovalRequired,
        "expired" => EngineFailure::Expired,
        "locked" | "no_vault" | "agent_unavailable" | "agent_state" | "vault_error"
        | "unknown_method" | "secret_unavailable" | ERROR_UNAVAILABLE => EngineFailure::Unavailable,
        "invalid" => EngineFailure::Invalid,
        "unknown_request" => EngineFailure::UnknownRequest,
        "not_granted" => EngineFailure::NotGranted,
        "no_session" | ERROR_CONNECTION_CLOSED => EngineFailure::SessionLost,
        _ => EngineFailure::Transport,
    }
}

/// How a [`DaemonEngine`] finds and checks the engine.
#[derive(Debug, Clone)]
pub struct EngineOptions {
    service: String,
    app: String,
    expect: HostExpectation,
    suite: Option<Suite>,
    deadline: Duration,
    honour_env_overrides: bool,
}

/// The default bound on connecting and on each call. A call that reaches a service waits for it, so
/// this is longer than the CLI's.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);

impl EngineOptions {
    /// Talk to the vault service `service` as the agent endpoint `app` (the `hello` label the
    /// engine maps to [`AGENT_METHODS`] only). The host must be the program `expect` names.
    ///
    /// Defaults: the per-user suite root, the environment ignored, a [`DEFAULT_DEADLINE`] bound.
    pub fn new(service: &str, app: &str, expect: HostExpectation) -> Self {
        EngineOptions {
            service: service.to_string(),
            app: app.to_string(),
            expect,
            suite: None,
            deadline: DEFAULT_DEADLINE,
            honour_env_overrides: false,
        }
    }

    /// Use this suite instead of resolving one.
    pub fn suite(mut self, suite: Suite) -> Self {
        self.suite = Some(suite);
        self
    }

    /// Bound on connecting and on each call. At least one millisecond: no wait is unbounded.
    pub fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline.max(Duration::from_millis(1));
        self
    }

    /// Let `RIGHTKIT_SUITE_ROOT` and the other overrides pick the suite root. For QA builds only.
    pub fn honour_env_overrides(mut self, honour: bool) -> Self {
        self.honour_env_overrides = honour;
        self
    }

    fn config(&self) -> ClientConfig {
        let config = ClientConfig::new(self.service.clone(), self.app.clone())
            .deadline(Some(self.deadline))
            .ignore_env_overrides(!self.honour_env_overrides);
        match &self.suite {
            Some(suite) => config.suite(suite.clone()),
            None => config,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The real link: one verified `rightkit-daemon` connection, one call at a time.
pub struct DaemonEngine {
    options: EngineOptions,
    client: Mutex<Option<Client>>,
    generation: AtomicU64,
}

impl DaemonEngine {
    /// Nothing connects until the first [`open`](EngineLink::open).
    pub fn new(options: EngineOptions) -> Self {
        DaemonEngine {
            options,
            client: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }
}

impl EngineLink for DaemonEngine {
    fn open(&self) -> Result<u64, EngineFailure> {
        let mut slot = lock(&self.client);
        let live = slot.as_ref().is_some_and(|client| !client.is_closed());
        if !live {
            *slot = None;
            match Client::connect_expecting(&self.options.config(), &self.options.expect) {
                Ok(client) => {
                    *slot = Some(client);
                    self.generation.fetch_add(1, Ordering::SeqCst);
                }
                Err(ConnectError::Service(error)) => return Err(classify(&error)),
                // A refused host is never `Unavailable`: something answered and it was the wrong program.
                Err(_) => return Err(EngineFailure::HostIdentity),
            }
        }
        Ok(self.generation.load(Ordering::SeqCst))
    }

    fn call(&self, generation: u64, method: &str, params: Value) -> Result<Value, EngineFailure> {
        if !AGENT_METHODS.contains(&method) {
            return Err(EngineFailure::Denied);
        }
        let slot = lock(&self.client);
        if self.generation.load(Ordering::SeqCst) != generation {
            return Err(EngineFailure::SessionLost);
        }
        match slot.as_ref() {
            Some(client) if !client.is_closed() => {
                let long = method == METHOD_GRANT_RUN;
                if long {
                    client.set_deadline(Some(self.options.deadline.max(RUN_DEADLINE)));
                }
                let reply = client.call(method, params).map_err(|e| classify(&e));
                if long {
                    client.set_deadline(Some(self.options.deadline));
                }
                reply
            }
            _ => Err(EngineFailure::SessionLost),
        }
    }
}
