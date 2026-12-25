//! What a paired computer asks over the link: the stream service, the checks of who asks and the
//! method each request goes to.

use std::sync::Arc;

use rightkit_fs::digest::hex;
use rightkit_mesh::devicelink::circle_inbound::{self, CircleInboundHost};
use rightkit_mesh::devicelink::guest_duty::{device_label, platform_word};
use rightkit_mesh::devicelink::host_support::{wipe_browser_text, wipe_events};
use rightkit_mesh::devicelink::link_inbound::{self, KindRule, RequestHost, RequestJournal};
use rightkit_mesh::devicelink::phone_outbox;
use rightkit_mesh::devicelink::phone_service::Caller;
use rightkit_mesh::devicelink::policy::OwnerPairedExt;
use rightkit_mesh::devicelink::{PairedDevice, RegistryStore};
use rightkit_mesh::link_call::{self, AnswerWrite, ok_answer, read_line_request, refusal_answer};
use rightkit_mesh::{BlockingStream, StreamService};
use serde_json::{Value, json};

use crate::consts::{
    CIRCLE_CHECKKEY, CIRCLE_INTRODUCE, CIRCLE_MEMBERS, CIRCLE_REVOKE, CIRCLE_WIPE, LINK_REQUEST,
    MESH_CALL_WAIT, MESH_LINE_MAX, RELAY_ADMIT, REVOKE_NOTICE,
};
use crate::error::HostError;
use crate::live::{cut_off_device, stop_unpaired_phone};
use crate::log;
use crate::phone_door::admitted_gate;
use crate::settings::relay_setting;
use crate::shared::{Inbound, Peer};
use crate::util::{audit, now_ms, short};

impl RequestHost for Inbound {
    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn journal(&self) -> Option<&dyn RequestJournal> {
        self.p
            .journal
            .as_ref()
            .map(|journal| &**journal as &dyn RequestJournal)
    }

    fn kind(&self, name: &str) -> KindRule {
        self.p.app.kind(name)
    }

    fn owner_paired(&self, caller: &PairedDevice) -> bool {
        caller.is_owner_paired(&self.p.root)
    }

    fn accepted(&self, device_id: &str, deduplicated: bool) {
        self.emit(
            "device.request.accepted",
            json!({ "deviceId": device_id, "deduplicated": deduplicated }),
        );
    }

    fn refused(&self, device_id: &str, reason: &str) {
        self.emit(
            "device.request.refused",
            json!({ "deviceId": device_id, "reason": reason }),
        );
        audit(
            "link.request_refused",
            json!({ "device": short(device_id), "reason": reason }),
        );
    }
}

impl CircleInboundHost for Inbound {
    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn relay(&self) -> Option<String> {
        relay_setting(&self.p)
    }

    fn grant_conflict(&self, pairing_id: &str, from: &str) {
        log::warn(
            "device.circle.grant_conflict",
            json!({ "pairingId": pairing_id, "from": from }),
        );
    }

    fn cut_off(&self, record: &PairedDevice) {
        cut_off_device(&self.p, &record.device.device_id, &record.public_key);
        phone_outbox::drop_device(&record.device.device_id);
        // Revoked from elsewhere: nobody here waits for an answer, so a failure is told as an event.
        if let Err(error) = stop_unpaired_phone(&self.p, record) {
            self.p.emit(
                "device.phone.stop_unconfirmed",
                serde_json::json!({
                    "deviceId": record.device.device_id,
                    "message": error.message,
                }),
            );
        }
    }

    fn emit(&self, event: &str, payload: Value) {
        Inbound::emit(self, event, payload);
    }
}

impl Inbound {
    pub(crate) fn emit(&self, name: &str, payload: Value) {
        self.p.emit(name, payload);
    }

    fn guest_seen(&self, peer: &Peer<'_>) {
        if let Ok(caller) = self.caller(peer)
            && caller.is_guest()
        {
            RegistryStore::new(self.p.registry_path()).note_guest_seen(&caller.device.device_id);
        }
    }

    fn resolve(&self, peer: &Peer<'_>, claimed: &str) -> Result<PairedDevice, HostError> {
        let registry = self.link.registry()?;
        let record = match peer {
            Peer::Mesh(key) => registry
                .devices
                .iter()
                .find(|d| d.is_active() && d.public_key == *key)
                .filter(|d| d.device.device_id == claimed),
        };
        record.cloned().ok_or_else(|| {
            HostError::new(
                "forbidden",
                "the link's device is not the device the message names",
            )
        })
    }

    fn link_request(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        link_inbound::link_request(&self.link, params, self, |claimed| {
            self.resolve(peer, claimed)
        })
    }

    fn revoke_notice(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        circle_inbound::revoke_notice(&self.link, params, self, |issuer| {
            self.resolve(peer, issuer).map(drop)
        })
    }

    pub(crate) fn caller(&self, peer: &Peer<'_>) -> Result<PairedDevice, HostError> {
        let Peer::Mesh(key) = peer;
        self.link
            .registry()?
            .devices
            .into_iter()
            .find(|d| d.is_active() && d.public_key == *key)
            .ok_or_else(|| HostError::new("forbidden", "the link's device is not a paired device"))
    }

    fn circle_members(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        Ok(circle_inbound::members(
            &self.link,
            &caller.device.device_id,
            params,
            self,
        )?)
    }

    fn circle_introduce(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        Ok(circle_inbound::introduce(
            &self.link,
            &caller.device.device_id,
            params,
            self,
        )?)
    }

    fn circle_revoke(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        Ok(circle_inbound::revoke(
            &self.link,
            &caller.device.device_id,
            params,
            self,
        )?)
    }

    fn circle_check_key(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        Ok(circle_inbound::check_key(
            &self.link,
            &caller.device.device_id,
            params,
            self,
        )?)
    }

    fn browser(&self, peer: &Peer<'_>, method: &str, params: &Value) -> Result<Value, HostError> {
        let Peer::Mesh(key) = peer;
        let registry = self.link.registry()?;
        let record = registry
            .devices
            .iter()
            .find(|d| d.is_active() && d.public_key == *key)
            .ok_or_else(|| HostError::new("forbidden", "not a paired device"))?;
        admitted_gate(record, now_ms())?;
        let caller = Caller {
            device_id: record.device.device_id.clone(),
            pairing_id: record.pairing_id.clone(),
            name: device_label(&record.device),
            platform: platform_word(&record.device.platform),
        };
        let empty = json!({});
        let params = if params.is_object() { params } else { &empty };
        self.p
            .phone
            .browser(&caller, method, params)
            .map_err(HostError::from)
    }

    /// A guest is refused here, before the method is looked at: it may only send link requests and
    /// use the browser.
    pub(crate) fn dispatch(
        &self,
        peer: &Peer<'_>,
        method: &str,
        params: &Value,
    ) -> Result<Value, HostError> {
        if method != LINK_REQUEST
            && !method.starts_with("browser.")
            && let Some(guest) = self.caller(peer).ok().filter(|c| c.is_guest())
        {
            audit(
                "guest.refused",
                json!({
                    "door": "link",
                    "device": short(&guest.device.device_id),
                    "reason": "devices",
                }),
            );
            return Err(HostError::new(
                "forbidden",
                "a cloud agent does not add or manage devices",
            ));
        }
        match method {
            CIRCLE_CHECKKEY => self.circle_check_key(peer, params),
            LINK_REQUEST => self.link_request(peer, params),
            REVOKE_NOTICE => self.revoke_notice(peer, params),
            CIRCLE_MEMBERS => self.circle_members(peer, params),
            CIRCLE_INTRODUCE => self.circle_introduce(peer, params),
            CIRCLE_REVOKE => self.circle_revoke(peer, params),
            CIRCLE_WIPE => self.circle_wipe(peer, params),
            RELAY_ADMIT => self.relay_admit(peer, params),
            browser if browser.starts_with("browser.") => self.browser(peer, browser, params),
            _ => Err(HostError::new("forbidden", "unknown device method")),
        }
    }
}

/// The link's stream service: one request line, one answer line.
pub(crate) struct LinkService {
    pub(crate) inbound: Arc<Inbound>,
}

impl StreamService for LinkService {
    fn serve(&self, peer: [u8; 32], mut stream: BlockingStream) {
        stream.control().set_timeout(MESH_CALL_WAIT);
        let answer = match read_line_request(&mut stream, MESH_LINE_MAX) {
            Some(Ok(mut request)) => {
                let method = request["method"].as_str().unwrap_or("").to_string();
                let mut params = request.get("params").cloned().unwrap_or(Value::Null);
                let key = hex(&peer);
                let outcome = self.inbound.dispatch(&Peer::Mesh(&key), &method, &params);
                if outcome.is_ok() {
                    self.inbound.guest_seen(&Peer::Mesh(&key));
                }
                wipe_events(&mut params);
                wipe_browser_text(&mut request);
                answer_of(outcome)
            }
            Some(Err(())) => refusal_answer("malformed", "bad request line", false),
            None => return,
        };
        send_answer(&mut stream, &answer);
    }
}

pub(crate) fn answer_of(outcome: Result<Value, HostError>) -> Value {
    match outcome {
        Ok(result) => ok_answer(result),
        Err(e) => refusal_answer(&e.code, &e.message, e.retryable),
    }
}

pub(crate) fn send_answer(stream: &mut BlockingStream, answer: &Value) {
    match link_call::write_answer(stream, answer, MESH_LINE_MAX as usize) {
        AnswerWrite::Sent => {}
        AnswerWrite::Unread(kind) => {
            log::info("mesh.answer_unread", json!({ "kind": format!("{kind:?}") }))
        }
        AnswerWrite::Failed(why) => log::warn(
            "step.failed",
            json!({ "step": "mesh.answer_write", "error": why }),
        ),
    }
}
