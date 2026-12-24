//! Pairing a device and a join request from the command line: polling pace, checks on code, stage
//! and expiry, dismissed and busy handling, and the signed approval of a join. A pairing card
//! wins over a join card. The card callbacks run with the queue locked, so they only publish.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};

use crate::unlock::CallFailure;
use crate::worker::{CardKind, CardRef, Choice, Shell, first, locked, spawn};

const PENDING: &str = "device.pair.pending";
const APPROVE: &str = "device.pair.approve";
const REJECT: &str = "device.pair.reject";
const JOIN_PENDING: &str = "device.join.request.pending";
const JOIN_CHALLENGE: &str = "device.owner.challenge";
const JOIN_CREATE: &str = "device.join.create";
const JOIN_DENY: &str = "device.join.request.deny";
const IDLE_EVERY: Duration = Duration::from_secs(5);
const OPEN_EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The code is to be typed on the other computer; it cannot be approved yet.
    Code,
    Confirm,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Pairing {
    pub pairing_id: String,
    /// Eight digits.
    pub code: String,
    pub device_name: String,
    pub platform: String,
    pub device_id: String,
    pub key_fingerprint: String,
    pub stage: Stage,
}

impl Pairing {
    /// The code in two groups of four.
    pub fn spaced_code(&self) -> String {
        format!("{} {}", &self.code[..4], &self.code[4..])
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Join {
    pub request_id: String,
    pub at_ms: u64,
}

pub trait PairingHost: Shell {
    fn sign_join(&self, challenge: &str, action: &str, client: &str) -> Result<Value, String>;
    fn show_pairing(&self, of: &CardRef, pairing: &Pairing);
    fn show_join(&self, of: &CardRef, join: &Join);
    /// The step of the card `of` failed with `code`; only Close is left.
    fn show_failure(&self, of: &CardRef, code: &str);
    fn close(&self);
}

struct State {
    open: bool,
    shown: Option<Pairing>,
    failed: bool,
    dismissed: Option<String>,
    busy: bool,
    join: Option<Join>,
    join_dismissed: Option<String>,
    join_failed: bool,
    join_busy: bool,
}

pub struct PairingQueue {
    state: Mutex<State>,
    last_poll_failure: Mutex<Option<String>>,
    started: AtomicBool,
}

impl Default for PairingQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingQueue {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                open: false,
                shown: None,
                failed: false,
                dismissed: None,
                busy: false,
                join: None,
                join_dismissed: None,
                join_failed: false,
                join_busy: false,
            }),
            last_poll_failure: Mutex::new(None),
            started: AtomicBool::new(false),
        }
    }

    pub fn start(&'static self, host: &'static impl PairingHost) {
        if !first(&self.started) {
            return;
        }
        spawn(host, "devices", "devices_thread_failed", move || {
            loop {
                let open = if host.engine_running() {
                    self.refresh(host)
                } else {
                    self.detach(host);
                    false
                };
                rightkit_wait::named("devices refresh").settle(if open {
                    OPEN_EVERY
                } else {
                    IDLE_EVERY
                });
            }
        });
    }

    fn refresh(&self, host: &impl PairingHost) -> bool {
        match host.poll(PENDING, json!({})) {
            Ok(reply) => {
                *locked(&self.last_poll_failure) = None;
                let open = reply.get("open").and_then(Value::as_bool).unwrap_or(false);
                self.apply(host, open, pairing_of(reply.get("pending")));
                if locked(&self.state).shown.is_none() {
                    self.poll_join(host);
                }
                open
            }
            Err(failure) => {
                if !matches!(failure, CallFailure::Unreachable(_)) {
                    let reason = failure.reason();
                    let mut last = locked(&self.last_poll_failure);
                    if last.as_deref() != Some(reason.as_str()) {
                        host.log("device_pair_poll", &[("reason", reason.as_str())]);
                        *last = Some(reason);
                    }
                }
                locked(&self.state).open
            }
        }
    }

    fn apply(&self, host: &impl PairingHost, open: bool, pending: Option<Pairing>) {
        let mut state = locked(&self.state);
        state.open = open;
        let Some(pending) = pending else {
            if !state.failed && state.shown.take().is_some() {
                host.close();
            }
            return;
        };
        if state.dismissed.as_deref() == Some(pending.pairing_id.as_str()) {
            return;
        }
        if state.shown.as_ref() == Some(&pending) {
            return;
        }
        let of = CardRef::new(CardKind::Pairing, &*pending.pairing_id);
        host.show_pairing(&of, &pending);
        state.shown = Some(pending);
        state.failed = false;
        state.join = None;
    }

    fn poll_join(&self, host: &impl PairingHost) {
        let Ok(reply) = host.poll(JOIN_PENDING, json!({})) else {
            return;
        };
        let now_ms = rightkit_time::unix_millis_now() as u64;
        self.apply_join(host, join_of(reply.get("request"), now_ms));
    }

    fn apply_join(&self, host: &impl PairingHost, next: Option<Join>) {
        let mut state = locked(&self.state);
        let Some(next) = next else {
            if !state.join_failed && !state.join_busy && state.join.take().is_some() {
                host.close();
            }
            return;
        };
        if state.join_dismissed.as_deref() == Some(next.request_id.as_str()) {
            return;
        }
        if state.join.as_ref() == Some(&next) {
            return;
        }
        host.show_join(&CardRef::new(CardKind::Join, &*next.request_id), &next);
        state.join = Some(next);
        state.join_failed = false;
    }

    fn detach(&self, host: &impl PairingHost) {
        let mut state = locked(&self.state);
        state.open = false;
        state.failed = false;
        if state.shown.take().is_some() {
            host.close();
        }
        state.join_failed = false;
        if state.join.take().is_some() {
            host.close();
        }
    }

    /// Answers the drawn card `of`; nothing happens when another card has taken its place.
    pub fn choose(
        &'static self,
        host: &'static impl PairingHost,
        of: &CardRef,
        choice: Option<Choice>,
    ) {
        let id = of.id.as_str();
        match (of.kind, choice) {
            (CardKind::Join, Some(Choice::Accept)) => self.join_approve(host, id),
            (CardKind::Join, Some(Choice::Decline)) => self.join_decline(host, id),
            (CardKind::Join, Some(Choice::Close)) => self.close_join(host, id),
            (CardKind::Pairing, Some(Choice::Accept)) => self.decide(host, APPROVE, id),
            (CardKind::Pairing, Some(Choice::Decline)) => self.decide(host, REJECT, id),
            (CardKind::Pairing, Some(Choice::Close)) => {
                let mut state = locked(&self.state);
                if state.shown.as_ref().is_some_and(|p| p.pairing_id != id) {
                    return;
                }
                if let Some(pending) = state.shown.take() {
                    state.dismissed = Some(pending.pairing_id);
                }
                state.failed = false;
                host.close();
            }
            _ => {}
        }
    }

    fn decide(&'static self, host: &'static impl PairingHost, method: &'static str, id: &str) {
        let pending = {
            let mut state = locked(&self.state);
            if state.busy || state.failed {
                return;
            }
            let Some(pending) = state.shown.clone().filter(|p| p.pairing_id == id) else {
                return;
            };
            if method == APPROVE && pending.stage != Stage::Confirm {
                return;
            }
            state.busy = true;
            pending
        };
        let spawned = spawn(
            host,
            "device-decide",
            "device_pair_thread_failed",
            move || {
                let params = json!({"pairingId": pending.pairing_id.clone()});
                let outcome = host.call(method, params).map(drop);
                self.decided(host, method, pending.pairing_id, outcome);
            },
        );
        if !spawned {
            locked(&self.state).busy = false;
        }
    }

    /// Applies the result of deciding pairing `id`; a pairing that has since taken its place is
    /// left alone.
    fn decided(
        &self,
        host: &impl PairingHost,
        method: &str,
        id: String,
        outcome: Result<(), CallFailure>,
    ) {
        let mut state = locked(&self.state);
        state.busy = false;
        let replaced = state.shown.as_ref().is_some_and(|p| p.pairing_id != id);
        match outcome {
            Ok(()) => {
                state.dismissed = Some(id);
                if !replaced && state.shown.take().is_some() {
                    state.failed = false;
                    host.close();
                }
            }
            Err(failure) => {
                host.log(
                    "device_pair_failed",
                    &[("method", method), ("reason", failure.reason().as_str())],
                );
                if !replaced {
                    state.failed = true;
                    let of = CardRef::new(CardKind::Pairing, id);
                    host.show_failure(&of, &refusal_code(&failure));
                }
            }
        }
    }

    fn close_join(&'static self, host: &'static impl PairingHost, id: &str) {
        if !locked(&self.state).join_failed {
            self.join_decline(host, id);
            return;
        }
        let mut state = locked(&self.state);
        if state.shown.is_some() {
            return;
        }
        if let Some(request) = state.join.take_if(|join| join.request_id == id) {
            state.join_dismissed = Some(request.request_id);
            state.join_failed = false;
            host.close();
        }
    }

    fn join_approve(&'static self, host: &'static impl PairingHost, id: &str) {
        let request = {
            let mut state = locked(&self.state);
            if state.join_busy || state.join_failed || state.shown.is_some() {
                return;
            }
            let Some(request) = state.join.clone().filter(|join| join.request_id == id) else {
                return;
            };
            state.join_busy = true;
            request
        };
        let spawned = spawn(
            host,
            "device-join",
            "device_join_thread_failed",
            move || {
                let outcome = approve_join(host, &request.request_id);
                let mut state = locked(&self.state);
                state.join_busy = false;
                let current = state.shown.is_none()
                    && state
                        .join
                        .as_ref()
                        .is_some_and(|join| join.request_id == request.request_id);
                match outcome {
                    Ok(()) => {
                        state.join_dismissed = Some(request.request_id);
                        if current {
                            state.join = None;
                            state.join_failed = false;
                            host.close();
                        }
                    }
                    Err(code) => {
                        host.log("device_join_failed", &[("reason", code.as_str())]);
                        if current {
                            state.join_failed = true;
                            let of = CardRef::new(CardKind::Join, request.request_id);
                            host.show_failure(&of, &code);
                        }
                    }
                }
            },
        );
        if !spawned {
            locked(&self.state).join_busy = false;
        }
    }

    fn join_decline(&'static self, host: &'static impl PairingHost, id: &str) {
        let request = {
            let mut state = locked(&self.state);
            if state.join_busy || state.shown.is_some() {
                return;
            }
            let Some(request) = state.join.take_if(|join| join.request_id == id) else {
                return;
            };
            state.join_dismissed = Some(request.request_id.clone());
            state.join_failed = false;
            host.close();
            request
        };
        spawn(
            host,
            "device-deny",
            "device_join_thread_failed",
            move || {
                let params = json!({"requestId": request.request_id});
                if let Err(failure) = host.call(JOIN_DENY, params) {
                    host.log(
                        "device_join_deny_failed",
                        &[("reason", failure.reason().as_str())],
                    );
                }
            },
        );
    }
}

fn refusal_code(failure: &CallFailure) -> String {
    match failure {
        CallFailure::Refused { code, .. } => code.clone(),
        _ => "unknown".to_string(),
    }
}

fn approve_join(host: &impl PairingHost, request_id: &str) -> Result<(), String> {
    let issued = host
        .call(JOIN_CHALLENGE, json!({"op": "join"}))
        .map_err(|failure| refusal_code(&failure))?;
    let text = |key: &str| issued.get(key).and_then(Value::as_str).map(str::to_string);
    let (Some(challenge), Some(action), Some(client)) =
        (text("challenge"), text("action"), text("client"))
    else {
        return Err("unavailable".to_string());
    };
    let sig = host
        .sign_join(&challenge, &action, &client)
        .map_err(|error| {
            host.log("device_join_sign_failed", &[("reason", error.as_str())]);
            "unavailable".to_string()
        })?;
    host.call(
        JOIN_CREATE,
        json!({"requestId": request_id, "challenge": challenge, "sig": sig}),
    )
    .map(|_| ())
    .map_err(|failure| refusal_code(&failure))
}

fn join_of(value: Option<&Value>, now_ms: u64) -> Option<Join> {
    let object = value?.as_object()?;
    let request_id = object
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?
        .to_string();
    let at_ms = object.get("atMs").and_then(Value::as_u64)?;
    let expires_at_ms = object.get("expiresAtMs").and_then(Value::as_u64)?;
    (expires_at_ms > now_ms).then_some(Join { request_id, at_ms })
}

fn pairing_of(value: Option<&Value>) -> Option<Pairing> {
    let object = value?.as_object()?;
    let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
    let pairing_id = text("pairingId").filter(|id| !id.is_empty())?;
    let code =
        text("code").filter(|code| code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit()))?;
    let stage = match text("stage")?.as_str() {
        "code" => Stage::Code,
        "confirm" => Stage::Confirm,
        _ => return None,
    };
    let expires_at_ms = object.get("expiresAtMs").and_then(Value::as_u64)?;
    if expires_at_ms <= rightkit_time::unix_millis_now() as u64 {
        return None;
    }
    Some(Pairing {
        pairing_id,
        code,
        device_name: text("deviceName")?,
        platform: text("platform")?,
        device_id: text("deviceId")?,
        key_fingerprint: text("keyFingerprint")?,
        stage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::scripted::Scripted;

    impl PairingHost for Scripted {
        fn sign_join(&self, _: &str, _: &str, _: &str) -> Result<Value, String> {
            Err("no key".to_string())
        }
        fn show_pairing(&self, of: &CardRef, _: &Pairing) {
            self.draw(of);
        }
        fn show_join(&self, of: &CardRef, _: &Join) {
            self.draw(of);
        }
        fn show_failure(&self, of: &CardRef, _: &str) {
            self.draw(of);
        }
        fn close(&self) {
            self.take_down(&[CardKind::Pairing, CardKind::Join]);
        }
    }

    fn pairing(id: &str) -> Option<Pairing> {
        Some(Pairing {
            pairing_id: id.to_string(),
            code: "12345678".to_string(),
            device_name: String::new(),
            platform: String::new(),
            device_id: String::new(),
            key_fingerprint: String::new(),
            stage: Stage::Confirm,
        })
    }

    #[test]
    fn a_result_applies_only_to_the_pairing_it_was_asked_for() {
        let queue: &'static PairingQueue = Box::leak(Box::default());
        let host = Scripted::new();
        queue.apply(host, true, pairing("a"));
        queue.apply(host, true, pairing("b"));
        let shown = Some(CardRef::new(CardKind::Pairing, "b"));
        let refused = Err(CallFailure::Unknown(String::new()));
        queue.decided(host, APPROVE, "a".to_string(), refused);
        assert_eq!(host.drawn(), shown);
        assert!(!locked(&queue.state).failed);
        queue.decided(host, APPROVE, "a".to_string(), Ok(()));
        assert_eq!(host.drawn(), shown);
        assert!(locked(&queue.state).shown.is_some());
    }
}
