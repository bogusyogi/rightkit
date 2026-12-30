//! [`HostError`] as this crate has always shaped it: the incumbent's record by value.
//! `rightkit-daemon-lan` boxes it.

use crate::server::{self, Handler, HostOptions, Hosted, ServiceConfig};
use crate::transport::EndpointError;
use crate::{ServiceRecord, Suite, SuiteError};
use std::sync::Arc;

#[derive(Debug)]
pub enum HostError {
    /// A live host of equal or better rank already serves this service.
    Held(ServiceRecord),
    /// The incumbent did not release within `takeover_timeout`.
    TakeoverTimeout,
    InvalidName(String),
    Suite(SuiteError),
    Io(std::io::Error),
    /// No socket path within the OS limit can name this service (typed; carries path, length, limit).
    Endpoint(EndpointError),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Held(r) => write!(
                f,
                "{} is already hosted by {} (rank {}, pid {})",
                r.service, r.role, r.rank, r.pid
            ),
            HostError::TakeoverTimeout => write!(f, "incumbent host did not release in time"),
            HostError::InvalidName(s) => write!(f, "invalid service name {s:?}"),
            HostError::Suite(e) => write!(f, "{e}"),
            HostError::Io(e) => write!(f, "{e}"),
            HostError::Endpoint(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<std::io::Error> for HostError {
    fn from(e: std::io::Error) -> Self {
        HostError::Io(e)
    }
}

impl From<SuiteError> for HostError {
    fn from(e: SuiteError) -> Self {
        HostError::Suite(e)
    }
}

impl From<server::HostError> for HostError {
    fn from(e: server::HostError) -> Self {
        match e {
            server::HostError::Held(record) => HostError::Held(*record),
            server::HostError::TakeoverTimeout => HostError::TakeoverTimeout,
            server::HostError::InvalidName(name) => HostError::InvalidName(name),
            server::HostError::Suite(e) => HostError::Suite(e),
            server::HostError::Io(e) => HostError::Io(e),
            server::HostError::Endpoint(e) => HostError::Endpoint(e),
        }
    }
}

/// Host `cfg.service` on `suite`: discover, rank, take over if outranking,
/// bind the current-user-only endpoint, publish `service.json`. Chunked calls (`rk.upload`) are
/// off unless the options set [`HostOptions::max_message`].
pub fn host(
    suite: &Suite,
    cfg: ServiceConfig,
    handler: Arc<dyn Handler>,
) -> Result<Hosted, HostError> {
    Ok(server::host(suite, cfg, handler)?)
}

/// [`host`] with explicit [`HostOptions`].
pub fn host_with_options(
    suite: &Suite,
    cfg: ServiceConfig,
    handler: Arc<dyn Handler>,
    options: HostOptions,
) -> Result<Hosted, HostError> {
    Ok(server::host_with_options(suite, cfg, handler, options)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lan_refusal_keeps_its_variant_and_message() {
        let boxed = server::HostError::InvalidName("a/b".into());
        let text = boxed.to_string();
        let error = HostError::from(boxed);
        assert!(matches!(error, HostError::InvalidName(ref name) if name == "a/b"));
        assert_eq!(error.to_string(), text);
    }
}
