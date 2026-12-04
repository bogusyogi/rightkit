//! Errors. No variant carries a source value: a message names a line or a record and a fixed reason, never content.

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The input is larger than `Limits::max_bytes` (or a zip entry inflates past it).
    #[error("input is larger than the limit of {limit} bytes")]
    TooLarge { limit: usize },
    /// More rows than `Limits::max_items`.
    #[error("more than {limit} items; stopped at {at}")]
    TooManyItems { limit: usize, at: String },
    /// The input is not the format it was said to be. `at` names a line, a record or a path.
    #[error("{at}: {reason}")]
    Format { at: String, reason: String },
    /// The input is a real format of this crate that this version cannot read (an encrypted export, a KDBX file).
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// Sealing or opening the passphrase export failed. A wrong passphrase and an altered file are not told apart.
    #[error("the export could not be opened: wrong passphrase or altered file")]
    Open,
    /// A passphrase or parameter was refused before any work was done.
    #[error("invalid {what}: {reason}")]
    Invalid {
        what: &'static str,
        reason: &'static str,
    },
    /// The OS random source or the key derivation failed.
    #[error("crypto failure: {0}")]
    Crypto(&'static str),
    /// Reading the input file failed.
    #[error("input file: {0}")]
    Io(String),
    /// The vault refused an operation (locked, unknown item). The vault's messages carry no secrets.
    #[error("vault: {0}")]
    Vault(#[from] rightkit_password_vault::Error),
}

impl Error {
    pub(crate) fn format(at: impl Into<String>, reason: impl Into<String>) -> Error {
        Error::Format {
            at: at.into(),
            reason: reason.into(),
        }
    }
}
