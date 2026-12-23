//! The queue of requests to be let in: one asks, the owner allows or denies it, and the asker
//! collects the answer once. Only the newest request stays open. The host holds the lock, checks
//! that it may be joined at all, and words the refusals.

use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_FAILS: u32 = 5;
pub const CAP: usize = 8;

pub struct JoinRequest {
    pub id: String,
    pub name: String,
    pub at_ms: u64,
    pub expires_ms: u64,
    pub state: ReqState,
    pub fails: u32,
    pub retry_at_ms: u64,
    pub pairing_id: Option<String>,
    pub binding: Arc<ReqBinding>,
}

/// Ties what was made for a request to it, so that dropping the request also ends that.
pub struct ReqBinding {
    pub deadline_ms: u64,
    pub cancelled: Mutex<bool>,
}

pub fn cancel_binding(binding: &ReqBinding) {
    *binding.cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
}

pub enum ReqState {
    Pending,
    Denied,
    Ready(String),
    Handed,
}

/// A request id is 32 to 64 hex digits; returned in lower case.
pub fn parse_request_id(id: &str) -> Option<String> {
    if id.len() < 32 || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(id.to_ascii_lowercase())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlreadyUsed;

/// Queue a request. Returns when it expires and the pairings to close: those of expired and of
/// every earlier request, which this one replaces.
pub fn add(
    requests: &mut Vec<JoinRequest>,
    id: String,
    name: &str,
    now: u64,
    ttl_ms: u64,
) -> Result<(u64, Vec<String>), AlreadyUsed> {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .take(40)
        .collect();
    let mut cancel: Vec<String> = Vec::new();
    requests.retain(|r| {
        let keep = r.expires_ms > now;
        if !keep {
            cancel_binding(&r.binding);
            cancel.extend(r.pairing_id.clone());
        }
        keep
    });
    if requests.iter().any(|r| r.id == id) {
        return Err(AlreadyUsed);
    }
    for r in requests.iter_mut() {
        if matches!(r.state, ReqState::Pending) {
            r.state = ReqState::Denied;
        }
        cancel_binding(&r.binding);
        cancel.extend(r.pairing_id.take());
    }
    if requests.len() >= CAP {
        requests.remove(0);
    }
    let expires_ms = now + ttl_ms;
    requests.push(JoinRequest {
        id,
        name,
        at_ms: now,
        expires_ms,
        state: ReqState::Pending,
        fails: 0,
        retry_at_ms: 0,
        pairing_id: None,
        binding: Arc::new(ReqBinding {
            deadline_ms: expires_ms,
            cancelled: Mutex::new(false),
        }),
    });
    Ok((expires_ms, cancel))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Unknown,
    Expired,
    Pending { expires_ms: u64 },
    Denied { locked: bool },
    Used,
    Ready(String),
}

/// Where request `id` stands. A ready answer is returned once.
pub fn status(requests: &mut [JoinRequest], id: &str, now: u64) -> Status {
    let Some(r) = requests.iter_mut().find(|r| r.id == id) else {
        return Status::Unknown;
    };
    if r.expires_ms <= now {
        return Status::Expired;
    }
    match &r.state {
        ReqState::Pending => Status::Pending {
            expires_ms: r.expires_ms,
        },
        ReqState::Denied => Status::Denied {
            locked: r.fails >= MAX_FAILS,
        },
        ReqState::Handed => Status::Used,
        ReqState::Ready(command) => {
            let command = command.clone();
            r.state = ReqState::Handed;
            Status::Ready(command)
        }
    }
}

/// The request waiting for the owner, if any.
pub fn pending(requests: &[JoinRequest], now: u64) -> Option<&JoinRequest> {
    requests
        .iter()
        .find(|r| matches!(r.state, ReqState::Pending) && r.expires_ms > now)
}

/// Deny a waiting request. `false` when none with this id was waiting.
pub fn deny(requests: &mut [JoinRequest], id: &str) -> bool {
    match requests.iter_mut().find(|r| r.id == id) {
        Some(r) if matches!(r.state, ReqState::Pending) => {
            r.state = ReqState::Denied;
            cancel_binding(&r.binding);
            true
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateRefusal {
    Unknown,
    Expired,
    Closed,
    RetryLater,
}

/// Whether the owner check for request `id` may run now.
pub fn gate(requests: &[JoinRequest], id: &str, now: u64) -> Result<Arc<ReqBinding>, GateRefusal> {
    let r = requests
        .iter()
        .find(|r| r.id == id)
        .ok_or(GateRefusal::Unknown)?;
    if r.expires_ms <= now {
        return Err(GateRefusal::Expired);
    }
    if !matches!(r.state, ReqState::Pending) {
        return Err(GateRefusal::Closed);
    }
    if r.retry_at_ms > now {
        return Err(GateRefusal::RetryLater);
    }
    Ok(r.binding.clone())
}

/// Count a failed owner check: the wait doubles and [`MAX_FAILS`] denies the request. `counted`
/// gets the count and whether this locks the request, before it is locked. Returns the same, or
/// `None` for an unknown id.
pub fn record_failure(
    requests: &mut [JoinRequest],
    id: &str,
    now: u64,
    counted: impl FnOnce(u32, bool),
) -> Option<(u32, bool)> {
    let r = requests.iter_mut().find(|r| r.id == id)?;
    r.fails += 1;
    r.retry_at_ms = now + (2000u64 << r.fails.min(8));
    let locked = r.fails >= MAX_FAILS;
    counted(r.fails, locked);
    if locked {
        r.state = ReqState::Denied;
        cancel_binding(&r.binding);
    }
    Some((r.fails, locked))
}

/// What the computer that asked reads back. `notch_seen` says a surface asked for waiting requests
/// lately.
pub fn status_answer(status: Status, notch_seen: bool) -> Value {
    match status {
        Status::Unknown => json!({ "state": "unknown" }),
        Status::Expired => json!({ "state": "expired" }),
        Status::Pending { expires_ms } => json!({
            "state": "pending",
            "expiresAtMs": expires_ms,
            "notchSeen": notch_seen,
        }),
        Status::Denied { locked } => json!({ "state": "denied", "locked": locked }),
        Status::Used => json!({ "state": "used", "lostAnswer": true }),
        Status::Ready(command) => json!({ "state": "ready", "command": command }),
    }
}

/// What the owner's surface reads: the request waiting for an answer, or none.
pub fn pending_answer(request: Option<&JoinRequest>) -> Value {
    match request {
        Some(r) => json!({ "request": {
            "requestId": r.id, "name": r.name, "atMs": r.at_ms,
            "expiresAtMs": r.expires_ms, "retryAtMs": r.retry_at_ms,
        } }),
        None => json!({ "request": null }),
    }
}

/// Why a link made for a request is not handed to it.
#[derive(Debug, PartialEq, Eq)]
pub enum Unpublishable {
    /// Denied, replaced or expired since the owner check began.
    Closed,
    /// The link was made under another binding.
    NotBound,
}

/// The pending request a link made under `binding` belongs to: its position and expiry.
pub fn publishable(
    requests: &[JoinRequest],
    id: &str,
    binding: Option<&Arc<ReqBinding>>,
    now: u64,
) -> Result<(usize, u64), Unpublishable> {
    let at = requests
        .iter()
        .position(|r| r.id == id && matches!(r.state, ReqState::Pending) && r.expires_ms > now)
        .ok_or(Unpublishable::Closed)?;
    if !binding.is_some_and(|b| Arc::ptr_eq(b, &requests[at].binding)) {
        return Err(Unpublishable::NotBound);
    }
    Ok((at, requests[at].expires_ms))
}

/// How a request ended, as the asker sees it in the host's status answers.
#[derive(Debug)]
pub enum Asked {
    /// The owner allowed it: the whole answer, which carries the join command.
    Ready(Value),
    /// Nothing on the host is showing the request to its owner.
    Unseen,
    Denied {
        locked: bool,
    },
    Expired,
    /// The answer was already handed over and the asker did not get it.
    Lost,
}

/// Polls `status` until the request ends. A request nothing has shown for `unseen_after` is
/// [`Asked::Unseen`].
pub fn await_answer<E>(
    expires_at_ms: u64,
    unseen_after: Duration,
    mut status: impl FnMut() -> Result<Value, E>,
    pause: impl Fn(),
) -> Result<Asked, E> {
    let started = Instant::now();
    loop {
        let answer = status()?;
        match answer.get("state").and_then(Value::as_str) {
            Some("ready") => return Ok(Asked::Ready(answer)),
            Some("pending") => {
                if answer.get("notchSeen").and_then(Value::as_bool) == Some(false)
                    && started.elapsed() > unseen_after
                {
                    return Ok(Asked::Unseen);
                }
            }
            Some("denied") => {
                let locked = answer.get("locked").and_then(Value::as_bool) == Some(true);
                return Ok(Asked::Denied { locked });
            }
            Some("expired") | Some("unknown") => return Ok(Asked::Expired),
            _ => return Ok(Asked::Lost),
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if expires_at_ms != 0 && now > expires_at_ms {
            return Ok(Asked::Expired);
        }
        pause();
    }
}

/// A host's endpoint id: 64 hex characters, lower case. `None` for anything else.
pub fn endpoint_id(text: &str) -> Option<String> {
    let id = text.trim().to_ascii_lowercase();
    (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// The pairing code as typed, with spaces and dashes dropped, when it has the right digits.
pub fn pairing_code(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (digits.len() == crate::PAIRING_CODE_DIGITS && digits.chars().all(|c| c.is_ascii_digit()))
        .then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> String {
        format!("{n:032x}")
    }

    #[test]
    fn a_newer_request_replaces_the_waiting_one() {
        let mut requests = Vec::new();
        add(&mut requests, id(1), "a<b>", 0, 100).unwrap();
        assert_eq!(requests[0].name, "ab");
        requests[0].pairing_id = Some("p".into());
        let (_, cancel) = add(&mut requests, id(2), "c", 1, 100).unwrap();
        assert_eq!(cancel, vec!["p".to_string()]);
        assert_eq!(
            status(&mut requests, &id(1), 2),
            Status::Denied { locked: false }
        );
        assert_eq!(add(&mut requests, id(2), "c", 2, 100), Err(AlreadyUsed));
        assert_eq!(pending(&requests, 2).map(|r| r.id.clone()), Some(id(2)));
    }

    #[test]
    fn a_ready_answer_is_collected_once() {
        let mut requests = Vec::new();
        add(&mut requests, id(1), "a", 0, 100).unwrap();
        requests[0].state = ReqState::Ready("go".into());
        assert_eq!(status(&mut requests, &id(1), 1), Status::Ready("go".into()));
        assert_eq!(status(&mut requests, &id(1), 1), Status::Used);
        assert_eq!(status(&mut requests, &id(1), 100), Status::Expired);
    }

    #[test]
    fn failed_checks_back_off_then_lock() {
        let mut requests = Vec::new();
        add(&mut requests, id(1), "a", 0, 1_000_000).unwrap();
        let mut seen = None;
        let counted = record_failure(&mut requests, &id(1), 0, |f, l| seen = Some((f, l)));
        assert_eq!((counted, seen), (Some((1, false)), Some((1, false))));
        assert_eq!(
            gate(&requests, &id(1), 3_999).err(),
            Some(GateRefusal::RetryLater)
        );
        assert!(gate(&requests, &id(1), 4_000).is_ok());
        for _ in 1..MAX_FAILS {
            record_failure(&mut requests, &id(1), 0, |_, _| {});
        }
        assert_eq!(
            gate(&requests, &id(1), 500_000).err(),
            Some(GateRefusal::Closed)
        );
        assert_eq!(
            status(&mut requests, &id(1), 1),
            Status::Denied { locked: true }
        );
    }
}
