//! The one error type of the library: a stable code a caller branches on, a fixed detail text that names a field or a rule,
//! never a value, and the status that code maps to. No secret, no key and no request content is ever put in either.

use rightkit_passkeys::PasskeyError;
use rightkit_password_vault::Error as VaultError;

use crate::status::Status;

/// Why an operation was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub detail: &'static str,
    pub status: Status,
}

impl Failure {
    /// A refusal whose status follows from its code (`Status::for_code`).
    pub fn new(code: &'static str, detail: &'static str) -> Failure {
        Failure {
            code,
            detail,
            status: Status::for_code(code),
        }
    }

    /// A refusal whose status is given. Used where one code covers two statuses by the cause (see `From<VaultError>`).
    pub fn with_status(code: &'static str, detail: &'static str, status: Status) -> Failure {
        Failure {
            code,
            detail,
            status,
        }
    }

    /// The request JSON or an argument is malformed or out of bounds.
    pub fn malformed(detail: &'static str) -> Failure {
        Failure::new("malformed", detail)
    }

    /// Well formed, but asks for something this library does not do.
    pub fn unsupported(detail: &'static str) -> Failure {
        Failure::new("unsupported", detail)
    }

    /// The calling app or origin is not one this library may answer.
    pub fn caller_refused(detail: &'static str) -> Failure {
        Failure::new("caller_refused", detail)
    }

    /// The vault side failed in a way that is not the caller's fault.
    pub fn internal(detail: &'static str) -> Failure {
        Failure::new("internal", detail)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}

impl std::error::Error for Failure {}

impl From<PasskeyError> for Failure {
    fn from(error: PasskeyError) -> Failure {
        let status = Status::from_passkey(&error);
        match error {
            // The matcher's own reason (`rp_id_mismatch`, `public_suffix`, `ip_literal`, ...) is a fixed name.
            PasskeyError::Origin(reason) => {
                Failure::with_status("origin_refused", reason.as_str(), status)
            }
            other => Failure::with_status(other.as_str(), "passkey core", status),
        }
    }
}

impl From<VaultError> for Failure {
    fn from(error: VaultError) -> Failure {
        let status = Status::from_vault(&error);
        let (code, detail) = match &error {
            // A wrong root key and an altered file are the same code; the status keeps the vault's own distinction.
            VaultError::UnlockFailed | VaultError::Authentication => {
                ("unlock_failed", "the vault did not open with this key")
            }
            VaultError::Locked => ("locked", "the vault is locked"),
            VaultError::NotFound => ("no_vault", "no vault file at this path"),
            VaultError::Format(_) => ("vault_format", "the vault file is not readable"),
            VaultError::Unknown(_) => ("not_found", "no such item"),
            VaultError::Invalid { .. } => ("malformed", "the vault refused an argument"),
            other if other.needs_owner_recovery() => (
                "recovery_required",
                rightkit_password_vault::RECOVERY_REQUIRED_REASON,
            ),
            _ => ("vault_error", "the vault refused the operation"),
        };
        Failure::with_status(code, detail, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_key_and_an_altered_file_answer_the_same_code() {
        let wrong = Failure::from(VaultError::UnlockFailed);
        let altered = Failure::from(VaultError::Authentication);
        assert_eq!(wrong.code, altered.code);
        assert_eq!(wrong.detail, altered.detail);
        assert_eq!(wrong.status, Status::UnlockFailed);
        assert_eq!(altered.status, Status::VaultFormat);
    }

    #[test]
    fn an_origin_refusal_keeps_the_matchers_name() {
        let failure = Failure::from(PasskeyError::Origin(
            rightkit_password_vault::Refusal::RpIdMismatch,
        ));
        assert_eq!(failure.code, "origin_refused");
        assert_eq!(failure.detail, "rp_id_mismatch");
        assert_eq!(failure.status, Status::Denied);
    }

    #[test]
    fn a_code_names_its_status() {
        assert_eq!(
            Failure::new("no_credential", "x").status,
            Status::NoCredential
        );
        assert_eq!(Failure::malformed("x").status, Status::InvalidArgument);
        assert_eq!(Failure::internal("x").status, Status::Internal);
    }

    #[test]
    fn owner_recovery_required_reports_recovery_status_and_message() {
        let failure = Failure::from(VaultError::Io(
            rightkit_password_vault::RECOVERY_REQUIRED_REASON.into(),
        ));
        assert_eq!(failure.code, "recovery_required");
        assert_eq!(
            failure.detail,
            rightkit_password_vault::RECOVERY_REQUIRED_REASON
        );
        assert_eq!(failure.status, Status::RecoveryRequired);
    }
}
