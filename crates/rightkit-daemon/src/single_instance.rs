//! One running copy of a service per user: take its spawn claim, or say who holds it.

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
