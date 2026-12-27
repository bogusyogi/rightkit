//! Error types for the portable `rightkit-sync-v2/1` server core.

use serde::Serialize;

/// Wire error envelope (`{"error":{"code","message"}}`) matching `packages/sync-worker/src/http.ts`.
#[derive(Debug, Serialize)]
pub(crate) struct WireErrorBody<'a> {
    pub(crate) error: WireErrorInner<'a>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WireErrorInner<'a> {
    pub(crate) code: &'a str,
    pub(crate) message: &'a str,
}

/// Errors returned by [`crate::SyncService`] and [`crate::SyncStore`].
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// Deterministic protocol/auth refusal mapped directly to an HTTP status and wire error code.
    #[error("{code}: {message}")]
    Refused {
        status: u16,
        code: &'static str,
        message: &'static str,
    },
    /// Underlying storage backend error (D1 or SQLite).
    #[error("sync server storage error: {0}")]
    Storage(String),
    /// JSON or wire encoding error.
    #[error("sync server encoding error: {0}")]
    Encoding(String),
    /// Stored state violates protocol invariants (broken chain, bad hex, sequence gap).
    #[error("sync server state is inconsistent")]
    Corrupt,
}

impl ServerError {
    pub(crate) const fn refused(status: u16, code: &'static str, message: &'static str) -> Self {
        Self::Refused {
            status,
            code,
            message,
        }
    }

    /// HTTP status code for this error.
    pub const fn status(&self) -> u16 {
        match self {
            Self::Refused { status, .. } => *status,
            Self::Storage(_) | Self::Encoding(_) | Self::Corrupt => 500,
        }
    }

    /// Machine-readable wire error code (content-free on internal errors).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Refused { code, .. } => code,
            Self::Corrupt => "log_corrupt",
            Self::Storage(_) | Self::Encoding(_) => "internal",
        }
    }

    /// Client-safe message (never leaks internal details or secrets).
    pub const fn client_message(&self) -> &'static str {
        match self {
            Self::Refused { message, .. } => message,
            Self::Corrupt => "stored sync state is inconsistent",
            Self::Storage(_) | Self::Encoding(_) => "internal error",
        }
    }
}

pub type Result<T> = core::result::Result<T, ServerError>;
