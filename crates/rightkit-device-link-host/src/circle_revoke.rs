//! Removing a computer from the circle (its wipe notice, the key rotation, retries), pulling the
//! circle's records, the household list, capability leases and where a task runs.

use std::sync::Arc;

use rightkit_agent_task_contract::{DeviceOffer, PlacementRequest, WaitReason};
use rightkit_mesh::circle::{WipeAck, WipeNotice, WipeStatus};
use rightkit_mesh::circle_ledger::PlanFailure;
use rightkit_mesh::circle_pull::Pulled;
use rightkit_mesh::devicelink::PairedDevice;
use rightkit_mesh::devicelink::circle_outbox::pushable;
use rightkit_mesh::devicelink::circle_place::{self, PlaceCall, Reach, place_answer};
use rightkit_mesh::devicelink::guest_duty::platform_word as platform_text;
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::sync::collections;
use rightkit_mesh::{PeerHello, PeerInfo, PeerTrust, RegistryTrust};
use serde_json::{Value, json};

use crate::circle_records::{
    CURSOR_FILE, HOUSEHOLD_FILE, HOUSEHOLD_WINDOW, LEASE_WINDOW, PULLS, WIPE_RETRY_CAP_MS,
    WIPE_RETRY_FIRST_MS, household, key_epoch, ledger, rotate_key, unreadable,
};
use crate::consts::{CIRCLE_WIPE, MESH_CALL_WAIT};
use crate::error::HostError;
use crate::log;
use crate::settings::circle_sync_on;
use crate::shared::{Core, Shared};
use crate::util::now_ms;

impl Shared {
    fn send_wipe(&self, record: &PairedDevice, notice: &WipeNotice) -> Option<WipeAck> {
        let params = serde_json::to_value(notice).ok()?;
        let answer = self
            .mesh_call(record, CIRCLE_WIPE, params, MESH_CALL_WAIT)
            .ok()?;
        serde_json::from_value(answer.get("ack")?.clone()).ok()
    }

    fn wipe_ack_keep(&self, device_id: &str, ack: WipeAck) {
        if let Err(error) = ledger(&self.p.root).keep_ack(device_id, ack) {
            log::step_failed("device.circle.ledger_save_failed", error);
        }
    }

    /// Order the removed computer's wipe. The notice goes out before the key is rotated.
    pub(crate) fn circle_revoke_plan(self: &Arc<Self>, core: &Arc<Core>, record: &PairedDevice) {
        if record.is_guest() || !circle_sync_on(&self.p) {
            return;
        }
        let Ok(endpoint) = unhex::<32>(&record.public_key) else {
            return;
        };
        let target = PeerInfo {
            endpoint,
            device_id: record.device.device_id.clone(),
            platform: platform_text(&record.device.platform),
            display_name: record.device.display_name.clone(),
            guest: false,
        };
        let trust = RegistryTrust::new(self.p.registry_path());
        // The wipe of the target does not depend on the other members, so it is still ordered.
        let others = trust.members().unwrap_or_else(|error| {
            log::step_failed("device.circle.members_unreadable", error);
            Vec::new()
        });
        let planned = ledger(&self.p.root).plan(
            core.identity.device_id(),
            &target,
            &others,
            || key_epoch(&self.p),
            now_ms,
        );
        let notice = match planned {
            Ok(notice) => notice,
            Err(PlanFailure::Refused(error)) => {
                log::step_failed("device.circle.plan_revoke_failed", error);
                return;
            }
            Err(PlanFailure::NotKept(error)) => {
                log::step_failed("device.circle.ledger_save_failed", error);
                return;
            }
        };
        if let Some(ack) = self.send_wipe(record, &notice) {
            self.wipe_ack_keep(&record.device.device_id, ack);
        }
        let rotated = rotate_key(&self.p);
        self.p.emit(
            "device.circle.revoke_planned",
            json!({
                "deviceId": record.device.device_id,
                "keyEpoch": notice.key_epoch,
                "rotatedTo": rotated,
            }),
        );
    }

    pub(crate) fn circle_wipe_retry(self: &Arc<Self>, core: &Arc<Core>) {
        ledger(&self.p.root).retry(
            now_ms(),
            WIPE_RETRY_FIRST_MS,
            WIPE_RETRY_CAP_MS,
            |device_id| core.link.device(device_id).ok().flatten(),
            |record, notice| self.send_wipe(record, notice),
            |error| log::step_failed("device.circle.ledger_save_failed", error),
        );
    }

    pub(crate) fn circle_wipes(&self) -> Value {
        let rows: Vec<Value> = ledger(&self.p.root)
            .load()
            .rows
            .iter()
            .filter(|row| row.issued_here)
            .map(|row| {
                let (state, completed) = match row.status() {
                    WipeStatus::Pending => ("pending", None),
                    WipeStatus::Acknowledged { completed_ms } => {
                        ("acknowledged", Some(completed_ms))
                    }
                };
                json!({
                    "deviceId": row.record.target_device_id,
                    "state": state,
                    "issuedMs": row.record.issued_ms,
                    "membershipRevision": row.record.membership_revision.0,
                    "keyEpoch": row.record.key_epoch,
                    "completedMs": completed,
                    "attempts": row.tries,
                })
            })
            .collect();
        json!({ "wipes": rows })
    }

    pub(crate) fn circle_pull(self: &Arc<Self>, core: &Arc<Core>) {
        // A build without `sync` has no key to open the circle's records with.
        if !circle_sync_on(&self.p) || !cfg!(feature = "sync") {
            return;
        }
        let Some(running) = self.p.live.mesh() else {
            return;
        };
        let Ok(registry) = core.link.registry() else {
            return;
        };
        let up = self.up_set();
        for record in registry.devices.iter().filter(|d| {
            d.is_active() && !d.is_guest() && pushable(d) && up.contains(&d.device.device_id)
        }) {
            let id = record.device.device_id.clone();
            let Ok(key) = unhex::<32>(&record.public_key) else {
                continue;
            };
            let pulled = PULLS.pull(
                &self.p.root.join(CURSOR_FILE),
                &id,
                collections::CIRCLE,
                unreadable,
                |wanted| running.block_on(running.mesh().reconcile(&key, wanted)),
            );
            match pulled {
                Pulled::Skipped => {}
                Pulled::Failed(error) => {
                    log::warn(
                        "device.circle.pull_failed",
                        json!({ "deviceId": id, "error": error.to_string() }),
                    );
                }
                Pulled::Done { applied, not_kept } => {
                    if let Some(error) = not_kept {
                        log::step_failed("device.circle.cursor_save_failed", error);
                    }
                    if applied > 0 {
                        self.p.emit(
                            "device.circle.pulled",
                            json!({ "deviceId": id, "applied": applied }),
                        );
                    }
                }
            }
        }
    }

    pub(crate) fn household_set(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        owner_gate(params)?;
        let core = self.core()?;
        let path = self.p.root.join(HOUSEHOLD_FILE);
        Ok(household(&path).set(core.identity.device_id(), params, HOUSEHOLD_WINDOW)?)
    }

    pub(crate) fn capability_lease(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        owner_gate(params)?;
        let path = self.p.root.join(HOUSEHOLD_FILE);
        Ok(household(&path).lease(params, LEASE_WINDOW)?)
    }

    fn placement_offers(
        self: &Arc<Self>,
        core: &Arc<Core>,
        request: &PlacementRequest,
    ) -> Result<Vec<DeviceOffer>, HostError> {
        let registry = core.link.registry()?;
        let up = self.up_set();
        let running = self.p.live.mesh();
        Ok(circle_place::offers(
            &registry,
            core.identity.device().clone(),
            cfg!(target_os = "linux"),
            request.grants.clone(),
            &up,
            |public_key| {
                let Some((mesh, key)) = running.as_ref().zip(unhex::<32>(public_key).ok()) else {
                    return Reach::default();
                };
                Reach {
                    live: mesh.peer_path(&key).is_some_and(|path| path.live),
                    capabilities: match mesh.peer_hello_cached(&key) {
                        PeerHello::Known { caps, .. } => caps,
                        _ => Vec::new(),
                    },
                }
            },
        ))
    }

    pub(crate) fn tool_place(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let core = self.core()?;
        let me = core.identity.device_id().to_string();
        let call = PlaceCall::parse(params, &me).map_err(HostError::params)?;
        if call.origin != me {
            household(&self.p.root.join(HOUSEHOLD_FILE))
                .require_leases(&call.request.required_capabilities, &call.origin)?;
        }
        let offers = self.placement_offers(&core, &call.request)?;
        place_answer(
            call.request.place(&offers, &call.origin),
            &me,
            wait_words,
            |device_id| self.send_request(device_id, call.effect, &call.payload),
        )
    }
}

fn wait_words(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::NoDevices => "no computer of yours is available, so this waits",
        WaitReason::PinnedDeviceOffline => {
            "the computer this is pinned to is off, so this waits until it is back"
        }
        WaitReason::NoEligibleDevice => {
            "no computer that is on has what this needs, so this waits until one does"
        }
    }
}

/// The owner's own check, before the household list or a lease changes.
fn owner_gate(params: &Value) -> Result<(), HostError> {
    rightkit_remote_gateway::unlock::authorise_device_op(
        "join",
        params.get("pin").and_then(Value::as_str),
        params.get("challenge").and_then(Value::as_str),
        params.get("sig"),
    )
    .map_err(|refusal| HostError::new(refusal.code, refusal.message))
}
