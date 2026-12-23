//! One request from an app to the host installed beside it, after checking that the peer is that
//! executable.

use std::time::Duration;

use serde_json::Value;

use crate::{Client, ClientConfig, ConnectError, HostExpectation};

/// Why a call did not return a result. The string is a short code, not a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiblingCallError {
    /// The host was not reachable, or answered that trying again may work.
    Unreachable(String),
    /// The peer is not the expected host, or it refused the request.
    Refused(String),
}

impl std::fmt::Display for SiblingCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(code) => write!(f, "the host is not reachable: {code}"),
            Self::Refused(code) => write!(f, "the host refused the request: {code}"),
        }
    }
}

impl std::error::Error for SiblingCallError {}

/// The bearer a discovery record may be used with: none while the local transport is on.
pub fn discovery_bearer(local_transport_enabled: bool, record_token: &str) -> Option<&str> {
    if local_transport_enabled {
        None
    } else {
        Some(record_token)
    }
}

/// Call `method` on the service `service` of app `app`, served by the executable `executable`
/// beside this one, within `deadline`. Blocks.
///
/// # Errors
///
/// See [`SiblingCallError`].
pub fn call_sibling_host(
    service: &str,
    app: &str,
    executable: &str,
    deadline: Duration,
    method: &str,
    params: Value,
) -> Result<Value, SiblingCallError> {
    let config = ClientConfig::new(service, app).deadline(Some(deadline));
    let expect = HostExpectation::sibling_executable(executable)
        .map_err(|_| SiblingCallError::Refused("host_identity".into()))?;
    let client = Client::connect_expecting(&config, &expect).map_err(|error| match error {
        ConnectError::Service(service) => SiblingCallError::Unreachable(service.code),
        _ => SiblingCallError::Refused("host_identity".into()),
    })?;
    let outcome = match client.call(method, params) {
        Ok(value) => Ok(value),
        Err(error) if error.retryable => Err(SiblingCallError::Unreachable(error.code)),
        Err(error) => Err(SiblingCallError::Refused(error.code)),
    };
    drop(client);
    outcome
}
