//! The host's state of the pairing it offers and of the join it runs: what is shown to the owner,
//! the owner's decision, and the wait for an outcome.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

use crate::LinkError;
use crate::circle::{TokenGrant, secret_hash};
use crate::identity::DeviceIdentity;
use crate::join_token::JoinToken;
use crate::link::DeviceLink;
use crate::pairing::{PendingApproval, join_verifier};
use crate::transport::{
    ChannelError, Decision, HostHooks, MeshJoinResult, StreamHost, open_stream_host,
    open_stream_host_join,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub struct PairingView {
    pub code: Option<String>,
    pub pending: Option<PendingApproval>,
    pub recorded: Option<String>,
    pub ended: bool,
}

/// The platform word of a joiner, as the device records use it.
pub fn joiner_platform_word(word: &str) -> &'static str {
    match word {
        "mac" | "macos" => "mac",
        "windows" => "windows",
        "linux" => "linux",
        "ios" => "ios",
        _ => "",
    }
}

/// What a surface shows of the offered pairing.
pub fn pending_answer(view: &PairingView, pairing_id: &str, expires_at_ms: u64, now: u64) -> Value {
    if view.ended || now >= expires_at_ms {
        return json!({ "open": false, "pending": null });
    }
    let Some(code) = view.code.as_deref() else {
        return json!({ "open": true, "pending": null });
    };
    let (stage, name, platform, device_id, fingerprint) = match view.pending.as_ref() {
        Some(p) => (
            "confirm",
            p.joiner_name().to_string(),
            joiner_platform_word(p.joiner_platform()),
            p.joiner_device_id().to_string(),
            p.fingerprint().to_string(),
        ),
        None => ("code", String::new(), "", String::new(), String::new()),
    };
    json!({
        "open": true,
        "pending": {
            "pairingId": pairing_id,
            "code": code,
            "stage": stage,
            "deviceName": name,
            "platform": platform,
            "deviceId": device_id,
            "keyFingerprint": fingerprint,
            "expiresAtMs": expires_at_ms,
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecideError {
    /// The other side has not confirmed the code yet.
    NotReady,
    Ended,
}

/// The owner's yes or no to the offered pairing. Yes counts only once the joiner is waiting; no
/// closes the session either way.
pub fn decide(
    view: &Mutex<PairingView>,
    channel: &StreamHost,
    approve: bool,
) -> Result<(), DecideError> {
    let ready = {
        let view = lock(view);
        !view.ended && view.pending.is_some()
    };
    if approve {
        if !ready {
            return Err(DecideError::NotReady);
        }
        if !channel.decide(Decision::Approve) {
            return Err(DecideError::Ended);
        }
        return Ok(());
    }
    if ready {
        channel.decide(Decision::Reject);
    }
    channel.close();
    Ok(())
}

/// The pairing this computer offers.
pub struct PairingSlot {
    pub pairing_id: String,
    pub expires_at_ms: u64,
    pub channel: Arc<StreamHost>,
    pub view: Arc<Mutex<PairingView>>,
    /// A strict join link: the only offer a later join call may replace or cancel.
    pub join: bool,
}

/// A joiner is waiting for the owner's answer.
#[derive(Debug, PartialEq, Eq)]
pub struct AwaitingApproval;

/// A code pairing is open, which a join link does not replace.
#[derive(Debug, PartialEq, Eq)]
pub struct CodePairingOpen;

impl PairingSlot {
    /// Neither expired nor ended.
    pub fn live(&self, now: u64) -> bool {
        now < self.expires_at_ms && !lock(&self.view).ended
    }

    /// Close this offer to make room for a code pairing.
    pub fn supersede(&self, now: u64) -> Result<(), AwaitingApproval> {
        if self.live(now) {
            if lock(&self.view).pending.is_some() {
                return Err(AwaitingApproval);
            }
            self.channel.close();
        }
        Ok(())
    }

    /// Close a live join link to make room for another; returns the pairing id it replaced.
    pub fn supersede_join(&self, now: u64) -> Result<Option<String>, CodePairingOpen> {
        if !self.live(now) {
            return Ok(None);
        }
        if !self.join {
            return Err(CodePairingOpen);
        }
        self.channel.close();
        Ok(Some(self.pairing_id.clone()))
    }

    /// Close the channel unless its session already ended.
    pub fn close_unless_ended(&self) {
        if !lock(&self.view).ended {
            self.channel.close();
        }
    }
}

/// How to open an offer.
pub struct OfferPlan<'a> {
    pub port: u16,
    pub relay: Option<String>,
    pub addrs: Vec<SocketAddr>,
    /// The owner-signed token grant and its secret.
    pub signed: Option<(&'a TokenGrant, [u8; 32])>,
    /// Offer a join token, not a typed code.
    pub join: bool,
    /// With `join`: a joiner that sends no proof is refused.
    pub strict: bool,
    /// With `join`: a lower deadline than the offer's.
    pub deadline_ms: Option<u64>,
}

#[derive(Debug)]
pub enum OpenError {
    Link(LinkError),
    Channel(ChannelError),
}

/// Begin a pairing and open the channel that serves it. `hooks` gets the pairing id and the view
/// the offer shows.
pub fn open_offer(
    link: &DeviceLink,
    identity: Arc<DeviceIdentity>,
    plan: OfferPlan<'_>,
    now: u64,
    hooks: impl FnOnce(String, Arc<Mutex<PairingView>>) -> Box<dyn HostHooks>,
) -> Result<(PairingSlot, Option<JoinToken>), OpenError> {
    let key = identity.public_key();
    let (session, offer) = match plan.signed {
        Some((grant, _)) => link.begin_pairing_granted(key, plan.port, grant, now),
        None => link.begin_pairing(key, plan.port, now),
    }
    .map_err(OpenError::Link)?;
    let view = Arc::new(Mutex::new(PairingView::default()));
    let hooks = hooks(offer.pairing_id.clone(), view.clone());
    let pairing_id = offer.pairing_id.clone();
    let expires_at_ms = offer.expires_at_ms;
    let (channel, token) = if plan.join {
        let token = match plan.signed {
            Some((grant, secret)) => JoinToken::with_secret(
                key,
                &offer.pairing_id,
                secret,
                Some(grant.relay.clone()),
                plan.addrs,
            ),
            None => JoinToken::generate(key, &offer.pairing_id, plan.relay, plan.addrs),
        }
        .map_err(OpenError::Link)?;
        let verifier = join_verifier(&token.secret);
        let channel = open_stream_host_join(
            identity,
            session,
            offer,
            hooks,
            verifier,
            plan.strict,
            plan.deadline_ms,
        )
        .map_err(OpenError::Channel)?;
        (channel, Some(token))
    } else {
        let channel =
            open_stream_host(identity, session, offer, hooks).map_err(OpenError::Channel)?;
        (channel, None)
    };
    let slot = PairingSlot {
        pairing_id,
        expires_at_ms,
        channel,
        view,
        join: plan.join && plan.strict,
    };
    Ok((slot, token))
}

/// Record the host of a finished join, confirm the pairing and return its device id. With the
/// link's secret and a redemption the pairing is recorded under that grant and relay.
pub fn complete_join(
    link: &DeviceLink,
    result: MeshJoinResult,
    token_secret: Option<&[u8; 32]>,
    relay: Option<&str>,
    now: u64,
) -> Result<String, LinkError> {
    let MeshJoinResult { outcome, grant } = result;
    let record = match (token_secret, grant.redemption.as_ref()) {
        (Some(secret), Some(redemption)) => link.complete_pairing_with_grant(
            &outcome,
            grant.admit.as_ref(),
            Some(redemption),
            &secret_hash(secret),
            relay,
        )?,
        _ => link.complete_pairing_with_host_proof(&outcome, grant.admit.as_ref())?,
    };
    drop(grant);
    link.confirm_pairing(&record.device.device_id, &outcome.pairing_id, now)?;
    Ok(record.device.device_id)
}

/// The outcome of a join, once there is one, and the signal that it arrived.
type Done<E> = (Mutex<Option<Result<(), E>>>, Condvar);

/// A join this computer runs: the code goes in through `code_tx`, the outcome comes out of `done`.
pub struct JoinSlot<E> {
    pub pairing_id: Mutex<Option<String>>,
    pub host_device_id: Mutex<Option<String>>,
    pub code_tx: Mutex<Option<Sender<String>>>,
    pub cancelled: AtomicBool,
    done: Arc<Done<E>>,
}

impl<E: Clone> Default for JoinSlot<E> {
    fn default() -> Self {
        JoinSlot {
            pairing_id: Mutex::new(None),
            host_device_id: Mutex::new(None),
            code_tx: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            done: Arc::new((Mutex::new(None), Condvar::new())),
        }
    }
}

impl<E: Clone> JoinSlot<E> {
    /// Neither finished nor rejected.
    pub fn running(&self) -> bool {
        lock(&self.done.0).is_none() && !self.cancelled.load(Ordering::SeqCst)
    }

    pub fn finish(&self, outcome: Result<(), E>) {
        let (cell, ready) = &*self.done;
        *lock(cell) = Some(outcome);
        ready.notify_all();
    }

    pub fn wait_done(&self, wait: Duration) -> Option<Result<(), E>> {
        let (cell, ready) = &*self.done;
        let guard = lock(cell);
        let (guard, _) = ready
            .wait_timeout_while(guard, wait, |outcome| outcome.is_none())
            .unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }
}

/// The code a person typed, without spaces and dashes; `None` unless it is eight digits.
pub fn typed_code(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_code_is_eight_digits() {
        assert_eq!(typed_code("1234-5678").as_deref(), Some("12345678"));
        assert_eq!(typed_code("1234 567"), None);
        assert_eq!(typed_code("1234567a"), None);
    }

    #[test]
    fn a_join_slot_reports_its_outcome_once_finished() {
        let slot: JoinSlot<String> = JoinSlot::default();
        assert!(slot.running());
        assert_eq!(slot.wait_done(Duration::ZERO), None);
        slot.finish(Err("no".to_string()));
        assert!(!slot.running());
        assert_eq!(slot.wait_done(Duration::ZERO), Some(Err("no".to_string())));
    }

    #[test]
    fn an_ended_or_expired_pairing_shows_nothing() {
        let view = PairingView {
            code: Some("11112222".to_string()),
            ..PairingView::default()
        };
        assert_eq!(pending_answer(&view, "p", 10, 10)["open"], json!(false));
        assert_eq!(
            pending_answer(&view, "p", 10, 9)["pending"]["stage"],
            "code"
        );
    }
}
