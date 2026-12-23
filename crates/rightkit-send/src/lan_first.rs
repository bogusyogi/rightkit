//! A send that tries the local network first and falls back when the receiver is certain not to
//! have been asked: the sends waiting on their local outcome, and how that outcome reads. The
//! host owns what each waiting send holds and what it does next.

use crate::{Error, FailurePhase, Transfer};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends seen before their send was registered.
const ENDED_KEPT: usize = 64;

/// A stable code for how a transfer ended.
pub fn error_code(t: &Transfer) -> &'static str {
    use Error as E;
    match t.state.as_str() {
        "done" => return "none",
        "cancelled" => return "cancelled",
        "declined" => return "declined",
        _ => {}
    }
    match &t.error {
        None => "failed",
        Some(E::PeerUnreachable { .. }) => "peer_unreachable",
        Some(E::PeerLost { .. }) => "peer_lost",
        Some(E::PeerPlaintext { .. }) => "peer_plaintext",
        Some(E::PeerIdentityMismatch { .. }) => "identity_mismatch",
        Some(E::InvalidIdentity { .. }) => "invalid_identity",
        Some(E::PeerAnswer { .. }) => "peer_answer",
        Some(E::PeerReply { .. }) => "peer_reply",
        Some(E::PeerNeedsPin { .. }) => "needs_pin",
        Some(E::PeerBusy { .. }) => "peer_busy",
        Some(E::PeerTooLarge { .. }) => "too_large",
        Some(E::PeerRateLimited { .. }) => "rate_limited",
        Some(E::FileRefused { .. }) => "file_refused",
        Some(E::FileDamaged { .. } | E::Damaged { .. }) => "file_damaged",
        Some(E::FileStopped { .. }) => "file_stopped",
        Some(E::SenderStopped) => "sender_stopped",
        Some(E::SaveFailed { .. }) => "save_failed",
        Some(E::Interrupted { .. }) => "interrupted",
        Some(E::Unverified { .. }) => "unverified",
        Some(E::Mark { .. }) => "mark_failed",
        Some(E::Unreadable { .. } | E::NotFileOrFolder { .. }) => "unreadable",
        Some(_) => "other",
    }
}

/// The code of a failed send whose receiver cannot have asked its owner, so the same files may
/// go another way. `phase` is [`crate::Service::failure_phase`] of the transfer.
pub fn pre_accept_code(t: &Transfer, phase: Option<FailurePhase>) -> Option<&'static str> {
    if t.state != "failed" {
        return None;
    }
    phase
        .is_some_and(|phase| !phase.owner_may_have_been_asked())
        .then(|| error_code(t))
}

/// Why a local send could not be started.
pub fn start_refusal(error: &Error) -> &'static str {
    match error {
        Error::DeviceBlocked => "lan_blocked",
        Error::DeviceNotNearby | Error::NoUsableAddress => "not_nearby",
        _ => "lan_refused",
    }
}

struct Held<R> {
    value: R,
    at: Instant,
}

/// The local sends still waiting for their outcome, by local transfer id.
pub struct Waiting<R> {
    held: Mutex<Option<HashMap<String, Held<R>>>>,
    ended: Mutex<VecDeque<Transfer>>,
    life: Duration,
}

impl<R> Waiting<R> {
    pub const fn new(life: Duration) -> Self {
        Waiting {
            held: Mutex::new(None),
            ended: Mutex::new(VecDeque::new()),
            life,
        }
    }

    /// Wait on `id`. Returns its end when that already arrived; hand it to
    /// [`Waiting::finished`].
    pub fn wait(&self, id: String, value: R) -> Option<Transfer> {
        lock(&self.held).get_or_insert_with(HashMap::new).insert(
            id.clone(),
            Held {
                value,
                at: Instant::now(),
            },
        );
        let mut ended = lock(&self.ended);
        ended
            .iter()
            .position(|t| t.id == id)
            .and_then(|at| ended.remove(at))
    }

    /// The waiting send `t` ends, or `None`; an end nobody waits on yet is kept.
    pub fn finished(&self, t: &Transfer) -> Option<R> {
        let held = self.remove(&t.id);
        if held.is_none() {
            let mut ended = lock(&self.ended);
            ended.push_back(t.clone());
            while ended.len() > ENDED_KEPT {
                ended.pop_front();
            }
        }
        held
    }

    pub fn remove(&self, id: &str) -> Option<R> {
        lock(&self.held)
            .as_mut()
            .and_then(|m| m.remove(id))
            .map(|h| h.value)
    }

    /// The sends older than the wait's life.
    pub fn stale(&self) -> Vec<String> {
        lock(&self.held)
            .as_ref()
            .map(|map| {
                map.iter()
                    .filter(|(_, h)| h.at.elapsed() > self.life)
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn any(&self, test: impl Fn(&R) -> bool) -> bool {
        lock(&self.held)
            .iter()
            .flat_map(|map| map.values())
            .any(|h| test(&h.value))
    }

    pub fn len(&self) -> usize {
        lock(&self.held).as_ref().map_or(0, HashMap::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
