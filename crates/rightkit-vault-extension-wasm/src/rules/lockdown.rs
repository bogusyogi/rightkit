//! The lockdown state machine (W4-07). No clock of its own: the caller passes a monotonic time in milliseconds.
//!
//! The engine answers `lockdown` with `{locked, agent_sessions, epoch}`. The extension may fill, reveal or capture ONLY
//! while its latest confirmation says "no agent session is active" and that confirmation is fresh. Everything else is a
//! refusal. The initial state is "unconfirmed", never "open".

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::safe_integer;

/// How long one confirmation lets an operation start.
pub const FRESH_MS: f64 = 2000.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LockState {
    Unconfirmed { reason: String },
    Open { at: f64, epoch: i64 },
    Locked { at: f64, sessions: i64, epoch: i64 },
}

pub fn initial() -> LockState {
    LockState::Unconfirmed {
        reason: "not_checked".into(),
    }
}

impl LockState {
    pub fn kind(&self) -> &'static str {
        match self {
            LockState::Unconfirmed { .. } => "unconfirmed",
            LockState::Open { .. } => "open",
            LockState::Locked { .. } => "locked",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Confirmation {
    pub locked: bool,
    pub sessions: i64,
    pub epoch: i64,
}

/// The host's reply result, exactly: three known fields, a boolean and two whole numbers, and `locked` agreeing with the
/// count. Anything else is not a confirmation.
pub fn parse_reply(raw: &Value) -> Option<Confirmation> {
    let record = raw.as_object()?;
    if record.len() != 3 {
        return None;
    }
    let locked = record.get("locked")?.as_bool()?;
    let sessions = safe_integer(record.get("agent_sessions")?)?;
    let epoch = safe_integer(record.get("epoch")?)?;
    if !(0..=i64::from(u32::MAX)).contains(&sessions) || epoch < 0 || locked != (sessions > 0) {
        return None;
    }
    Some(Confirmation {
        locked,
        sessions,
        epoch,
    })
}

pub fn parsed_reply_json(raw: &Value) -> Value {
    match parse_reply(raw) {
        Some(c) => {
            json!({ "ok": true, "locked": c.locked, "sessions": c.sessions, "epoch": c.epoch })
        }
        None => json!({ "ok": false, "reason": "malformed" }),
    }
}

pub enum Event<'a> {
    /// A reply to a `lockdown` request that was SENT at `at` (the send time, not the arrival time: an agent that started
    /// while the request was in flight must not be missed).
    Reply { raw: &'a Value, at: f64 },
    /// The host said an error code, timed out, or could not be started.
    Failure { code: &'a str },
    /// The port to the host closed.
    HostLost,
}

/// A failure or a lost host always leaves "unconfirmed". A reply sent earlier than the state's own stamp is a late answer
/// to an older question and is ignored, so an old "open" can never overwrite a newer "locked".
pub fn next(state: &LockState, event: Event) -> LockState {
    let unconfirmed = |reason: &str| LockState::Unconfirmed {
        reason: reason.into(),
    };
    match event {
        Event::Failure { code } => unconfirmed(code),
        Event::HostLost => unconfirmed("host_unavailable"),
        Event::Reply { raw, at } => {
            if let LockState::Open { at: stamp, .. } | LockState::Locked { at: stamp, .. } = state {
                if at < *stamp {
                    return state.clone();
                }
            }
            match parse_reply(raw) {
                None => unconfirmed("malformed"),
                Some(c) if c.locked => LockState::Locked {
                    at,
                    sessions: c.sessions,
                    epoch: c.epoch,
                },
                Some(c) => LockState::Open { at, epoch: c.epoch },
            }
        }
    }
}

/// May an operation start now? Only from a fresh "open". No operation is let through a lockdown. `Ok` is the epoch.
pub fn guard(state: &LockState, now: f64) -> Result<i64, &'static str> {
    match state {
        LockState::Locked { .. } => Err("locked"),
        LockState::Unconfirmed { .. } => Err("unconfirmed"),
        LockState::Open { at, epoch } => {
            // NaN is never fresh.
            if now >= *at && now - *at <= FRESH_MS {
                Ok(*epoch)
            } else {
                Err("unconfirmed")
            }
        }
    }
}

/// Between the check before an operation and the check after it, nothing may have changed: both open, same epoch.
pub fn unchanged(before: &LockState, after: &LockState) -> bool {
    matches!((before, after), (LockState::Open { epoch: a, .. }, LockState::Open { epoch: b, .. }) if a == b)
}

/// Whether anything held for a later save must be dropped on entering `state`.
pub fn must_purge(state: &LockState) -> bool {
    !matches!(state, LockState::Open { .. })
}

/// What the page and the toolbar show.
pub fn banner(state: &LockState) -> &'static str {
    match state {
        LockState::Open { .. } => "none",
        other => other.kind(),
    }
}
