//! The guest-link store: the shares the owner minted, each scoped to one session.
//!
//! Shares live in memory only. The daemon keeps the SHA-256 of each token, never the token, and
//! every share dies with the daemon process. The routes that mint and list them are in
//! `rightkit-agent-server-access`.

use axum::http::Method;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Follows one credential's deadline; the sender going away means the credential was revoked
/// or replaced.
pub type CredentialLife = tokio::sync::watch::Receiver<std::time::Instant>;

/// The longest a share may live: 7 days.
pub const MAX_TTL_SECS: u64 = 7 * 24 * 60 * 60;
/// The shortest a share may live: 1 minute.
pub const MIN_TTL_SECS: u64 = 60;
/// The default lifetime: 1 hour.
pub const DEFAULT_TTL_SECS: u64 = 60 * 60;

// Not `Clone`: the one `deadline` sender goes with the entry, and that is what ends open streams.
#[derive(Debug)]
pub struct Share {
    pub id: String,
    pub session_id: String,
    token_hash: String,
    pub can_approve: bool,
    deadline: tokio::sync::watch::Sender<Instant>,
    /// The same moment on the computer's clock. `deadline` stands still while a Mac or Linux
    /// computer sleeps; this one does not, and it can be set back. The first of the two ends the share.
    ends: SystemTime,
    pub expires_at: String,
    pub created_at: String,
}

/// What a guest request may do, attached to the request by `require_token`.
#[derive(Clone, Debug)]
pub struct GuestContext {
    pub share_id: String,
    pub session_id: String,
    pub can_approve: bool,
    pub expires_at: String,
    pub life: CredentialLife,
    pub ends: SystemTime,
}

/// Marks a request that arrived on the LAN listener (`serve --lan`).
#[derive(Clone, Copy, Debug)]
pub struct LanOrigin;

static SHARES: Mutex<Vec<Share>> = Mutex::new(Vec::new());

pub fn shares() -> std::sync::MutexGuard<'static, Vec<Share>> {
    SHARES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn hash(token: &str) -> String {
    rightkit_crypto::hex_encode(&rightkit_crypto::sha256(token.as_bytes()))
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|error| format!("no randomness: {error}"))?;
    Ok(rightkit_crypto::hex_encode(&buf))
}

fn iso(at: SystemTime) -> String {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
        .unwrap_or(0);
    i64::try_from(secs)
        .ok()
        .and_then(|secs| rightkit_time::DateTime::from_unix(secs, 0))
        .map(|dt| dt.format_rfc3339())
        .unwrap_or_default()
}

pub fn prune(list: &mut Vec<Share>) {
    let (now, clock) = (Instant::now(), SystemTime::now());
    list.retain(|share| *share.deadline.borrow() > now && share.ends > clock);
}

/// Mint a share; returns (share id, token, expiry). The token is shown once.
pub fn mint(
    session_id: &str,
    ttl_secs: u64,
    can_approve: bool,
) -> Result<(String, String, String), String> {
    let ttl = Duration::from_secs(ttl_secs.clamp(MIN_TTL_SECS, MAX_TTL_SECS));
    mint_for(session_id, ttl, can_approve)
}

/// [`mint`] with the lifetime as given.
pub fn mint_for(
    session_id: &str,
    ttl: Duration,
    can_approve: bool,
) -> Result<(String, String, String), String> {
    // A `g_` prefix tells a guest token from the owner token in logs and UIs.
    let token = format!("g_{}", random_hex(32)?);
    let id = format!("share-{}", random_hex(6)?);
    let ends = SystemTime::now() + ttl;
    let expires_at = iso(ends);
    let mut list = shares();
    prune(&mut list);
    list.push(Share {
        id: id.clone(),
        session_id: session_id.to_string(),
        token_hash: hash(&token),
        can_approve,
        deadline: tokio::sync::watch::Sender::new(Instant::now() + ttl),
        ends,
        expires_at: expires_at.clone(),
        created_at: rightkit_agent_engine_protocol::now_iso(),
    });
    Ok((id, token, expires_at))
}

/// The live share a presented token belongs to, if any. The comparison is constant-time over
/// the token's hash, so neither the token nor a prefix of it is learnable by timing.
pub fn resolve(token: &str) -> Option<GuestContext> {
    if !token.starts_with("g_") {
        return None;
    }
    let presented = hash(token);
    let mut list = shares();
    prune(&mut list);
    list.iter()
        .find(|share| rightkit_crypto::ct_eq(share.token_hash.as_bytes(), presented.as_bytes()))
        .map(|share| GuestContext {
            share_id: share.id.clone(),
            session_id: share.session_id.clone(),
            can_approve: share.can_approve,
            expires_at: share.expires_at.clone(),
            life: share.deadline.subscribe(),
            ends: share.ends,
        })
}

/// Whether a guest may make this request: its own session's event stream,
/// history and replay, a resume of that session (it loads stored history, no
/// model call), its approvals when granted, and `GET /guest/whoami`.
pub fn guest_allows(method: &Method, path: &str, guest: &GuestContext) -> bool {
    if *method == Method::GET && path == "/guest/whoami" {
        return true;
    }
    let Some(rest) = path.strip_prefix("/sessions/") else {
        return false;
    };
    let Some((id, tail)) = rest.split_once('/') else {
        return false;
    };
    let id = percent_decode(id);
    if id != guest.session_id {
        return false;
    }
    match (method, tail) {
        (&Method::GET, "events" | "events/history" | "events/replay") => true,
        (&Method::POST, "resume") => true,
        (&Method::POST, "tool-approval") => guest.can_approve,
        // After a reload the waiting card is fetched again; it lists only this session's
        // own pending calls, the same ones its events already carry.
        (&Method::GET, "pending") => guest.can_approve,
        _ => false,
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Remove a share now, which ends its open streams. `false` when no live share has that id.
pub fn revoke(id: &str) -> bool {
    let mut list = shares();
    let before = list.len();
    list.retain(|share| share.id != id);
    list.len() != before
}

/// Remove every share of a session, which ends their open streams. A session id can be used again after a delete, so a link
/// must not outlive the session it was made for.
pub fn revoke_session(session_id: &str) {
    let mut list = shares();
    let before = list.len();
    list.retain(|share| share.session_id != session_id);
    let ended = before - list.len();
    drop(list);
    if ended > 0 {
        tracing::info!(event = "guest_shares_ended_with_session", session = %session_id, ended, "guest share");
    }
}

// ---------- routes (owner only: `guest_allows` refuses them to guests) ----------

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateShareRequest {
    expires_in_secs: Option<u64>,
    can_approve: bool,
}

#[cfg(test)]
mod guest_pending_tests {
    use super::*;

    fn guest(can_approve: bool) -> GuestContext {
        GuestContext {
            share_id: "s".into(),
            session_id: "sess-1".into(),
            can_approve,
            expires_at: String::new(),
            life: tokio::sync::watch::channel(Instant::now()).1,
            ends: SystemTime::now(),
        }
    }

    #[test]
    fn only_an_approving_guest_may_fetch_its_own_sessions_pending_list() {
        assert!(guest_allows(
            &Method::GET,
            "/sessions/sess-1/pending",
            &guest(true)
        ));
        assert!(!guest_allows(
            &Method::GET,
            "/sessions/sess-1/pending",
            &guest(false)
        ));
        assert!(!guest_allows(
            &Method::GET,
            "/sessions/other/pending",
            &guest(true)
        ));
        assert!(!guest_allows(
            &Method::POST,
            "/sessions/sess-1/pending",
            &guest(true)
        ));
        // Read-only links still follow events and nothing more.
        assert!(guest_allows(
            &Method::GET,
            "/sessions/sess-1/events",
            &guest(false)
        ));
    }

    #[test]
    fn a_guest_reaches_nothing_outside_its_own_session() {
        let guest = guest(true);
        assert!(guest_allows(&Method::GET, "/guest/whoami", &guest));
        assert!(!guest_allows(&Method::POST, "/guest/whoami", &guest));
        assert!(!guest_allows(&Method::GET, "/shares", &guest));
        assert!(!guest_allows(&Method::DELETE, "/shares/x", &guest));
        assert!(!guest_allows(
            &Method::POST,
            "/sessions/sess-1/shares",
            &guest
        ));
        assert!(!guest_allows(
            &Method::POST,
            "/sessions/sess-1/messages",
            &guest
        ));
        assert!(!guest_allows(&Method::GET, "/sessions/sess-1", &guest));
        assert!(!guest_allows(&Method::GET, "/sessions//events", &guest));
        // The id is compared after percent-decoding, so an encoded other id is still refused.
        assert!(!guest_allows(
            &Method::GET,
            "/sessions/sess-%32/events",
            &guest
        ));
        assert!(guest_allows(
            &Method::GET,
            "/sessions/sess%2D1/events",
            &guest
        ));
    }

    #[test]
    fn a_minted_token_resolves_until_revoked_and_is_not_stored() {
        let (id, token, _) = mint("sess-mint", 3600, false).expect("mint");
        assert!(token.starts_with("g_"));
        let found = resolve(&token).expect("a live token resolves");
        assert_eq!(found.share_id, id);
        assert_eq!(found.session_id, "sess-mint");
        assert!(!found.can_approve);
        assert!(shares().iter().all(|share| share.token_hash != token));
        assert!(resolve("g_not-a-real-token").is_none());
        assert!(resolve(token.trim_start_matches("g_")).is_none());
        assert!(revoke(&id));
        assert!(resolve(&token).is_none());
        assert!(!revoke(&id));
    }

    #[test]
    fn a_sessions_shares_end_with_it_and_no_others_do() {
        let (_, first, _) = mint("sess-gone", 3600, true).expect("mint");
        let (_, second, _) = mint("sess-gone", 3600, false).expect("mint");
        let (_, other, _) = mint("sess-gone-2", 3600, false).expect("mint");
        let stream = resolve(&first).expect("live").life;
        revoke_session("sess-gone");
        assert!(resolve(&first).is_none() && resolve(&second).is_none());
        assert!(stream.has_changed().is_err(), "an open stream ends too");
        assert!(resolve(&other).is_some());
    }

    #[test]
    fn a_share_whose_time_ran_out_while_the_computer_slept_is_over() {
        let (id, token, _) = mint("sess-slept", 3600, false).expect("mint");
        for share in shares().iter_mut().filter(|share| share.id == id) {
            share.ends = SystemTime::now() - Duration::from_secs(1);
        }
        assert!(resolve(&token).is_none());
    }

    #[test]
    fn a_lifetime_is_clamped_to_the_allowed_range() {
        mint("sess-ttl", 1, false).expect("mint");
        let list = shares();
        let share = list
            .iter()
            .find(|share| share.session_id == "sess-ttl")
            .expect("share");
        let left = share
            .deadline
            .borrow()
            .saturating_duration_since(Instant::now());
        assert!(left > Duration::from_secs(MIN_TTL_SECS - 5));
        assert!(left <= Duration::from_secs(MIN_TTL_SECS));
    }
}
