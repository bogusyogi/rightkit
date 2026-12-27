//! Admitting a guest to the relay: what the deciding computer registers, what the computer that
//! made the guest link forwards to it, and how a guest asks.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rightkit_mesh::devicelink::join_token::JoinToken;
use rightkit_mesh::devicelink::relay_admit::{AdmitBounds, AdmitRefusal, EnrolSlot};
use rightkit_mesh::devicelink::relay_admit_host::{AdmitFile, ApplyError};
use rightkit_mesh::devicelink::{
    CLOCK_SKEW_MS, DeviceLink, GUEST_LEASE_MAX_MS, MemberRole, PAIRING_TTL_MS, circle_outbox,
};
use rightkit_mesh::link_call::{ok_answer, refusal_answer};
use rightkit_mesh::relay_enrol::{self, AskFailure, AskPlan, Enrolment};
use rightkit_mesh::{BlockingStream, StreamService};
use serde_json::{Value, json};

use crate::consts::{
    ENROL_BUDGET, ENROL_BUDGET_FILE, ENROL_DELIVERY_WAIT, ENROL_DIAL_WAIT, ENROL_LINE_MAX,
    ENROL_RETRY_GAP, ENROL_STREAM_WAIT, ENROL_TRUST_NONE, RELAY_ADMIT, RELAY_ADMIT_PER_MINTER,
    RELAY_ADMIT_STATE_FILE, RELAY_ADMIT_TOTAL,
};
use crate::error::HostError;
use crate::log;
use crate::ports::Ports;
use crate::run::GUEST_PENDING_MS;
use crate::shared::{Core, Inbound, Peer, Shared};
use crate::util::{audit, lock, now_ms};

/// The open guest links whose guest may still ask for the relay.
pub(crate) static GUEST_ENROL: Mutex<Vec<EnrolSlot>> = Mutex::new(Vec::new());

static RELAY_ADMIT_IO: Mutex<()> = Mutex::new(());

pub(crate) struct RelayEnrolService {
    pub(crate) shared: Weak<Shared>,
}

impl StreamService for RelayEnrolService {
    fn serve(&self, peer: [u8; 32], mut stream: BlockingStream) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        stream.control().set_timeout(ENROL_STREAM_WAIT);
        let answer = match shared.relay_enrol_serve(&peer, &mut stream) {
            Ok(result) => ok_answer(result),
            Err(error) => {
                log::warn("device.relay.enrol_refused", json!({ "code": error.code }));
                audit(
                    "link.peer_refused",
                    json!({ "door": "relay_enrol", "reason": error.code }),
                );
                refusal_answer(&error.code, &error.message, error.retryable)
            }
        };
        peer_gone_frame(rightkit_sidecar::write_json_line_flush(
            &mut stream,
            &answer,
            ENROL_LINE_MAX,
        ));
    }
}

pub(crate) fn peer_gone_frame(result: Result<(), rightkit_sidecar::FrameError>) {
    match result {
        Err(rightkit_sidecar::FrameError::Io(error)) => log::peer_gone(Err(error)),
        Err(_) => log::warn("step.failed", json!({ "step": "enrol_answer" })),
        Ok(()) => {}
    }
}

/// Where the relay reads whom it admits; `None` on a computer that does not decide it.
pub(crate) fn relay_admit_file() -> Option<PathBuf> {
    rightkit_mesh::devicelink::host::relay_admit_file()
}

fn admit_file(p: &Ports) -> AdmitFile<'_> {
    AdmitFile {
        root: &p.root,
        state_file: RELAY_ADMIT_STATE_FILE,
        io: &RELAY_ADMIT_IO,
    }
}

pub(crate) fn relay_admit_write(link: &DeviceLink, p: &Ports) {
    let Some(path) = relay_admit_file() else {
        return;
    };
    let published = admit_file(p).publish(link, &path, now_ms());
    if let Some(error) = published.state_error {
        log::warn(
            "device.relay.admit_state_failed",
            json!({ "code": error.code }),
        );
    }
    match published.list {
        Ok(None) => {}
        Ok(Some((entries, enrolments))) => log::info(
            "device.relay.admit_written",
            json!({ "entries": entries, "enrolments": enrolments }),
        ),
        Err(error) => log::error(
            "device.relay.admit_write_failed",
            json!({ "error": error.to_string() }),
        ),
    }
}

fn admit_refusal(refusal: AdmitRefusal) -> HostError {
    use AdmitRefusal as Refused;
    match refusal {
        Refused::OutOfRange => {
            HostError::params("bootstrap key, link expiry or lease out of range")
        }
        Refused::OtherBootstrapKey => HostError::new(
            "conflict",
            "this guest link is registered with another bootstrap key",
        ),
        Refused::BadProof => HostError::new("forbidden", "the guest's key proof does not verify"),
        Refused::GuestWindow => HostError::params("guest admission window out of range"),
        Refused::OtherGuestKey => HostError::new(
            "conflict",
            "another guest key already enrolled for this link",
        ),
        Refused::Revoked => HostError::new("revoked", "that guest key is revoked"),
        Refused::Busy => HostError::new(
            "busy",
            "too many guest links are waiting for relay admission",
        ),
    }
}

impl Inbound {
    pub(crate) fn relay_admit(&self, peer: &Peer<'_>, params: &Value) -> Result<Value, HostError> {
        let caller = self.caller(peer)?;
        if caller.is_guest() || !caller.admit {
            return Err(HostError::new(
                "forbidden",
                "only one of the owner's computers that may admit devices registers a guest for the relay",
            ));
        }
        if relay_admit_file().is_none() {
            return Err(HostError::new(
                "unsupported",
                "this computer does not decide relay admission",
            ));
        }
        let bounds = AdmitBounds {
            link_ttl_ms: PAIRING_TTL_MS,
            skew_ms: CLOCK_SKEW_MS,
            lease_max_ms: GUEST_LEASE_MAX_MS,
            guest_pending_ms: GUEST_PENDING_MS,
            per_minter: RELAY_ADMIT_PER_MINTER,
            total: RELAY_ADMIT_TOTAL,
        };
        let op = admit_file(&self.p)
            .apply(&self.link, &caller, params, &bounds, now_ms())
            .map_err(|error| match error {
                ApplyError::BadPairingId => HostError::params("`pairingId` is 32 lowercase hex"),
                ApplyError::BadOp => HostError::params("`op` is bootstrap, guest or close"),
                ApplyError::Refused(refusal) => admit_refusal(refusal),
                ApplyError::State(e) => HostError {
                    code: e.code.to_string(),
                    message: e.message,
                    retryable: e.retryable,
                },
            })?;
        relay_admit_write(&self.link, &self.p);
        self.p.emit(
            "device.relay.admit",
            json!({ "op": op, "by": caller.device.device_id }),
        );
        Ok(json!({ "admitted": op != "close" }))
    }
}

impl Shared {
    /// Queue `params` for every computer that decides relay admission; returns the queued ids.
    pub(crate) fn relay_admit_send(
        self: &Arc<Self>,
        core: &Arc<Core>,
        pairing_id: &str,
        params: Value,
        expires_ms: u64,
    ) -> Vec<String> {
        let Ok(registry) = core.link.registry() else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for member in registry
            .devices
            .iter()
            .filter(|d| circle_outbox::pushable(d) && !d.is_guest() && d.role == MemberRole::Server)
        {
            let to = member.device.device_id.clone();
            ids.push(format!("{RELAY_ADMIT}|{to}|{pairing_id}"));
            self.circle_send(
                to,
                RELAY_ADMIT,
                pairing_id.to_string(),
                Some((params.clone(), expires_ms)),
            );
        }
        ids
    }

    pub(crate) fn relay_admit_close(self: &Arc<Self>, core: &Arc<Core>, pairing_id: &str) {
        lock(&GUEST_ENROL).retain(|s| s.pairing_id != pairing_id);
        let window = PAIRING_TTL_MS + GUEST_PENDING_MS;
        self.relay_admit_send(
            core,
            pairing_id,
            json!({ "op": "close", "pairingId": pairing_id }),
            now_ms().saturating_add(window),
        );
        self.relay_access_close(&core.link, pairing_id);
    }

    pub(crate) fn relay_admit_refresh(self: &Arc<Self>) {
        if relay_admit_file().is_none() {
            return;
        }
        if let Ok(core) = self.core() {
            relay_admit_write(&core.link, &self.p);
        }
    }

    pub(crate) fn relay_enrol_serve(
        self: &Arc<Self>,
        peer: &[u8; 32],
        stream: &mut BlockingStream,
    ) -> Result<Value, HostError> {
        let now = now_ms();
        let Enrolment {
            pairing_id,
            expires_ms,
            lease_until_ms: lease_until,
            nonce,
            bootstrap,
            guest,
            signature,
        } = relay_enrol::take(stream, peer, &GUEST_ENROL, now, ENROL_LINE_MAX, || {
            Ok::<_, HostError>(self.core()?.identity.public_key_hex())
        })?;
        let core = self.core()?;
        let guest_until = lease_until.min(now.saturating_add(PAIRING_TTL_MS + GUEST_PENDING_MS));
        let ids = self.relay_admit_send(
            &core,
            &pairing_id,
            json!({
                "op": "guest",
                "pairingId": pairing_id,
                "bootstrapKey": bootstrap,
                "guestKey": guest,
                "nonce": nonce,
                "signature": signature,
                "expiresAtMs": expires_ms,
                "guestUntilMs": guest_until,
                "leaseExpiresAtMs": lease_until,
            }),
            guest_until,
        );
        let listed = self.relay_access_admit(&pairing_id, &guest, guest_until);
        if ids.is_empty() && !listed {
            return Err(HostError::new(
                "no_server",
                "the relay keeps no access list and no computer in this circle is marked server to decide its admission",
            ));
        }
        log::info("device.relay.enrolled", json!({ "servers": ids.len() }));
        let deadline = Instant::now() + ENROL_DELIVERY_WAIT;
        loop {
            let waiting = self
                .with_outbox(|outbox| outbox.load())
                .iter()
                .any(|e| ids.contains(&e.id));
            if !waiting && (!listed || self.relay_access_taken(&guest)) {
                return Ok(json!({ "relay": "sent" }));
            }
            if Instant::now() >= deadline {
                return Ok(json!({ "relay": "queued" }));
            }
            rightkit_wait::named("devicelink_host relay_enrol_serve pause")
                .settle(Duration::from_millis(250));
        }
    }

    pub(crate) fn relay_enrol(
        &self,
        core: &Arc<Core>,
        token: &JoinToken,
        relay: &str,
    ) -> Result<Value, HostError> {
        let busy = || {
            HostError::new(
                "join_in_progress",
                "a join is already running on this computer; wait for it to end",
            )
        };
        if self.relay_enrolling.swap(true, Ordering::SeqCst) {
            return Err(busy());
        }
        if lock(&self.token_join).is_some() {
            self.relay_enrolling.store(false, Ordering::SeqCst);
            return Err(busy());
        }
        let outcome = self.relay_enrol_attempts(core, token, relay);
        self.relay_enrolling.store(false, Ordering::SeqCst);
        Ok(match outcome {
            Ok(relay) => {
                log::info("device.relay.enrol_ok", json!({ "relay": relay }));
                json!({ "state": relay })
            }
            Err(error) => {
                log::warn("device.relay.enrol_failed", json!({ "code": error.code }));
                json!({ "state": "failed", "code": error.code, "message": error.message })
            }
        })
    }

    fn relay_enrol_attempts(
        &self,
        core: &Arc<Core>,
        token: &JoinToken,
        relay: &str,
    ) -> Result<String, HostError> {
        let plan = AskPlan {
            trust_path: self.p.root.join(ENROL_TRUST_NONE),
            budget_path: self.p.root.join(ENROL_BUDGET_FILE),
            budget: ENROL_BUDGET,
            dial_wait: ENROL_DIAL_WAIT,
            retry_gap: ENROL_RETRY_GAP,
            stream_wait: ENROL_STREAM_WAIT,
            line_max: ENROL_LINE_MAX,
        };
        relay_enrol::ask(&core.identity, token, relay, &plan, |gap| {
            rightkit_wait::named("devicelink_host relay_enrol_attempts pause").settle(gap);
        })
        .map_err(|failure| match failure {
            AskFailure::Key(error) => HostError::from(error),
            AskFailure::Refused(refused) => HostError::from(refused),
        })
    }
}
