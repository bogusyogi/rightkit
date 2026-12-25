//! What this computer sends on: the circle outbox and its pump, the mailbox round, removing a
//! device, grants and requests to other computers.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use rightkit_chat_bridge::chat::mesh::{DELIVER, RECEIPT};
use rightkit_mesh::PeerInfo;
use rightkit_mesh::devicelink::circle_outbox::{
    self, CircleMethods, Outbox, PumpHost, Undelivered,
};
use rightkit_mesh::devicelink::host_support::{
    CIRCLE_INTENT_MAX_MS, CIRCLE_OUTBOX_BACKSTOP, CIRCLE_OUTBOX_QUICK, OutboxEntry,
};
use rightkit_mesh::devicelink::revoke::{self, RevokeError, RevokeHost};
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::devicelink::{EffectClass, LinkError, PairedDevice, link_inbound, phone_outbox};
use rightkit_mesh::mail_route::{self, ChatTaken, MailHost, MailItem, MailMethods, MailRefusal};
use rightkit_mesh::queue::Taken;
use rightkit_send::transport::SmallFailure;
use serde_json::{Value, json};

use crate::consts::{
    CIRCLE_CHECKKEY, CIRCLE_INTRODUCE, CIRCLE_MEMBERS, CIRCLE_REVOKE, LINK_REQUEST, MAIL_EVERY,
    MAIL_RETRY, MESH_CALL_WAIT, NOTICE_WAIT, RELAY_ADMIT, REVOKE_NOTICE,
};
use crate::error::{HostError, str_param};
use crate::live::{cut_off_device, stop_unpaired_phone};
use crate::log;
use crate::peer_calls::{chat_settled, serve_chat};
use crate::ports::MailRun;
use crate::settings::relay_setting;
use crate::share_link::{small_answer, take_small};
use crate::shared::{Core, Peer, Shared};
use crate::util::{lock, now_ms};

impl Shared {
    pub(crate) fn mail_now(&self) {
        *lock(&self.mail_due) = Instant::now();
        self.wake();
    }

    pub(crate) fn mail_if_due(self: &Arc<Self>) {
        if Instant::now() < *lock(&self.mail_due) || self.stop.load(Ordering::SeqCst) {
            return;
        }
        self.p.share.mailbox_sweep();
        let Some(mail) = self.p.mail.current() else {
            return;
        };
        if self.mail_running.swap(true, Ordering::SeqCst) {
            return;
        }
        *lock(&self.mail_due) = Instant::now() + MAIL_EVERY;
        let shared = self.clone();
        let spawned = std::thread::Builder::new()
            .name(self.p.names.thread("mailbox"))
            .spawn(move || {
                log::thread_ended(
                    "mailbox_round",
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        shared.mail_round(&mail);
                    })),
                );
                shared.mail_running.store(false, Ordering::SeqCst);
            });
        if let Err(error) = spawned {
            self.mail_running.store(false, Ordering::SeqCst);
            log::error(
                "device.mailbox.thread_failed",
                json!({ "error": error.to_string() }),
            );
        }
    }

    fn mail_round(self: &Arc<Self>, mail: &Arc<dyn MailRun>) {
        let Ok(core) = self.core() else {
            return;
        };
        if self.mail_woke.swap(false, Ordering::SeqCst) {
            mail.woke();
        }
        if !mail.round(&|from, item| mail_item(&core, from, item)) {
            let mut due = lock(&self.mail_due);
            *due = (*due).min(Instant::now() + MAIL_RETRY);
        }
    }

    /// Also leave a removal where its recipient collects mail, once for each queued entry.
    fn mail_removal(&self, entry: &OutboxEntry, record: &PairedDevice, params: Value) {
        if entry.method != CIRCLE_REVOKE {
            return;
        }
        let mark = format!("{}|{}", entry.id, entry.created_ms);
        let (Ok(key), Some(mail)) = (unhex::<32>(&record.public_key), self.p.mail.current()) else {
            return;
        };
        if lock(&self.mailed).contains(&mark) {
            return;
        }
        let item = MailItem::Link {
            method: CIRCLE_REVOKE.to_string(),
            params,
        };
        if mail.deposit(&key, &item).is_ok() {
            lock(&self.mailed).insert(mark);
        }
    }

    pub(crate) fn grants_set(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let device_id = str_param(params, "deviceId")?;
        let revision = params
            .get("revision")
            .and_then(Value::as_u64)
            .ok_or_else(|| HostError::params("missing param `revision`"))?;
        let classes: Vec<EffectClass> = serde_json::from_value(
            params
                .get("classes")
                .cloned()
                .ok_or_else(|| HostError::params("missing param `classes`"))?,
        )
        .map_err(|e| HostError::params(format!("bad param `classes`: {e}")))?;
        let expires = match params.get("expiresAtMs") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or_else(|| HostError::params("bad param `expiresAtMs`"))?,
            ),
        };
        let core = self.core()?;
        let record = core
            .link
            .set_grants(device_id, &classes, expires, revision)?;
        Ok(serde_json::to_value(record).unwrap_or_else(|_| json!({})))
    }

    pub(crate) fn revoke(self: &Arc<Self>, device_id: &str) -> Result<Value, HostError> {
        let core = self.core()?;
        let record = self.find_record(&core, device_id)?;
        let told = revoke::revoke_and_tell(
            &core.link,
            core.identity.device_id(),
            &record,
            &self.parting,
            &Removal {
                shared: self,
                core: &core,
            },
        )
        .map_err(|error| match error {
            RevokeError::Link(error) => HostError::from(error),
            RevokeError::StillActive => {
                HostError::new("not_revoked", "the device's record was not revoked")
            }
        })?;
        // The device is unpaired whatever this answers; the answer is given once the rest is done.
        let stopped = stop_unpaired_phone(&self.p, &record);
        phone_outbox::drop_device(device_id);
        self.p.owner.push_forget(device_id);
        lock(&self.mesh_up).remove(device_id);
        self.circle_revoke_all(&core, device_id);
        self.circle_revoke_plan(&core, &record);
        if record.is_guest() {
            self.relay_admit_close(&core, &record.pairing_id);
        }
        self.p.emit(
            "device.revoked",
            json!({ "deviceId": device_id, "by": "local" }),
        );
        self.wake();
        stopped.map_err(|error| {
            HostError::new(
                &error.code,
                format!("the phone is unpaired, but: {}", error.message),
            )
        })?;
        Ok(json!({
            "revoked": true,
            "deviceId": device_id,
            "peerNotified": told.notified,
            "peerQueued": told.queued,
        }))
    }

    pub(crate) fn with_outbox<R>(&self, f: impl FnOnce(&Outbox<'_>) -> R) -> R {
        f(&Outbox {
            dir: &self.p.root,
            path: self.p.root.join("circle-outbox.json"),
            io: &self.outbox_io,
            failed: &|error| {
                log::error("device.circle.outbox_failed", json!({ "error": error }));
            },
        })
    }

    pub(crate) fn circle_send(
        self: &Arc<Self>,
        recipient_id: String,
        method: &'static str,
        subject: String,
        signed: Option<(Value, u64)>,
    ) {
        let created_ms = now_ms();
        let expires_ms = signed
            .as_ref()
            .map_or(created_ms.saturating_add(CIRCLE_INTENT_MAX_MS), |(_, e)| *e);
        let entry = OutboxEntry {
            id: format!("{method}|{recipient_id}|{subject}"),
            recipient: recipient_id,
            method: method.to_string(),
            subject,
            created_ms,
            expires_ms,
            signed: signed.map(|(message, _)| message),
        };
        self.with_outbox(|outbox| outbox.push(entry));
        *lock(&self.pump_due) = Instant::now();
        self.wake();
    }

    pub(crate) fn circle_pump_if_due(self: &Arc<Self>) {
        if Instant::now() < *lock(&self.pump_due) || self.stop.load(Ordering::SeqCst) {
            return;
        }
        if self.pump_running.swap(true, Ordering::SeqCst) {
            return;
        }
        *lock(&self.pump_due) = Instant::now() + CIRCLE_OUTBOX_BACKSTOP;
        let shared = self.clone();
        let spawned = std::thread::Builder::new()
            .name(self.p.names.thread("circle"))
            .spawn(move || {
                log::thread_ended(
                    "circle_pump",
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.circle_pump())),
                );
                shared.pump_running.store(false, Ordering::SeqCst);
            });
        if let Err(error) = spawned {
            self.pump_running.store(false, Ordering::SeqCst);
            log::error(
                "device.circle.thread_failed",
                json!({ "error": error.to_string() }),
            );
        }
    }

    fn circle_pump(self: &Arc<Self>) {
        let Ok(core) = self.core() else {
            *lock(&self.pump_due) = Instant::now() + CIRCLE_OUTBOX_QUICK;
            return;
        };
        self.check_key_announce_if_new(&core);
        self.circle_pull(&core);
        self.circle_wipe_retry(&core);
        let host = Pump {
            shared: self,
            core: &core,
        };
        if self.with_outbox(|outbox| circle_outbox::pump(outbox, CIRCLE_REVOKE, &host)) {
            let mut due = lock(&self.pump_due);
            *due = (*due).min(Instant::now() + CIRCLE_OUTBOX_QUICK);
        }
    }

    pub(crate) fn check_key_announce_if_new(self: &Arc<Self>, core: &Arc<Core>) {
        let current = rightkit_owner_approvals::approval_sig::engine_owner_check_key()
            .and_then(|(_, _, binding)| binding.map(|b| b.signature));
        {
            let mut announced = lock(&self.check_key_announced);
            if current.is_none() || *announced == current {
                return;
            }
            *announced = current;
        }
        let Ok(registry) = core.link.registry() else {
            return;
        };
        let me = core.identity.device_id().to_string();
        for member in circle_outbox::told_of(&registry, &me) {
            self.circle_send(member, CIRCLE_CHECKKEY, me.clone(), None);
        }
    }

    pub(crate) fn circle_announce(self: &Arc<Self>, core: &Arc<Core>, new_id: &str) {
        let Ok(registry) = core.link.registry() else {
            return;
        };
        let me = core.identity.device_id().to_string();
        let owed = circle_outbox::announcement(&registry, &me, new_id);
        if owed.list_to_new {
            self.circle_send(new_id.to_string(), CIRCLE_MEMBERS, new_id.to_string(), None);
        }
        for member in owed.introduce_to {
            self.circle_send(member, CIRCLE_INTRODUCE, new_id.to_string(), None);
        }
    }

    pub(crate) fn circle_revoke_all(self: &Arc<Self>, core: &Arc<Core>, target_id: &str) {
        let Ok(registry) = core.link.registry() else {
            return;
        };
        for (to, value, expires) in
            circle_outbox::revocations(&core.link, &registry, target_id, now_ms())
        {
            self.circle_send(
                to,
                CIRCLE_REVOKE,
                target_id.to_string(),
                Some((value, expires)),
            );
        }
    }

    pub(crate) fn send_revoke_notice(&self, core: &Arc<Core>, record: &PairedDevice) -> bool {
        let message = core.link.make_revoke(core.identity.device_id(), now_ms());
        let Ok(params) = serde_json::to_value(&message) else {
            return false;
        };
        self.mesh_call(record, REVOKE_NOTICE, params, NOTICE_WAIT)
            .is_ok()
    }

    pub(crate) fn send_request(
        self: &Arc<Self>,
        device_id: &str,
        effect: EffectClass,
        payload: &Value,
    ) -> Result<Value, HostError> {
        let core = self.core()?;
        let record = self.find_record(&core, device_id)?;
        let params =
            link_inbound::outgoing_request(&core.identity, &record, effect, payload, now_ms())?;
        self.mesh_call(&record, LINK_REQUEST, params, MESH_CALL_WAIT)
    }
}

struct Pump<'a> {
    shared: &'a Arc<Shared>,
    core: &'a Arc<Core>,
}

impl PumpHost for Pump<'_> {
    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::SeqCst)
    }

    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn record(&self, device_id: &str) -> Result<Option<PairedDevice>, LinkError> {
        self.core.link.device(device_id)
    }

    fn build(&self, entry: &OutboxEntry, now: u64) -> Result<Option<Value>, LinkError> {
        circle_outbox::build(
            &self.core.link,
            &CircleMethods {
                members: CIRCLE_MEMBERS,
                introduce: CIRCLE_INTRODUCE,
                check_key: CIRCLE_CHECKKEY,
                revoke: CIRCLE_REVOKE,
            },
            entry,
            || relay_setting(&self.shared.p),
            now,
        )
    }

    fn deliver(
        &self,
        record: &PairedDevice,
        entry: &OutboxEntry,
        params: &Value,
    ) -> Result<(), Undelivered> {
        let method: &str = match entry.method.as_str() {
            CIRCLE_MEMBERS => CIRCLE_MEMBERS,
            CIRCLE_INTRODUCE => CIRCLE_INTRODUCE,
            CIRCLE_CHECKKEY => CIRCLE_CHECKKEY,
            RELAY_ADMIT => RELAY_ADMIT,
            _ => CIRCLE_REVOKE,
        };
        self.shared
            .mesh_call(record, method, params.clone(), MESH_CALL_WAIT)
            .map(|_| ())
            .map_err(|e| Undelivered {
                code: e.code,
                retryable: e.retryable,
            })
    }

    fn mail(&self, entry: &OutboxEntry, record: &PairedDevice, params: Value) {
        self.shared.mail_removal(entry, record, params);
    }

    fn expired(&self, entry: &OutboxEntry) {
        self.shared.p.emit(
            "device.circle.undelivered",
            json!({ "deviceId": entry.recipient, "method": entry.method, "reason": "expired" }),
        );
    }

    fn refused(&self, entry: &OutboxEntry, code: &str) {
        self.shared.p.emit(
            "device.circle.refused",
            json!({ "deviceId": entry.recipient, "method": entry.method, "reason": code }),
        );
    }
}

struct Removal<'a> {
    shared: &'a Shared,
    core: &'a Arc<Core>,
}

impl RevokeHost for Removal<'_> {
    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn removing(&self, device_id: &str) {
        self.shared.p.share.device_removed(device_id);
    }

    fn cut_off(&self, device_id: &str, public_key: &str) {
        cut_off_device(&self.shared.p, device_id, public_key);
    }

    fn send_notice(&self, record: &PairedDevice) -> bool {
        self.shared.send_revoke_notice(self.core, record)
    }

    fn deposit_parting(
        &self,
        record: &PairedDevice,
        notice: Value,
        cut_off: &mut dyn FnMut() -> bool,
    ) -> Option<bool> {
        let mail = self.shared.p.mail.current()?;
        let key = unhex::<32>(&record.public_key).ok()?;
        let item = MailItem::Link {
            method: REVOKE_NOTICE.to_string(),
            params: notice,
        };
        Some(matches!(
            mail.deposit_unless(&key, &item, &mut || cut_off()),
            Ok(Some(_))
        ))
    }
}

/// Where a collected mail item enters: each kind passes the same checks as on a live link.
struct MailDoor<'a> {
    core: &'a Arc<Core>,
}

impl MailHost for MailDoor<'_> {
    fn take_small(&self, from: &PeerInfo, body: &[u8]) -> u8 {
        take_small(&self.core.inbound.p, from, body)
    }

    fn settled(&self, device_id: &str, seq: u64, verdict: u8) {
        let p = &self.core.inbound.p;
        p.share.mailbox_settled(
            device_id,
            seq,
            small_answer(p, verdict).unwrap_or(Err(SmallFailure::NoAnswer)),
        );
    }

    fn link(&self, endpoint_hex: &str, method: &str, params: &Value) -> Result<(), MailRefusal> {
        self.core
            .inbound
            .dispatch(&Peer::Mesh(endpoint_hex), method, params)
            .map(drop)
            .map_err(mail_refusal)
    }

    fn chat(&self, device_id: &str, method: &str, request: &Value) -> ChatTaken {
        let record = match self.core.link.device(device_id) {
            Ok(Some(record)) => record,
            Ok(None) => return ChatTaken::UnknownDevice,
            Err(_) => return ChatTaken::Unreadable,
        };
        ChatTaken::Served(
            serve_chat(&self.core.inbound.p, &record, method, request).map_err(mail_refusal),
        )
    }

    fn delivered(&self, params: &Value, answer: &Value) {
        chat_settled(params, answer);
    }

    fn refused(&self, device_id: &str, method: &str, code: &str) {
        log::warn(
            "device.mailbox.item_refused",
            json!({ "device": device_id, "method": method, "code": code }),
        );
    }
}

fn mail_refusal(error: HostError) -> MailRefusal {
    MailRefusal {
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

fn mail_item(core: &Arc<Core>, from: &PeerInfo, item: MailItem) -> Taken {
    let methods = MailMethods {
        link: &[REVOKE_NOTICE, CIRCLE_REVOKE],
        chat: &[DELIVER, RECEIPT],
        deliver: DELIVER,
    };
    mail_route::route(from, item, &methods, &MailDoor { core })
}
