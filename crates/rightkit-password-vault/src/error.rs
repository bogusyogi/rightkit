//! Errors. No variant carries key material or item content; messages are safe to log.

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An argument was rejected before any work was done.
    #[error("invalid {what}: {reason}")]
    Invalid {
        what: &'static str,
        reason: &'static str,
    },
    /// The password or the Secret Key is wrong, or what proves it (the header, the root key wrap) was altered. The
    /// three are deliberately indistinguishable. A key released by something else over an altered file answers this too.
    #[error("the vault could not be unlocked")]
    UnlockFailed,
    /// The operation needs an unlocked vault.
    #[error("the vault is locked")]
    Locked,
    /// A vault file already exists where a new one was asked for.
    #[error("a vault already exists at this path")]
    AlreadyExists,
    /// No vault file at the path.
    #[error("no vault at this path")]
    NotFound,
    /// The file is not a vault this version reads (unknown format, malformed, or out-of-range parameters).
    #[error("the vault file is not readable: {0}")]
    Format(&'static str),
    /// A sealed record failed authentication: it was altered, moved or belongs elsewhere.
    #[error("a vault record failed authentication")]
    Authentication,
    /// No item or collection with that id.
    #[error("no such {0}")]
    Unknown(&'static str),
    /// The item changed since the caller read it.
    #[error("the item was changed since it was read")]
    Conflict,
    /// The OS random source failed.
    #[error("random source failed")]
    Random,
    /// Reading or writing the vault file failed.
    #[error("vault file: {0}")]
    Io(String),
}

/// Reason carried by [`Error::Io`] when a read-only open encounters a hot SQLite rollback journal
/// that only the owner engine may recover.
pub const RECOVERY_REQUIRED_REASON: &str = "Open Ward to finish recovery";

impl Error {
    /// True when a read-only open refused a store with an unrecovered SQLite rollback journal.
    pub fn needs_owner_recovery(&self) -> bool {
        matches!(self, Error::Io(reason) if reason == RECOVERY_REQUIRED_REASON)
    }
}
