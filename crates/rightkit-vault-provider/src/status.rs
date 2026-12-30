//! The status a refusal reports to a C ABI or any other caller that wants numbers. The numbers are part of an ABI: a value is
//! never renumbered or reused. `0` is success; everything else is a refusal or a failure and no output was produced.
//! No status ever carries a value from the vault.

use rightkit_passkeys::PasskeyError;
use rightkit_password_vault::Error as VaultError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Status {
    Ok = 0,
    /// A value that is not well formed, or an argument that is out of bounds.
    InvalidArgument = 1,
    /// There is no vault file at the path.
    NotFound = 2,
    /// The root key does not open this vault, or the file was altered. Never told apart.
    UnlockFailed = 3,
    /// The session is not unlocked.
    Locked = 4,
    /// The file is not a vault this build reads, or a sealed record failed authentication.
    VaultFormat = 5,
    /// There is no such item, it is not a login, or it holds no password.
    NoRecord = 6,
    /// The saved origins of the item do not include the requested service exactly.
    OriginMismatch = 7,
    /// The item's user name is not the user name the identity named.
    UserMismatch = 8,
    /// No passkey with that credential id for that relying party.
    NoCredential = 9,
    /// The passkey core refused: origin, relying party, app binding or user verification.
    Denied = 10,
    /// The credential is device-bound (its signature counter would move) and this copy cannot store the new count, so
    /// nothing is signed.
    CounterNotPersistable = 11,
    /// The caller did not pass proof that the person was verified for this request.
    NotVerified = 12,
    /// The vault or chooser index has an unrecovered rollback journal; open the owner app to finish recovery.
    RecoveryRequired = 13,
    /// The login changed, or is no longer the only one for that site and user name, since it was offered for an update.
    ItemChanged = 14,
    /// A bug, a failed random source or signing call.
    Internal = 99,
}

impl Status {
    pub const fn code(self) -> i32 {
        self as i32
    }

    /// The status of a stable refusal code (see `Failure`). An unknown code is `Internal`: never a guess at success.
    pub fn for_code(code: &str) -> Status {
        match code {
            "malformed"
            | "unsupported"
            | "invalid_user_handle"
            | "invalid_challenge"
            | "client_data_unavailable"
            | "invalid_record"
            | "unsupported_version" => Status::InvalidArgument,
            "no_vault" => Status::NotFound,
            "unlock_failed" => Status::UnlockFailed,
            "locked" => Status::Locked,
            "vault_format" => Status::VaultFormat,
            "not_found" => Status::NoRecord,
            "origin_mismatch" => Status::OriginMismatch,
            "user_mismatch" => Status::UserMismatch,
            "no_credential" => Status::NoCredential,
            "counter_not_persistable" => Status::CounterNotPersistable,
            "verification_required" => Status::NotVerified,
            "recovery_required" => Status::RecoveryRequired,
            "item_changed" => Status::ItemChanged,
            "caller_refused"
            | "origin_refused"
            | "app_not_bound"
            | "rp_id_required"
            | "user_presence_required"
            | "user_verification_required"
            | "unsupported_algorithm"
            | "credential_excluded"
            | "read_only" => Status::Denied,
            _ => Status::Internal,
        }
    }

    pub fn from_vault(error: &VaultError) -> Status {
        match error {
            VaultError::NotFound => Status::NotFound,
            VaultError::UnlockFailed => Status::UnlockFailed,
            VaultError::Locked => Status::Locked,
            VaultError::Format(_) | VaultError::Authentication => Status::VaultFormat,
            VaultError::Invalid { .. } => Status::InvalidArgument,
            VaultError::Unknown(_) => Status::NoRecord,
            other if other.needs_owner_recovery() => Status::RecoveryRequired,
            _ => Status::Internal,
        }
    }

    pub fn from_passkey(error: &PasskeyError) -> Status {
        match error {
            PasskeyError::NoCredential => Status::NoCredential,
            PasskeyError::Origin(_)
            | PasskeyError::AppNotBound
            | PasskeyError::RpIdRequired
            | PasskeyError::UserPresenceRequired
            | PasskeyError::UserVerificationRequired
            | PasskeyError::UnsupportedAlgorithm
            | PasskeyError::CredentialExcluded => Status::Denied,
            PasskeyError::InvalidUserHandle
            | PasskeyError::InvalidChallenge
            | PasskeyError::ClientDataUnavailable
            | PasskeyError::InvalidRecord(_)
            | PasskeyError::UnsupportedVersion(_) => Status::InvalidArgument,
            _ => Status::Internal,
        }
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "provider status {}", self.code())
    }
}

impl std::error::Error for Status {}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_codes_are_the_published_numbers() {
        assert_eq!(Status::Ok.code(), 0);
        assert_eq!(Status::InvalidArgument.code(), 1);
        assert_eq!(Status::NotFound.code(), 2);
        assert_eq!(Status::UnlockFailed.code(), 3);
        assert_eq!(Status::Locked.code(), 4);
        assert_eq!(Status::VaultFormat.code(), 5);
        assert_eq!(Status::NoRecord.code(), 6);
        assert_eq!(Status::OriginMismatch.code(), 7);
        assert_eq!(Status::UserMismatch.code(), 8);
        assert_eq!(Status::NoCredential.code(), 9);
        assert_eq!(Status::Denied.code(), 10);
        assert_eq!(Status::CounterNotPersistable.code(), 11);
        assert_eq!(Status::NotVerified.code(), 12);
        assert_eq!(Status::RecoveryRequired.code(), 13);
        assert_eq!(Status::Internal.code(), 99);
    }

    #[test]
    fn owner_recovery_required_has_its_own_status_and_code() {
        assert_eq!(
            Status::for_code("recovery_required"),
            Status::RecoveryRequired
        );
        assert_eq!(
            Status::from_vault(&VaultError::Io(
                rightkit_password_vault::RECOVERY_REQUIRED_REASON.into()
            )),
            Status::RecoveryRequired
        );
    }

    #[test]
    fn a_wrong_key_and_a_damaged_file_are_not_the_same_status_as_a_missing_file() {
        assert_eq!(Status::from_vault(&VaultError::NotFound), Status::NotFound);
        assert_eq!(
            Status::from_vault(&VaultError::UnlockFailed),
            Status::UnlockFailed
        );
        assert_eq!(
            Status::from_vault(&VaultError::Authentication),
            Status::VaultFormat
        );
    }

    #[test]
    fn an_unknown_code_is_never_a_success() -> TestResult {
        assert_eq!(Status::for_code("no_such_code"), Status::Internal);
        assert_ne!(Status::for_code("no_such_code").code(), Status::Ok.code());
        Ok(())
    }
}
