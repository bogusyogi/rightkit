//! Pairing on the computer that admits: the offered code or join link, the enrollment requests that
//! ask for one, the owner check before anything is made or approved, and the push key.
//!
//! `JOIN_REQUESTS` is always taken before the `host` lock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_fs::digest::hex;
use rightkit_mesh::SyncMesh;
use rightkit_mesh::devicelink::circle::{
    EndorsementBatch, EndorsementBatchExt, TokenGrant, wire_platform_is_computer,
};
use rightkit_mesh::devicelink::join_admission::{
    GrantRefusal, PendingAdmissions, PreparedSecrets, redeem_prepared,
};
use rightkit_mesh::devicelink::join_request::{
    self as join_queue, GateRefusal, JoinRequest, ReqBinding, ReqState, Unpublishable,
    cancel_binding, parse_request_id,
};
use rightkit_mesh::devicelink::join_token::JoinToken;
use rightkit_mesh::devicelink::pair_hooks::{OfferAdmission, PairHooks, PairHost};
use rightkit_mesh::devicelink::pair_session::{
    self, DecideError, OfferPlan, OpenError, PairingSlot,
};
use rightkit_mesh::devicelink::relay_admit::{self, EnrolSlot};
use rightkit_mesh::devicelink::{
    GUEST_LEASE_DEFAULT_MS, GUEST_LEASE_MAX_MS, LinkError, PAIRING_TTL_MS, PairedDevice,
};
use rightkit_mesh::pair_stream::Redial;
use rightkit_owner_approvals::approval_sig::OwnerCheckProof;
use rightkit_remote_gateway::unlock::{self, Admission};
use serde_json::{Value, json};

use crate::consts::{MESH_DIAL_WAIT, MESH_PAIR_PORT};
use crate::error::{HostError, channel_error, str_param};
use crate::live::{close_live, cut_off_device};
use crate::log;
use crate::ports::{Ports, Say};
use crate::relay_admission::GUEST_ENROL;
use crate::settings::{listen_setting, relay_setting};
use crate::shared::{Core, Shared};
use crate::util::{audit, lock, now_ms};

/// Guest links not yet redeemed: (pairing id, lease, link expiry).
pub(crate) static GUEST_JOINS: Mutex<Vec<(String, u64, u64)>> = Mutex::new(Vec::new());

/// The signed admissions waiting for their pairing to be decided.
pub(crate) static ADMIT_PENDING: PendingAdmissions<(OwnerCheckProof, Admission)> =
    PendingAdmissions::new();

static JOIN_PREPARED: PreparedSecrets = PreparedSecrets::new();
const JOIN_PREPARED_TTL_MS: u64 = 3 * 60 * 1000;

static JOIN_NOTCH_POLL_MS: AtomicU64 = AtomicU64::new(0);
pub(crate) static JOIN_REQUESTS: Mutex<Vec<JoinRequest>> = Mutex::new(Vec::new());

fn request_id_param(params: &Value) -> Result<String, HostError> {
    parse_request_id(str_param(params, "requestId")?).ok_or_else(|| {
        HostError::params("`requestId` is 32 to 64 hex digits (random, made by the caller)")
    })
}

fn listen_off() -> HostError {
    HostError::new(
        "listen_off",
        "turn on Accept device links first: a paired device needs this computer listening",
    )
}

fn join_request(
    p: &Ports,
    params: &Value,
    requests: &mut Vec<JoinRequest>,
) -> Result<(Value, Vec<String>), HostError> {
    let id = request_id_param(params)?;
    if !listen_setting(p) {
        return Err(listen_off());
    }
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let (expires_ms, cancel) = join_queue::add(requests, id, name, now_ms(), PAIRING_TTL_MS)
        .map_err(|_| HostError::params("that requestId is already used"))?;
    audit("join.requested", json!({}));
    Ok((json!({ "ok": true, "expiresAtMs": expires_ms }), cancel))
}

pub(crate) fn join_request_status(params: &Value) -> Result<Value, HostError> {
    let id = request_id_param(params)?;
    let mut requests = lock(&JOIN_REQUESTS);
    let now = now_ms();
    let status = join_queue::status(&mut requests, &id, now);
    let notch_seen = now.saturating_sub(JOIN_NOTCH_POLL_MS.load(Ordering::Relaxed)) < 20_000;
    Ok(join_queue::status_answer(status, notch_seen))
}

pub(crate) fn push_key_status(p: &Ports) -> Result<Value, HostError> {
    p.owner.push_key_status()
}

pub(crate) fn join_request_pending() -> Value {
    let now = now_ms();
    JOIN_NOTCH_POLL_MS.store(now, Ordering::Relaxed);
    let requests = lock(&JOIN_REQUESTS);
    join_queue::pending_answer(join_queue::pending(&requests, now))
}

pub(crate) fn join_request_deny(params: &Value) -> Result<Value, HostError> {
    let id = request_id_param(params)?;
    let mut requests = lock(&JOIN_REQUESTS);
    if join_queue::deny(&mut requests, &id) {
        audit("join.denied", json!({ "by": "owner" }));
    }
    Ok(json!({ "ok": true }))
}

fn join_request_gate(p: &Ports, id: &str) -> Result<Arc<ReqBinding>, HostError> {
    let requests = lock(&JOIN_REQUESTS);
    join_queue::gate(&requests, id, now_ms()).map_err(|refusal| match refusal {
        GateRefusal::Unknown => HostError::new("request_unknown", "no such enrollment request"),
        GateRefusal::Expired => HostError::new("request_expired", p.say(Say::RequestExpired)),
        GateRefusal::Closed => HostError::new(
            "request_closed",
            "the enrollment request was already answered or denied",
        ),
        GateRefusal::RetryLater => HostError::new(
            "retry_later",
            "too many failed owner checks; wait before trying again",
        ),
    })
}

fn join_request_failed(id: &str) {
    let now = now_ms();
    let mut requests = lock(&JOIN_REQUESTS);
    join_queue::record_failure(&mut requests, id, now, |fails, locked| {
        audit(
            "join.owner_check_failed",
            json!({ "fails": fails, "locked": locked }),
        );
    });
}

struct JoinSigned {
    proof: OwnerCheckProof,
    admission: Admission,
    grant: TokenGrant,
    secret: [u8; 32],
}

fn keep_join_grant(pairing_id: &str, signed: Option<JoinSigned>) {
    let Some(signed) = signed else {
        return;
    };
    ADMIT_PENDING.keep(pairing_id, (signed.proof, signed.admission));
}

fn join_check(params: &Value) -> Result<Option<JoinSigned>, HostError> {
    let proof = unlock::authorise_device_op_proof(
        "join",
        params.get("pin").and_then(Value::as_str),
        params.get("challenge").and_then(Value::as_str),
        params.get("sig"),
    )
    .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
    let Some((proof, admission)) = proof else {
        return Ok(None);
    };
    let unknown = || {
        HostError::new(
            "device_challenge_unknown",
            "this owner check is unknown, expired or already used; try again",
        )
    };
    let guest = params.get("guest").and_then(Value::as_bool) == Some(true);
    let (grant, secret) = redeem_prepared(&admission.grants, guest, &JOIN_PREPARED, now_ms())
        .map_err(|refusal| match refusal {
            GrantRefusal::Unknown => unknown(),
            GrantRefusal::ScopeMismatch => HostError::new(
                "scope_mismatch",
                "owner approval was for a different member class",
            ),
        })?;
    Ok(Some(JoinSigned {
        proof,
        admission,
        grant,
        secret,
    }))
}

pub(crate) fn pair_redial(p: &Ports, mesh: Arc<SyncMesh>, key: [u8; 32]) -> Redial {
    Redial {
        mesh,
        key,
        alpn: p.names.alpn_pair,
        wait: MESH_DIAL_WAIT,
        failed: |error| log::step_failed("device.pair.redial_failed", error),
    }
}

/// What the pairing steps of one offer reach in the host.
struct Hooks {
    shared: Arc<Shared>,
    core: Arc<Core>,
}

impl PairHost for Hooks {
    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn emit(&self, event: &str, payload: Value) {
        self.shared.emit(event, payload);
    }

    fn audit(&self, event: &str, fields: Value) {
        audit(event, fields);
    }

    fn info(&self, event: &str, fields: Value) {
        log::info(event, fields);
    }

    fn warn(&self, event: &str, fields: Value) {
        log::warn(event, fields);
    }

    fn step_failed(&self, step: &str, error: LinkError) {
        log::step_failed(step, error);
    }

    fn relay_url(&self) -> String {
        relay_setting(&self.shared.p).unwrap_or_default()
    }

    fn take_guest_lease(&self, pairing_id: &str) -> Option<u64> {
        let mut joins = lock(&GUEST_JOINS);
        joins
            .iter()
            .position(|(id, _, _)| id == pairing_id)
            .map(|at| joins.remove(at).1)
    }

    fn take_admission(&self, pairing_id: &str) -> Option<OfferAdmission> {
        let (proof, admission) = ADMIT_PENDING.take(pairing_id)?;
        Some(OfferAdmission {
            batch: EndorsementBatch::from_check_grants(
                proof,
                admission.bodies.clone(),
                admission.grants.clone(),
            ),
            has_grants: !admission.grants.is_empty(),
        })
    }

    fn cut_off(&self, device_id: &str, public_key: &str) {
        cut_off_device(&self.shared.p, device_id, public_key);
    }

    fn drop_channel(&self, pairing_id: &str) {
        let mut slot = lock(&self.shared.mesh_pair);
        if slot
            .as_ref()
            .is_some_and(|host| host.pairing_id() == pairing_id)
        {
            *slot = None;
        }
    }

    fn paired(&self, device_id: &str) {
        self.shared.circle_announce(&self.core, device_id);
        self.shared.mail_now();
    }

    fn drop_offer(&self, pairing_id: &str) {
        let mut host = lock(&self.shared.host);
        if host
            .pairing
            .as_ref()
            .is_some_and(|slot| slot.pairing_id == pairing_id)
        {
            host.pairing = None;
        }
    }

    fn wake(&self) {
        self.shared.wake();
    }
}

impl Shared {
    pub(crate) fn pair_start(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let signed = join_check(params)?;
        if !listen_setting(&self.p) {
            return Err(listen_off());
        }
        let core = self.core()?;
        let key = core.identity.public_key();
        let started = |slot: &PairingSlot, secret: Option<String>| {
            json!({
                "pairingId": slot.pairing_id,
                "expiresAtMs": slot.expires_at_ms,
                "endpointId": hex(&key),
                "secret": secret,
                "relayUrl": relay_setting(&self.p),
                "addrs": self
                    .p
                    .live
                    .mesh()
                    .map(|mesh| mesh.lan_addrs().iter().map(|a| a.to_string()).collect::<Vec<_>>())
                    .unwrap_or_default(),
            })
        };
        {
            let host = lock(&self.host);
            if let Some(slot) = host.pairing.as_ref() {
                slot.supersede(now_ms()).map_err(|_| {
                    HostError::new(
                        "pairing_open",
                        "a device is waiting for your approval; answer it first",
                    )
                })?;
            }
        }
        let (slot, token) = self.open_pairing(&core, true, false, signed.as_ref(), false, None)?;
        keep_join_grant(&slot.pairing_id, signed);
        let answer = started(&slot, token.map(|t| hex(&t.secret)));
        lock(&self.host).pairing = Some(slot);
        self.wake();
        Ok(answer)
    }

    fn open_pairing(
        self: &Arc<Self>,
        core: &Arc<Core>,
        join: bool,
        strict: bool,
        signed: Option<&JoinSigned>,
        request_bound: bool,
        request: Option<Arc<ReqBinding>>,
    ) -> Result<(PairingSlot, Option<JoinToken>), HostError> {
        let relay = relay_setting(&self.p);
        let mesh = self.ensure_mesh(core, relay.as_deref(), true, false)?;
        let plan = OfferPlan {
            port: MESH_PAIR_PORT,
            relay,
            addrs: mesh.lan_addrs(),
            signed: signed.map(|signed| (&signed.grant, signed.secret)),
            join,
            strict,
            deadline_ms: request.as_ref().map(|b| b.deadline_ms),
        };
        let (slot, token) = pair_session::open_offer(
            &core.link,
            core.identity.clone(),
            plan,
            now_ms(),
            |pairing_id, view| {
                Box::new(PairHooks::new(
                    Hooks {
                        shared: self.clone(),
                        core: core.clone(),
                    },
                    core.link.clone(),
                    view,
                    pairing_id,
                    request_bound,
                    request.clone(),
                ))
            },
        )
        .map_err(|error| match error {
            OpenError::Link(error) => HostError::from(error),
            OpenError::Channel(error) => channel_error(&error),
        })?;
        *lock(&self.mesh_pair) = Some(slot.channel.clone());
        Ok((slot, token))
    }

    pub(crate) fn join_create(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let bound = match params.get("requestId") {
            Some(_) => {
                if params.get("guest").and_then(Value::as_bool) == Some(true) {
                    return Err(HostError::params(
                        "an enrollment request adds a computer, not a guest",
                    ));
                }
                let id = request_id_param(params)?;
                let binding = join_request_gate(&self.p, &id)?;
                Some((id, binding))
            }
            None => None,
        };
        let binding = bound.as_ref().map(|(_, binding)| binding.clone());
        let bound = bound.map(|(id, _)| id);
        let signed = match join_check(params) {
            Ok(signed) => signed,
            Err(error) => {
                if let Some(id) = bound.as_deref() {
                    join_request_failed(id);
                }
                return Err(error);
            }
        };
        if params.get("guest").and_then(Value::as_bool) == Some(true) && signed.is_none() {
            return Err(HostError::new(
                "owner_check_required",
                "a guest link needs the owner check (Touch ID or Hello), not a PIN",
            ));
        }
        if !listen_setting(&self.p) {
            return Err(listen_off());
        }
        let core = self.core()?;
        let replaced = match lock(&self.host).pairing.as_ref() {
            Some(slot) => slot.supersede_join(now_ms()).map_err(|_| {
                HostError::new(
                    "pairing_open",
                    "a pairing is open on this computer; finish or cancel it first",
                )
            })?,
            None => None,
        };
        if let Some(old) = replaced {
            let enrolling = lock(&GUEST_ENROL).iter().any(|s| s.pairing_id == old);
            if enrolling {
                self.relay_admit_close(&core, &old);
            }
        }
        let (mut slot, token) = self.open_pairing(
            &core,
            true,
            true,
            signed.as_ref(),
            bound.is_some(),
            binding.clone(),
        )?;
        keep_join_grant(&slot.pairing_id, signed);
        let guest = params.get("guest").and_then(Value::as_bool) == Some(true);
        let lease = params
            .get("leaseMs")
            .and_then(Value::as_u64)
            .unwrap_or(GUEST_LEASE_DEFAULT_MS);
        if guest {
            let mut joins = lock(&GUEST_JOINS);
            joins.retain(|(_, _, until)| *until > now_ms());
            joins.push((slot.pairing_id.clone(), lease, slot.expires_at_ms));
        }
        let Some(token) = token else {
            return Err(HostError::new("join_unavailable", "no join token was made"));
        };
        let text = token.encode();
        let mut answer = json!({
            "token": text,
            "command": self.p.say(Say::JoinCommand(&text)),
            "pairingId": slot.pairing_id,
            "expiresAtMs": slot.expires_at_ms,
        });
        if guest && token.relay.is_some() {
            let state = match relay_admit::bootstrap_key(&token.secret, &token.pairing_id) {
                Ok(bootstrap) => {
                    let lease_until = slot
                        .expires_at_ms
                        .saturating_add(lease.min(GUEST_LEASE_MAX_MS));
                    {
                        let mut slots = lock(&GUEST_ENROL);
                        let now = now_ms();
                        slots.retain(|s| s.expires_ms > now && s.pairing_id != slot.pairing_id);
                        slots.push(EnrolSlot {
                            pairing_id: slot.pairing_id.clone(),
                            bootstrap,
                            expires_ms: slot.expires_at_ms,
                            lease_until_ms: lease_until,
                            guest: None,
                        });
                    }
                    let sent = self.relay_admit_send(
                        &core,
                        &slot.pairing_id,
                        json!({
                            "op": "bootstrap",
                            "pairingId": slot.pairing_id,
                            "bootstrapKey": hex(&bootstrap),
                            "expiresAtMs": slot.expires_at_ms,
                            "leaseExpiresAtMs": lease_until,
                        }),
                        slot.expires_at_ms,
                    );
                    let listed = self.relay_access_admit(
                        &slot.pairing_id,
                        &hex(&bootstrap),
                        slot.expires_at_ms,
                    );
                    if sent.is_empty() && !listed {
                        "no_server"
                    } else {
                        "queued"
                    }
                }
                Err(_) => "unavailable",
            };
            answer["relayAdmission"] = json!(state);
        }
        if params.get("guest").and_then(Value::as_bool) == Some(true) {
            match self.p.app.linux_offer(&text) {
                Ok(linux) => answer["linux"] = linux,
                Err(why) => answer["linuxUnavailable"] = json!(why),
            }
        }
        if let Some(id) = bound.as_deref() {
            let command = answer["command"].as_str().unwrap_or_default().to_string();
            let pairing_id = slot.pairing_id.clone();
            let fail_closed = |slot: &PairingSlot, code: &'static str, message: &str| {
                slot.channel.close();
                ADMIT_PENDING.forget(&slot.pairing_id);
                HostError::new(code, message.to_string())
            };
            let mut requests = lock(&JOIN_REQUESTS);
            let (at, expires) =
                match join_queue::publishable(&requests, id, binding.as_ref(), now_ms()) {
                    Ok(found) => found,
                    Err(Unpublishable::Closed) => {
                        return Err(fail_closed(
                            &slot,
                            "request_closed",
                            &self.p.say(Say::RequestClosed),
                        ));
                    }
                    Err(Unpublishable::NotBound) => {
                        return Err(fail_closed(
                            &slot,
                            "request_closed",
                            "the link was not bound to its request; no link was made",
                        ));
                    }
                };
            let timer_binding = requests[at].binding.clone();
            let weak = Arc::downgrade(self);
            let timer_pairing = pairing_id.clone();
            let spawned = std::thread::Builder::new()
                .name(self.p.names.thread("join-request-expiry"))
                .spawn(move || {
                    let wait = expires.saturating_sub(now_ms());
                    rightkit_wait::named("devicelink_host join_create pause")
                        .settle(Duration::from_millis(wait.saturating_add(250)));
                    cancel_binding(&timer_binding);
                    if let Some(shared) = weak.upgrade() {
                        let _requests = lock(&JOIN_REQUESTS);
                        shared.close_join_pairing(&timer_pairing);
                    }
                });
            if spawned.is_err() {
                return Err(fail_closed(
                    &slot,
                    "timer_unavailable",
                    "the link's expiry timer could not start; no link was made",
                ));
            }
            slot.expires_at_ms = slot.expires_at_ms.min(expires);
            lock(&self.host).pairing = Some(slot);
            requests[at].state = ReqState::Ready(command);
            requests[at].pairing_id = Some(pairing_id);
            drop(requests);
            self.wake();
            return Ok(json!({
                "ok": true,
                "bound": true,
                "pairingId": answer["pairingId"],
                "expiresAtMs": answer["expiresAtMs"],
            }));
        }
        lock(&self.host).pairing = Some(slot);
        self.wake();
        Ok(answer)
    }

    pub(crate) fn join_request_call(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let mut requests = lock(&JOIN_REQUESTS);
        let (answer, cancel) = join_request(&self.p, params, &mut requests)?;
        for pairing_id in cancel {
            self.close_join_pairing(&pairing_id);
        }
        Ok(answer)
    }

    pub(crate) fn close_join_pairing(&self, pairing_id: &str) {
        let host = lock(&self.host);
        if let Some(slot) = host
            .pairing
            .as_ref()
            .filter(|slot| slot.join && slot.pairing_id == pairing_id)
        {
            slot.close_unless_ended();
        }
        ADMIT_PENDING.forget(pairing_id);
    }

    pub(crate) fn join_cancel(self: &Arc<Self>) -> Result<Value, HostError> {
        let cancelled = {
            let host = lock(&self.host);
            match host.pairing.as_ref().filter(|slot| slot.join) {
                Some(slot) => {
                    slot.channel.close();
                    ADMIT_PENDING.forget(&slot.pairing_id);
                    Some(slot.pairing_id.clone())
                }
                None => None,
            }
        };
        let Some(pairing_id) = cancelled else {
            return Ok(json!({ "ok": true, "cancelled": false }));
        };
        let enrolling = lock(&GUEST_ENROL)
            .iter()
            .any(|s| s.pairing_id == pairing_id);
        if enrolling && let Ok(core) = self.core() {
            self.relay_admit_close(&core, &pairing_id);
        }
        Ok(json!({ "ok": true, "cancelled": true }))
    }

    pub(crate) fn pair_pending(&self) -> Result<Value, HostError> {
        let host = lock(&self.host);
        let Some(slot) = host.pairing.as_ref() else {
            return Ok(json!({ "open": false, "pending": null }));
        };
        let view = lock(&slot.view);
        Ok(pair_session::pending_answer(
            &view,
            &slot.pairing_id,
            slot.expires_at_ms,
            now_ms(),
        ))
    }

    pub(crate) fn owner_challenge(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let (op, admission) = match str_param(params, "op")? {
            "join" => {
                let core = self.core()?;
                let link = &core.link;
                let now = now_ms();
                let (mut grant, secret) = link.prepare_token_grant(now)?;
                grant.relay = relay_setting(&self.p).unwrap_or_default();
                if params.get("guest").and_then(Value::as_bool) == Some(true) {
                    let lease = params
                        .get("leaseMs")
                        .and_then(Value::as_u64)
                        .unwrap_or(GUEST_LEASE_DEFAULT_MS)
                        .min(GUEST_LEASE_MAX_MS);
                    if lease == 0 {
                        return Err(HostError::params("guest lease must be positive"));
                    }
                    grant.member_class = "guest".to_string();
                    grant.lease_expires_at_ms = now.saturating_add(lease);
                }
                let bodies = link.plan_grant_endorsements(now)?;
                JOIN_PREPARED.keep(&grant.pairing_id, secret, now, JOIN_PREPARED_TTL_MS);
                (
                    "join".to_string(),
                    Some(Admission {
                        bodies,
                        grants: vec![grant],
                        new_device_id: String::new(),
                        transcript_hash: String::new(),
                    }),
                )
            }
            "approve" => {
                let pairing_id = str_param(params, "pairingId")?;
                let pending = lock(&self.host)
                    .pairing
                    .as_ref()
                    .filter(|slot| slot.pairing_id == pairing_id)
                    .and_then(|slot| lock(&slot.view).pending.clone());
                let admission = match pending {
                    Some(pending) => {
                        let bodies = self.core()?.link.plan_endorsements(
                            pending.joiner_device_id(),
                            pending.joiner_key(),
                            wire_platform_is_computer(pending.joiner_platform()),
                            pending.joiner_check().cloned(),
                            now_ms(),
                        )?;
                        Some(Admission {
                            bodies,
                            grants: Vec::new(),
                            new_device_id: pending.joiner_device_id().to_string(),
                            transcript_hash: pending.transcript_hash_hex(),
                        })
                    }
                    None => None,
                };
                (format!("approve:{pairing_id}"), admission)
            }
            "push.key" => (format!("push.key:{}", str_param(params, "digest")?), None),
            "push.key.clear" => ("push.key.clear".to_string(), None),
            _ => {
                return Err(HostError::params(
                    "`op` is join, approve, push.key or push.key.clear",
                ));
            }
        };
        unlock::device_challenge_admit(&op, admission)
            .map_err(|refusal| HostError::new(refusal.code, refusal.message))
    }

    pub(crate) fn pair_approve(&self, params: &Value) -> Result<Value, HostError> {
        let pairing_id = str_param(params, "pairingId")?;
        let op = format!("approve:{pairing_id}");
        let proof = unlock::authorise_device_op_proof(
            &op,
            params.get("pin").and_then(Value::as_str),
            params.get("challenge").and_then(Value::as_str),
            params.get("sig"),
        )
        .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
        if let Some((proof, admission)) = proof {
            let waiting = lock(&self.host)
                .pairing
                .as_ref()
                .filter(|slot| slot.pairing_id == pairing_id)
                .and_then(|slot| lock(&slot.view).pending.clone());
            let matches = waiting.as_ref().is_some_and(|p| {
                p.joiner_device_id() == admission.new_device_id
                    && admission
                        .body(&admission.new_device_id)
                        .is_some_and(|b| b.public_key == p.joiner_key())
                    && p.transcript_hash_hex() == admission.transcript_hash
            });
            if !matches {
                return Err(HostError::new(
                    "device_challenge_unknown",
                    "the owner check named another device; try again",
                ));
            }
            ADMIT_PENDING.keep(pairing_id, (proof, admission));
        }
        self.pair_decide(pairing_id, true)
    }

    pub(crate) fn admit_set(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        unlock::authorise_device_op(
            "join",
            None,
            params.get("challenge").and_then(Value::as_str),
            params.get("sig"),
        )
        .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
        let device_id = str_param(params, "deviceId")?;
        let allowed = params
            .get("allowed")
            .and_then(Value::as_bool)
            .ok_or_else(|| HostError::params("missing param `allowed`"))?;
        let stored = self.core()?.link.set_admit(device_id, allowed);
        let record = ending_on_removal(allowed, stored, |key| close_live(&self.p, key))?;
        Ok(json!({ "deviceId": record.device.device_id, "admit": record.admit }))
    }

    pub(crate) fn push_key_set(&self, params: &Value) -> Result<Value, HostError> {
        let key_id = str_param(params, "keyId")?;
        let team_id = str_param(params, "teamId")?;
        let p8 = str_param(params, "p8")?;
        let op = format!(
            "push.key:{}",
            self.p.owner.push_key_digest(key_id, team_id, p8)
        );
        unlock::authorise_device_op(
            &op,
            params.get("pin").and_then(Value::as_str),
            params.get("challenge").and_then(Value::as_str),
            params.get("sig"),
        )
        .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
        announced(self.p.owner.push_key_set(key_id, team_id, p8), || {
            self.p.owner.push_key_changed()
        })?;
        log::info("push.key_set", json!({}));
        Ok(json!({ "configured": true, "keyId": key_id, "teamId": team_id }))
    }

    pub(crate) fn push_key_clear(&self, params: &Value) -> Result<Value, HostError> {
        unlock::authorise_device_op(
            "push.key.clear",
            params.get("pin").and_then(Value::as_str),
            params.get("challenge").and_then(Value::as_str),
            params.get("sig"),
        )
        .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
        let removed = announced(self.p.owner.push_key_clear(), || {
            self.p.owner.push_key_changed()
        })?;
        log::info("push.key_cleared", json!({}));
        Ok(json!({ "configured": false, "removed": removed }))
    }

    pub(crate) fn pair_decide(&self, pairing_id: &str, approve: bool) -> Result<Value, HostError> {
        {
            let host = lock(&self.host);
            if let Some(slot) = host.pairing.as_ref().filter(|s| s.pairing_id == pairing_id) {
                pair_session::decide(&slot.view, &slot.channel, approve).map_err(|error| {
                    match error {
                        DecideError::NotReady => HostError::retry(
                            "not_ready",
                            "the other computer has not confirmed the code yet",
                        ),
                        DecideError::Ended => {
                            HostError::new("session_ended", "the pairing already ended")
                        }
                    }
                })?;
                return Ok(json!({ "ok": true }));
            }
        }
        if approve {
            return Err(HostError::new(
                "unknown_pairing",
                "no pairing session on this computer has that id",
            ));
        }
        let join = lock(&self.join).clone();
        if let Some(slot) = join
            && lock(&slot.pairing_id).as_deref() == Some(pairing_id)
        {
            slot.cancelled.store(true, Ordering::SeqCst);
            *lock(&slot.code_tx) = None;
            return Ok(json!({ "ok": true }));
        }
        Err(HostError::new(
            "unknown_pairing",
            "no pairing session on this computer has that id",
        ))
    }
}

/// `end` gets the key of a device whose `admit` or terminal was just removed: not of one that was given it, and
/// nothing after a refusal.
pub(crate) fn ending_on_removal<E>(
    allowed: bool,
    stored: Result<PairedDevice, E>,
    end: impl FnOnce(&str),
) -> Result<PairedDevice, E> {
    if let Ok(record) = &stored
        && !allowed
    {
        end(&record.public_key);
    }
    stored
}

/// `changed` runs once the stored key did change, never after a refusal.
fn announced<T, E>(stored: Result<T, E>, changed: impl FnOnce()) -> Result<T, E> {
    if stored.is_ok() {
        changed();
    }
    stored
}

#[cfg(test)]
mod key_change_tests {
    use super::announced;

    #[test]
    fn the_alert_sender_hears_of_a_key_only_once_it_was_stored() {
        let mut told = 0;
        assert_eq!(announced::<_, ()>(Ok(false), || told += 1), Ok(false));
        assert_eq!(told, 1);
        assert_eq!(
            announced::<(), _>(Err("refused"), || told += 1),
            Err("refused")
        );
        assert_eq!(told, 1);
    }
}

#[cfg(test)]
mod admit_removal_tests {
    use rightkit_mesh::devicelink::PairedDevice;
    use serde_json::json;

    use super::ending_on_removal;

    fn ended(allowed: bool, stored: Result<PairedDevice, ()>) -> Vec<String> {
        let mut keys = Vec::new();
        let _ = ending_on_removal(allowed, stored, |key| keys.push(key.to_string()));
        keys
    }

    #[test]
    fn removing_admit_closes_that_devices_connections() {
        let record: PairedDevice = serde_json::from_value(json!({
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
        }))
        .expect("a registry record");
        assert_eq!(ended(false, Ok(record.clone())), ["ab"]);
        assert!(ended(true, Ok(record)).is_empty());
        assert!(ended(false, Err(())).is_empty());
    }
}
