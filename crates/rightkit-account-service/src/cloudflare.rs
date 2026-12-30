//! The few Cloudflare calls the service makes itself: exchange the code, list what the account
//! holds (recovery proof) and revoke the permission.

use std::collections::BTreeMap;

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
/// Cloudflare's name for the role of an account's owner.
const OWNER_ROLE: &str = "Super Administrator - All Privileges";

/// The permission of one consent. Lives in memory only: for one request, or in [`crate::HeldPermissions`] while it
/// still has to be revoked.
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

#[cfg(test)]
impl Grant {
    pub(crate) fn made_up() -> Grant {
        Grant {
            access_token: "made-up-access".to_owned(),
            refresh_token: Some("made-up-refresh".to_owned()),
        }
    }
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
    // Each is tried, also when the other could not be given back.
    let mut revoked = true;
    for token in tokens.into_iter().flatten() {
        let reply = outbound
            .send(form(
                CF_REVOKE_URL,
                &[("token", token), ("client_id", client_id)],
            ))
            .await;
        revoked &= reply.is_ok_and(|r| r.status == 200);
    }
    if revoked {
        Ok(())
    } else {
        Err(failed)
    }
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

/// A Worker of the consenting user, and the Cloudflare account it is in.
pub(crate) struct OwnedWorker {
    pub origin: String,
    pub cloudflare_account: String,
}

/// The Cloudflare accounts this consent covers and the consenting user owns: has the role of `Super Administrator` in.
/// Whoever is only a member of an account, with whatever other rights, does not speak for the vault in it. A membership
/// that does not name its role counts as none. By id, with the name where Cloudflare gave one.
pub(crate) async fn owned_accounts<O: Outbound>(
    outbound: &O,
    grant: &Grant,
) -> Result<BTreeMap<String, Option<String>>> {
    let id_of = |account: Option<&Value>| {
        let id = account?.get("id")?.as_str()?;
        segment(id).map(str::to_owned)
    };
    let covered = api_get(outbound, grant, "/accounts?per_page=50").await?;
    let covered: BTreeMap<String, Option<String>> = covered
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|account| {
            let name = account.get("name").and_then(Value::as_str);
            let name = name.filter(|n| !n.is_empty()).map(str::to_owned);
            Some((id_of(Some(account))?, name))
        })
        .collect();
    let memberships = api_get(outbound, grant, "/memberships?status=accepted&per_page=50").await?;
    let owns = |membership: &Value| {
        let roles = membership.get("roles").and_then(Value::as_array);
        membership.get("status").and_then(Value::as_str) == Some("accepted")
            && roles
                .into_iter()
                .flatten()
                .any(|role| role.as_str() == Some(OWNER_ROLE))
    };
    Ok(memberships
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| owns(m))
        .filter_map(|m| id_of(m.get("account")))
        .filter_map(|id| {
            let name = covered.get(&id)?.clone();
            Some((id, name))
        })
        .take(MAX_ACCOUNTS)
        .collect())
}

/// Every Worker in the accounts the consenting user owns, by its `workers.dev` origin.
pub(crate) async fn owned_workers<O: Outbound>(
    outbound: &O,
    grant: &Grant,
) -> Result<Vec<OwnedWorker>> {
    let mut owned = Vec::new();
    for id in owned_accounts(outbound, grant).await?.into_keys() {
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
                owned.push(OwnedWorker {
                    origin: format!("https://{name}.{subdomain}.workers.dev").to_ascii_lowercase(),
                    cloudflare_account: id.clone(),
                });
            }
        }
    }
    Ok(owned)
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use async_trait::async_trait;

    use super::*;
    use crate::HttpReply;

    /// Never answers for the refresh token.
    struct HalfDown(RefCell<Vec<String>>);

    #[async_trait(?Send)]
    impl Outbound for HalfDown {
        async fn send(&self, call: HttpCall) -> Result<HttpReply> {
            let body = String::from_utf8(call.body.unwrap_or_default()).unwrap_or_default();
            let refused = body.contains("made-up-refresh");
            self.0.borrow_mut().push(body);
            if refused {
                return Err(Error::upstream());
            }
            Ok(HttpReply {
                status: 200,
                body: Vec::new(),
            })
        }
    }

    #[test]
    fn a_token_is_given_back_even_when_the_other_could_not_be() {
        let grant = Grant::made_up();
        let cloudflare = HalfDown(RefCell::default());
        let done = pin!(revoke(&cloudflare, "client", &grant))
            .poll(&mut Context::from_waker(Waker::noop()));
        assert!(matches!(done, Poll::Ready(Err(e)) if e.code == "revoke_failed"));
        let sent = cloudflare.0.borrow();
        assert!(sent.iter().any(|b| b.contains("made-up-access")));
    }
}
