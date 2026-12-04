use thiserror::Error;

/// Why a breach lookup gave no answer. Fixed text: nothing about the password or the response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BreachError {
    /// The breach check is off or no checker is installed. No network code ran.
    #[error("breach check is disabled")]
    Disabled,
    #[error("breach range prefix is not 5 hex characters")]
    InvalidPrefix,
    #[error("breach service unreachable")]
    Network,
    #[error("breach service rate limited the request")]
    RateLimited,
    #[error("breach service returned an unusable response")]
    BadResponse,
}
