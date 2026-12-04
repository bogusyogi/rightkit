//! One error type. Every message is fixed text: nothing an agent sent, nothing a service
//! answered and no secret is ever copied into an error.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConnectorError {
    #[error("unknown connector")]
    UnknownConnector,
    #[error("unknown action")]
    UnknownAction,
    /// The reason is a fixed phrase naming the rule that refused the definition.
    #[error("invalid definition: {0}")]
    InvalidDefinition(&'static str),
    #[error("parameter `{name}` is missing")]
    MissingParam { name: String },
    /// `name` is sanitised: only ASCII letters, digits and `_` survive, at most 40 characters.
    #[error("parameter `{name}` is not declared by the action")]
    UnknownParam { name: String },
    #[error("parameter `{name}` refused: {reason}")]
    InvalidParam { name: String, reason: &'static str },
    #[error("the request body is too large")]
    RequestTooLarge,
    /// Too short to redact by value, or not printable ASCII (a header cannot carry it safely).
    #[error("the credential cannot be used in a header")]
    SecretUnusable,
    #[error("the credential is not available")]
    SecretUnavailable,
    /// The assembled URL failed its own host, path and character check.
    #[error("the request failed its own target check")]
    ForgedTarget,
    #[error("the call is not authorised")]
    NotAuthorized,
    #[error("the service answered with status {status}")]
    Upstream { status: u16 },
    #[error("the service redirected the call; redirects are never followed")]
    RedirectRefused,
    #[error("the call timed out")]
    Timeout,
    #[error("the destination is not permitted")]
    AddressDenied,
    #[error("the call failed in transport")]
    Transport,
    #[error("the response exceeded its size bound")]
    ResponseTooLarge,
    #[error("the response was refused: {0}")]
    ResponseRejected(&'static str),
}

/// A name taken from agent input, made safe to print.
pub(crate) fn safe_name(raw: &str) -> String {
    raw.chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '?'
            }
        })
        .collect()
}
