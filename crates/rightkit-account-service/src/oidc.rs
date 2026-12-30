//! Google and Apple ID tokens: RS256 against the provider's published keys.

use data_encoding::BASE64URL_NOPAD;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use rsa::{BoxedUint, PublicKey};
use serde_json::Value;
use sha2::Sha256;

use crate::error::{Error, Result};

const MAX_TOKEN_AGE_S: i64 = 600;
const SKEW_S: i64 = 60;

#[derive(Clone, Debug)]
pub struct OidcProvider {
    /// `google` or `apple`.
    pub name: &'static str,
    pub issuers: &'static [&'static str],
    pub jwks_url: &'static str,
    pub client_ids: Vec<String>,
}

impl OidcProvider {
    pub fn google(client_ids: Vec<String>) -> Self {
        Self {
            name: "google",
            issuers: &["https://accounts.google.com", "accounts.google.com"],
            jwks_url: "https://www.googleapis.com/oauth2/v3/certs",
            client_ids,
        }
    }

    pub fn apple(client_ids: Vec<String>) -> Self {
        Self {
            name: "apple",
            issuers: &["https://appleid.apple.com"],
            jwks_url: "https://appleid.apple.com/auth/keys",
            client_ids,
        }
    }
}

pub(crate) struct Identity {
    pub subject: String,
    pub expires_at_s: i64,
}

fn refused() -> Error {
    Error::new(401, "login_refused", "sign-in failed")
}

fn decode(part: &str) -> Result<Vec<u8>> {
    BASE64URL_NOPAD
        .decode(part.as_bytes())
        .map_err(|_| refused())
}

fn json(part: &str) -> Result<Value> {
    serde_json::from_slice(&decode(part)?).map_err(|_| refused())
}

fn jwk_key(jwks: &[u8], kid: &str) -> Result<PublicKey> {
    let set: Value = serde_json::from_slice(jwks).map_err(|_| Error::upstream())?;
    let key = set
        .get("keys")
        .and_then(Value::as_array)
        .and_then(|keys| {
            keys.iter().find(|k| {
                k.get("kid").and_then(Value::as_str) == Some(kid)
                    && k.get("kty").and_then(Value::as_str) == Some("RSA")
            })
        })
        .ok_or_else(refused)?;
    let number = |name: &str| -> Result<BoxedUint> {
        let raw = key.get(name).and_then(Value::as_str).ok_or_else(refused)?;
        Ok(BoxedUint::from_be_slice_vartime(&decode(raw)?))
    };
    let public = PublicKey::new(number("n")?, number("e")?).map_err(|_| refused())?;
    if rsa::traits::PublicKeyParts::n(&public).bit_width() < 2048 {
        return Err(refused());
    }
    Ok(public)
}

/// Verify `token` for `provider`. When the token or the request carries a nonce, both must.
pub(crate) fn verify(
    provider: &OidcProvider,
    jwks: &[u8],
    token: &str,
    nonce: Option<&str>,
    now_s: i64,
) -> Result<Identity> {
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refused());
    };
    let header = json(head)?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(refused());
    }
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .ok_or_else(refused)?;
    let key = VerifyingKey::<Sha256>::new(jwk_key(jwks, kid)?);
    let signature = Signature::try_from(decode(signature)?.as_slice()).map_err(|_| refused())?;
    key.verify(format!("{head}.{body}").as_bytes(), &signature)
        .map_err(|_| refused())?;

    let claims = json(body)?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let number = |name: &str| claims.get(name).and_then(Value::as_i64);
    let issuer = text("iss").ok_or_else(refused)?;
    let audience_ok = |aud: &str| provider.client_ids.iter().any(|id| id == aud);
    let audience = match claims.get("aud") {
        Some(Value::String(aud)) => audience_ok(aud),
        Some(Value::Array(list)) => {
            list.len() == 1 && list.iter().all(|a| a.as_str().is_some_and(audience_ok))
        }
        _ => false,
    };
    let expires_at_s = number("exp").ok_or_else(refused)?;
    let issued_at = number("iat").ok_or_else(refused)?;
    let subject = text("sub")
        .filter(|s| !s.is_empty() && s.len() <= 255)
        .ok_or_else(refused)?;
    if !provider.issuers.contains(&issuer)
        || !audience
        || expires_at_s <= now_s
        || issued_at > now_s.saturating_add(SKEW_S)
        || issued_at < now_s.saturating_sub(MAX_TOKEN_AGE_S)
        || text("nonce") != nonce
    {
        return Err(refused());
    }
    Ok(Identity {
        subject: subject.to_owned(),
        expires_at_s,
    })
}
