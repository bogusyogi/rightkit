//! Request building, separate from sending.
//!
//! [`RequestPlan`] is the request without its credential: host, method, canonical path, query and
//! body. The policy decision is made on a plan. [`RequestPlan::bind`] adds the vault secret and
//! gives a [`PreparedRequest`], which can be inspected (final URL, redacted headers) or turned into
//! a `rightkit_http::Request`. Nothing here touches the network.

use std::fmt;
use std::time::Duration;

use rightkit_http::{ApprovedOrigins, CredentialScope, Request, RetryPolicy};
use rightkit_password_vault::SecretString;
use zeroize::Zeroizing;

use crate::action::{AuthHeader, HttpMethod, ResponseShape};
use crate::error::ConnectorError;
use crate::shape::{shape_response, RedactedResult};

pub const REDACTED: &str = "[redacted]";
/// A shorter credential cannot be redacted by value without erasing ordinary text.
pub const MIN_SECRET_LEN: usize = 8;
pub const MAX_SECRET_LEN: usize = 4096;

#[derive(Debug, Clone)]
pub struct RequestPlan {
    pub(crate) connector: String,
    pub(crate) action: String,
    pub(crate) method: HttpMethod,
    pub(crate) host: String,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) auth: AuthHeader,
    pub(crate) shape: ResponseShape,
    pub(crate) max_response_bytes: usize,
    pub(crate) timeout_secs: u64,
    pub(crate) owner_confirms_each_use: bool,
}

impl RequestPlan {
    pub fn connector(&self) -> &str {
        &self.connector
    }

    pub fn action(&self) -> &str {
        &self.action
    }

    pub fn method(&self) -> HttpMethod {
        self.method
    }

    /// The exact host. Never carries a port, userinfo or a scheme.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The canonical path, without query or fragment. This is what `policy::authorize` matches
    /// against a grant's path templates.
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }

    /// The fixed extra headers (no credential).
    pub fn fixed_headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub fn auth_header_name(&self) -> &str {
        &self.auth.header
    }

    pub fn max_response_bytes(&self) -> usize {
        self.max_response_bytes
    }

    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs
    }

    /// Does the owner confirm each use of this action? When it does, the gateway sends the request
    /// only if `PolicyContext::confirmed` holds this same request.
    pub fn owner_confirms_each_use(&self) -> bool {
        self.owner_confirms_each_use
    }

    /// Would both plans send the same request: connector, action, method, URL, headers and body?
    pub fn same_request(&self, other: &RequestPlan) -> bool {
        self.connector == other.connector
            && self.action == other.action
            && self.method == other.method
            && self.host == other.host
            && self.path == other.path
            && self.query == other.query
            && self.headers == other.headers
            && self.body == other.body
    }

    /// Does the request change state at the service (POST, PUT, PATCH, DELETE)?
    pub fn is_write(&self) -> bool {
        self.method.is_write()
    }

    /// The final URL: `https://<host><path>[?<query>]`.
    pub fn url(&self) -> String {
        if self.query.is_empty() {
            format!("https://{}{}", self.host, self.path)
        } else {
            format!("https://{}{}?{}", self.host, self.path, self.query)
        }
    }

    /// Lower the response bound to `cap` (a grant's `max_response_bytes`). Never raises it.
    pub fn with_response_cap(mut self, cap: u64) -> Self {
        let cap = usize::try_from(cap).unwrap_or(usize::MAX);
        self.max_response_bytes = self.max_response_bytes.min(cap);
        self
    }

    /// The assembled URL must be exactly this plan's host and path, and carry nothing that could
    /// change the destination. A second, independent check of what `ActionSpec::plan` built.
    pub(crate) fn self_check(&self) -> Result<(), ConnectorError> {
        let url = self.url();
        if url.bytes().any(|b| {
            !(0x21..0x7f).contains(&b) || matches!(b, b'\\' | b'#' | b'@' | b'"' | b'<' | b'>')
        }) {
            return Err(ConnectorError::ForgedTarget);
        }
        let prefix = format!("https://{}/", self.host);
        let rest = url
            .strip_prefix(prefix.as_str())
            .ok_or(ConnectorError::ForgedTarget)?;
        let (path_part, query_part) = match rest.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (rest, None),
        };
        if format!("/{path_part}") != self.path {
            return Err(ConnectorError::ForgedTarget);
        }
        if let Some(q) = query_part {
            if q.contains('?') {
                return Err(ConnectorError::ForgedTarget);
            }
        }
        Ok(())
    }

    /// Add the secret. It is refused when it is too short to redact, or is not printable ASCII
    /// without spaces (a header could not carry it, and CR or LF would split the header block).
    pub fn bind(&self, secret: &SecretString) -> Result<PreparedRequest, ConnectorError> {
        let s = secret.expose();
        if s.len() < MIN_SECRET_LEN
            || s.len() > MAX_SECRET_LEN
            || !s.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(ConnectorError::SecretUnusable);
        }
        self.self_check()?;
        Ok(PreparedRequest {
            plan: self.clone(),
            secret: Zeroizing::new(s.to_string()),
        })
    }

    /// Shape a response to this plan, offline. `status` must be 2xx. Used by `Connector::execute`
    /// and by anything that wants to check redaction without a network.
    pub fn shape_response(
        &self,
        secret: &SecretString,
        status: u16,
        body: &[u8],
    ) -> Result<RedactedResult, ConnectorError> {
        if (300..400).contains(&status) {
            return Err(ConnectorError::RedirectRefused);
        }
        if !(200..300).contains(&status) {
            return Err(ConnectorError::Upstream { status });
        }
        if body.len() > self.max_response_bytes {
            return Err(ConnectorError::ResponseTooLarge);
        }
        shape_response(&self.shape, status, body, secret.expose())
    }
}

/// A plan with the secret bound in. Debug and `redacted_headers` never show it.
pub struct PreparedRequest {
    plan: RequestPlan,
    secret: Zeroizing<String>,
}

impl PreparedRequest {
    pub fn plan(&self) -> &RequestPlan {
        &self.plan
    }

    pub fn method(&self) -> HttpMethod {
        self.plan.method
    }

    pub fn host(&self) -> &str {
        &self.plan.host
    }

    pub fn path(&self) -> &str {
        &self.plan.path
    }

    pub fn url(&self) -> String {
        self.plan.url()
    }

    pub fn body(&self) -> Option<&[u8]> {
        self.plan.body()
    }

    pub(crate) fn secret_text(&self) -> &str {
        self.secret.as_str()
    }

    /// Every header that will be sent, with the credential's value replaced by `[redacted]`.
    pub fn redacted_headers(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.plan.headers.clone();
        if self.plan.body.is_some() {
            out.push(("Content-Type".to_string(), "application/json".to_string()));
        }
        out.push((self.plan.auth.header.clone(), REDACTED.to_string()));
        out
    }

    /// The request for `rightkit-http`: the secret is in the declared auth header only, registered
    /// for redaction, with no retry, no redirect to another origin and a credential scope of this
    /// host alone.
    pub fn http_request(&self) -> Result<Request, ConnectorError> {
        let timeout = Duration::from_secs(self.plan.timeout_secs);
        let mut req = Request::new(self.plan.method.to_client(), self.plan.url());
        for (k, v) in &self.plan.headers {
            req = req.header(k.clone(), v.clone());
        }
        if let Some(body) = &self.plan.body {
            req = req
                .header("Content-Type", "application/json")
                .body(body.clone());
        }
        let auth_value =
            Zeroizing::new(format!("{}{}", self.plan.auth.prefix, self.secret.as_str()));
        req = req
            .secret_header(self.plan.auth.header.clone(), auth_value.as_str())
            .redact_value(self.secret.as_str());
        let scope = CredentialScope::parse(&format!("https://{}", self.plan.host))
            .ok_or(ConnectorError::ForgedTarget)?;
        Ok(req
            .timeout(timeout)
            .deadline(timeout)
            .retry(RetryPolicy::none())
            .max_response_bytes(self.plan.max_response_bytes)
            .credential_scope(scope)
            .approved_redirect_origins(ApprovedOrigins::new()))
    }
}

impl fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedRequest")
            .field("method", &self.plan.method)
            .field("url", &self.plan.url())
            .field("headers", &self.redacted_headers())
            .field("body_len", &self.plan.body.as_ref().map(Vec::len))
            .finish()
    }
}
