//! One request to one host with the credential in it, and the whole answer. Used by the loopback proxy and by
//! token minting; the typed connector actions use [`Transport`](crate::Transport) instead.

use std::time::Duration;

use rightkit_http::{Client, ClientConfig, Method, Request, RetryPolicy};

use crate::error::ConnectorError;

const TIMEOUT: Duration = Duration::from_secs(60);
/// The largest answer read from an upstream service.
pub const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

/// What is sent. `headers` already hold the credential.
pub struct Forward {
    pub host: String,
    pub method: String,
    /// Starts with `/`; may carry a query.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Scrubbed from every error and debug line.
    pub secrets: Vec<zeroize::Zeroizing<String>>,
}

impl std::fmt::Debug for Forward {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forward")
            .field("host", &self.host)
            .field("method", &self.method)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub status: u16,
    /// Lower-cased names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub trait Upstream: Send + Sync {
    /// Send once. Never follows a redirect: a 3xx comes back with its headers.
    fn send(&self, request: &Forward) -> Result<Reply, ConnectorError>;
}

/// HTTPS to public addresses only, certificate verification on, no redirect, no retry, no proxy.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpUpstream;

pub(crate) fn method_of(name: &str) -> Option<Method> {
    match name {
        "GET" => Some(Method::Get),
        "HEAD" => Some(Method::Head),
        "POST" => Some(Method::Post),
        "PUT" => Some(Method::Put),
        "PATCH" => Some(Method::Patch),
        "DELETE" => Some(Method::Delete),
        _ => None,
    }
}

impl Upstream for HttpUpstream {
    fn send(&self, request: &Forward) -> Result<Reply, ConnectorError> {
        let method = method_of(&request.method).ok_or(ConnectorError::Transport)?;
        let mut config = ClientConfig::first_party(vec![request.host.clone()]).https_only(true);
        config.user_agent = concat!("rightkit-vault-connectors/", env!("CARGO_PKG_VERSION")).into();
        config.connect_timeout = Some(Duration::from_secs(10));
        config.request_timeout = TIMEOUT;
        config.response_timeout = Some(TIMEOUT);
        config.recv_body_timeout = Some(TIMEOUT);
        config.max_redirects = 0;
        config.max_redirects_will_error = false;
        config.max_response_bytes = MAX_REPLY_BYTES;
        config.retry = RetryPolicy::none();
        config.redact_values = request.secrets.iter().map(|s| s.to_string()).collect();
        let client = Client::try_new(config).map_err(|_| ConnectorError::Transport)?;
        let mut http = Request::new(
            method,
            format!("https://{}{}", request.host, request.target),
        );
        for (name, value) in &request.headers {
            http = http.header(name.clone(), value.clone());
        }
        if !request.body.is_empty() {
            http = http.body(request.body.clone());
        }
        let response = client
            .send_any(&http)
            .map_err(|_| ConnectorError::Transport)?;
        Ok(Reply {
            status: response.status,
            headers: response.headers,
            body: response.body,
        })
    }
}
