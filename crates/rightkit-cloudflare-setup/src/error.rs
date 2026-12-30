//! Typed errors for Cloudflare setup operations.
//!
//! Error values never embed OAuth tokens, API tokens, or Worker secret values.

use std::fmt;

#[cfg(not(target_arch = "wasm32"))]
use rightkit_http::HttpError;
#[cfg(not(target_arch = "wasm32"))]
use rightkit_oauth::OAuthError;

/// Error returned by Cloudflare setup operations.
#[derive(Debug)]
#[non_exhaustive]
pub enum SetupError {
    /// Caller supplied an invalid configuration, resource name, account ID, or plan.
    InvalidConfig(String),
    /// A Worker bundle failed SHA-256 integrity or structure validation before upload.
    BundleIntegrity(String),
    /// OAuth sign-in, token refresh, or credential resolution failed.
    #[cfg(not(target_arch = "wasm32"))]
    OAuth(OAuthError),
    /// Underlying HTTP transport or address-policy failure.
    #[cfg(not(target_arch = "wasm32"))]
    Http(HttpError),
    /// The host that makes the calls for `apply_over` failed or answered out of order.
    Transport(String),
    /// The Cloudflare API rejected the request.
    Api {
        operation: String,
        status: u16,
        code: Option<i64>,
        message: String,
    },
    /// The Cloudflare sign-in or bearer token was rejected as expired or invalid (HTTP 401).
    Unauthorized {
        operation: String,
        status: u16,
        code: Option<i64>,
        message: String,
    },
    /// The sign-in is valid but lacks permission for the requested operation (HTTP 403).
    MissingPermission {
        operation: String,
        status: u16,
        code: Option<i64>,
        message: String,
    },
    /// The requested operation would require moving to a paid Cloudflare plan or exceeded free-plan limits.
    PaidPlanRequired { operation: String, message: String },
    /// A Worker with the target name already exists and does not carry the required ownership tag.
    ForeignWorker {
        worker_name: String,
        expected_tag: String,
    },
    /// A D1 database or R2 bucket already exists without proof of ownership (tag or binding on a tagged Worker).
    ForeignResource { kind: &'static str, name: String },
    /// The Cloudflare account has not registered a `workers.dev` subdomain yet.
    NoWorkersSubdomain,
    /// The user belongs to multiple Cloudflare accounts and no `account_id` was selected.
    MultipleAccounts { accounts: Vec<(String, String)> },
    /// A newly created TURN key failed live credential verification; Worker secrets and old key were not replaced.
    TurnVerificationFailed { message: String },
    /// OS credential store read or write failure (never carries secret bytes).
    CredentialStore(String),
    /// Local filesystem I/O failure when loading prebuilt Worker files.
    Io(String),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "transport error: {msg}"),
            Self::InvalidConfig(msg) => write!(f, "invalid Cloudflare setup config: {msg}"),
            Self::BundleIntegrity(msg) => write!(f, "Worker bundle integrity check failed: {msg}"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::OAuth(err) => write!(f, "Cloudflare OAuth error: {err}"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Http(err) => write!(f, "HTTP error: {err}"),
            Self::Api {
                operation,
                status,
                code,
                message,
            } => match code {
                Some(c) => write!(
                    f,
                    "Cloudflare API error during {operation} (HTTP {status}, code {c}): {message}"
                ),
                None => write!(
                    f,
                    "Cloudflare API error during {operation} (HTTP {status}): {message}"
                ),
            },
            Self::Unauthorized {
                operation,
                status,
                code,
                message,
            } => match code {
                Some(c) => write!(
                    f,
                    "Cloudflare sign-in is expired or invalid during {operation} (HTTP {status}, code {c}): {message}"
                ),
                None => write!(
                    f,
                    "Cloudflare sign-in is expired or invalid during {operation} (HTTP {status}): {message}"
                ),
            },
            Self::MissingPermission {
                operation,
                status,
                code,
                message,
            } => match code {
                Some(c) => write!(
                    f,
                    "Cloudflare sign-in lacks permission for {operation} (HTTP {status}, code {c}): {message}"
                ),
                None => write!(
                    f,
                    "Cloudflare sign-in lacks permission for {operation} (HTTP {status}): {message}"
                ),
            },
            Self::PaidPlanRequired { operation, message } => write!(
                f,
                "stopped before moving to a paid Cloudflare plan during {operation}: {message}"
            ),
            Self::ForeignWorker {
                worker_name,
                expected_tag,
            } => write!(
                f,
                "refusing to modify existing Worker \"{worker_name}\": missing required ownership tag \"{expected_tag}\""
            ),
            Self::ForeignResource { kind, name } => write!(
                f,
                "refusing to use existing Cloudflare {kind} \"{name}\": no proof of ownership (not tagged and not bound to a tagged Worker)"
            ),
            Self::NoWorkersSubdomain => f.write_str(
                "Cloudflare account has no workers.dev subdomain yet; claim one in the Cloudflare dashboard under Workers & Pages and retry",
            ),
            Self::MultipleAccounts { accounts } => write!(
                f,
                "Cloudflare sign-in has {} accounts; select an account_id explicitly before running setup",
                accounts.len()
            ),
            Self::TurnVerificationFailed { message } => {
                write!(f, "new TURN key verification failed: {message}")
            }
            Self::CredentialStore(msg) => write!(f, "credential store error: {msg}"),
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
        }
    }
}

impl std::error::Error for SetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::OAuth(err) => Some(err),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Http(err) => Some(err),
            _ => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<OAuthError> for SetupError {
    fn from(value: OAuthError) -> Self {
        Self::OAuth(value)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<HttpError> for SetupError {
    fn from(value: HttpError) -> Self {
        Self::Http(value)
    }
}
