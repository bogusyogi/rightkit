//! One request from an app to the host installed beside it, after checking that the peer is that
//! executable.

use std::time::{Duration, Instant};

use rightkit_app_cli::engine::Failure;
use serde_json::Value;

use crate::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite,
    ERROR_CONNECTION_CLOSED, ERROR_TIMEOUT,
};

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

/// The code of a host that is still starting.
pub const ENGINE_STARTING: &str = "engine_starting";
/// The code of a host that is stopping.
pub const ENGINE_SHUTTING_DOWN: &str = "engine_shutting_down";
pub const ENGINE_START_TIMEOUT: &str = "engine_start_timeout";
pub const ENGINE_UNRESPONSIVE: &str = "engine_unresponsive";
pub const ENGINE_ELEVATED: &str = "engine_refused_elevated";

pub fn is_starting(why: &str) -> bool {
    why.starts_with(ENGINE_STARTING)
}

pub fn is_elevated(why: &str) -> bool {
    why.starts_with(ENGINE_ELEVATED)
}

/// What a failed engine call means for the person at the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineTrouble {
    /// The engine is still starting.
    Starting,
    /// The engine refuses an elevated (administrator) caller.
    Elevated,
    NotRunning,
    /// The request was sent and no answer came: it may have run.
    Unconfirmed(String),
    /// The engine's own refusal.
    Refused(String),
}

pub fn engine_trouble(failure: Failure) -> EngineTrouble {
    match failure {
        Failure::Unreachable(why) if is_starting(&why) => EngineTrouble::Starting,
        Failure::Unreachable(why) if is_elevated(&why) => EngineTrouble::Elevated,
        Failure::Unreachable(_) => EngineTrouble::NotRunning,
        Failure::Unknown(detail) => EngineTrouble::Unconfirmed(detail),
        Failure::Refused { message, .. } => EngineTrouble::Refused(message),
    }
}

#[cfg(windows)]
fn elevated() -> bool {
    rightkit_sys::win_token::process_elevated()
}

#[cfg(not(windows))]
fn elevated() -> bool {
    false
}

/// The resident engine installed beside this program, and how long to wait for it.
#[derive(Clone, Copy, Debug)]
pub struct EngineHost {
    pub service: &'static str,
    pub app: &'static str,
    /// The sibling program's name, without the platform's executable suffix.
    pub executable: &'static str,
    pub start_poll: Duration,
    pub connect_wait: Duration,
    /// Said instead of the transport's own reason when no connection was made.
    pub unavailable: Option<&'static str>,
}

impl EngineHost {
    /// Call `method`, waiting up to `start_wait` for a starting engine and `request_wait` for the
    /// answer. `bound` cuts each request wait to what is left before it (at least 500 ms).
    ///
    /// # Errors
    ///
    /// [`Failure`]: unreachable, unknown or refused.
    pub fn call_within(
        &self,
        method: &str,
        params: Value,
        start_wait: Duration,
        request_wait: Duration,
        bound: Option<Instant>,
    ) -> Result<Value, Failure> {
        let suite =
            Suite::per_user_default().map_err(|error| Failure::Unreachable(error.to_string()))?;
        let deadline = Instant::now() + start_wait;
        loop {
            let request_wait = match bound {
                Some(end) => end
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(500))
                    .min(request_wait),
                None => request_wait,
            };
            let (error, connected) = match self.connect(&suite, request_wait) {
                Err(error) => (error, false),
                Ok(client) => match client.call(method, params.clone()) {
                    Ok(value) => return Ok(value),
                    Err(error) => (error, true),
                },
            };
            if error.code == ERROR_TIMEOUT {
                return Err(if connected {
                    unresponsive("the request", request_wait)
                } else {
                    unresponsive("the connection", self.connect_wait)
                });
            }
            if error.code == ENGINE_STARTING {
                if Instant::now() < deadline {
                    rightkit_wait::named("the engine to finish starting").settle(self.start_poll);
                    continue;
                }
                return Err(Failure::Unreachable(format!(
                    "{ENGINE_START_TIMEOUT}: engine did not start within {} (last: {}: {})",
                    wait_text(start_wait),
                    error.code,
                    error.message
                )));
            }
            if !connected
                && error.code == "io"
                && error.message.contains("pipe closed")
                && elevated()
            {
                return Err(Failure::Unreachable(format!(
                    "{ENGINE_ELEVATED}: the engine refused this elevated process; run the command from a non-administrator terminal ({}: {})",
                    error.code, error.message
                )));
            }
            if let Some(unavailable) = self.unavailable.filter(|_| !connected) {
                return Err(Failure::Unreachable(format!(
                    "{unavailable} ({}: {})",
                    error.code, error.message
                )));
            }
            return Err(if connected {
                classify(error)
            } else {
                unreachable(error)
            });
        }
    }

    fn connect(&self, suite: &Suite, request_wait: Duration) -> Result<Client, ServiceError> {
        let engine = format!("{}{}", self.executable, std::env::consts::EXE_SUFFIX);
        let expect = HostExpectation::sibling_executable(&engine)
            .map_err(|error| ServiceError::new("host_unknown", error.to_string()))?;
        let config = ClientConfig::new(self.service, self.app)
            .suite(suite.clone())
            .deadline(Some(self.connect_wait));
        let client = Client::connect_expecting(&config, &expect)
            .map_err(ConnectError::into_service_error)?;
        client.set_deadline(Some(request_wait));
        Ok(client)
    }
}

fn unresponsive(during: &str, wait: Duration) -> Failure {
    Failure::Unknown(format!(
        "{ENGINE_UNRESPONSIVE}: the engine did not answer {during} within {}; it may be busy or hung",
        wait_text(wait)
    ))
}

fn wait_text(wait: Duration) -> String {
    if wait >= Duration::from_secs(1) {
        format!("{} s", wait.as_secs())
    } else {
        format!("{} ms", wait.as_millis())
    }
}

fn unreachable(error: ServiceError) -> Failure {
    Failure::Unreachable(format!("{}: {}", error.code, error.message))
}

fn classify(error: ServiceError) -> Failure {
    if matches!(error.code.as_str(), ENGINE_STARTING | ENGINE_SHUTTING_DOWN) {
        return unreachable(error);
    }
    if error.retryable || matches!(error.code.as_str(), ERROR_CONNECTION_CLOSED | ERROR_TIMEOUT) {
        return Failure::Unknown(format!("{}: {}", error.code, error.message));
    }
    Failure::Refused {
        code: error.code,
        message: error.message,
    }
}
