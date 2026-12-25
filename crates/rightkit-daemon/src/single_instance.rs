//! One running copy of a service per user: take its spawn claim, or say who holds it.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::{read_record, SpawnClaim, SpawnClaimError, Suite};

pub enum SingleInstance {
    /// This process is the copy. Keep the claim for as long as it runs.
    Owned(SpawnClaim),
    /// Another process holds it; `pid` is what its published record says, when there is one.
    Held {
        pid: Option<u32>,
    },
    Failed(std::io::Error),
}

pub fn claim_single(suite: &Suite, service: &str) -> SingleInstance {
    match SpawnClaim::acquire(suite, service) {
        Ok(claim) => SingleInstance::Owned(claim),
        Err(SpawnClaimError::AlreadyHeld(_)) => SingleInstance::Held {
            pid: read_record(suite, service).map(|record| record.pid),
        },
        Err(SpawnClaimError::Io(error)) => SingleInstance::Failed(error),
    }
}

/// Whether this process is the copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Owned,
    Taken,
    Unavailable,
}

/// The application's wording for a claim it did not get; the detail is appended.
#[derive(Clone, Copy)]
pub struct ClaimWording {
    pub held: &'static str,
    pub failed: &'static str,
}

/// The process-wide claim: decided once and held for as long as the process runs.
#[derive(Default)]
pub struct ProcessClaim {
    outcome: OnceLock<(Claim, Option<String>)>,
    held: OnceLock<SpawnClaim>,
}

impl ProcessClaim {
    pub const fn new() -> Self {
        Self {
            outcome: OnceLock::new(),
            held: OnceLock::new(),
        }
    }

    /// A service folder another principal owns is moved aside before the claim; `repaired` hears
    /// `Ok(Some(where it went))` or the error that kept it in place. A platform without sockets or
    /// pipes always owns the claim.
    pub fn claim(
        &self,
        suite: impl FnOnce() -> Result<Suite, String>,
        service: &str,
        wording: ClaimWording,
        repaired: impl FnOnce(std::io::Result<Option<PathBuf>>),
    ) -> Claim {
        self.outcome
            .get_or_init(|| self.decide(suite, service, wording, repaired))
            .0
    }

    pub fn error(&self) -> Option<String> {
        self.outcome.get().and_then(|outcome| outcome.1.clone())
    }

    fn decide(
        &self,
        suite: impl FnOnce() -> Result<Suite, String>,
        service: &str,
        wording: ClaimWording,
        repaired: impl FnOnce(std::io::Result<Option<PathBuf>>),
    ) -> (Claim, Option<String>) {
        if !cfg!(any(unix, windows)) {
            return (Claim::Owned, None);
        }
        let failed = |error: String| {
            (
                Claim::Unavailable,
                Some(format!("{}: {error}", wording.failed)),
            )
        };
        let suite = match suite() {
            Ok(suite) => suite,
            Err(error) => return failed(error),
        };
        let service_dir = suite.service_dir(service);
        if service_dir.exists() {
            repaired(rightkit_fs::private_cached::ensure_private_dir_repairing(
                &service_dir,
            ));
        }
        match claim_single(&suite, service) {
            SingleInstance::Owned(claim) => {
                self.held.get_or_init(|| claim);
                (Claim::Owned, None)
            }
            SingleInstance::Held { pid } => {
                let detail = pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default();
                (Claim::Taken, Some(format!("{}{detail}", wording.held)))
            }
            SingleInstance::Failed(error) => failed(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_claim_is_held_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().expect("dir");
        let suite = Suite::at(dir.path().to_path_buf()).expect("suite");
        let SingleInstance::Owned(first) = claim_single(&suite, "svc") else {
            panic!("first claim");
        };
        assert!(matches!(
            claim_single(&suite, "svc"),
            SingleInstance::Held { pid: None }
        ));
        drop(first);
        assert!(matches!(
            claim_single(&suite, "svc"),
            SingleInstance::Owned(_)
        ));
    }
}
