//! Sending. [`Transport`] is the only place a request meets the network; [`HttpTransport`] sends
//! through `rightkit-http` with a client built for the one host of the request.

use std::fmt;
use std::time::Duration;

use rightkit_http::{
    ApprovedOrigins, Client, ClientConfig, CredentialScope, HttpError, Method,
    Request as HttpRequest, RetryPolicy,
};
use zeroize::Zeroizing;

use crate::alias::Provider;
use crate::error::AliasError;

/// Seconds allowed for the whole of one call, and the ceiling of each phase.
pub const TIMEOUT_SECS: u64 = 20;
/// The largest reply read, in bytes. A larger reply is refused.
pub const MAX_REPLY_BYTES: usize = 64 * 1024;

const USER_AGENT: &str = concat!("rightkit-email-alias/", env!("CARGO_PKG_VERSION"));

/// One built call: a fixed host, a method, a path and query made from checked parts, the headers
/// the provider needs, an optional JSON body, and the credential header. Built only by this
/// crate. Its `Debug` prints `[redacted]` for the credential.
pub struct Request {
    pub(crate) provider: Provider,
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) headers: Vec<(&'static str, &'static str)>,
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) credential_header: &'static str,
    pub(crate) credential_prefix: &'static str,
    pub(crate) token: Zeroizing<String>,
}

impl Request {
    /// The provider this call goes to.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The one host this call goes to. Always the provider's fixed host.
    pub fn host(&self) -> &'static str {
        self.provider.host()
    }

    /// The HTTP method.
    pub fn method(&self) -> Method {
        self.method
    }

    /// The path, without query. Built from fixed templates and checked ids.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The query string, without the `?`. Empty when there is none.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The full `https` URL: the fixed host, the path and the query.
    pub fn url(&self) -> String {
        if self.query.is_empty() {
            format!("https://{}{}", self.host(), self.path)
        } else {
            format!("https://{}{}?{}", self.host(), self.path, self.query)
        }
    }

    /// The fixed headers that go with every call of this provider, besides the credential.
    pub fn headers(&self) -> &[(&'static str, &'static str)] {
        &self.headers
    }

    /// The JSON body, when the call has one.
    pub fn body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }

    /// The name of the header that carries the credential.
    pub fn credential_header(&self) -> &'static str {
        self.credential_header
    }

    /// The full credential header value: the prefix and the token. For a [`Transport`] only.
    pub fn credential_value(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("{}{}", self.credential_prefix, self.token.as_str()))
    }

    /// The bare token, for a [`Transport`] to register for redaction. Never place it in a result,
    /// an error or a log.
    pub fn token(&self) -> &str {
        self.token.as_str()
    }

    /// The time bound of this call.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(TIMEOUT_SECS)
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method.as_str())
            .field("url", &self.url())
            .field("headers", &self.headers)
            .field("credential_header", &self.credential_header)
            .field("credential", &"[redacted]")
            .field("body_len", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// A reply as far as this crate looks at it: the status, and the body only when 2xx.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawReply {
    /// The HTTP status.
    pub status: u16,
    /// The body, for a 2xx status only; empty otherwise.
    pub body: Vec<u8>,
}

/// Sends one [`Request`]. The only code that touches the network. Must never follow a redirect:
/// a 3xx comes back as its status.
pub trait Transport: Send + Sync {
    /// Send one request and return its reply.
    fn send(&self, request: &Request) -> Result<RawReply, AliasError>;
}

/// HTTPS only, certificate verification on, first-party policy for the request's one host (public
/// addresses only: loopback, private, link-local and metadata destinations are refused, and the
/// check runs on the addresses resolved for the connection), no proxy, no redirect, no retry,
/// every phase bounded by [`TIMEOUT_SECS`], and the reply bounded by [`MAX_REPLY_BYTES`].
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpTransport;

impl HttpTransport {
    /// The transport. It holds no state.
    pub fn new() -> Self {
        HttpTransport
    }
}

fn map_error(e: &HttpError) -> AliasError {
    match e {
        HttpError::Timeout { .. } => AliasError::Timeout,
        HttpError::BodyTooLarge { .. } => AliasError::ResponseTooLarge,
        HttpError::AddressDenied { .. } | HttpError::HttpsRequired { .. } => {
            AliasError::AddressDenied
        }
        HttpError::RedirectRefused { .. } => AliasError::RedirectRefused,
        _ => AliasError::Transport,
    }
}

impl Transport for HttpTransport {
    fn send(&self, request: &Request) -> Result<RawReply, AliasError> {
        let timeout = request.timeout();
        let mut config =
            ClientConfig::first_party(vec![request.host().to_string()]).https_only(true);
        config.user_agent = USER_AGENT.to_string();
        config.connect_timeout = Some(timeout.min(Duration::from_secs(10)));
        config.request_timeout = timeout;
        config.response_timeout = Some(timeout);
        config.recv_body_timeout = Some(timeout);
        config.max_redirects = 0;
        config.max_response_bytes = MAX_REPLY_BYTES;
        config.retry = RetryPolicy::none();
        config.redact_values = vec![request.token().to_string()];

        let client = Client::try_new(config).map_err(|e| map_error(&e))?;
        let scope = CredentialScope::parse(&format!("https://{}", request.host()))
            .ok_or(AliasError::ForgedTarget)?;
        let credential = request.credential_value();
        let mut http = HttpRequest::new(request.method(), request.url())
            .secret_header(request.credential_header(), credential.as_str())
            .redact_value(request.token())
            .timeout(timeout)
            .deadline(timeout)
            .retry(RetryPolicy::none())
            .max_response_bytes(MAX_REPLY_BYTES)
            .credential_scope(scope)
            .approved_redirect_origins(ApprovedOrigins::new());
        for (name, value) in request.headers() {
            http = http.header(*name, *value);
        }
        if let Some(body) = request.body() {
            http = http
                .header("Content-Type", "application/json")
                .body(body.to_vec());
        }
        let response = client.send_any(&http).map_err(|e| map_error(&e))?;
        let ok = (200..300).contains(&response.status);
        Ok(RawReply {
            status: response.status,
            body: if ok { response.body } else { Vec::new() },
        })
    }
}
