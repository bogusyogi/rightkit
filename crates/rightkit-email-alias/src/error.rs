//! One error type. Every message is fixed text: nothing a caller passed, nothing a provider
//! answered, and no token is ever copied into an error.

use thiserror::Error;

/// Why an alias call was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AliasError {
    /// The token is outside 8 to 4096 bytes, or holds a byte that cannot travel in a header.
    #[error("the token cannot be used in a header")]
    TokenUnusable,
    /// The domain is not a plain DNS name of two or more labels with a letter in the last one.
    #[error("the domain is refused")]
    InvalidDomain,
    /// The note is longer than 200 bytes or holds a character other than printable ASCII or space.
    #[error("the note is refused")]
    InvalidNote,
    /// The alias id is not in the shape its provider uses, or belongs to another provider.
    #[error("the alias id is refused")]
    InvalidAliasId,
    /// A request could not be encoded as JSON.
    #[error("the request could not be encoded")]
    Encoding,
    /// The assembled request failed its own host, path and query check.
    #[error("the request failed its own target check")]
    ForgedTarget,
    /// The provider answered 401 or 403: the token is not accepted.
    #[error("the provider rejected the token")]
    TokenRejected,
    /// The provider answered 429.
    #[error("the provider is rate limiting this token; try again later")]
    RateLimited,
    /// The provider answered a status that the operation does not accept.
    #[error("the provider answered with status {status}")]
    Upstream {
        /// The HTTP status the provider sent.
        status: u16,
    },
    /// The provider answered with a redirect, which is never followed.
    #[error("the provider redirected the call; redirects are never followed")]
    RedirectRefused,
    /// The call did not finish within its time bound.
    #[error("the call timed out")]
    Timeout,
    /// The destination is not a permitted public HTTPS address.
    #[error("the destination is not permitted")]
    AddressDenied,
    /// The call failed in transport.
    #[error("the call failed in transport")]
    Transport,
    /// The reply exceeded its size bound.
    #[error("the reply exceeded its size bound")]
    ResponseTooLarge,
    /// The provider answered a create as successful, but its reply could not be read into an
    /// alias. The alias may exist at the provider, and this crate holds no id to remove it with:
    /// the owner must check the provider's account.
    #[error("the create was accepted but its reply could not be read; check the account")]
    CreatedUnconfirmed,
    /// The reply was refused for the stated reason. The reason is a fixed phrase.
    #[error("the reply was refused: {0}")]
    ResponseRejected(&'static str),
}
