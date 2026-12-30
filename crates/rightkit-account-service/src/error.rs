use rightkit_vault_sync_server::ServerError;

/// Every refusal carries a stable code; no message holds a secret or a provider's reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub code: &'static str,
    pub message: &'static str,
    pub retry_after_s: Option<u64>,
}

pub type Result<T> = core::result::Result<T, Error>;

impl Error {
    pub const fn new(status: u16, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            retry_after_s: None,
        }
    }

    pub const fn bad_request() -> Self {
        Self::new(400, "bad_request", "the request is malformed")
    }

    pub const fn storage() -> Self {
        Self::new(503, "storage_error", "storage is unavailable")
    }

    pub const fn upstream() -> Self {
        Self::new(
            502,
            "upstream_error",
            "a provider did not answer as expected",
        )
    }

    pub const fn rate_limited(retry_after_s: u64) -> Self {
        Self {
            status: 429,
            code: "rate_limited",
            message: "too many attempts",
            retry_after_s: Some(retry_after_s),
        }
    }
}

impl From<ServerError> for Error {
    fn from(_: ServerError) -> Self {
        Self::storage()
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}
