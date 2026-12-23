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
