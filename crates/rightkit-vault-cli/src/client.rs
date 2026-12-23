//! The owner's calls over `rightkit-password-vault`'s verified broker connection (feature `client`), and what
//! each way an owner request can fail means in the CLI output contract.

use crate::inject::InjectError;
use crate::owner::{Engine, EngineError, OwnerError};
use crate::run::RunError;
use rightkit_password_vault::client::{Status, VaultClient};
use serde_json::Value;

impl Engine for VaultClient {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.owner_call(method, params)
            .map_err(|(status, code)| EngineError {
                code: code.to_owned(),
                exit_code: status.exit_code(),
            })
    }
}

/// The status and code a failure is reported with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub status: Status,
    pub code: String,
}

fn failure(status: Status, code: &str) -> Failure {
    Failure {
        status,
        code: code.to_owned(),
    }
}

/// How an owner request that ended without values is reported.
pub fn owner_failure(error: &OwnerError) -> Failure {
    match error {
        OwnerError::Engine(error) => failure(
            Status::from_exit_code(error.exit_code).unwrap_or(Status::TransportFailure),
            &error.code,
        ),
        OwnerError::Denied => failure(Status::Denied, "denied"),
        OwnerError::Expired => failure(Status::Expired, "expired"),
        OwnerError::Cancelled => failure(Status::Expired, "cancelled"),
        OwnerError::ProgramNotFound => failure(Status::InvalidRequest, "program_not_found"),
        OwnerError::Spawn(_) => failure(Status::InvalidRequest, "program_not_started"),
        OwnerError::Malformed | OwnerError::CountMismatch => {
            failure(Status::TransportFailure, "host_error")
        }
    }
}

/// How an inject that did not finish is reported. `Err` hands back the refusal of the caller's `connect`.
pub fn inject_failure<E>(error: InjectError<E>) -> Result<Failure, E> {
    Ok(match error {
        InjectError::Unreadable => failure(Status::InvalidRequest, "file_not_read"),
        InjectError::Template(_) => failure(Status::InvalidRequest, "invalid"),
        InjectError::FileExists => failure(Status::InvalidRequest, "file_exists"),
        InjectError::NotWritten => failure(Status::InvalidRequest, "file_not_written"),
        InjectError::Connect(refusal) => return Err(refusal),
        InjectError::Owner(error) => owner_failure(&error),
    })
}

/// How a run that did not start is reported. `Err` hands back the refusal of the caller's `connect`.
pub fn run_failure<E>(error: RunError<E>) -> Result<Failure, E> {
    Ok(match error {
        RunError::Unreadable => failure(Status::InvalidRequest, "file_not_read"),
        RunError::Profile(_) => failure(Status::InvalidRequest, "invalid"),
        RunError::Connect(refusal) => return Err(refusal),
        RunError::Owner(error) => owner_failure(&error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_owner_outcome_has_one_status_and_code() {
        let table = [
            (OwnerError::Denied, Status::Denied, "denied"),
            (OwnerError::Expired, Status::Expired, "expired"),
            (OwnerError::Cancelled, Status::Expired, "cancelled"),
            (
                OwnerError::ProgramNotFound,
                Status::InvalidRequest,
                "program_not_found",
            ),
            (
                OwnerError::Spawn(std::io::ErrorKind::PermissionDenied),
                Status::InvalidRequest,
                "program_not_started",
            ),
            (
                OwnerError::Malformed,
                Status::TransportFailure,
                "host_error",
            ),
            (
                OwnerError::CountMismatch,
                Status::TransportFailure,
                "host_error",
            ),
        ];
        for (error, status, code) in table {
            assert_eq!(owner_failure(&error), failure(status, code));
        }
    }

    #[test]
    fn an_engine_refusal_keeps_its_code_and_an_unknown_exit_code_is_a_transport_failure() {
        let engine = |exit_code| {
            owner_failure(&OwnerError::Engine(EngineError {
                code: "locked".to_owned(),
                exit_code,
            }))
        };
        assert_eq!(engine(12), failure(Status::Unavailable, "locked"));
        assert_eq!(engine(1), failure(Status::TransportFailure, "locked"));
    }

    #[test]
    fn each_run_failure_has_one_status_and_code() {
        assert_eq!(
            run_failure::<u8>(RunError::Unreadable),
            Ok(failure(Status::InvalidRequest, "file_not_read"))
        );
        assert_eq!(
            run_failure::<u8>(RunError::Profile(crate::envfile::EnvError::TooLarge)),
            Ok(failure(Status::InvalidRequest, "invalid"))
        );
        assert_eq!(
            run_failure::<u8>(RunError::Owner(OwnerError::Denied)),
            Ok(failure(Status::Denied, "denied"))
        );
        assert_eq!(run_failure(RunError::Connect(7)), Err(7));
    }

    #[test]
    fn a_refused_connection_stays_the_callers_own() {
        assert_eq!(inject_failure(InjectError::Connect(7)), Err(7));
        assert_eq!(
            inject_failure::<u8>(InjectError::FileExists),
            Ok(failure(Status::InvalidRequest, "file_exists"))
        );
    }
}
