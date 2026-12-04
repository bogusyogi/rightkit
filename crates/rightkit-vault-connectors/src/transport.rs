//! Sending. [`Transport`] is the only place a plan meets the network; [`HttpTransport`] sends
//! through `rightkit-http` with a client built for the one host of the request.

use std::time::Duration;

use rightkit_http::{Client, ClientConfig, HttpError, RetryPolicy};

use crate::error::ConnectorError;
use crate::plan::PreparedRequest;

/// A response as far as the connector looks at it: the status, and the body only when 2xx.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub trait Transport: Send + Sync {
    /// Send one prepared request. Never follows a redirect: a 3xx comes back as its status.
    fn send(&self, request: &PreparedRequest) -> Result<RawResponse, ConnectorError>;
}

/// HTTPS only, certificate verification on, first-party policy for the request's one host (public
/// addresses only: loopback, private, link-local and metadata destinations are refused, and the
/// check runs on the addresses resolved for the connection), no proxy, no redirect, no retry, every
/// phase bounded by the action's timeout, the response bounded by its byte limit.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    user_agent: String,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport {
    pub fn new() -> Self {
        HttpTransport {
            user_agent: concat!("rightkit-vault-connectors/", env!("CARGO_PKG_VERSION"))
                .to_string(),
        }
    }
}

fn map_error(e: &HttpError) -> ConnectorError {
    match e {
        HttpError::Timeout { .. } => ConnectorError::Timeout,
        HttpError::BodyTooLarge { .. } => ConnectorError::ResponseTooLarge,
        HttpError::AddressDenied { .. } | HttpError::HttpsRequired { .. } => {
            ConnectorError::AddressDenied
        }
        HttpError::RedirectRefused { .. } => ConnectorError::RedirectRefused,
        _ => ConnectorError::Transport,
    }
}

impl Transport for HttpTransport {
    fn send(&self, request: &PreparedRequest) -> Result<RawResponse, ConnectorError> {
        let timeout = Duration::from_secs(request.plan().timeout_secs());
        let mut config =
            ClientConfig::first_party(vec![request.host().to_string()]).https_only(true);
        config.user_agent = self.user_agent.clone();
        config.connect_timeout = Some(timeout.min(Duration::from_secs(10)));
        config.request_timeout = timeout;
        config.response_timeout = Some(timeout);
        config.recv_body_timeout = Some(timeout);
        config.max_redirects = 0;
        config.max_response_bytes = request.plan().max_response_bytes();
        config.retry = RetryPolicy::none();
        config.redact_values = vec![request.secret_text().to_string()];

        let client = Client::try_new(config).map_err(|e| map_error(&e))?;
        let http = request.http_request()?;
        let response = client.send_any(&http).map_err(|e| map_error(&e))?;
        let ok = (200..300).contains(&response.status);
        Ok(RawResponse {
            status: response.status,
            body: if ok { response.body } else { Vec::new() },
        })
    }
}
