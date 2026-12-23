//! A guest with no direct path asks the computer that minted its link to have it admitted to the
//! relay: the asking side and the answering side of that one exchange. The open links, the files
//! and what "admitted" sets off are the host's.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_device_link_core::host_support::read_request;
use rightkit_device_link_core::join_token::JoinToken;
use rightkit_device_link_core::relay_admit::{self, BindRefusal, EnrolSlot};
use rightkit_device_link_core::{DeviceIdentity, LinkError};
use rightkit_fs::digest::hex;
use serde_json::{Value, json};

use crate::endpoint::{MeshInit, SyncMesh};
use crate::link_call::{Refused, read_answer};
use crate::registry_trust::RegistryTrust;
use crate::seal::MemoryKeyStore;
use crate::settings::MeshSettings;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the guest's request proved.
#[derive(Debug)]
pub struct Enrolment {
    pub pairing_id: String,
    pub expires_ms: u64,
    pub lease_until_ms: u64,
    pub nonce: String,
    pub bootstrap: String,
    pub guest: String,
    pub signature: String,
}

#[derive(Debug)]
pub enum EnrolRefusal {
    /// No open link names this key.
    NoSlot,
    Nonce(LinkError),
    Send(String),
    NoRequest,
    OtherLink,
    BadProof,
    Ended,
    OtherKey,
}

/// Challenge the peer that dialled with a link's bootstrap key and check its proof. The guest key
/// is bound to the link only after the proof verifies. `host_key` (this computer's key, hex) is
/// asked for once a link is found.
pub fn take<S, E>(
    stream: &mut S,
    peer: &[u8; 32],
    slots: &Mutex<Vec<EnrolSlot>>,
    now: u64,
    line_max: usize,
    host_key: impl FnOnce() -> Result<String, E>,
) -> Result<Enrolment, E>
where
    S: Read + Write,
    E: From<EnrolRefusal>,
{
    let (pairing_id, expires_ms, lease_until_ms) = {
        let mut slots = lock(slots);
        let slot = relay_admit::slot_for(&mut slots, peer, now).ok_or(EnrolRefusal::NoSlot)?;
        (
            slot.pairing_id.clone(),
            slot.expires_ms,
            slot.lease_until_ms,
        )
    };
    let host = host_key()?;
    let nonce = relay_admit::nonce().map_err(EnrolRefusal::Nonce)?;
    rightkit_sidecar::write_json_line_flush(&mut *stream, &json!({ "nonce": nonce }), line_max)
        .map_err(|e| EnrolRefusal::Send(e.to_string()))?;
    let request = read_request(stream, line_max as u64)
        .ok()
        .flatten()
        .ok_or(EnrolRefusal::NoRequest)?;
    let field = |name: &str| {
        request
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    if field("pairingId") != pairing_id {
        return Err(EnrolRefusal::OtherLink.into());
    }
    let guest = field("guestKey");
    let signature = field("signature");
    let bootstrap = hex(peer);
    relay_admit::verify_enrol(&guest, &pairing_id, &nonce, &bootstrap, &host, &signature)
        .map_err(|_| EnrolRefusal::BadProof)?;
    relay_admit::bind_guest(&mut lock(slots), &pairing_id, &guest).map_err(
        |refusal| match refusal {
            BindRefusal::Ended => EnrolRefusal::Ended,
            BindRefusal::OtherKey => EnrolRefusal::OtherKey,
        },
    )?;
    Ok(Enrolment {
        pairing_id,
        expires_ms,
        lease_until_ms,
        nonce,
        bootstrap,
        guest,
        signature,
    })
}

#[derive(Debug)]
pub enum AskFailure {
    Key(LinkError),
    Refused(Refused),
}

/// How the guest asks.
pub struct AskPlan {
    /// A trust file that lists nobody: the bootstrap endpoint trusts no peer.
    pub trust_path: PathBuf,
    pub budget_path: PathBuf,
    /// The whole time for attempts.
    pub budget: Duration,
    pub dial_wait: Duration,
    pub retry_gap: Duration,
    pub stream_wait: Duration,
    pub line_max: usize,
}

fn refused(code: &str, message: impl Into<String>, retryable: bool) -> Refused {
    Refused {
        code: code.to_string(),
        message: message.into(),
        retryable,
    }
}

/// Ask the minter of `token` to admit `identity` to `relay`, retrying a retryable failure while
/// the budget lasts. `Ok` is what the minter says became of it.
pub fn ask(
    identity: &DeviceIdentity,
    token: &JoinToken,
    relay: &str,
    plan: &AskPlan,
    pause: impl Fn(Duration),
) -> Result<String, AskFailure> {
    let mut seed =
        relay_admit::bootstrap_seed(&token.secret, &token.pairing_id).map_err(AskFailure::Key)?;
    let expected = relay_admit::bootstrap_key(&token.secret, &token.pairing_id);
    let deadline = Instant::now() + plan.budget;
    let result = match expected {
        Err(error) => Err(AskFailure::Key(error)),
        Ok(expected) => loop {
            match ask_once(identity, token, relay, plan, &seed, &expected) {
                Ok(state) => break Ok(state),
                Err(error) if !error.retryable => break Err(AskFailure::Refused(error)),
                Err(error) => {
                    if Instant::now() + plan.retry_gap + plan.dial_wait > deadline {
                        break Err(AskFailure::Refused(error));
                    }
                    pause(plan.retry_gap);
                }
            }
        },
    };
    seed.fill(0);
    result
}

fn ask_once(
    identity: &DeviceIdentity,
    token: &JoinToken,
    relay: &str,
    plan: &AskPlan,
    seed: &[u8; 32],
    expected: &[u8; 32],
) -> Result<String, Refused> {
    let init = MeshInit {
        seed: *seed,
        settings: MeshSettings::for_device_link(Some(relay), false, false),
        trust: Arc::new(RegistryTrust::new(plan.trust_path.clone())),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: plan.budget_path.clone(),
        records: None,
        bulk: None,
        services: Vec::new(),
        open_alpns: vec![relay_admit::ALPN],
        guest_alpns: Vec::new(),
    };
    let mesh =
        SyncMesh::start(init).map_err(|e| refused("mesh_unavailable", e.to_string(), true))?;
    if mesh.id() != *expected {
        mesh.shutdown();
        return Err(refused(
            "bootstrap_identity",
            "the bootstrap endpoint id is not the derived bootstrap key",
            false,
        ));
    }
    if !token.addrs.is_empty() {
        mesh.note_addrs(&token.endpoint, token.addrs.clone());
    }
    let outcome = (|| {
        let mut stream = mesh
            .open_stream(&token.endpoint, relay_admit::ALPN, plan.dial_wait)
            .map_err(|e| refused("relay_enrol_unreachable", e.to_string(), true))?;
        stream.control().set_timeout(plan.stream_wait);
        prove(&mut stream, identity, token, &hex(expected), plan.line_max)
    })();
    mesh.shutdown();
    outcome
}

/// Answer the minter's nonce on an open stream.
fn prove<S: Read + Write>(
    stream: &mut S,
    identity: &DeviceIdentity,
    token: &JoinToken,
    bootstrap: &str,
    line_max: usize,
) -> Result<String, Refused> {
    let line = |stream: &mut S, missing: &str| {
        read_request(stream, line_max as u64)
            .ok()
            .flatten()
            .ok_or_else(|| refused("request_failed", missing, true))
    };
    let first = line(stream, "no enrolment nonce")?;
    if first["ok"].as_bool() == Some(false) {
        read_answer(&first)?;
    }
    let nonce = first["nonce"]
        .as_str()
        .filter(|n| relay_admit::is_id_hex(n))
        .ok_or_else(|| refused("malformed", "bad enrolment nonce", false))?
        .to_string();
    let pairing_id = hex(&token.pairing_id);
    let signature = relay_admit::sign_enrol(
        identity,
        &pairing_id,
        &nonce,
        bootstrap,
        &hex(&token.endpoint),
    );
    let request = json!({
        "pairingId": pairing_id,
        "guestKey": identity.public_key_hex(),
        "signature": signature,
    });
    rightkit_sidecar::write_json_line_flush(&mut *stream, &request, line_max)
        .map_err(|e| refused("request_failed", e.to_string(), true))?;
    let answer = line(stream, "no enrolment answer")?;
    let result = read_answer(&answer)?;
    Ok(result["relay"].as_str().unwrap_or("sent").to_string())
}

#[cfg(test)]
mod tests;
