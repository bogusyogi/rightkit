//! The host's side of the vault broker.
//!
//! [`Upstream`] is the one thing the protocol layer calls, so the matching rules can be proved offline against an
//! in-memory stand-in. [`BrokerUpstream`] is the real one: it connects to the engine's broker as the app's extension
//! app and verifies the OS-reported executable of the listening process before the first byte is written
//! (`Client::connect_expecting`), the same trust the CLI client uses. It reads no environment variable and never
//! honours a suite override.
//!
//! [`BrokerLockdown`] is the second, separate connection: the one question "is an agent session active?", asked of a
//! service, as an app, with a method that the host's manifests name ([`LockdownTarget`]). Nothing here names a product.
use std::sync::Mutex;
use std::time::Duration;

use rightkit_daemon::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, ERROR_CONNECTION_CLOSED,
    ERROR_FORBIDDEN, ERROR_HOST_HANDOFF, ERROR_HOST_IDENTITY, ERROR_NOT_ALLOWED,
    ERROR_RATE_LIMITED, ERROR_SUITE_UNRESOLVED, ERROR_TIMEOUT, ERROR_UNAUTHENTICATED,
    ERROR_UNAVAILABLE,
};
use serde_json::Value;

/// The broker methods this host may call, and the list the broker must give the extension app label. Nothing else is
/// reachable through [`BrokerUpstream`], whatever the protocol layer asks.
///
/// * `vault.status`: whether a vault exists and is unlocked.
/// * `vault.matches`: summaries of the items for an origin.
/// * `vault.reveal`: one secret field of one item. The host asks only for `password`, and only after the matcher
///   passed that item for the page's exact origin.
/// * `vault.capture`: queue a captured login as a pending item. The engine writes nothing to the vault until the
///   owner confirms it in the app.
/// * `vault.totp`: the current code of a login the matcher passed for the page.
/// * `vault.generate`: a new password, which the engine keeps in the generated history.
/// * `vault.fill.list`, `vault.fill.reveal`: the cards and identities to pick from, and the fields of the one picked.
pub const ALLOWED_METHODS: &[&str] = &[
    "vault.status",
    "vault.matches",
    "vault.reveal",
    "vault.capture",
    "vault.totp",
    "vault.generate",
    "vault.fill.list",
    "vault.fill.reveal",
];

const DEADLINE: Duration = Duration::from_secs(10);
/// A signed request may be waiting on the person: a device unlock shows Touch ID or Hello.
const GATE_DEADLINE: Duration = Duration::from_secs(90);

/// Why the engine could not answer, with no engine text attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamError {
    Locked,
    NoVault,
    /// No engine, a timeout, a closed connection or a host handoff. Worth retrying later.
    Unavailable,
    /// The broker refused this caller or this method.
    Refused,
    /// The listening process is not the expected engine.
    Identity,
    /// No such item for that page.
    NoMatch,
    /// The item has no value to fill.
    NoSecret,
    /// The owner has been asked in the window and has not answered. Ask again.
    ApprovalPending,
    /// The owner refused this fill.
    Denied,
    /// The request was signed by a key the owner has not approved.
    Unpaired,
    /// A fill without a fresh click of its own.
    NoGesture,
    /// The login was not among those offered for this sign-in, or the offer is over. Nothing was written.
    NotOffered,
    /// The login changed after it was offered. Nothing was written.
    Conflict,
    /// An agent is at work, so the browser gets nothing.
    AgentActive,
    /// The engine says the request is not valid.
    Invalid,
    Internal,
}

/// The longest service, app or method name a manifest may give the lockdown question.
const MAX_TARGET_NAME: usize = 64;

/// Where the lockdown question goes: the local service, the `hello` app label and the one method, all taken from the
/// host manifests (`rightkit_lockdown`). The host has no default for them, so a host with none configured cannot ask
/// and answers locked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockdownTarget {
    pub service: String,
    pub app: String,
    pub method: String,
}

fn target_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TARGET_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl LockdownTarget {
    /// `None` unless every name is 1 to 64 characters of letters, digits, `.`, `_` and `-`, and the method is not one
    /// of [`ALLOWED_METHODS`] (the lockdown connection never carries a vault call).
    pub fn new(service: &str, app: &str, method: &str) -> Option<LockdownTarget> {
        let valid = target_name(service)
            && target_name(app)
            && target_name(method)
            && !ALLOWED_METHODS.contains(&method);
        valid.then(|| LockdownTarget {
            service: service.to_string(),
            app: app.to_string(),
            method: method.to_string(),
        })
    }
}

/// The lockdown question: one call, no parameters, the engine's answer unread. The protocol layer checks the shape.
pub trait LockdownProbe {
    fn ask(&self) -> Result<Value, UpstreamError>;
}

/// The engine's check of the extension's pairing (contract C7). Served beside the lockdown question, to this host alone.
pub const PAIR: &str = "vault.browser.pair";
/// Checks one signed request.
pub const AUTHORIZE: &str = "vault.browser.authorize";

/// Who the engine says sent a request. A host with none passes nothing on.
pub trait Gate {
    /// `method` is [`PAIR`] or [`AUTHORIZE`].
    fn ask_gate(&self, method: &str, params: Value) -> Result<Value, UpstreamError>;
}

/// A call to the vault engine. One at a time.
pub trait Upstream {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError>;
}

/// How to reach the engine.
#[derive(Debug, Clone)]
pub struct UpstreamConfig {
    /// The broker's service name, for example `vault`.
    pub service: String,
    /// The `hello` app label the app assigns to its browser extension host.
    pub app: String,
    /// The engine executable's bare file name, expected in this host's own directory.
    pub engine_file_name: String,
}

pub struct BrokerUpstream {
    config: UpstreamConfig,
    client: Mutex<Option<Client>>,
}

impl UpstreamError {
    /// What the browser may be told about the engine's refusal `code`. Every code without a name of its own here is
    /// `Internal`: nothing else of the engine reaches a browser.
    pub fn of(code: &str) -> UpstreamError {
        match code {
            ERROR_FORBIDDEN | ERROR_NOT_ALLOWED | ERROR_UNAUTHENTICATED | ERROR_RATE_LIMITED => {
                UpstreamError::Refused
            }
            "locked" => UpstreamError::Locked,
            "no_vault" => UpstreamError::NoVault,
            ERROR_UNAVAILABLE
            | ERROR_TIMEOUT
            | ERROR_CONNECTION_CLOSED
            | ERROR_HOST_HANDOFF
            | ERROR_SUITE_UNRESOLVED => UpstreamError::Unavailable,
            ERROR_HOST_IDENTITY => UpstreamError::Identity,
            "invalid" => UpstreamError::Invalid,
            "unpaired" => UpstreamError::Unpaired,
            "no_gesture" => UpstreamError::NoGesture,
            "not_offered" => UpstreamError::NotOffered,
            "conflict" => UpstreamError::Conflict,
            "agent_active" => UpstreamError::AgentActive,
            "bad_signature" | "replayed" => UpstreamError::Refused,
            "no_match" | "unknown" => UpstreamError::NoMatch,
            "no_secret" => UpstreamError::NoSecret,
            "approval_pending" => UpstreamError::ApprovalPending,
            "denied" => UpstreamError::Denied,
            "origin_refused" | "busy" => UpstreamError::Refused,
            _ => UpstreamError::Internal,
        }
    }
}

fn classify(error: &ServiceError) -> UpstreamError {
    UpstreamError::of(error.code.as_str())
}

impl BrokerUpstream {
    /// Nothing connects until the first call, so a host started while the engine is down still answers `hello`.
    pub fn new(config: UpstreamConfig) -> BrokerUpstream {
        BrokerUpstream {
            config,
            client: Mutex::new(None),
        }
    }
}

/// Connect to `service` as `app`, with the listening process verified as the sibling executable `engine_file_name`
/// before the first byte is written.
fn connect_engine(
    service: &str,
    app: &str,
    engine_file_name: &str,
    deadline: Duration,
) -> Result<Client, UpstreamError> {
    let expect = HostExpectation::sibling_executable(engine_file_name)
        .map_err(|_| UpstreamError::Identity)?;
    let config = ClientConfig::new(service.to_string(), app.to_string())
        .deadline(Some(deadline))
        .ignore_env_overrides(true);
    Client::connect_expecting(&config, &expect).map_err(|e| match &e {
        ConnectError::Service(service) => classify(service),
        // A refused host is never "unavailable": something answered and it was the wrong program.
        _ => UpstreamError::Identity,
    })
}

/// One call on the connection in `slot`, connecting first when there is none. A lost or wrong engine empties the slot,
/// so the next call connects and verifies again.
fn call_in_slot(
    slot: &Mutex<Option<Client>>,
    connect: impl FnOnce() -> Result<Client, UpstreamError>,
    method: &str,
    params: Value,
) -> Result<Value, UpstreamError> {
    let mut slot = slot.lock().map_err(|_| UpstreamError::Internal)?;
    if slot.is_none() {
        *slot = Some(connect()?);
    }
    let outcome = match slot.as_ref() {
        Some(client) => client.call(method, params),
        None => return Err(UpstreamError::Internal),
    };
    match outcome {
        Ok(value) => Ok(value),
        Err(error) => {
            let mapped = classify(&error);
            if matches!(mapped, UpstreamError::Unavailable | UpstreamError::Identity) {
                // Reconnect, and re-verify the engine, on the next call.
                *slot = None;
            }
            Err(mapped)
        }
    }
}

/// The engine's answer to the lockdown question, over a connection of its own.
pub struct BrokerLockdown {
    target: LockdownTarget,
    engine_file_name: String,
    client: Mutex<Option<Client>>,
}

impl BrokerLockdown {
    /// Nothing connects until the first question. `engine_file_name` is the engine's bare file name, expected in this
    /// host's own directory.
    pub fn new(target: LockdownTarget, engine_file_name: &str) -> BrokerLockdown {
        BrokerLockdown {
            target,
            engine_file_name: engine_file_name.to_string(),
            client: Mutex::new(None),
        }
    }
}

impl LockdownProbe for BrokerLockdown {
    fn ask(&self) -> Result<Value, UpstreamError> {
        call_in_slot(
            &self.client,
            || {
                connect_engine(
                    &self.target.service,
                    &self.target.app,
                    &self.engine_file_name,
                    DEADLINE,
                )
            },
            &self.target.method,
            Value::Object(serde_json::Map::new()),
        )
    }
}

impl Gate for BrokerLockdown {
    fn ask_gate(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        if method != PAIR && method != AUTHORIZE {
            return Err(UpstreamError::Refused);
        }
        call_in_slot(
            &self.client,
            || {
                connect_engine(
                    &self.target.service,
                    &self.target.app,
                    &self.engine_file_name,
                    GATE_DEADLINE,
                )
            },
            method,
            params,
        )
    }
}

impl Upstream for BrokerUpstream {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        if !ALLOWED_METHODS.contains(&method) {
            return Err(UpstreamError::Refused);
        }
        call_in_slot(
            &self.client,
            || {
                connect_engine(
                    &self.config.service,
                    &self.config.app,
                    &self.config.engine_file_name,
                    DEADLINE,
                )
            },
            method,
            params,
        )
    }
}
