//! Errors at the boundary. The text is `code: message`, the form `web/src/crypto/wasm.ts` parses. Every message is a
//! fixed string: no variant carries a password, a key, an item field or any vault content, so a message is safe to show.
#![deny(unsafe_code)]

use rightkit_password_vault::Error as VaultError;
use rightkit_vault_sync::recovery::{find_code, FindCodeError};
use zeroize::Zeroizing;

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
    /// The folder of a synced vault keeps its name.
    FolderSynced,
    /// No recovery code is in the text given.
    RecoveryCodeMissing,
    /// The text given holds two or more different recovery codes.
    RecoveryCodesDiffer,
    /// A value of an item does not fit its field (`Core::refused_field` names it).
    FieldInvalid,
    /// A backup is restored only where there is no vault.
    VaultExists,
    /// The file is not a backup of this app, or it was altered.
    BackupInvalid,
    /// The master password has to be typed for this.
    PasswordRequired,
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
            Code::FolderSynced => "folder_synced",
            Code::RecoveryCodeMissing => "recovery_code_missing",
            Code::RecoveryCodesDiffer => "recovery_codes_differ",
            Code::FieldInvalid => "field_invalid",
            Code::VaultExists => "vault_exists",
            Code::BackupInvalid => "backup_invalid",
            Code::PasswordRequired => "password_required",
        }
    }
}

/// A refusal with a stable code and a fixed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreError {
    code: Code,
    message: &'static str,
    /// A finer code than `code`, where the page tells sentences of one kind apart (`View::error_code`).
    reason: Option<&'static str>,
}

impl CoreError {
    pub const fn new(code: Code, message: &'static str) -> CoreError {
        CoreError {
            code,
            message,
            reason: None,
        }
    }

    pub(crate) const fn because(mut self, reason: &'static str) -> CoreError {
        self.reason = Some(reason);
        self
    }

    pub(crate) const fn reason(&self) -> Option<&'static str> {
        self.reason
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

/// Longer than any code with its separators: a text of more than this was pasted, not typed.
const TYPED_CODE_CHARS: usize = 80;

/// The one recovery code in what the person typed or pasted. The text is in neither refusal.
pub(crate) fn pasted_code(text: &str) -> Result<Zeroizing<String>> {
    let typed = text.trim().chars().count() <= TYPED_CODE_CHARS;
    find_code(text).map_err(|refusal| match refusal {
        FindCodeError::Missing if typed => {
            CoreError::new(Code::RecoveryInvalid, "That recovery code is not valid.")
        }
        FindCodeError::Missing => CoreError::new(
            Code::RecoveryCodeMissing,
            "No recovery code was found in that text.",
        ),
        FindCodeError::Several => CoreError::new(
            Code::RecoveryCodesDiffer,
            "That text holds more than one recovery code. Give only one.",
        ),
    })
}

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

#[cfg(test)]
mod pasted_code_tests {
    use super::*;

    #[test]
    fn a_mistyped_code_and_a_text_without_one_are_told_apart() {
        let refused = |text: &str| pasted_code(text).map(|_| ()).map_err(|e| e.code());
        assert_eq!(refused("RPR1-0123-4567"), Err(Code::RecoveryInvalid));
        let sheet = "Recovery sheet. ".repeat(10);
        assert_eq!(refused(&sheet), Err(Code::RecoveryCodeMissing));
    }
}
