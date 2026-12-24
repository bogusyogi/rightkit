//! Guest devices: listing, approval, cutting off the lapsed and stopping them all.

use std::collections::HashSet;
use std::sync::Arc;

use rightkit_mesh::devicelink::guest_duty;
use serde_json::{Value, json};

use crate::error::HostError;
use crate::live::cut_off_device;
use crate::log;
use crate::pairing::{ADMIT_PENDING, GUEST_JOINS};
use crate::relay_admission::GUEST_ENROL;
use crate::shared::{Core, Shared};
use crate::util::{audit, lock, now_ms, short};

impl Shared {
    pub(crate) fn guest_list(self: &Arc<Self>) -> Result<Value, HostError> {
        let core = self.core()?;
        let now = now_ms();
        Ok(json!({ "guests": guest_duty::guest_rows(&core.link.guests()?, now) }))
    }

    pub(crate) fn guest_approve(self: &Arc<Self>, device_id: &str) -> Result<Value, HostError> {
        let core = self.core()?;
        let pending = self.find_record(&core, device_id)?;
        if pending
            .grant_pair
            .as_ref()
            .and_then(|pair| pair.grant())
            .is_some_and(|grant| now_ms() >= grant.expires_at_ms)
        {
            return Err(HostError::new(
                "invite_expired",
                "create a fresh guest link; its admission window has expired",
            ));
        }
        let record = core.link.approve_guest(device_id, now_ms())?;
        self.circle_announce(&core, &record.device.device_id);
        self.emit(
            "device.guest.approved",
            json!({ "deviceId": record.device.device_id }),
        );
        Ok(json!({ "ok": true, "deviceId": record.device.device_id }))
    }

    pub(crate) fn guest_enforce(self: &Arc<Self>, core: &Arc<Core>, cut: &mut HashSet<String>) {
        let Ok(registry) = core.link.registry() else {
            return;
        };
        for guest in guest_duty::guests_to_cut(&registry.devices, now_ms(), cut) {
            let id = &guest.device_id;
            cut_off_device(&self.p, id, &guest.public_key);
            lock(&self.mesh_up).remove(id);
            if guest.idle {
                audit(
                    "guest.lapsed",
                    json!({ "device": short(id), "reason": "idle" }),
                );
                self.emit(
                    "device.guest.lapsed",
                    json!({ "deviceId": id, "reason": "idle" }),
                );
            }
        }
    }

    /// Cancels every open guest link and cuts every guest off before the slower revocations.
    pub(crate) fn guest_stop_all(self: &Arc<Self>) -> Result<Value, HostError> {
        let core = self.core()?;
        let mut links: Vec<String> = lock(&GUEST_JOINS)
            .drain(..)
            .map(|(pairing_id, _, _)| pairing_id)
            .collect();
        links.extend(lock(&GUEST_ENROL).iter().map(|s| s.pairing_id.clone()));
        links.sort();
        links.dedup();
        let mut voided = 0u32;
        {
            let host = lock(&self.host);
            if let Some(slot) = host
                .pairing
                .as_ref()
                .filter(|slot| slot.join && links.contains(&slot.pairing_id))
            {
                slot.channel.close();
                ADMIT_PENDING.forget(&slot.pairing_id);
                voided += 1;
            }
        }
        for pairing_id in &links {
            self.relay_admit_close(&core, pairing_id);
        }
        let guests = core.link.guests()?;
        let now = now_ms();
        for record in &guests {
            if let Err(error) = core.link.revoke_local(&record.device.device_id, now) {
                log::step_failed("guest.revoke_failed", error);
            }
            cut_off_device(&self.p, &record.device.device_id, &record.public_key);
        }
        let mut stopped = 0u32;
        let mut failed = 0u32;
        for record in &guests {
            match self.revoke(&record.device.device_id) {
                Ok(_) => stopped += 1,
                Err(_) => failed += 1,
            }
        }
        audit(
            "guest.stop_all",
            json!({ "guests": stopped, "failed": failed, "links": voided }),
        );
        self.emit(
            "device.guest.stopped",
            json!({ "guests": stopped, "links": voided }),
        );
        Ok(
            json!({ "ok": failed == 0, "revoked": stopped, "failed": failed, "linksCancelled": voided }),
        )
    }
}
