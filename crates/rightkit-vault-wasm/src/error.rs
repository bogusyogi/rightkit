//! Errors at the boundary. The text is `code: message`, the form `web/src/crypto/wasm.ts` parses. Every message is a
//! fixed string: no variant carries a password, a key, an item field or any vault content, so a message is safe to show.
#![deny(unsafe_code)]

use rightkit_password_vault::Error as VaultError;

/// The codes of `CoreErrorCode` in `web/src/crypto/wasm.ts` and of `EnrollErrorCode` in `web/src/enroll/messages.ts` that
/// this crate can raise. (`abi` is raised by the web side.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    UnlockFailed,
    KdfOutOfRange,
    KdfUnsupported,
    Format,
    Locked,
    Unknown,
    Invalid,
    Conflict,
    Memory,
    Internal,
    PairMismatch,
    PairBurned,
    PairOrder,
    RosterInvalid,
    BundleInvalid,
    Rollback,
    RecoveryInvalid,
    StalePrf,
    Unsupported,
    /// The server could not be reached or refused; nothing is lost and the call can be repeated.
    Sync,
    /// The account service did not accept the sign-in.
    SignIn,
    /// Too many attempts; wait.
    Throttled,
    /// A held step ran out of time or was taken out of order.
    Expired,
}

impl Code {
    pub const fn as_str(self) -> &'static str {
        match self {
            Code::UnlockFailed => "unlock_failed",
            Code::KdfOutOfRange => "kdf_out_of_range",
            Code::KdfUnsupported => "kdf_unsupported",
            Code::Format => "format",
            Code::Locked => "locked",
            Code::Unknown => "unknown",
            Code::Invalid => "invalid",
            Code::Conflict => "conflict",
            Code::Memory => "memory",
            Code::Internal => "internal",
            Code::PairMismatch => "pair_mismatch",
            Code::PairBurned => "pair_burned",
            Code::PairOrder => "pair_order",
            Code::RosterInvalid => "roster_invalid",
            Code::BundleInvalid => "bundle_invalid",
            Code::Rollback => "rollback",
            Code::RecoveryInvalid => "recovery_invalid",
            Code::StalePrf => "stale_prf",
            Code::Unsupported => "unsupported",
            Code::Sync => "sync",
            Code::SignIn => "sign_in",
            Code::Throttled => "throttled",
            Code::Expired => "expired",
        }
    }
}

/// A refusal with a stable code and a fixed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreError {
    code: Code,
    message: &'static str,
}

impl CoreError {
    pub const fn new(code: Code, message: &'static str) -> CoreError {
        CoreError { code, message }
    }

    pub const fn code(&self) -> Code {
        self.code
    }

    pub const fn message(&self) -> &'static str {
        self.message
    }

    pub(crate) fn invalid(message: &'static str) -> CoreError {
        CoreError::new(Code::Invalid, message)
    }

    pub(crate) fn format(message: &'static str) -> CoreError {
        CoreError::new(Code::Format, message)
    }

    pub(crate) fn internal() -> CoreError {
        CoreError::new(Code::Internal, "The vault core could not complete that.")
    }

    pub(crate) fn locked() -> CoreError {
        CoreError::new(Code::Locked, "The vault is locked.")
    }

    pub(crate) fn unlock_failed() -> CoreError {
        CoreError::new(
            Code::UnlockFailed,
            "The password is wrong, or the vault was altered.",
        )
    }

    pub(crate) fn pair_order(message: &'static str) -> CoreError {
        CoreError::new(Code::PairOrder, message)
    }

    pub(crate) fn roster_invalid(message: &'static str) -> CoreError {
        CoreError::new(Code::RosterInvalid, message)
    }

    /// Whether the vault may have changed in memory before this error was raised, so memory could differ from storage.
    pub(crate) fn may_leave_changes(&self) -> bool {
        matches!(self.code, Code::Format | Code::Internal | Code::Memory)
    }
}

impl core::fmt::Display for CoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for CoreError {}

pub type Result<T> = core::result::Result<T, CoreError>;

/// The vault's error as a boundary error. The vault's own messages are fixed strings and carry no content.
pub(crate) fn from_vault(error: VaultError) -> CoreError {
    match error {
        VaultError::UnlockFailed => CoreError::unlock_failed(),
        VaultError::Locked => CoreError::locked(),
        VaultError::Format(reason) => {
            if reason.contains("key derivation parameters") {
                CoreError::new(Code::KdfOutOfRange, reason)
            } else {
                CoreError::new(Code::Format, reason)
            }
        }
        VaultError::Authentication => CoreError::format("A vault record failed authentication."),
        VaultError::Unknown(_) => {
            CoreError::new(Code::Unknown, "No such item, collection or field.")
        }
        VaultError::Invalid { reason, .. } => {
            if reason.contains("conflicting") {
                CoreError::new(Code::Conflict, reason)
            } else {
                CoreError::invalid(reason)
            }
        }
        VaultError::Conflict => {
            CoreError::new(Code::Conflict, "The item was changed since it was read.")
        }
        VaultError::Random
        | VaultError::AlreadyExists
        | VaultError::NotFound
        | VaultError::Io(_) => CoreError::internal(),
    }
}
