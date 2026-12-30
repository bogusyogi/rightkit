//! HS256 JWT bearer authentication for `rightkit-sync-http/1` and `rightkit-sync-v2/1`.

use std::collections::BTreeSet;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use hmac::{Hmac, KeyInit, Mac};
use rightkit_vault_sync::DeviceId;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{Result, ServerError};

type HmacSha256 = Hmac<Sha256>;

pub const AUDIENCE: &str = "rightkit-sync";
pub const SCOPE: &str = "sync";
pub const MAX_TOKEN_LIFETIME_S: i64 = 24 * 3600;
pub const DEVICE_SESSION_TTL_S: i64 = 10 * 60;
pub const MIN_CLAIM_SECRET_LEN: usize = 32;
pub const CLOCK_SKEW_S: i64 = 60;

/// Names accepted for `app` and `account_id`: `[A-Za-z0-9._:@-]{1,128}`.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'@' | b'-'))
}

/// Authenticated `(app, account)` namespace derived strictly from a verified JWT.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Scope {
    app: String,
    account: String,
}

impl Scope {
    /// Construct a scope from already-authenticated claims.
    pub fn for_authenticated_principal(app: &str, account: &str) -> Result<Self> {
        if !valid_name(app) || !valid_name(account) {
            return Err(ServerError::refused(
                400,
                "invalid_scope",
                "invalid app or account scope",
            ));
        }
        Ok(Self {
            app: app.to_owned(),
            account: account.to_owned(),
        })
    }

    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn account(&self) -> &str {
        &self.account
    }
}

/// Verified caller identity returned by [`authenticate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub app: String,
    pub account: String,
    pub iat: i64,
    pub device: Option<DeviceId>,
    pub erase: bool,
    /// Minted for a master-password proof: may read sealed data and nothing else.
    pub proof: bool,
}

impl Principal {
    pub fn scope(&self) -> Result<Scope> {
        Scope::for_authenticated_principal(&self.app, &self.account)
    }

    /// Effective timestamp (unix ms) compared against `erased_accounts.erased_at`.
    ///
    /// Device tokens minted by this server (`self.device.is_some()`) use `iat * 1000` directly.
    /// Externally minted tokens (`self.device.is_none()`, accepted with up to `+CLOCK_SKEW_S`
    /// clock skew) subtract `CLOCK_SKEW_S * 1000` so a token minted just before an erase on a
    /// fast external clock cannot survive the erase.
    pub const fn erase_cutoff_ms(&self) -> i64 {
        let iat_ms = self.iat.saturating_mul(1000);
        if self.device.is_some() || self.proof {
            iat_ms
        } else {
            iat_ms.saturating_sub(CLOCK_SKEW_S.saturating_mul(1000))
        }
    }
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
}

#[derive(Deserialize)]
struct JwtClaims {
    sub: String,
    app: String,
    aud: String,
    scp: String,
    iat: i64,
    exp: i64,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    dev: Option<String>,
    #[serde(default)]
    act: Option<String>,
}

fn unauthorized(code: &'static str, message: &'static str) -> ServerError {
    ServerError::refused(401, code, message)
}

fn is_bearer_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn verify_hmac(secret: &str, signing_input: &[u8], signature: &[u8]) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(signing_input);
    mac.verify_slice(signature).is_ok()
}

/// Verify an `Authorization: Bearer <jwt>` HS256 sync token against `secrets` (current + optional previous).
pub fn authenticate(
    auth_header: Option<&str>,
    secrets: &[&str],
    allowed_apps: &BTreeSet<String>,
    now_secs: i64,
) -> Result<Principal> {
    let header = auth_header.unwrap_or("");
    let Some(token) = header.strip_prefix("Bearer ") else {
        return Err(unauthorized("missing_token", "bearer token required"));
    };
    if token.is_empty() || !token.bytes().all(is_bearer_token_char) {
        return Err(unauthorized("missing_token", "bearer token required"));
    }

    let mut parts = token.split('.');
    let Some(h) = parts.next() else {
        return Err(unauthorized("invalid_token", "malformed token"));
    };
    let Some(p) = parts.next() else {
        return Err(unauthorized("invalid_token", "malformed token"));
    };
    let Some(s) = parts.next() else {
        return Err(unauthorized("invalid_token", "malformed token"));
    };
    if parts.next().is_some() {
        return Err(unauthorized("invalid_token", "malformed token"));
    }

    let header_bytes = BASE64URL_NOPAD
        .decode(h.as_bytes())
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;
    let payload_bytes = BASE64URL_NOPAD
        .decode(p.as_bytes())
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;
    let signature = BASE64URL_NOPAD
        .decode(s.as_bytes())
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;

    let head: JwtHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;
    if head.alg != "HS256" {
        return Err(unauthorized("invalid_token", "unsupported algorithm"));
    }

    let signing_input = format!("{h}.{p}");
    let valid = secrets
        .iter()
        .any(|secret| verify_hmac(secret, signing_input.as_bytes(), &signature));
    if !valid {
        return Err(unauthorized("invalid_token", "bad signature"));
    }

    let claims_val: serde_json::Value = serde_json::from_slice(&payload_bytes)
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;
    let Some(obj) = claims_val.as_object() else {
        return Err(unauthorized("invalid_token", "malformed token"));
    };
    if matches!(obj.get("dev"), Some(serde_json::Value::Null)) {
        return Err(unauthorized("invalid_token", "bad device"));
    }
    if matches!(obj.get("act"), Some(serde_json::Value::Null)) {
        return Err(unauthorized("invalid_token", "bad action"));
    }
    if matches!(obj.get("nbf"), Some(serde_json::Value::Null)) {
        return Err(unauthorized("invalid_token", "malformed token"));
    }

    let claims: JwtClaims = serde_json::from_value(claims_val)
        .map_err(|_| unauthorized("invalid_token", "malformed token"))?;

    if claims.aud != AUDIENCE || claims.scp != SCOPE {
        return Err(unauthorized("invalid_token", "wrong audience or scope"));
    }
    if claims.exp <= now_secs {
        return Err(unauthorized("session_expired", "sync session expired"));
    }
    if claims.iat > now_secs.saturating_add(CLOCK_SKEW_S) {
        return Err(unauthorized("invalid_token", "token issued in the future"));
    }
    if let Some(nbf) = claims.nbf {
        if nbf > now_secs.saturating_add(CLOCK_SKEW_S) {
            return Err(unauthorized("invalid_token", "token not yet valid"));
        }
    }
    if claims.exp.saturating_sub(claims.iat) > MAX_TOKEN_LIFETIME_S {
        return Err(unauthorized("invalid_token", "token lifetime too long"));
    }
    if !valid_name(&claims.sub) {
        return Err(unauthorized("invalid_token", "bad subject"));
    }
    if claims.app.is_empty() || !valid_name(&claims.app) {
        return Err(unauthorized("invalid_token", "bad app"));
    }
    if !allowed_apps.contains(&claims.app) {
        return Err(ServerError::refused(
            403,
            "app_not_allowed",
            "app is not enabled on this worker",
        ));
    }

    if let Some(act) = claims.act.as_deref() {
        if !matches!(act, "erase" | "proof") || claims.dev.is_some() {
            return Err(unauthorized("invalid_token", "bad action"));
        }
        let erase = act == "erase";
        return Ok(Principal {
            app: claims.app,
            account: claims.sub,
            iat: claims.iat,
            device: None,
            erase,
            proof: !erase,
        });
    }

    let device = match claims.dev {
        None => None,
        Some(raw) => {
            Some(DeviceId::parse(&raw).map_err(|_| unauthorized("invalid_token", "bad device"))?)
        }
    };

    Ok(Principal {
        app: claims.app,
        account: claims.sub,
        iat: claims.iat,
        device,
        erase: false,
        proof: false,
    })
}

fn is_claim_secret_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn ct_eq_32(a: &[u8], b: &[u8]) -> bool {
    if a.len() != 32 || b.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Verify `Authorization: Claim <secret>` against `ENROLMENT_CLAIM_SECRET` using constant-time
/// SHA-256 digest comparison (`POST /v2/owner/claim`).
pub fn verify_claim_secret(auth_header: Option<&str>, configured: Option<&str>) -> Result<()> {
    let expected = configured.unwrap_or("");
    if expected.len() < MIN_CLAIM_SECRET_LEN {
        return Err(ServerError::refused(
            503,
            "claim_not_configured",
            "enrolment claim secret is not configured on this deployment",
        ));
    }
    let header = auth_header.unwrap_or("");
    let Some(given) = header.strip_prefix("Claim ") else {
        return Err(ServerError::refused(
            401,
            "claim_refused",
            "valid claim secret required",
        ));
    };
    if !(16..=512).contains(&given.len()) || !given.bytes().all(is_claim_secret_char) {
        return Err(ServerError::refused(
            401,
            "claim_refused",
            "valid claim secret required",
        ));
    }
    let given_hash = Sha256::digest(given.as_bytes());
    let expected_hash = Sha256::digest(expected.as_bytes());
    if !ct_eq_32(given_hash.as_slice(), expected_hash.as_slice()) {
        return Err(ServerError::refused(
            401,
            "claim_refused",
            "valid claim secret required",
        ));
    }
    Ok(())
}

/// Truncated SHA-256 address key for per-IP throttling (`v2_throttle`). Never stores raw IP.
pub fn address_key(client_ip: Option<&str>) -> String {
    let ip = client_ip.unwrap_or("unknown");
    let digest = Sha256::digest(format!("rightkit-address|{ip}").as_bytes());
    let prefix = digest.get(..16).unwrap_or(digest.as_slice());
    HEXLOWER.encode(prefix)
}

/// Mint the read-only session a verified master-password proof gets (`POST /v2/auth/prove`).
pub fn mint_proof_token(secret: &str, app: &str, account: &str, now_secs: i64) -> Result<String> {
    sign_token(
        secret,
        &serde_json::json!({
            "sub": account,
            "app": app,
            "aud": AUDIENCE,
            "scp": SCOPE,
            "act": "proof",
            "iat": now_secs,
            "exp": now_secs.saturating_add(DEVICE_SESSION_TTL_S),
        }),
    )
}

/// Mint a device-bound HS256 sync JWT (`POST /v2/device/session` / `POST /v2/owner/claim`).
pub fn mint_device_token(
    secret: &str,
    app: &str,
    account: &str,
    device: &DeviceId,
    now_secs: i64,
) -> Result<String> {
    sign_token(
        secret,
        &serde_json::json!({
            "sub": account,
            "app": app,
            "aud": AUDIENCE,
            "scp": SCOPE,
            "dev": device.as_str(),
            "iat": now_secs,
            "exp": now_secs.saturating_add(DEVICE_SESSION_TTL_S),
        }),
    )
}

fn sign_token(secret: &str, claims: &serde_json::Value) -> Result<String> {
    if secret.is_empty() {
        return Err(ServerError::Encoding(
            "SYNC_JWT_SECRET is not configured".to_owned(),
        ));
    }
    let head_json = serde_json::to_vec(&serde_json::json!({ "alg": "HS256", "typ": "JWT" }))
        .map_err(|e| ServerError::Encoding(e.to_string()))?;
    let body_json = serde_json::to_vec(claims).map_err(|e| ServerError::Encoding(e.to_string()))?;
    let h = BASE64URL_NOPAD.encode(&head_json);
    let p = BASE64URL_NOPAD.encode(&body_json);
    let input = format!("{h}.{p}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| ServerError::Encoding("invalid hmac key".to_owned()))?;
    mac.update(input.as_bytes());
    let sig = BASE64URL_NOPAD.encode(&mac.finalize().into_bytes());
    Ok(format!("{input}.{sig}"))
}

/// Helper to sign HS256 JWTs in tests and harnesses.
#[doc(hidden)]
pub fn mint_test_jwt(secret: &str, claims: &serde_json::Value) -> Result<String> {
    let head_json = serde_json::to_vec(&serde_json::json!({ "alg": "HS256", "typ": "JWT" }))
        .map_err(|e| ServerError::Encoding(e.to_string()))?;
    let body_json = serde_json::to_vec(claims).map_err(|e| ServerError::Encoding(e.to_string()))?;
    let h = BASE64URL_NOPAD.encode(&head_json);
    let p = BASE64URL_NOPAD.encode(&body_json);
    let input = format!("{h}.{p}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| ServerError::Encoding("invalid hmac key".to_owned()))?;
    mac.update(input.as_bytes());
    let sig = BASE64URL_NOPAD.encode(&mac.finalize().into_bytes());
    Ok(format!("{input}.{sig}"))
}
