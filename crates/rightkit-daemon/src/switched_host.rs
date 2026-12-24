//! A program's calls to its own sibling host behind an off switch. While the switch is off no call
//! leaves the process and the discovery record's token stays the bearer. The host names the
//! service and words the failures.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::{call_sibling_host, discovery_bearer, SiblingCallError};

/// Why a call did not return a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalCallError {
    /// The switch is off.
    Disabled,
    Unreachable(String),
    Refused(String),
}

/// The failure a host answers: a stable code and the text to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFailure {
    pub code: String,
    pub message: String,
}

/// The host's words for each [`LocalCallError`]. The host's code follows `unreachable` and
/// `refused` after a colon.
#[derive(Debug, Clone, Copy)]
pub struct HostFailureWording {
    pub switched_off: &'static str,
    pub unreachable: &'static str,
    pub refused: &'static str,
}

impl HostFailure {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    /// `switch-off`, `unreachable` or `refused`.
    pub fn from_call(error: LocalCallError, wording: &HostFailureWording) -> Self {
        match error {
            LocalCallError::Disabled => Self::new("switch-off", wording.switched_off),
            LocalCallError::Unreachable(code) => {
                Self::new("unreachable", format!("{}: {code}", wording.unreachable))
            }
            LocalCallError::Refused(code) => {
                Self::new("refused", format!("{}: {code}", wording.refused))
            }
        }
    }
}

/// One sibling host and the switch in front of it.
#[derive(Debug, Clone, Copy)]
pub struct SwitchedHost {
    pub enabled: bool,
    pub service: &'static str,
    pub app: &'static str,
    /// The host's executable name beside this program.
    pub executable: &'static str,
    pub deadline: Duration,
}

impl SwitchedHost {
    /// [`discovery_bearer`] under this switch.
    pub fn bearer<'a>(&self, record_token: &'a str) -> Option<&'a str> {
        discovery_bearer(self.enabled, record_token)
    }

    /// One request to the host.
    ///
    /// # Errors
    ///
    /// The switch is off, or the host was not reached or refused.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, LocalCallError> {
        if !self.enabled {
            return Err(LocalCallError::Disabled);
        }
        call_sibling_host(
            self.service,
            self.app,
            self.executable,
            self.deadline,
            method,
            params,
        )
        .map_err(|error| match error {
            SiblingCallError::Unreachable(code) => LocalCallError::Unreachable(code),
            SiblingCallError::Refused(code) => LocalCallError::Refused(code),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: SwitchedHost = SwitchedHost {
        enabled: false,
        service: "example-daemon",
        app: "example",
        executable: "example",
        deadline: Duration::from_secs(1),
    };

    #[test]
    fn a_switched_off_host_is_not_called_and_keeps_the_record_token() {
        assert_eq!(
            OFF.call("devices.list", Value::Null),
            Err(LocalCallError::Disabled)
        );
        assert_eq!(OFF.bearer("token"), Some("token"));
    }

    #[test]
    fn each_failure_has_its_own_code() {
        let wording = HostFailureWording {
            switched_off: "off",
            unreachable: "gone",
            refused: "no",
        };
        assert_eq!(
            HostFailure::from_call(LocalCallError::Disabled, &wording),
            HostFailure::new("switch-off", "off")
        );
        assert_eq!(
            HostFailure::from_call(LocalCallError::Unreachable("x".into()), &wording),
            HostFailure::new("unreachable", "gone: x")
        );
        assert_eq!(
            HostFailure::from_call(LocalCallError::Refused("y".into()), &wording),
            HostFailure::new("refused", "no: y")
        );
    }
}
