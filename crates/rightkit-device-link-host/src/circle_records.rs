//! The circle's files (revocations, pull cursors, household links), the key that seals its records,
//! the records that travel between the owner's computers and the wipe this computer is ordered to do.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_mesh::circle::{WipeNotice, WipeOrder, WipeStatus, WipeTarget, handle_wipe_notice};
use rightkit_mesh::circle_household::{HouseholdStore, Refusal, Window};
use rightkit_mesh::circle_ledger::{self, LedgerFile};
use rightkit_mesh::circle_pull::Puller;
use rightkit_mesh::devicelink::PairedDevice;
use rightkit_mesh::devicelink::circle::CheckKeyExt;
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::{MeshError, RecordStore, RegistryTrust};
use serde_json::{Value, json};

use crate::error::HostError;
use crate::log;
use crate::ports::Ports;
use crate::settings::circle_sync_on;
use crate::shared::{Inbound, Peer};
use crate::util::now_ms;

pub(crate) const LEDGER_FILE: &str = "circle-revocations.json";
pub(crate) const CURSOR_FILE: &str = "circle-cursors.json";
pub(crate) const HOUSEHOLD_FILE: &str = "circle-household.json";
pub(crate) const WIPE_MARKER: &str = "circle-wipe-pending.json";
const PULL_GAP: Duration = Duration::from_secs(15);
pub(crate) const WIPE_RETRY_FIRST_MS: u64 = 60_000;
pub(crate) const WIPE_RETRY_CAP_MS: u64 = 6 * 60 * 60 * 1000;
pub(crate) const HOUSEHOLD_WINDOW: Window = Window {
    default_ms: 24 * 60 * 60 * 1000,
    max_ms: 30 * 24 * 60 * 60 * 1000,
};
pub(crate) const LEASE_WINDOW: Window = Window {
    default_ms: 60 * 60 * 1000,
    max_ms: 24 * 60 * 60 * 1000,
};

static LEDGER_IO: Mutex<()> = Mutex::new(());
static HOUSEHOLD_IO: Mutex<()> = Mutex::new(());
pub(crate) static PULLS: Puller = Puller::new(PULL_GAP);

pub(crate) fn unreadable(path: &Path) {
    log::error(
        "device.circle.file_unreadable",
        json!({ "file": path.file_name().and_then(|n| n.to_str()) }),
    );
}

impl From<Refusal> for HostError {
    fn from(refusal: Refusal) -> HostError {
        HostError::new(refusal.code, refusal.message)
    }
}

pub(crate) fn household(path: &Path) -> HouseholdStore<'_> {
    HouseholdStore {
        path,
        lock: &HOUSEHOLD_IO,
        unreadable,
        now_ms,
    }
}

pub(crate) fn ledger(root: &Path) -> LedgerFile {
    LedgerFile::new(root.join(LEDGER_FILE), &LEDGER_IO, unreadable)
}

pub(crate) fn wipe_state(root: &Path, device_id: &str) -> Value {
    let ledger = ledger(root).load();
    match ledger.row(device_id).filter(|row| row.issued_here) {
        None => Value::Null,
        Some(row) => match row.status() {
            WipeStatus::Pending => {
                json!({ "state": "pending", "issuedMs": row.notice.issued_ms })
            }
            WipeStatus::Acknowledged { completed_ms } => {
                json!({ "state": "acknowledged", "completedMs": completed_ms })
            }
        },
    }
}

#[cfg(feature = "sync")]
pub(crate) fn key_epoch(p: &Ports) -> u64 {
    p.names.circle_keys.current_epoch()
}

#[cfg(not(feature = "sync"))]
pub(crate) fn key_epoch(_p: &Ports) -> u64 {
    0
}

#[cfg(feature = "sync")]
pub(crate) fn rotate_key(p: &Ports) -> Option<u64> {
    p.names.circle_keys.rotate()
}

#[cfg(not(feature = "sync"))]
pub(crate) fn rotate_key(_p: &Ports) -> Option<u64> {
    None
}

#[cfg(feature = "sync")]
pub(crate) fn erase_key(p: &Ports) -> bool {
    p.names.circle_keys.erase()
}

#[cfg(not(feature = "sync"))]
pub(crate) fn erase_key(_p: &Ports) -> bool {
    false
}

#[cfg(feature = "sync")]
mod sealed {
    use std::sync::Arc;

    use rightkit_agent_task_journal::{JournalRecordStore, RecordSeal};
    use rightkit_mesh::circle::WipeOrder;
    use rightkit_mesh::circle_keys::CircleKeys;
    use rightkit_mesh::circle_ledger::{RevocationHost, RevocationStore};
    use rightkit_mesh::sync::{CollectionGate, collections};
    use rightkit_mesh::{MeshError, PeerTrust, RecordStore, RegistryTrust};

    use super::{ledger, wipe_self};
    use crate::ports::Ports;
    use crate::util::now_ms;

    struct CircleSeal(&'static CircleKeys);

    impl RecordSeal for CircleSeal {
        fn seal(
            &self,
            collection: &str,
            id: &str,
            version: u64,
            plain: &[u8],
        ) -> Result<Vec<u8>, rightkit_agent_task_journal::MeshError> {
            self.0
                .seal(collection, id, version, plain)
                .map_err(crate::journal_link::error_out)
        }

        fn open(
            &self,
            collection: &str,
            id: &str,
            version: u64,
            sealed: &[u8],
        ) -> Result<Vec<u8>, rightkit_agent_task_journal::MeshError> {
            self.0
                .open(collection, id, version, sealed)
                .map_err(crate::journal_link::error_out)
        }
    }

    struct Revocations {
        seal: Arc<dyn RecordSeal>,
        p: Arc<Ports>,
    }

    impl RevocationHost for Revocations {
        fn seal(
            &self,
            collection: &str,
            id: &str,
            version: u64,
            plain: &[u8],
        ) -> Result<Vec<u8>, MeshError> {
            self.seal
                .seal(collection, id, version, plain)
                .map_err(crate::journal_link::error_in)
        }

        fn open(
            &self,
            collection: &str,
            id: &str,
            version: u64,
            sealed: &[u8],
        ) -> Result<Vec<u8>, MeshError> {
            self.seal
                .open(collection, id, version, sealed)
                .map_err(crate::journal_link::error_in)
        }

        fn local_device_id(&self) -> Option<String> {
            self.p.live.own_id()
        }

        fn now_ms(&self) -> u64 {
            now_ms()
        }

        fn wipe_self(&self, order: &WipeOrder) {
            wipe_self(&self.p, order);
        }
    }

    pub(super) fn store(
        p: &Arc<Ports>,
        trust: &Arc<RegistryTrust>,
    ) -> Option<Arc<dyn RecordStore>> {
        let seal: Arc<dyn RecordSeal> = Arc::new(CircleSeal(p.names.circle_keys));
        let journal = p.journal.clone()?;
        let trust: Arc<dyn PeerTrust> = trust.clone();
        let store = RevocationStore::new(
            crate::journal_link::MeshRecords(JournalRecordStore::new(
                journal,
                Arc::new(crate::journal_link::JournalTrust(trust.clone())),
                seal.clone(),
            )),
            trust,
            Revocations { seal, p: p.clone() },
            ledger(&p.root),
        );
        Some(Arc::new(CollectionGate::new(store, collections::CIRCLE)))
    }
}

/// The circle's records, when the owner turned their sync on and this build can seal them.
pub(crate) fn records(p: &Arc<Ports>, trust: &Arc<RegistryTrust>) -> Option<Arc<dyn RecordStore>> {
    if !circle_sync_on(p) {
        return None;
    }
    #[cfg(feature = "sync")]
    {
        sealed::store(p, trust)
    }
    #[cfg(not(feature = "sync"))]
    {
        // Without the key store there is nothing to seal with, so no record leaves.
        let _ = trust;
        log::warn(
            "device.circle.sync_unavailable",
            json!({ "reason": "no circle key store in this build" }),
        );
        None
    }
}

pub(crate) fn wipe_self(p: &Ports, order: &WipeOrder) -> Vec<WipeTarget> {
    let erased = circle_ledger::wipe_self(
        &p.root.join(WIPE_MARKER),
        order,
        now_ms(),
        || erase_key(p),
        |error| log::step_failed("device.circle.wipe_marker_failed", error),
    );
    log::warn(
        "device.circle.wipe_self",
        json!({ "keyErased": erased.contains(&WipeTarget::CircleKey), "copiesErased": false }),
    );
    erased
}

/// Whether `caller` may order this computer to erase its key: only one the owner lets add and
/// remove devices here, with an owner-check key bound to it, as a removal needs.
fn may_order_erase(caller: &PairedDevice) -> bool {
    !caller.is_guest()
        && caller.admit
        && caller
            .admit_check_key
            .as_ref()
            .is_some_and(|key| key.bound_or_log(&caller.device.device_id, &caller.public_key))
}

impl Inbound {
    /// The order is fixed: the link's own record, its right to remove devices, its key, the notice
    /// checked against the paired devices, and only then the erase.
    pub(crate) fn circle_wipe(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        if !may_order_erase(&caller) {
            log::warn(
                "device.circle.wipe_refused",
                json!({ "by": caller.device.device_id }),
            );
            return Err(HostError::new(
                "forbidden",
                "this device may not remove computers",
            ));
        }
        let notice: WipeNotice = serde_json::from_value(params.clone())
            .map_err(|e| HostError::params(format!("bad wipe notice: {e}")))?;
        let from = unhex::<32>(&caller.public_key)
            .map_err(|_| HostError::new("malformed", "the device key is malformed"))?;
        let local =
            self.p.live.own_id().ok_or_else(|| {
                HostError::retry("no_identity", "this computer has no identity yet")
            })?;
        let trust = RegistryTrust::new(self.p.registry_path());
        let order =
            handle_wipe_notice(&trust, &local, &from, &notice, now_ms()).map_err(|e| match e {
                MeshError::Store(_) => HostError::retry("state_unavailable", e.to_string()),
                _ => HostError::new("refused", e.to_string()),
            })?;
        let erased = wipe_self(&self.p, &order);
        let ack = order.acknowledge(&erased, now_ms());
        self.emit(
            "device.circle.wiped",
            json!({ "by": caller.device.device_id, "erased": erased.len() }),
        );
        Ok(json!({ "ack": ack }))
    }
}

#[cfg(test)]
mod erase_authority_tests {
    use rightkit_mesh::devicelink::PairedDevice;
    use serde_json::{Value, json};

    use super::may_order_erase;

    fn allowed(extra: &Value) -> bool {
        let mut record = json!({
            "schema_version": 1,
            "pairing_id": "pairing-1",
            "device": { "schema_version": 1, "device_id": "d1", "platform": "mac" },
            "public_key": "ab",
            "paired_at_ms": 1,
            "revision": 1,
            "state": { "state": "active" },
            "grants": [],
            "grants_expire_at_ms": null,
            "manage_peers": false,
        });
        for (key, value) in extra.as_object().expect("an object") {
            record[key] = value.clone();
        }
        let record: PairedDevice = serde_json::from_value(record).expect("a registry record");
        may_order_erase(&record)
    }

    #[test]
    fn a_paired_device_without_the_right_to_remove_devices_cannot_order_an_erase() {
        let unbound = json!({ "device": "mac-owner-check", "public_key": "04ab" });
        assert!(!allowed(&json!({})));
        assert!(!allowed(&json!({ "admit": true })));
        assert!(!allowed(
            &json!({ "admit": false, "admit_check_key": unbound })
        ));
        assert!(!allowed(
            &json!({ "admit": true, "admit_check_key": unbound })
        ));
    }
}
