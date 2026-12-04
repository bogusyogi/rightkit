//! The host's side of the vault broker.
//!
//! [`Upstream`] is the one thing the protocol layer calls, so the matching rules can be proved offline against an
//! in-memory stand-in. [`BrokerUpstream`] is the real one: it connects to the engine's broker as the `rp-extension`
//! app and verifies the OS-reported executable of the listening process before the first byte is written
//! (`Client::connect_expecting`), the same trust the CLI client uses. It reads no environment variable and never
//! honours a suite override.
use std::sync::Mutex;
use std::time::Duration;

use rightkit_daemon::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, ERROR_CONNECTION_CLOSED,
    ERROR_FORBIDDEN, ERROR_HOST_HANDOFF, ERROR_HOST_IDENTITY, ERROR_NOT_ALLOWED,
    ERROR_RATE_LIMITED, ERROR_SUITE_UNRESOLVED, ERROR_TIMEOUT, ERROR_UNAUTHENTICATED,
    ERROR_UNAVAILABLE,
};
use serde_json::Value;

/// The broker methods this host may call, and the list the broker must give the `rp-extension` app. Nothing else is
/// reachable through [`BrokerUpstream`], whatever the protocol layer asks.
///
/// * `vault.status`: whether a vault exists and is unlocked.
/// * `vault.matches`: summaries of the items for an origin.
/// * `vault.reveal`: one secret field of one item. The host asks only for `password`, and only after the matcher
///   passed that item for the page's exact origin.
/// * `vault.capture`: queue a captured login as a pending item. The engine writes nothing to the vault until the
///   owner confirms it in the app.
pub const ALLOWED_METHODS: &[&str] = &[
    "vault.status",
    "vault.matches",
    "vault.reveal",
    "vault.capture",
];

const DEADLINE: Duration = Duration::from_secs(10);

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
    /// The engine says the request is not valid.
    Invalid,
    Internal,
}

/// A call to the vault engine. One at a time.
pub trait Upstream {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError>;
}

/// How to reach the engine.
#[derive(Debug, Clone)]
pub struct UpstreamConfig {
    /// The broker's service name, for example `rightpass-vault`.
    pub service: String,
    /// The `hello` app label, [`crate::BROKER_APP`].
    pub app: String,
    /// The engine executable's bare file name, expected in this host's own directory.
    pub engine_file_name: String,
}

pub struct BrokerUpstream {
    config: UpstreamConfig,
    client: Mutex<Option<Client>>,
}

fn classify(error: &ServiceError) -> UpstreamError {
    match error.code.as_str() {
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
        _ => UpstreamError::Internal,
    }
}

impl BrokerUpstream {
    /// Nothing connects until the first call, so a host started while the engine is down still answers `hello`.
    pub fn new(config: UpstreamConfig) -> BrokerUpstream {
        BrokerUpstream {
            config,
            client: Mutex::new(None),
        }
    }

    fn connect(&self) -> Result<Client, UpstreamError> {
        let expect = HostExpectation::sibling_executable(&self.config.engine_file_name)
            .map_err(|_| UpstreamError::Identity)?;
        let config = ClientConfig::new(self.config.service.clone(), self.config.app.clone())
            .deadline(Some(DEADLINE))
            .ignore_env_overrides(true);
        Client::connect_expecting(&config, &expect).map_err(|e| match &e {
            ConnectError::Service(service) => classify(service),
            // A refused host is never "unavailable": something answered and it was the wrong program.
            _ => UpstreamError::Identity,
        })
    }
}

impl Upstream for BrokerUpstream {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        if !ALLOWED_METHODS.contains(&method) {
            return Err(UpstreamError::Refused);
        }
        let mut slot = self.client.lock().map_err(|_| UpstreamError::Internal)?;
        if slot.is_none() {
            *slot = Some(self.connect()?);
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
}
