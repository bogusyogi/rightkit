//! The app side of [`LICENSE_SNAPSHOT_METHOD`]: hand a daemon the licence snapshot frame over its
//! private local service, after checking that the peer is the expected executable.

use std::path::Path;

use crate::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, LICENSE_SNAPSHOT_METHOD,
};

/// Why a snapshot was not acknowledged. The string is a short code, not a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotDeliveryError {
    /// The daemon was not reachable; trying again may work.
    Unreachable(String),
    /// The peer is not the expected daemon, or it refused the frame.
    Refused(String),
}

impl std::fmt::Display for SnapshotDeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(code) => write!(f, "the daemon is not reachable: {code}"),
            Self::Refused(code) => write!(f, "the snapshot was refused: {code}"),
        }
    }
}

impl std::error::Error for SnapshotDeliveryError {}

/// A connect failure is unreachable only when the service says trying again may work.
fn connect_refusal(service: ServiceError) -> SnapshotDeliveryError {
    if service.retryable {
        SnapshotDeliveryError::Unreachable(service.code)
    } else {
        SnapshotDeliveryError::Refused(service.code)
    }
}

/// Deliver `frame_b64` to the service `service` of app `app`, served by `daemon_executable`, and
/// return the daemon's base64 acknowledgement. Blocks.
///
/// # Errors
///
/// See [`SnapshotDeliveryError`].
pub fn deliver_license_snapshot(
    service: &str,
    app: &str,
    daemon_executable: &Path,
    frame_b64: &str,
) -> Result<String, SnapshotDeliveryError> {
    let config = ClientConfig::new(service.to_string(), app);
    let expect = HostExpectation::executable(daemon_executable);
    let client = Client::connect_expecting(&config, &expect).map_err(|error| match error {
        ConnectError::Service(service) => connect_refusal(service),
        _ => SnapshotDeliveryError::Refused("host_identity".into()),
    })?;
    let outcome = match client.call(
        LICENSE_SNAPSHOT_METHOD,
        serde_json::json!({ "frame": frame_b64 }),
    ) {
        Ok(value) => value["ack"]
            .as_str()
            .map(str::to_string)
            .ok_or(SnapshotDeliveryError::Refused("no_ack".into())),
        Err(error) if error.retryable => Err(SnapshotDeliveryError::Unreachable(error.code)),
        Err(error) => Err(SnapshotDeliveryError::Refused(error.code)),
    };
    drop(client);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permanent_connect_refusal_is_not_reported_as_unreachable() {
        let refused = connect_refusal(ServiceError::new("unauthenticated", "no"));
        assert_eq!(
            refused,
            SnapshotDeliveryError::Refused("unauthenticated".into())
        );
        let later = connect_refusal(ServiceError::retryable("service_unavailable", "later"));
        assert_eq!(
            later,
            SnapshotDeliveryError::Unreachable("service_unavailable".into())
        );
    }
}
