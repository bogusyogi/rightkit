//! A program's calls to its own resident host: the host's executable is checked before every
//! connection, one connection is kept for polling and dropped after a failure, and every error is
//! sorted by what the caller may assume about the request.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;

use crate::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite, ENGINE_SHUTTING_DOWN,
    ENGINE_STARTING, ERROR_CONNECTION_CLOSED, ERROR_TIMEOUT,
};

/// The time [`HostLink::poll`] gives one answer.
const POLL_DEADLINE: Duration = Duration::from_secs(10);

/// Why a call to the host gave no result.
#[derive(Debug)]
pub enum Failure {
    /// The request did not reach a host that could run it.
    Unreachable(String),
    /// The request may or may not have run.
    Unknown(String),
    /// The host refused it.
    Refused { code: String, message: String },
}

impl Failure {
    /// What to show a person: a refusal's own words without its code, else the reason.
    pub fn message(&self) -> String {
        match self {
            Failure::Refused { message, .. } => message.clone(),
            other => other.reason(),
        }
    }

    pub fn reason(&self) -> String {
        match self {
            Failure::Unreachable(text) | Failure::Unknown(text) => text.clone(),
            Failure::Refused { code, message } => format!("{code}: {message}"),
        }
    }
}

/// One program's link to its host.
pub struct HostLink {
    service: &'static str,
    app: &'static str,
    /// The host's executable, as path components below the folder of the running program.
    host: &'static [&'static str],
    poll: Mutex<Option<Client>>,
}

impl HostLink {
    pub const fn new(
        service: &'static str,
        app: &'static str,
        host: &'static [&'static str],
    ) -> Self {
        Self {
            service,
            app,
            host,
            poll: Mutex::new(None),
        }
    }

    /// One call on a connection of its own, with the client's default deadline.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, Failure> {
        let client = self.connect()?;
        client
            .call(method, params)
            .map_err(|error| self.classify(error))
    }

    /// [`call`](Self::call) with the caller's deadline.
    pub fn call_within(
        &self,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value, Failure> {
        let client = self.connect()?;
        client.set_deadline(Some(deadline));
        client
            .call(method, params)
            .map_err(|error| self.classify(error))
    }

    /// A call without a deadline whose events go to `on_event`, on a connection of its own.
    pub fn subscribe(
        &self,
        method: &str,
        params: Value,
        on_event: &mut dyn FnMut(&Value),
    ) -> Result<(), Failure> {
        let client = self.connect()?;
        client.set_deadline(None);
        client
            .call_large(method, params, on_event)
            .map(drop)
            .map_err(|error| self.classify(error))
    }

    /// [`poll_within`](Self::poll_within) with the standard poll deadline.
    pub fn poll(&self, method: &str, params: Value) -> Result<Value, Failure> {
        self.poll_within(method, params, POLL_DEADLINE)
    }

    /// A call on the kept connection, which is dropped after an unreachable or unknown outcome.
    pub fn poll_within(
        &self,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value, Failure> {
        let mut slot = self.poll.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(self.connect()?);
        }
        let outcome = match slot.as_ref() {
            Some(client) => {
                client.set_deadline(Some(deadline));
                client
                    .call(method, params)
                    .map_err(|error| self.classify(error))
            }
            None => return Err(Failure::Unreachable("poll link missing".into())),
        };
        if matches!(outcome, Err(Failure::Unreachable(_) | Failure::Unknown(_))) {
            *slot = None;
        }
        outcome
    }

    fn connect(&self) -> Result<Client, Failure> {
        let suite =
            Suite::per_user_default().map_err(|error| Failure::Unreachable(error.to_string()))?;
        let expect =
            HostExpectation::relative_to_current_exe(1, self.host.iter().collect::<PathBuf>())
                .map_err(|error| {
                    unreachable(ServiceError::new("host_unknown", error.to_string()))
                })?;
        let config = ClientConfig::new(self.service, self.app).suite(suite);
        Client::connect_expecting(&config, &expect)
            .map_err(ConnectError::into_service_error)
            .map_err(unreachable)
    }

    fn classify(&self, error: ServiceError) -> Failure {
        if matches!(error.code.as_str(), ENGINE_STARTING | ENGINE_SHUTTING_DOWN) {
            return unreachable(error);
        }
        if error.retryable || matches!(error.code.as_str(), ERROR_CONNECTION_CLOSED | ERROR_TIMEOUT)
        {
            return Failure::Unknown(format!("{}: {}", error.code, error.message));
        }
        Failure::Refused {
            code: error.code,
            message: error.message,
        }
    }
}

fn unreachable(error: ServiceError) -> Failure {
    Failure::Unreachable(format!("{}: {}", error.code, error.message))
}

#[cfg(test)]
mod failure_tests {
    use super::{Failure, HostLink};
    use crate::{ServiceError, ENGINE_SHUTTING_DOWN, ENGINE_STARTING};

    #[test]
    fn a_host_starting_or_stopping_is_unreachable() {
        let link = HostLink::new("s", "a", &["host"]);
        for code in [ENGINE_STARTING, ENGINE_SHUTTING_DOWN] {
            let failure = link.classify(ServiceError::new(code, "wait"));
            assert!(matches!(failure, Failure::Unreachable(_)));
        }
    }

    #[test]
    fn a_refusal_is_shown_without_its_code() {
        let refused = Failure::Refused {
            code: "busy".into(),
            message: "The disk is in use.".into(),
        };
        assert_eq!(refused.message(), "The disk is in use.");
        assert_eq!(Failure::Unknown("late".into()).message(), "late");
    }
}
