//! The few Cloudflare calls the service makes itself: exchange the code, list what the account
//! holds (recovery proof) and revoke the permission.

use data_encoding::BASE64URL_NOPAD;
use serde_json::Value;
use url::form_urlencoded::Serializer;

use crate::error::{Error, Result};
use crate::{HttpCall, Outbound};

pub const CF_TOKEN_URL: &str = "https://dash.cloudflare.com/oauth2/token";
/// Not yet proven against a real account.
pub const CF_REVOKE_URL: &str = "https://dash.cloudflare.com/oauth2/revoke";
pub const CF_API_BASE: &str = "https://api.cloudflare.com/client/v4";
/// Accounts and scripts examined for one recovery proof.
const MAX_ACCOUNTS: usize = 10;

/// The permission of one consent. Lives in memory for one request.
pub(crate) struct Grant {
    pub access_token: String,
    refresh_token: Option<String>,
}

fn form(url: &str, pairs: &[(&str, &str)]) -> HttpCall {
    let mut body = Serializer::new(String::new());
    body.extend_pairs(pairs);
    HttpCall {
        method: "POST",
        url: url.to_owned(),
        headers: vec![(
            "content-type",
            "application/x-www-form-urlencoded".to_owned(),
        )],
        body: Some(body.finish().into_bytes()),
    }
}

pub(crate) async fn exchange_code<O: Outbound>(
    outbound: &O,
    client_id: &str,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<Grant> {
    let reply = outbound
        .send(form(
            CF_TOKEN_URL,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("code", code),
                ("code_verifier", code_verifier),
                ("redirect_uri", redirect_uri),
            ],
        ))
        .await?;
    let refused = Error::new(
        401,
        "cloudflare_refused",
        "Cloudflare did not accept the code",
    );
    if reply.status != 200 {
        return Err(refused);
    }
    let body: Value = serde_json::from_slice(&reply.body).map_err(|_| Error::upstream())?;
    let text = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_owned);
    Ok(Grant {
        access_token: text("access_token").ok_or(refused)?,
        refresh_token: text("refresh_token"),
    })
}

/// Revoke everything the consent granted. A refresh token was not asked for; one that arrives anyway
/// is revoked first.
pub(crate) async fn revoke<O: Outbound>(
    outbound: &O,
    client_id: &str,
    grant: &Grant,
) -> Result<()> {
    let failed = Error::new(
        502,
        "revoke_failed",
        "the Cloudflare permission was not revoked; remove it in the Cloudflare dashboard",
    );
    let tokens = [grant.refresh_token.as_deref(), Some(&grant.access_token)];
    for token in tokens.into_iter().flatten() {
        let reply = outbound
            .send(form(
                CF_REVOKE_URL,
                &[("token", token), ("client_id", client_id)],
            ))
            .await
            .map_err(|_| failed.clone())?;
        if reply.status != 200 {
            return Err(failed);
        }
    }
    Ok(())
}

async fn api_get<O: Outbound>(outbound: &O, grant: &Grant, path: &str) -> Result<Value> {
    let reply = outbound
        .send(HttpCall {
            method: "GET",
            url: format!("{CF_API_BASE}{path}"),
            headers: vec![("authorization", format!("Bearer {}", grant.access_token))],
            body: None,
        })
        .await?;
    if reply.status != 200 {
        return Err(Error::upstream());
    }
    let mut body: Value = serde_json::from_slice(&reply.body).map_err(|_| Error::upstream())?;
    Ok(body.get_mut("result").map(Value::take).unwrap_or_default())
}

/// Cloudflare ids and names are used as path and host segments.
fn segment(raw: &str) -> Option<&str> {
    (!raw.is_empty()
        && raw.len() <= 63
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(raw)
}

/// The `workers.dev` origin of every Worker the consenting user can see.
pub(crate) async fn worker_origins<O: Outbound>(
    outbound: &O,
    grant: &Grant,
) -> Result<Vec<String>> {
    let accounts = api_get(outbound, grant, "/accounts?per_page=50").await?;
    let mut origins = Vec::new();
    for account in accounts.as_array().into_iter().flatten().take(MAX_ACCOUNTS) {
        let Some(id) = account.get("id").and_then(Value::as_str).and_then(segment) else {
            continue;
        };
        let subdomain = api_get(
            outbound,
            grant,
            &format!("/accounts/{id}/workers/subdomain"),
        )
        .await?;
        let Some(subdomain) = subdomain
            .get("subdomain")
            .and_then(Value::as_str)
            .and_then(segment)
        else {
            continue;
        };
        let scripts = api_get(outbound, grant, &format!("/accounts/{id}/workers/scripts")).await?;
        for script in scripts.as_array().into_iter().flatten() {
            if let Some(name) = script.get("id").and_then(Value::as_str).and_then(segment) {
                origins
                    .push(format!("https://{name}.{subdomain}.workers.dev").to_ascii_lowercase());
            }
        }
    }
    Ok(origins)
}

/// A PKCE verifier is 43 to 128 unreserved characters.
pub(crate) fn valid_code_verifier(raw: &str) -> bool {
    (43..=128).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// A secret for a Worker being set up.
pub(crate) fn random_secret() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::storage())?;
    Ok(BASE64URL_NOPAD.encode(&bytes))
}
