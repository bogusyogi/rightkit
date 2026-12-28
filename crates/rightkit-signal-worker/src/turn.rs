//! The rules of the relay budget, and what the provider's answers mean.

use serde_json::Value;

use crate::auth::Refusal;

pub const TTL_SECONDS: i64 = 600;
pub const SESSION_MS: i64 = 30 * 60 * 1000;
/// 2 Mbps in both directions for one credential's lifetime.
pub const RESERVE_BYTES: i64 = 2 * 2_000_000 / 8 * TTL_SECONDS;

/// A session's place in the ledger.
pub const PENDING: &str = "pending";
pub const ISSUED: &str = "issued";
/// The provider may have issued: nothing is retried until the credential would have ended.
pub const UNKNOWN: &str = "unknown";
/// Revoking was asked for and the provider has not confirmed it.
pub const REVOKING: &str = "revoking";
/// The provider confirmed, or there was nothing to revoke.
pub const CLOSED: &str = "closed";

/// The month's allowance `gigabytes` names; `None` when it is no amount above zero.
pub fn monthly_bytes(gigabytes: &str) -> Option<i64> {
    let amount: f64 = gigabytes.trim().parse().ok()?;
    (amount.is_finite() && amount > 0.0).then_some((amount * 1e9) as i64)
}

/// The session that asks, as the ledger already knows it.
#[derive(Clone, Copy)]
pub struct Held<'a> {
    pub state: &'a str,
    pub started: i64,
}

/// The lifetime in seconds of the credential to ask for, or why none.
///
/// `others` says whether another session still holds the relay, `used` what the month counts.
pub fn reserve(
    held: Option<Held<'_>>,
    expires: i64,
    others: bool,
    used: i64,
    allowance: i64,
    now: i64,
) -> Result<i64, Refusal> {
    let started = match held {
        Some(Held {
            state: PENDING | UNKNOWN,
            ..
        }) if expires > now => return Err((409, "issuance_unknown")),
        Some(Held {
            state: REVOKING | CLOSED,
            ..
        }) => return Err((410, "session_over")),
        Some(held) => held.started,
        None => now,
    };
    let left = (started + SESSION_MS - now) / 1000;
    // The provider refuses lifetimes under a minute.
    if left < 60 {
        return Err((410, "session_over"));
    }
    if others {
        return Err((409, "turn_busy"));
    }
    if used.saturating_add(RESERVE_BYTES) > allowance {
        return Err((429, "quota_exceeded"));
    }
    Ok(left.min(TTL_SECONDS))
}

/// What the month counts for one session: what was reserved, or what the computer saw if more.
pub fn counted(reserved: i64, relayed: i64) -> i64 {
    reserved.max(relayed.max(0).saturating_mul(2))
}

#[derive(Debug, PartialEq)]
pub enum Issue {
    Issued {
        ice_servers: Value,
        usernames: Vec<String>,
    },
    Quota,
    Rejected,
    Unknown,
}

/// What the provider's answer to a request for credentials means.
pub fn issue(status: u16, body: &str) -> Issue {
    match status {
        200..=299 => {
            let ice_servers = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|mut all| all.get_mut("iceServers").map(Value::take));
            let Some(ice_servers) = ice_servers else {
                return Issue::Unknown;
            };
            let usernames: Vec<String> = ice_servers
                .as_array()
                .map_or(std::slice::from_ref(&ice_servers), Vec::as_slice)
                .iter()
                .filter_map(|server| server.get("username")?.as_str().map(str::to_owned))
                .collect();
            if usernames.is_empty() {
                return Issue::Unknown;
            }
            Issue::Issued {
                ice_servers,
                usernames,
            }
        }
        429 => Issue::Quota,
        400..=499 => Issue::Rejected,
        _ => Issue::Unknown,
    }
}

/// `text` as one segment of a URL path.
pub fn segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_session_thirty_minutes_and_a_month_bound_the_relay() {
        let allowance = 50_000_000_000;
        let ask =
            |held, expires, others, used, now| reserve(held, expires, others, used, allowance, now);
        let held = |state| Some(Held { state, started: 0 });
        assert_eq!(ask(None, 0, false, 0, 0), Ok(600));
        assert_eq!(ask(None, 0, true, 0, 0), Err((409, "turn_busy")));
        assert_eq!(
            ask(None, 0, false, allowance - RESERVE_BYTES + 1, 0),
            Err((429, "quota_exceeded"))
        );
        assert_eq!(
            ask(held(ISSUED), 0, false, 0, SESSION_MS - 100_000),
            Ok(100)
        );
        assert_eq!(
            ask(held(ISSUED), 0, false, 0, SESSION_MS),
            Err((410, "session_over"))
        );
        assert_eq!(
            ask(held(CLOSED), 0, false, 0, 1),
            Err((410, "session_over"))
        );
        assert_eq!(
            ask(held(UNKNOWN), 500_000, false, 0, 1),
            Err((409, "issuance_unknown"))
        );
        assert_eq!(ask(held(PENDING), 500_000, false, 0, 600_000), Ok(600));
    }

    #[test]
    fn only_a_clear_refusal_means_nothing_was_issued() {
        let ok = r#"{"iceServers":[{"urls":["stun:a"]},{"urls":["turn:a"],"username":"u","credential":"c"}]}"#;
        assert!(matches!(issue(201, ok), Issue::Issued { usernames, .. } if usernames == ["u"]));
        assert_eq!(issue(201, "{}"), Issue::Unknown);
        assert_eq!(issue(500, ""), Issue::Unknown);
        assert_eq!(issue(429, ""), Issue::Quota);
        assert_eq!(issue(401, ""), Issue::Rejected);
    }
}
