//! What the host does with each step of a pairing it offers: show the code, record the joiner,
//! admit it to the circle, and confirm or undo the record when the session ends.

use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_fs::digest::hex;
use serde_json::{Value, json};

use crate::LinkError;
use crate::circle::{EndorsementBatch, Redemption};
use crate::host_support::{channel_reason, link_code};
use crate::join_request::ReqBinding;
use crate::link::DeviceLink;
use crate::pair_session::PairingView;
use crate::pairing::{PairingOutcome, PendingApproval};
use crate::registry::GuestPass;
use crate::transport::{ChannelError, HostHooks};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The owner check's signed admission for one pairing.
pub struct OfferAdmission {
    pub batch: EndorsementBatch,
    /// Whether the signature covered a token grant, not only member endorsements.
    pub has_grants: bool,
}

/// What the pairing steps reach in the host.
pub trait PairHost: Send + 'static {
    fn now_ms(&self) -> u64;
    fn emit(&self, event: &str, payload: Value);
    fn audit(&self, event: &str, fields: Value);
    fn info(&self, event: &str, fields: Value);
    fn warn(&self, event: &str, fields: Value);
    fn step_failed(&self, step: &str, error: LinkError);
    /// The relay this host advertises, empty when it has none.
    fn relay_url(&self) -> String;
    /// The guest lease waiting for this pairing, taken once.
    fn take_guest_lease(&self, pairing_id: &str) -> Option<u64>;
    /// The signed admission waiting for this pairing, taken once.
    fn take_admission(&self, pairing_id: &str) -> Option<OfferAdmission>;
    /// Close every live path to a revoked device.
    fn cut_off(&self, device_id: &str, public_key: &str);
    /// The pairing failed: forget the channel that served it.
    fn drop_channel(&self, pairing_id: &str);
    /// The device is paired: tell the other members and collect its mail.
    fn paired(&self, device_id: &str);
    /// The session ended: forget the offered pairing.
    fn drop_offer(&self, pairing_id: &str);
    fn wake(&self);
}

pub struct PairHooks<H: PairHost> {
    host: H,
    link: Arc<DeviceLink>,
    view: Arc<Mutex<PairingView>>,
    pairing_id: String,
    request_bound: bool,
    request: Option<Arc<ReqBinding>>,
    recorded_key: Option<String>,
    sent_admit: Option<EndorsementBatch>,
    sent_redemption: Option<Redemption>,
}

impl<H: PairHost> PairHooks<H> {
    /// With `request_bound` the joiner is recorded only while `request` is live.
    pub fn new(
        host: H,
        link: Arc<DeviceLink>,
        view: Arc<Mutex<PairingView>>,
        pairing_id: String,
        request_bound: bool,
        request: Option<Arc<ReqBinding>>,
    ) -> PairHooks<H> {
        PairHooks {
            host,
            link,
            view,
            pairing_id,
            request_bound,
            request,
            recorded_key: None,
            sent_admit: None,
            sent_redemption: None,
        }
    }

    fn revoke_unsigned_guest(&self, device_id: &str, public_key: &str) {
        if let Err(error) = self.link.revoke_local(device_id, self.host.now_ms()) {
            self.host.step_failed("guest.revoke_failed", error);
        }
        self.host.cut_off(device_id, public_key);
        self.host.warn(
            "device.guest.refused_unsigned",
            json!({ "deviceId": device_id }),
        );
    }

    fn approved_inner(
        &mut self,
        outcome: &PairingOutcome,
        peer: &[u8; 32],
    ) -> Result<String, String> {
        if hex(peer) != outcome.peer_key {
            return Err("peer_key_mismatch".to_string());
        }
        let request = self.request.clone();
        let _admission = if self.request_bound {
            let Some(binding) = request.as_ref() else {
                return Err("request_unbound".to_string());
            };
            let guard = lock(&binding.cancelled);
            if *guard || self.host.now_ms() >= binding.deadline_ms {
                return Err("request_expired".to_string());
            }
            Some(guard)
        } else {
            None
        };
        let guest_lease = self.host.take_guest_lease(&self.pairing_id);
        let record = match guest_lease {
            Some(lease) => self
                .link
                .complete_pairing_guest(outcome, lease, self.host.now_ms()),
            None => self.link.complete_pairing(outcome),
        }
        .map_err(|e| link_code(&e).0.to_string())?;
        self.recorded_key = Some(record.public_key.clone());
        lock(&self.view).recorded = Some(record.device.device_id.clone());
        if let Some(pass) = record.guest.as_ref() {
            self.host.info(
                "device.guest.pending",
                json!({ "deviceId": record.device.device_id, "checkCode": pass.check_code }),
            );
        }
        if record.guest.is_none() {
            self.host.emit(
                "device.join.redeemed",
                json!({
                    "pairingId": self.pairing_id,
                    "deviceId": record.device.device_id,
                    "checkCode": GuestPass::check_code(&self.pairing_id, &outcome.peer_key),
                }),
            );
        }
        let admission = self.host.take_admission(&self.pairing_id);
        if record.guest.is_some() && !matches!(&admission, Some(a) if a.has_grants) {
            self.revoke_unsigned_guest(&record.device.device_id, &record.public_key);
            return Err("guest_unsigned".to_string());
        }
        if let Some(OfferAdmission { batch, has_grants }) = admission {
            if !has_grants {
                match self.link.record_endorsement(
                    &batch,
                    &record.device.device_id,
                    self.host.now_ms(),
                ) {
                    Ok(()) => self.sent_admit = Some(batch),
                    Err(error) => self.host.warn(
                        "device.circle.endorsement_refused",
                        json!({ "error": error.to_string() }),
                    ),
                }
            } else {
                match self.link.record_grant_redemption(
                    &batch,
                    &record.device.device_id,
                    self.host.now_ms(),
                ) {
                    Ok(redemption) => {
                        self.sent_admit = Some(batch);
                        self.sent_redemption = Some(redemption);
                    }
                    Err(error) => {
                        self.host.warn(
                            "device.circle.grant_refused",
                            json!({ "error": error.to_string() }),
                        );
                        if record.guest.is_some() {
                            self.revoke_unsigned_guest(
                                &record.device.device_id,
                                &record.public_key,
                            );
                            return Err("guest_grant_refused".to_string());
                        }
                    }
                }
            }
        }
        Ok("mesh".to_string())
    }
}

impl<H: PairHost> HostHooks for PairHooks<H> {
    fn code_ready(&mut self, pairing_id: &str, code: &str) {
        lock(&self.view).code = Some(code.to_string());
        self.host.emit(
            "device.pairing.pending",
            json!({ "pairingId": pairing_id, "stage": "code" }),
        );
    }

    fn pending(&mut self, pending: &PendingApproval) {
        lock(&self.view).pending = Some(pending.clone());
        self.host.emit(
            "device.pairing.pending",
            json!({ "pairingId": pending.pairing_id(), "stage": "confirm" }),
        );
    }

    fn approved(&mut self, outcome: &PairingOutcome, peer: &[u8; 32]) -> Result<String, String> {
        let result = self.approved_inner(outcome, peer);
        if let Err(reason) = &result {
            self.host.audit("join.refused", json!({ "reason": reason }));
        }
        result
    }

    fn admit_proof(&mut self) -> Option<EndorsementBatch> {
        self.sent_admit.clone()
    }

    fn admit_redemption(&mut self) -> Option<Redemption> {
        self.sent_redemption.clone()
    }

    fn relay_url(&mut self) -> Option<String> {
        Some(self.host.relay_url())
    }

    fn resume_allowed(&mut self, pairing_id: &str, peer: &[u8; 32]) -> bool {
        if pairing_id != self.pairing_id {
            return false;
        }
        let Ok(registry) = self.link.registry() else {
            return false;
        };
        let peer_hex = hex(peer);
        let found = registry.devices.iter().find(|d| {
            d.is_active()
                && d.pairing_id == pairing_id
                && rightkit_crypto::ct_eq(d.public_key.as_bytes(), peer_hex.as_bytes())
        });
        if let Some(d) = found
            && let Err(error) =
                self.link
                    .confirm_pairing(&d.device.device_id, pairing_id, self.host.now_ms())
        {
            self.host.step_failed("pairing.confirm_failed", error);
        }
        found.is_some()
    }

    fn finished(&mut self, result: &Result<(), ChannelError>) {
        let recorded = {
            let mut view = lock(&self.view);
            view.ended = true;
            view.code = None;
            view.pending = None;
            view.recorded.take()
        };
        if result.is_err() {
            self.host.drop_channel(&self.pairing_id);
        }
        if let (false, Some(device_id)) = (result.is_err(), recorded.as_ref()) {
            if let Err(error) =
                self.link
                    .confirm_pairing(device_id, &self.pairing_id, self.host.now_ms())
            {
                self.host.step_failed("pairing.confirm_failed", error);
            }
            self.host.paired(device_id);
        }
        if let (true, Some(device_id), Some(key)) =
            (result.is_err(), recorded, self.recorded_key.take())
            && let Err(error) = self.link.revoke_local_if_pairing(
                &device_id,
                &self.pairing_id,
                &key,
                self.host.now_ms(),
            )
        {
            self.host.step_failed("pairing.revoke_failed", error);
        }
        self.host.drop_offer(&self.pairing_id);
        let reason = match result {
            Ok(()) => "paired",
            Err(error) => channel_reason(error),
        };
        self.host.emit(
            "device.pairing.ended",
            json!({ "pairingId": self.pairing_id, "ok": result.is_ok(), "reason": reason }),
        );
        self.host.audit(
            "pairing.ended",
            json!({ "ok": result.is_ok(), "reason": reason, "side": "host" }),
        );
        self.host.wake();
    }
}
