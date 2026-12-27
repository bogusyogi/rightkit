//! This computer as the joiner: by a code typed against another computer's endpoint id, or by
//! redeeming a join command.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_fs::digest::hex;
use rightkit_mesh::SyncMesh;
use rightkit_mesh::devicelink::guest_duty::device_label as device_name;
use rightkit_mesh::devicelink::host_support::host_record_relay;
use rightkit_mesh::devicelink::join_token::{JoinToken, redeem_relay};
use rightkit_mesh::devicelink::pair_session;
use rightkit_mesh::devicelink::relay_repair::RelayRepair;
use rightkit_mesh::devicelink::transport::{JoinPrompt, MeshJoinResult};
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::devicelink::{GuestPass, key_fingerprint};
use rightkit_mesh::pair_stream::{TokenJoinError, join_with_code, join_with_token};
use rightkit_remote_gateway::{Origin, approvals};
use serde_json::{Value, json};

use crate::consts::{CODE_VERDICT_WAIT, MESH_JOIN_PROMPT_WAIT};
use crate::error::{HostError, channel_error, str_param};
use crate::log;
use crate::pairing::pair_redial;
use crate::ports::Say;
use crate::settings::{keep_learned_relay, learned_relay, relay_setting};
use crate::shared::{Core, JoinSlot, Shared};
use crate::util::{lock, now_ms};

/// The approval's tool name; each join is answered on its own.
const JOIN_ACT: &str = "device.join";
/// How long one call waits for the owner. With the join's own wait it stays inside the caller's.
const JOIN_OWNER_WAIT: Duration = Duration::from_secs(40);
const JOIN_OWNER_LOOK: Duration = Duration::from_millis(250);

/// The join the owner was last asked about here: what it is bound to and the request's id.
static JOIN_ASKED: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Whether the owner confirms a join on this computer. The computer that is joined becomes one of
/// the owner's, and its own owner check says nothing about whose computer it is. A headless Linux
/// box with no way to prove its owner has nobody to ask.
fn join_needs_owner() -> bool {
    cfg!(any(target_os = "macos", windows)) || approvals::local_proof()
}

fn asked_id(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("(request ")?;
    let (id, _) = rest.split_once(')')?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Asks the owner to confirm joining the computer with key `host`, and waits up to `wait`. The
/// answer is used up by the join it was given for: `pairing` tells two joins of one host apart.
fn owner_confirms_join(host: &[u8; 32], pairing: &[u8], wait: Duration) -> Result<(), HostError> {
    let bind = approvals::bind_of(&[JOIN_ACT.as_bytes(), host, pairing]);
    let asked = lock(&JOIN_ASKED)
        .clone()
        .filter(|(to, _)| *to == bind)
        .map(|(_, id)| id);
    let id = match asked {
        Some(id) => id,
        None => {
            let refusal = approvals::request_act_held(
                Origin::Local,
                JOIN_ACT,
                &bind,
                &format!(
                    "join this computer to another one (key {}). It becomes one of your computers: its chats can message yours. Approve only if you started this",
                    key_fingerprint(host)
                ),
            );
            let Some(id) = asked_id(&refusal.message) else {
                return Err(HostError::new(refusal.code, refusal.message));
            };
            *lock(&JOIN_ASKED) = Some((bind.clone(), id.clone()));
            id
        }
    };
    let until = Instant::now() + wait;
    loop {
        let state = approvals::serve_outcome(&id)
            .map_err(|e| HostError::new(e.code, e.message))?
            .state;
        if state == "pending" && Instant::now() < until {
            std::thread::sleep(JOIN_OWNER_LOOK);
            continue;
        }
        if state == "pending" {
            return Err(HostError::new(
                "approval_required",
                "confirm on this computer's screen that it may join, then run the same command again",
            ));
        }
        *lock(&JOIN_ASKED) = None;
        return match state.as_str() {
            "approved" => approvals::take_act_held(Origin::Local, JOIN_ACT, &bind, &id)
                .map_err(|e| HostError::new(e.code, e.message)),
            "denied" => Err(HostError::new(
                "denied",
                "joining was refused on this computer",
            )),
            _ => Err(HostError::new(
                "approval_expired",
                "nobody confirmed the join on this computer in time; run the command again",
            )),
        };
    }
}

impl Shared {
    pub(crate) fn pair_join(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let host_text = str_param(params, "host")?;
        let host_key = (host_text.len() == 64)
            .then(|| unhex::<32>(host_text).ok())
            .flatten()
            .ok_or_else(|| {
                HostError::params("`host` is the other computer's endpoint id (64 hex characters)")
            })?;
        if join_needs_owner() {
            owner_confirms_join(&host_key, b"code", Duration::ZERO)?;
        }
        let core = self.core()?;
        let relay = relay_setting(&self.p);
        let mesh = self.ensure_mesh(&core, relay.as_deref(), false, false)?;

        let slot = Arc::new(JoinSlot::default());
        {
            let mut current = lock(&self.join);
            if current.as_ref().is_some_and(|s| s.running()) {
                return Err(HostError::new(
                    "join_in_progress",
                    "a pairing is already being joined; reject it first",
                ));
            }
            *current = Some(slot.clone());
        }
        let (code_tx, code_rx) = mpsc::channel::<String>();
        *lock(&slot.code_tx) = Some(code_tx);
        let (prompt_tx, prompt_rx) = mpsc::channel::<Value>();

        let worker = {
            let shared = self.clone();
            let core = core.clone();
            let slot = slot.clone();
            std::thread::Builder::new()
                .name(self.p.names.thread("devicelink-join"))
                .spawn(move || {
                    let ask = |prompt: &JoinPrompt<'_>| {
                        *lock(&slot.pairing_id) = Some(prompt.pairing_id.to_string());
                        *lock(&slot.host_device_id) = Some(prompt.host.device_id.clone());
                        log::receiver_gone(
                            "pair_prompt",
                            prompt_tx.send(json!({
                                "pairingId": prompt.pairing_id,
                                "hostName": device_name(prompt.host),
                                "hostFingerprint": prompt.host_fingerprint,
                                "expiresAtMs": prompt.expires_at_ms,
                            })),
                        );
                        let wait =
                            Duration::from_millis(prompt.expires_at_ms.saturating_sub(now_ms()));
                        code_rx.recv_timeout(wait).ok()
                    };
                    let joined =
                        join_with_code(pair_redial(&shared.p, mesh, host_key), &core.identity, ask);
                    let outcome = match joined {
                        Ok(_) if slot.cancelled.load(Ordering::SeqCst) => Err(HostError::new(
                            "cancelled",
                            "the pairing was rejected on this computer",
                        )),
                        Ok(result) => shared.finish_join_mesh(&core, result, None, None),
                        Err(error) => Err(channel_error(&error)),
                    };
                    let pairing_id = lock(&slot.pairing_id).clone();
                    match &outcome {
                        Ok(()) => shared.emit(
                            "device.pair.joined",
                            json!({ "pairingId": pairing_id, "ok": true }),
                        ),
                        Err(error) => shared.emit(
                            "device.pair.joined",
                            json!({ "pairingId": pairing_id, "ok": false, "reason": error.code }),
                        ),
                    }
                    *lock(&slot.code_tx) = None;
                    slot.finish(outcome);
                    shared.wake();
                })
                .map_err(|e| HostError::retry("thread", e.to_string()))?
        };
        drop(worker);

        match prompt_rx.recv_timeout(MESH_JOIN_PROMPT_WAIT) {
            Ok(prompt) => Ok(prompt),
            Err(error) => {
                if matches!(error, RecvTimeoutError::Disconnected)
                    && let Some(result) = slot.wait_done(Duration::from_secs(1))
                {
                    return result.map(|()| json!({}));
                }
                *lock(&slot.code_tx) = None;
                Err(HostError::retry("timeout", "the host did not answer"))
            }
        }
    }

    pub(crate) fn pair_code(&self, params: &Value) -> Result<Value, HostError> {
        let pairing_id = str_param(params, "pairingId")?;
        let digits = pair_session::typed_code(str_param(params, "code")?)
            .ok_or_else(|| HostError::params("the code is eight digits"))?;
        let slot = lock(&self.join)
            .clone()
            .filter(|s| lock(&s.pairing_id).as_deref() == Some(pairing_id))
            .ok_or_else(|| HostError::new("unknown_pairing", "no pairing is waiting for a code"))?;
        let sender = lock(&slot.code_tx).clone();
        sender
            .ok_or_else(|| HostError::new("session_ended", "the pairing already ended"))?
            .send(digits)
            .map_err(|_| HostError::new("session_ended", "the pairing already ended"))?;
        match slot.wait_done(CODE_VERDICT_WAIT) {
            Some(Ok(())) => Ok(json!({
                "state": "paired",
                "deviceId": lock(&slot.host_device_id).clone(),
            })),
            Some(Err(error)) => Err(error),
            None => Ok(json!({ "state": "awaiting-approval" })),
        }
    }

    pub(crate) fn join_redeem(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let token = JoinToken::parse(str_param(params, "token")?)
            .map_err(|_| HostError::params(self.p.say(Say::NotAJoinToken)))?;
        if join_needs_owner() {
            owner_confirms_join(&token.endpoint, &token.pairing_id, JOIN_OWNER_WAIT)?;
        }
        let core = self.core()?;
        let (relay, enrol_with) =
            redeem_relay(relay_setting(&self.p), token.relay.as_deref(), || {
                learned_relay(&self.p)
            });
        let enrol = match enrol_with {
            Some(token_relay) => Some(self.relay_enrol(&core, &token, token_relay)?),
            None => None,
        };
        {
            let mut joining = lock(&self.token_join);
            if joining.is_some() {
                return Err(HostError::new(
                    "join_in_progress",
                    "a join is already running on this computer; wait for it to end",
                ));
            }
            *joining = Some(relay.clone());
        }
        let mesh = match self.ensure_mesh(&core, relay.as_deref(), false, false) {
            Ok(mesh) => mesh,
            Err(error) => {
                *lock(&self.token_join) = None;
                return Err(error);
            }
        };
        if !token.addrs.is_empty() {
            mesh.note_addrs(&token.endpoint, token.addrs.clone());
        }
        let (tx, rx) = mpsc::channel::<Result<Value, HostError>>();
        let shared = self.clone();
        let spawned = std::thread::Builder::new()
            .name(self.p.names.thread("devicelink-join"))
            .spawn(move || {
                let result = shared.join_attempt(&core, &mesh, &token).map(|mut answer| {
                    if let Some(enrol) = enrol {
                        answer["relayEnrol"] = enrol;
                    }
                    answer
                });
                *lock(&shared.token_join) = None;
                let payload = match &result {
                    Ok(answer) => json!({
                        "pairingId": hex(&token.pairing_id),
                        "ok": true,
                        "relayKept": answer["relayKept"].as_bool().unwrap_or(true),
                    }),
                    Err(error) => json!({
                        "pairingId": hex(&token.pairing_id),
                        "ok": false,
                        "reason": error.code,
                    }),
                };
                shared.emit("device.pair.joined", payload);
                log::receiver_gone("pair_result", tx.send(result));
                shared.wake();
            });
        if let Err(error) = spawned {
            *lock(&self.token_join) = None;
            return Err(HostError::retry("thread", error.to_string()));
        }
        rx.recv_timeout(Duration::from_secs(45))
            .unwrap_or_else(|_| Err(HostError::retry("timeout", "the host did not answer")))
    }

    fn join_attempt(
        &self,
        core: &Arc<Core>,
        mesh: &Arc<SyncMesh>,
        token: &JoinToken,
    ) -> Result<Value, HostError> {
        let redial = pair_redial(&self.p, Arc::clone(mesh), token.endpoint);
        let joined =
            join_with_token(redial, &core.identity, token).map_err(|error| match error {
                TokenJoinError::Unreachable(e) => {
                    HostError::new("host_unreachable", format!("cannot reach the host: {e}"))
                }
                TokenJoinError::UsedUp => HostError::new(
                    "join_refused",
                    "the host closed the connection: the join command is used up, expired or cancelled; make a new one on the host",
                ),
                TokenJoinError::Channel(error) => channel_error(&error),
            })?;
        let host = joined.outcome.peer.clone();
        self.finish_join_mesh(core, joined, Some(&token.secret), token.relay.as_deref())?;
        let relay_kept = if relay_setting(&self.p).is_none() {
            match keep_learned_relay(&self.p, token.relay.as_deref()) {
                Ok(_) => {
                    *lock(&self.relay_repair) = None;
                    true
                }
                Err(error) => {
                    log::warn(
                        "device.relay.learn_failed",
                        json!({ "error": error, "failures": 1 }),
                    );
                    *lock(&self.relay_repair) = token.relay.clone().map(|relay| RelayRepair {
                        relay,
                        failures: 1,
                        source: "join",
                    });
                    false
                }
            }
        } else {
            true
        };
        let mut answer = json!({
            "state": "paired",
            "deviceId": host.device_id,
            "hostName": device_name(&host),
            "checkCode": GuestPass::check_code(
                &hex(&token.pairing_id),
                &hex(&core.identity.public_key()),
            ),
            "relayKept": relay_kept,
        });
        if !relay_kept {
            let recoverable = token.relay.as_deref().is_some_and(|relay| {
                core.link
                    .registry()
                    .ok()
                    .and_then(|registry| host_record_relay(&registry.devices))
                    .as_deref()
                    == Some(relay)
            });
            answer["relayRepair"] = json!("retrying");
            answer["relayRecoverable"] = json!(recoverable);
            answer["warning"] = json!(self.p.say(if recoverable {
                Say::RelayUnsavedRecoverable
            } else {
                Say::RelayUnsavedLost
            }));
        }
        Ok(answer)
    }

    fn finish_join_mesh(
        &self,
        core: &Arc<Core>,
        result: MeshJoinResult,
        token_secret: Option<&[u8; 32]>,
        relay: Option<&str>,
    ) -> Result<(), HostError> {
        let device_id =
            pair_session::complete_join(&core.link, result, token_secret, relay, now_ms())?;
        lock(&self.mesh_up).remove(&device_id);
        self.mail_now();
        Ok(())
    }
}

#[cfg(test)]
mod owner_confirms_tests {
    use std::time::Duration;

    use rightkit_remote_gateway::approvals;

    use super::{JOIN_ACT, owner_confirms_join};

    const HOST: [u8; 32] = [7; 32];
    const OTHER: [u8; 32] = [8; 32];

    fn ask(host: &[u8; 32]) -> String {
        owner_confirms_join(host, b"first", Duration::ZERO)
            .expect_err("the owner has not answered")
            .code
            .to_string()
    }

    fn waiting() -> approvals::Item {
        approvals::pending_held()
            .expect("the engine's record")
            .into_iter()
            .find(|item| item.scope == JOIN_ACT)
            .expect("a join is waiting")
    }

    #[test]
    fn a_join_goes_on_once_for_the_computer_the_owner_confirmed() {
        approvals::mark_engine_process();
        assert_eq!(ask(&HOST), "approval_required");
        let shown = waiting();
        let digest = approvals::item_digest(&shown);
        assert!(approvals::decide_held(&shown.id, true, &digest).is_err());
        assert_eq!(ask(&HOST), "approval_required");

        assert!(approvals::decide_held_verified(&shown.id, &digest).expect("the owner's answer"));
        owner_confirms_join(&HOST, b"first", Duration::ZERO).expect("confirmed");
        assert_eq!(ask(&HOST), "approval_required");
        assert_eq!(ask(&OTHER), "approval_required");
    }
}
