//! The browser client's own credential (SBX-2, rightkit#2109).
//!
//! The page served under `/web` used to receive the daemon's bearer token in its URL fragment
//! and keep it in `sessionStorage`, so any script in that origin held the daemon's whole
//! authority. With `host_options::web_scoped_credential` on, `{app} web` asks the daemon for a
//! web credential instead and puts that in the fragment. A web credential:
//!
//! * is minted by the daemon, only for a caller that presented the owner bearer
//!   (`POST /web/credential`), and is random, never derived from the daemon token;
//! * is short-lived: [`TTL`] from its mint or last renewal, never past [`MAX_LIFETIME`] from its
//!   mint, and gone when the daemon exits (the table is in memory). An answer still open when it
//!   ends, an event stream included, ends with it (`auth::until_ended`). Its time stands still
//!   while a Mac or Linux computer sleeps, so the owner's page still works after the lid was closed;
//! * is scoped ([`allows`]): the session routes, the two workspace read routes the page uses,
//!   `GET /guest/whoami`, `GET /health` and its own renewal. It cannot mint a credential, read or
//!   change provider accounts, configuration, permissions rules, shares, clients or the daemon's
//!   lifecycle, or reach any other route;
//! * is accepted only in the `Authorization` header: never in a URL, whatever
//!   `query_token_on_sse_route` says, and never on the LAN listener.
//!
//! The page's own code does not change: it sends whatever token its fragment carried as the
//! bearer. Renewal is one call it may add.

use axum::http::{Method, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a credential lives from its mint or its last renewal.
pub(crate) const TTL: Duration = Duration::from_secs(60 * 60);
/// The longest a credential lives however often it is renewed.
pub(crate) const MAX_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
/// Most live credentials; the one closest to expiry gives way.
const MAX_LIVE: usize = 32;
/// A `w_` prefix tells a web credential from the owner token and a guest link in logs and UIs.
const PREFIX: &str = "w_";
pub(crate) const MINT_ROUTE: &str = "/web/credential";
pub(crate) const RENEW_ROUTE: &str = "/web/credential/renew";

pub(crate) struct Credential {
    token_hash: String,
    minted: Instant,
    deadline: tokio::sync::watch::Sender<Instant>,
}

fn table() -> MutexGuard<'static, Vec<Credential>> {
    static TABLE: OnceLock<Mutex<Vec<Credential>>> = OnceLock::new();
    TABLE
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn hash(token: &str) -> String {
    rightkit_crypto::hex_encode(&rightkit_crypto::sha256(token.as_bytes()))
}

fn prune(list: &mut Vec<Credential>, now: Instant) {
    list.retain(|credential| *credential.deadline.borrow() > now);
}

fn expires_at_text(remaining: Duration) -> String {
    let secs = SystemTime::now()
        .checked_add(remaining)
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());
    i64::try_from(secs)
        .ok()
        .and_then(|secs| rightkit_time::DateTime::from_unix(secs, 0))
        .map(|at| at.format_rfc3339())
        .unwrap_or_default()
}

/// Mint a credential. Returns the token (shown once; only its hash is kept) and how long it
/// lives.
pub(crate) fn mint() -> Result<(String, Duration), String> {
    mint_at(Instant::now())
}

fn mint_at(now: Instant) -> Result<(String, Duration), String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|error| format!("no randomness: {error}"))?;
    let token = format!("{PREFIX}{}", rightkit_crypto::hex_encode(&raw));
    let mut list = table();
    prune(&mut list, now);
    while list.len() >= MAX_LIVE {
        let soonest = list
            .iter()
            .enumerate()
            .min_by_key(|(_, credential)| *credential.deadline.borrow())
            .map(|(index, _)| index);
        match soonest {
            Some(index) => {
                list.remove(index);
            }
            None => break,
        }
    }
    list.push(Credential {
        token_hash: hash(&token),
        minted: now,
        deadline: tokio::sync::watch::Sender::new(now + TTL),
    });
    Ok((token, TTL))
}

/// Whether `token` is a live web credential.
pub(crate) fn is_live(token: &str) -> bool {
    life(token).is_some()
}

/// How long the live web credential `token` lasts; `None` when it is not one. The comparison is
/// constant-time over the token's hash, so neither the token nor a prefix of it is learnable by
/// timing.
pub(crate) fn life(token: &str) -> Option<crate::auth::CredentialLife> {
    life_at(token, Instant::now())
}

fn life_at(token: &str, now: Instant) -> Option<crate::auth::CredentialLife> {
    if !token.starts_with(PREFIX) {
        return None;
    }
    let presented = hash(token);
    let mut list = table();
    prune(&mut list, now);
    list.iter()
        .find(|credential| {
            rightkit_crypto::ct_eq(credential.token_hash.as_bytes(), presented.as_bytes())
        })
        .map(|credential| credential.deadline.subscribe())
}

/// Push a live credential's expiry out to [`TTL`] from now, never past [`MAX_LIFETIME`] from its
/// mint. Returns how long it now lives; `None` when it is not live.
fn renew_at(token: &str, now: Instant) -> Option<Duration> {
    if !token.starts_with(PREFIX) {
        return None;
    }
    let presented = hash(token);
    let mut list = table();
    prune(&mut list, now);
    let credential = list.iter().find(|credential| {
        rightkit_crypto::ct_eq(credential.token_hash.as_bytes(), presented.as_bytes())
    })?;
    let cap = credential.minted + MAX_LIFETIME;
    let current = *credential.deadline.borrow();
    let deadline = (now + TTL).min(cap).max(current.min(cap));
    credential.deadline.send_replace(deadline);
    Some(deadline.saturating_duration_since(now))
}

/// The scope of a web credential: what the page needs and nothing else. An allowlist, so a route
/// added to the daemon later is refused until it is named here.
pub(crate) fn allows(method: &Method, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    if path == "/sessions" || path.starts_with("/sessions/") {
        // Shares are minted on a session path and hand out further bearers: owner only.
        return !path.ends_with("/shares");
    }
    match path {
        "/workspace/tree" | "/workspace/file" | "/guest/whoami" | "/health" => {
            method == Method::GET
        }
        RENEW_ROUTE => method == Method::POST,
        _ => false,
    }
}

/// `POST /web/credential`: the owner asks for a credential to hand to the page. Reached only
/// with the owner bearer: a web credential's own scope and a guest link's both exclude it.
async fn mint_credential() -> Result<Json<serde_json::Value>, StatusCode> {
    let (token, ttl) = mint().map_err(|error| {
        tracing::error!(%error, "web credential not minted");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(serde_json::json!({
        "schemaVersion": crate::host_identity::schema("web_credential.v1"),
        "token": token,
        "expiresInSeconds": ttl.as_secs(),
        "expiresAt": expires_at_text(ttl),
        "maxLifetimeSeconds": MAX_LIFETIME.as_secs(),
    })))
}

/// `POST /web/credential/renew`: the page extends the credential it presents as its bearer.
async fn renew_credential(
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    // The owner bearer has nothing to renew.
    let remaining = renew_at(presented, Instant::now()).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(serde_json::json!({
        "schemaVersion": crate::host_identity::schema("web_credential.v1"),
        "expiresInSeconds": remaining.as_secs(),
        "expiresAt": expires_at_text(remaining),
    })))
}

pub(crate) fn credential_routes() -> Router<crate::api::DaemonState> {
    Router::new()
        .route(MINT_ROUTE, post(mint_credential))
        .route(RENEW_ROUTE, post(renew_credential))
}

/// The table is process-wide and the tests below move the clock past expiry, which prunes it:
/// every test that mints a credential holds this, one at a time.
#[cfg(test)]
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Drops every credential, as running out does.
#[cfg(test)]
pub(crate) fn forget_all() {
    table().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_live_at(token: &str, now: Instant) -> bool {
        life_at(token, now).is_some()
    }

    #[test]
    fn a_credential_is_random_prefixed_and_live_until_its_ttl() {
        let _serial = serial();
        let now = Instant::now();
        let (first, ttl) = mint_at(now).expect("mint");
        let (second, _) = mint_at(now).expect("mint");
        assert_eq!(ttl, TTL);
        assert!(first.starts_with("w_") && first.len() == 2 + 64);
        assert_ne!(first, second);
        assert!(is_live_at(&first, now + TTL - Duration::from_secs(1)));
        assert!(!is_live_at(&first, now + TTL + Duration::from_secs(1)));
        assert!(!is_live_at("w_not-a-credential", now));
        assert!(!is_live_at(first.trim_start_matches("w_"), now));
    }

    #[test]
    fn renewal_extends_a_live_credential_but_never_past_its_maximum_lifetime() {
        let _serial = serial();
        let start = Instant::now();
        let (token, _) = mint_at(start).expect("mint");
        let later = start + Duration::from_secs(50 * 60);
        assert_eq!(renew_at(&token, later), Some(TTL));
        assert!(is_live_at(&token, start + Duration::from_secs(100 * 60)));
        // Renewed again and again, it still ends 12 hours after it was minted.
        let mut at = later;
        while at < start + MAX_LIFETIME - Duration::from_secs(60) {
            assert!(renew_at(&token, at).is_some());
            at += Duration::from_secs(45 * 60);
        }
        assert!(!is_live_at(
            &token,
            start + MAX_LIFETIME + Duration::from_secs(1)
        ));
        assert_eq!(
            renew_at(&token, start + MAX_LIFETIME + Duration::from_secs(1)),
            None
        );
        // An expired credential is not brought back.
        let (lapsed, _) = mint_at(start).expect("mint");
        assert_eq!(
            renew_at(&lapsed, start + TTL + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn the_scope_is_the_session_api_and_nothing_that_grants_more() {
        let get = Method::GET;
        let post = Method::POST;
        // What the page calls.
        assert!(allows(&get, "/sessions"));
        assert!(allows(&post, "/sessions"));
        assert!(allows(&post, "/sessions/abc/messages"));
        assert!(allows(&get, "/sessions/abc/events?after=3"));
        assert!(allows(&post, "/sessions/abc/tool-approval"));
        assert!(allows(&get, "/workspace/tree?path=."));
        assert!(allows(&get, "/workspace/file"));
        assert!(allows(&get, "/guest/whoami"));
        assert!(allows(&get, "/health"));
        assert!(allows(&post, RENEW_ROUTE));
        // What would grant more than the page has.
        assert!(!allows(&post, MINT_ROUTE));
        assert!(!allows(&post, "/sessions/abc/shares"));
        assert!(!allows(&get, "/shares"));
        assert!(!allows(&post, "/clients"));
        assert!(!allows(&get, "/clients"));
        // Everything else the daemon serves.
        for path in [
            "/runtime/resource-metrics",
            "/runtime/context/status",
            "/accounts",
            "/provider-auth",
            "/permissions/rules",
            "/config",
            "/schedules",
            "/mcp",
            "/sessionsx",
            "/",
        ] {
            assert!(!allows(&get, path), "{path}");
            assert!(!allows(&post, path), "{path}");
        }
        assert!(!allows(&post, "/workspace/file"));
        assert!(!allows(&get, RENEW_ROUTE));
    }
}
