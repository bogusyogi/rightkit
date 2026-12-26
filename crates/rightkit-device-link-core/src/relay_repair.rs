//! A relay learned from a join that could not be saved yet: kept in memory, saved again until it
//! sticks, and recovered from the host's record after a restart.

use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::host_support::host_record_relay;
use crate::registry::PairedDevice;

/// Retries between two reports of the same failure.
const REPORT_EVERY: u32 = 12;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug)]
pub struct RelayRepair {
    pub relay: String,
    pub failures: u32,
    /// `join` or `registry`.
    pub source: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Retried {
    /// Nothing to save, or a failure not worth reporting.
    Quiet,
    Saved {
        failures: u32,
        source: &'static str,
    },
    Failed {
        error: String,
        failures: u32,
    },
}

/// Save the held relay with `keep`, without holding the lock while it writes.
pub fn retry(
    slot: &Mutex<Option<RelayRepair>>,
    keep: impl FnOnce(&str) -> Result<bool, String>,
) -> Retried {
    let Some(mut repair) = lock(slot).clone() else {
        return Retried::Quiet;
    };
    match keep(&repair.relay) {
        Ok(_) => {
            // Clear only the relay that was kept: a join may have held another one meanwhile.
            let mut held = lock(slot);
            if held.as_ref().is_some_and(|r| r.relay == repair.relay) {
                *held = None;
            }
            Retried::Saved {
                failures: repair.failures,
                source: repair.source,
            }
        }
        Err(error) => {
            repair.failures = repair.failures.saturating_add(1);
            let failures = repair.failures;
            let mut held = lock(slot);
            if held.as_ref().is_some_and(|r| r.relay == repair.relay) {
                *held = Some(repair);
            }
            if failures % REPORT_EVERY == 1 {
                Retried::Failed { error, failures }
            } else {
                Retried::Quiet
            }
        }
    }
}

/// Hold the relay the host's record names, if nothing is held. True when it was taken now.
pub fn recover(slot: &Mutex<Option<RelayRepair>>, devices: &[PairedDevice]) -> bool {
    let Some(relay) = host_record_relay(devices) else {
        return false;
    };
    let mut held = lock(slot);
    if held.is_some() {
        return false;
    }
    *held = Some(RelayRepair {
        relay,
        failures: 0,
        source: "registry",
    });
    true
}

pub fn status(slot: &Mutex<Option<RelayRepair>>) -> Value {
    match lock(slot).as_ref() {
        Some(repair) => json!({
            "relayUrl": repair.relay,
            "failures": repair.failures,
            "source": repair.source,
            "state": "retrying",
        }),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(relay: &str) -> RelayRepair {
        RelayRepair {
            relay: relay.to_string(),
            failures: 0,
            source: "join",
        }
    }

    #[test]
    fn a_relay_learned_while_the_kept_one_was_saved_is_not_dropped() {
        let slot = Mutex::new(Some(held("relay-a")));
        let retried = retry(&slot, |_| {
            *lock(&slot) = Some(held("relay-b"));
            Ok(true)
        });
        assert!(matches!(retried, Retried::Saved { .. }));
        assert_eq!(
            lock(&slot).as_ref().map(|r| r.relay.clone()),
            Some("relay-b".to_string())
        );
    }
}
