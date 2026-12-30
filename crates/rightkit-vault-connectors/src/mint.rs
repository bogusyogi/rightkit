//! Tier 2: a short-lived token made from a credential the agent never sees. GitHub first: an installation access
//! token, which GitHub expires after one hour, from the App's private key in the vault.

use std::collections::BTreeMap;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::error::ConnectorError;
use crate::upstream::{Forward, Upstream};

const HOST: &str = "api.github.com";
/// GitHub refuses a longer assertion.
const ASSERTION_SECS: u64 = 540;
/// Tier 2: a token lives an hour or less. The margin is for the two clocks.
const MAX_TOKEN_SECS: u64 = 3600 + 300;

/// What the owner granted the token to do.
#[derive(Debug, Clone, Default)]
pub struct GithubScope {
    pub app_id: String,
    pub installation_id: String,
    /// Such as `{"contents": "read", "pull_requests": "write"}`. Empty is refused: a token is never minted with
    /// everything the installation has.
    pub permissions: BTreeMap<String, String>,
    /// Repository names. Empty means every repository the installation has.
    pub repositories: Vec<String>,
}

/// The minted token. Zeroed on drop.
pub struct Minted {
    pub token: Zeroizing<String>,
    /// As the service wrote it.
    pub expires_at: String,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())
}

fn key_pair(pem: &str) -> Result<RsaKeyPair, ConnectorError> {
    let body: Zeroizing<String> = Zeroizing::new(
        pem.lines()
            .filter(|l| !l.starts_with("-----"))
            .map(str::trim)
            .collect(),
    );
    let der = Zeroizing::new(
        STANDARD
            .decode(body.as_bytes())
            .map_err(|_| ConnectorError::SecretUnavailable)?,
    );
    let parsed = if pem.contains("BEGIN RSA PRIVATE KEY") {
        RsaKeyPair::from_der(&der)
    } else {
        RsaKeyPair::from_pkcs8(&der)
    };
    parsed.map_err(|_| ConnectorError::SecretUnavailable)
}

fn assertion(
    app_id: &str,
    private_key: &str,
    now: u64,
) -> Result<Zeroizing<String>, ConnectorError> {
    let key = key_pair(private_key)?;
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    // Issued a minute back: the service's clock may be behind this one.
    let claims =
        json!({ "iat": now.saturating_sub(60), "exp": now + ASSERTION_SECS, "iss": app_id });
    let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut signature = vec![0u8; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut signature,
    )
    .map_err(|_| ConnectorError::SecretUnavailable)?;
    Ok(Zeroizing::new(format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(signature)
    )))
}

/// `YYYY-MM-DDTHH:MM:SSZ` as Unix seconds. Anything else is `None`.
fn unix_of(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() != 20 || !text.is_ascii() || bytes.get(19) != Some(&b'Z') {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from 1970-01-01, counting the year from March.
    let y = if month <= 2 { year - 1 } else { year };
    let yoe = y % 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = y / 400 * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Ask GitHub to revoke a token it minted: the token signs its own revocation.
pub fn revoke_github_token(upstream: &dyn Upstream, token: &str) -> Result<(), ConnectorError> {
    let bearer = Zeroizing::new(format!("Bearer {token}"));
    let reply = upstream.send(&Forward {
        host: HOST.to_string(),
        method: "DELETE".to_string(),
        target: "/installation/token".to_string(),
        headers: vec![
            ("authorization".into(), bearer.to_string()),
            ("accept".into(), "application/vnd.github+json".into()),
        ],
        body: Vec::new(),
        secrets: vec![Zeroizing::new(token.to_string()), bearer],
    })?;
    if reply.status == 204 {
        Ok(())
    } else {
        Err(ConnectorError::Transport)
    }
}

/// Ask GitHub for an installation token. The private key stays here; only the token comes back.
pub fn github_installation_token(
    upstream: &dyn Upstream,
    scope: &GithubScope,
    private_key: &str,
    now: u64,
) -> Result<Minted, ConnectorError> {
    if !digits(&scope.app_id) || !digits(&scope.installation_id) || scope.permissions.is_empty() {
        return Err(ConnectorError::SecretUnavailable);
    }
    let jwt = assertion(&scope.app_id, private_key, now)?;
    let mut body = json!({ "permissions": scope.permissions });
    if !scope.repositories.is_empty() {
        body["repositories"] = json!(scope.repositories);
    }
    let bearer = Zeroizing::new(format!("Bearer {}", jwt.as_str()));
    let reply = upstream.send(&Forward {
        host: HOST.to_string(),
        method: "POST".to_string(),
        target: format!("/app/installations/{}/access_tokens", scope.installation_id),
        headers: vec![
            ("authorization".into(), bearer.to_string()),
            ("accept".into(), "application/vnd.github+json".into()),
            ("content-type".into(), "application/json".into()),
        ],
        body: body.to_string().into_bytes(),
        secrets: vec![jwt, bearer],
    })?;
    if reply.status != 201 {
        return Err(ConnectorError::Transport);
    }
    let answer: Value =
        serde_json::from_slice(&reply.body).map_err(|_| ConnectorError::Transport)?;
    let token = answer.get("token").and_then(Value::as_str);
    let expires_at = answer.get("expires_at").and_then(Value::as_str);
    match (token, expires_at) {
        (Some(token), Some(expires_at))
            if !token.is_empty()
                && unix_of(expires_at).is_some_and(|at| at <= now + MAX_TOKEN_SECS) =>
        {
            Ok(Minted {
                token: Zeroizing::new(token.to_string()),
                expires_at: expires_at.chars().take(40).collect(),
            })
        }
        _ => Err(ConnectorError::Transport),
    }
}
