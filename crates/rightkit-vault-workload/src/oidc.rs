//! Checks the OIDC token a job presents before its agent may use anything.
//!
//! A machine such as a shared build runner runs many jobs under one user, so the program path alone does not say which
//! job is asking. For an agent whose credential carries an [`OidcSpec`], the broker also asks for the token the job's
//! platform signed (GitHub Actions, a Kubernetes projected service account token) and compares it with the policy the
//! owner signed.
//!
//! * Only RS256 and ES256 are accepted, each with a key of its own type. `none` and the HMAC names are refused, so a public
//!   key can never be used as a shared secret.
//! * Issuer, audience and subject must equal the policy's, and every extra claim it names must be equal too. There are no
//!   patterns: a wildcard subject is how one tenant's job passes for another's.
//! * The audience must be the policy's only one. A token also meant for someone else could be replayed by them.
//! * A token is good once. [`SeenTokens`] remembers each until it expires, by the hash of its signed part, because an
//!   ECDSA signature can be rewritten without its key while the signed part cannot.
//!
//! No error carries any part of the token.
use std::collections::BTreeMap;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::signature::{
    RsaPublicKeyComponents, UnparsedPublicKey, ECDSA_P256_SHA256_FIXED, RSA_PKCS1_2048_8192_SHA256,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::credential::CLOCK_SKEW_SECS;
use crate::text::{hex_array, hex_encode, https_parts, sha256};

/// The longest token read.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// The longest key set read.
pub const MAX_KEY_SET_BYTES: usize = 256 * 1024;
/// The longest a token may live, from its issue to its expiry. Both platforms issue for an hour or less.
pub const MAX_TOKEN_SECS: u64 = 2 * 60 * 60;
/// The most tokens remembered at one time. When they are all still valid, a new one is refused.
pub const MAX_SEEN: usize = 4096;
const MAX_KEYS: usize = 64;
const MAX_CLAIMS: usize = 8;
const MAX_TEXT: usize = 512;

/// Which job an agent must belong to. Part of the credential the owner signs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcSpec {
    /// The token's `iss`, for example `https://token.actions.githubusercontent.com`.
    pub issuer: String,
    /// Where the issuer publishes its keys: `https://<public host>/<path>`.
    pub keys_url: String,
    /// The token's only `aud`. Choose one that names this machine or its group.
    pub audience: String,
    /// The token's exact `sub`.
    pub subject: String,
    /// Further claims that must be equal, such as `repository_id`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub claims: BTreeMap<String, String>,
}

fn plain(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control)
}

impl OidcSpec {
    /// The structure checks, before a credential with this policy is signed or accepted.
    pub fn check(&self) -> Result<(), &'static str> {
        if !plain(&self.issuer) || !self.issuer.starts_with("https://") {
            return Err("the token issuer is not an https address");
        }
        if https_parts(&self.keys_url).is_none() {
            return Err("the issuer key address is not https://<host>/<path>");
        }
        if !plain(&self.audience) || !plain(&self.subject) {
            return Err("the token audience or subject is not valid");
        }
        if self.subject.contains('*') || self.audience.contains('*') {
            return Err("the token audience and subject cannot be patterns");
        }
        let claims_ok = self.claims.len() <= MAX_CLAIMS
            && self.claims.iter().all(|(k, v)| plain(k) && plain(v));
        if !claims_ok {
            return Err("a token claim is not valid");
        }
        Ok(())
    }
}

/// Why a token was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OidcError {
    /// Not a signed token this module reads.
    #[error("the token is not readable")]
    Malformed,
    /// An algorithm other than RS256 or ES256.
    #[error("the token uses a signature this broker does not accept")]
    Algorithm,
    /// The issuer publishes no key with the token's id. Its keys may have changed: fetch them again.
    #[error("the issuer has no such key")]
    UnknownKey,
    /// The signature does not verify.
    #[error("the token's signature does not verify")]
    Signature,
    /// Issuer, audience, subject or a named claim differs from the policy.
    #[error("the token is for another job")]
    Policy,
    /// Expired, not valid yet, or valid for too long.
    #[error("the token is outside its time limits")]
    Time,
    /// The token was presented before.
    #[error("the token has already been used")]
    Replayed,
    /// Too many tokens are remembered to accept another safely.
    #[error("too many tokens are in use")]
    Full,
    /// The issuer's key set could not be read.
    #[error("the issuer's keys are not readable")]
    KeySet,
}

#[derive(Debug, Clone, Deserialize)]
struct Key {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default, rename = "use")]
    purpose: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    y: Option<String>,
}

/// An issuer's published keys (a JSON Web Key Set).
#[derive(Debug, Clone)]
pub struct KeySet(Vec<Key>);

impl KeySet {
    /// Reads a key set. Entries of a kind this module cannot use are left out.
    pub fn parse(text: &str) -> Result<KeySet, OidcError> {
        if text.len() > MAX_KEY_SET_BYTES {
            return Err(OidcError::KeySet);
        }
        let value: Value = serde_json::from_str(text).map_err(|_| OidcError::KeySet)?;
        let list = value
            .get("keys")
            .and_then(Value::as_array)
            .filter(|l| l.len() <= MAX_KEYS)
            .ok_or(OidcError::KeySet)?;
        let keys: Vec<Key> = list
            .iter()
            .filter_map(|k| serde_json::from_value(k.clone()).ok())
            .collect();
        if keys.is_empty() {
            return Err(OidcError::KeySet);
        }
        Ok(KeySet(keys))
    }

    /// The one key with this id. Two keys with one id are refused, so an issuer's mistake is never settled by order.
    fn find(&self, kid: &str) -> Result<&Key, OidcError> {
        let mut found = self.0.iter().filter(|k| k.kid.as_deref() == Some(kid));
        match (found.next(), found.next()) {
            (Some(key), None) => Ok(key),
            _ => Err(OidcError::UnknownKey),
        }
    }
}

fn decode(part: &str) -> Result<Vec<u8>, OidcError> {
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| OidcError::Malformed)
}

fn key_part(part: Option<&String>) -> Result<Vec<u8>, OidcError> {
    let text = part.ok_or(OidcError::UnknownKey)?;
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| OidcError::UnknownKey)
}

fn check_signature(key: &Key, alg: &str, message: &[u8], sig: &[u8]) -> Result<(), OidcError> {
    if key.alg.as_deref().is_some_and(|a| a != alg)
        || key.purpose.as_deref().is_some_and(|u| u != "sig")
    {
        return Err(OidcError::UnknownKey);
    }
    match (alg, key.kty.as_str()) {
        ("RS256", "RSA") => {
            let (n, e) = (key_part(key.n.as_ref())?, key_part(key.e.as_ref())?);
            RsaPublicKeyComponents { n: &n, e: &e }
                .verify(&RSA_PKCS1_2048_8192_SHA256, message, sig)
                .map_err(|_| OidcError::Signature)
        }
        ("ES256", "EC") if key.crv.as_deref() == Some("P-256") => {
            let (x, y) = (key_part(key.x.as_ref())?, key_part(key.y.as_ref())?);
            if x.len() != 32 || y.len() != 32 {
                return Err(OidcError::UnknownKey);
            }
            let point = [[4u8].as_slice(), x.as_slice(), y.as_slice()].concat();
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point)
                .verify(message, sig)
                .map_err(|_| OidcError::Signature)
        }
        _ => Err(OidcError::Algorithm),
    }
}

/// A token that passed every check but the replay one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// When the token stops being valid. Nothing given for it may outlive this.
    pub expires_at: u64,
    /// The hash of its signed part, for [`SeenTokens`].
    pub(crate) digest: String,
}

/// Checks `token` against the owner's policy with the issuer's keys. The caller then passes the result to
/// [`SeenTokens::accept`]; only after that may the job be let in.
pub fn verify(
    token: &str,
    spec: &OidcSpec,
    keys: &KeySet,
    now: u64,
) -> Result<Verified, OidcError> {
    if token.len() > MAX_TOKEN_BYTES {
        return Err(OidcError::Malformed);
    }
    let (message, sig) = token.rsplit_once('.').ok_or(OidcError::Malformed)?;
    let (head, body) = message.split_once('.').ok_or(OidcError::Malformed)?;
    if body.contains('.') {
        return Err(OidcError::Malformed);
    }
    let head: Value = serde_json::from_slice(&decode(head)?).map_err(|_| OidcError::Malformed)?;
    // `crit` names extensions a reader must understand. This one understands none.
    if head.get("crit").is_some() {
        return Err(OidcError::Malformed);
    }
    let text = |v: &Value, name: &str| v.get(name).and_then(Value::as_str).map(str::to_string);
    let alg = text(&head, "alg").ok_or(OidcError::Malformed)?;
    if alg != "RS256" && alg != "ES256" {
        return Err(OidcError::Algorithm);
    }
    let kid = text(&head, "kid").ok_or(OidcError::Malformed)?;
    check_signature(keys.find(&kid)?, &alg, message.as_bytes(), &decode(sig)?)?;

    let claims: Value = serde_json::from_slice(&decode(body)?).map_err(|_| OidcError::Malformed)?;
    let audience = match claims.get("aud") {
        Some(Value::String(one)) => Some(one.as_str()),
        Some(Value::Array(list)) if list.len() == 1 => list.first().and_then(Value::as_str),
        _ => None,
    };
    let same = text(&claims, "iss").as_deref() == Some(spec.issuer.as_str())
        && audience == Some(spec.audience.as_str())
        && text(&claims, "sub").as_deref() == Some(spec.subject.as_str())
        && spec
            .claims
            .iter()
            .all(|(name, want)| text(&claims, name).as_ref() == Some(want));
    if !same {
        return Err(OidcError::Policy);
    }
    let time = |name: &str| claims.get(name).and_then(Value::as_u64);
    let (Some(issued), Some(expires)) = (time("iat"), time("exp")) else {
        return Err(OidcError::Time);
    };
    let latest_start = now.saturating_add(CLOCK_SKEW_SECS);
    let started = match claims.get("nbf") {
        None => true,
        Some(_) => time("nbf").is_some_and(|t| t <= latest_start),
    };
    if !started
        || issued > latest_start
        || expires <= now
        || expires <= issued
        || expires - issued > MAX_TOKEN_SECS
    {
        return Err(OidcError::Time);
    }
    Ok(Verified {
        expires_at: expires,
        digest: hex_encode(&sha256(message.as_bytes())),
    })
}

/// The tokens accepted so far that have not expired. The broker keeps them in a file, so a restart does not make an old
/// token new.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SeenTokens(BTreeMap<String, u64>);

impl SeenTokens {
    /// Reads a stored list. A damaged one is an error and never an empty list.
    pub fn parse(text: &str) -> Result<SeenTokens, OidcError> {
        let seen: SeenTokens = serde_json::from_str(text).map_err(|_| OidcError::Malformed)?;
        let ok = seen.0.len() <= MAX_SEEN && seen.0.keys().all(|k| hex_array::<32>(k).is_some());
        ok.then_some(seen).ok_or(OidcError::Malformed)
    }

    /// Takes a token once. Store the list before acting on the answer.
    pub fn accept(&mut self, token: &Verified, now: u64) -> Result<(), OidcError> {
        self.0.retain(|_, expires| *expires > now);
        if self.0.contains_key(&token.digest) {
            return Err(OidcError::Replayed);
        }
        if self.0.len() >= MAX_SEEN {
            return Err(OidcError::Full);
        }
        self.0.insert(token.digest.clone(), token.expires_at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
    use serde_json::json;

    type Outcome = Result<(), Box<dyn std::error::Error>>;
    const NOW: u64 = 1_800_000_000;

    struct Issuer {
        pair: EcdsaKeyPair,
        rng: SystemRandom,
    }

    impl Issuer {
        fn new() -> Result<Issuer, Box<dyn std::error::Error>> {
            let rng = SystemRandom::new();
            let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
                .map_err(|_| "no key")?;
            let pair =
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, made.as_ref(), &rng)
                    .map_err(|_| "no key")?;
            Ok(Issuer { pair, rng })
        }

        fn key(&self, kid: &str) -> Value {
            let point = self.pair.public_key().as_ref();
            let part = |from: usize| {
                URL_SAFE_NO_PAD.encode(point.get(from..from + 32).unwrap_or_default())
            };
            json!({ "kty": "EC", "crv": "P-256", "kid": kid, "use": "sig", "x": part(1), "y": part(33) })
        }

        fn keys(&self) -> Result<KeySet, OidcError> {
            KeySet::parse(&json!({ "keys": [self.key("k1")] }).to_string())
        }

        fn sign(&self, head: &Value, claims: &Value) -> Result<String, Box<dyn std::error::Error>> {
            let message = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(head.to_string()),
                URL_SAFE_NO_PAD.encode(claims.to_string())
            );
            let sig = self
                .pair
                .sign(&self.rng, message.as_bytes())
                .map_err(|_| "no signature")?;
            Ok(format!(
                "{message}.{}",
                URL_SAFE_NO_PAD.encode(sig.as_ref())
            ))
        }

        fn token(&self, claims: &Value) -> Result<String, Box<dyn std::error::Error>> {
            self.sign(&json!({ "alg": "ES256", "kid": "k1" }), claims)
        }
    }

    fn spec() -> OidcSpec {
        OidcSpec {
            issuer: "https://token.example.com".into(),
            keys_url: "https://token.example.com/keys".into(),
            audience: "vault-runner-1".into(),
            subject: "repo:acme/app:ref:refs/heads/main".into(),
            claims: BTreeMap::from([("repository_id".to_string(), "42".to_string())]),
        }
    }

    fn claims() -> Value {
        json!({
            "iss": "https://token.example.com",
            "aud": "vault-runner-1",
            "sub": "repo:acme/app:ref:refs/heads/main",
            "repository_id": "42",
            "iat": NOW,
            "nbf": NOW,
            "exp": NOW + 300,
        })
    }

    fn with(name: &str, value: Value) -> Value {
        let mut all = claims();
        if let Some(map) = all.as_object_mut() {
            map.insert(name.to_string(), value);
        }
        all
    }

    #[test]
    fn a_token_that_matches_is_accepted_once() -> Outcome {
        let issuer = Issuer::new()?;
        let token = issuer.token(&claims())?;
        let good = verify(&token, &spec(), &issuer.keys()?, NOW)?;
        assert_eq!(good.expires_at, NOW + 300);
        let mut seen = SeenTokens::default();
        seen.accept(&good, NOW)?;
        assert_eq!(seen.accept(&good, NOW + 1), Err(OidcError::Replayed));
        // The list survives a restart.
        let mut again = SeenTokens::parse(&serde_json::to_string(&seen)?)?;
        assert_eq!(again.accept(&good, NOW + 2), Err(OidcError::Replayed));
        assert!(SeenTokens::parse("{\"zz\":1}").is_err());
        Ok(())
    }

    #[test]
    fn another_job_or_tenant_is_refused() -> Outcome {
        let issuer = Issuer::new()?;
        for (name, value) in [
            ("sub", json!("repo:acme/app:pull_request")),
            ("sub", json!("repo:evil/app:ref:refs/heads/main")),
            ("aud", json!("someone-else")),
            ("aud", json!(["vault-runner-1", "someone-else"])),
            ("aud", json!([])),
            ("iss", json!("https://token.example.com/")),
            ("repository_id", json!("43")),
            ("repository_id", json!(42)),
        ] {
            let token = issuer.token(&with(name, value))?;
            assert_eq!(
                verify(&token, &spec(), &issuer.keys()?, NOW),
                Err(OidcError::Policy),
                "{name}"
            );
        }
        let listed = issuer.token(&with("aud", json!(["vault-runner-1"])))?;
        assert!(verify(&listed, &spec(), &issuer.keys()?, NOW).is_ok());
        Ok(())
    }

    #[test]
    fn time_limits_hold() -> Outcome {
        let issuer = Issuer::new()?;
        let keys = issuer.keys()?;
        let token = issuer.token(&claims())?;
        assert!(verify(&token, &spec(), &keys, NOW + 299).is_ok());
        assert_eq!(
            verify(&token, &spec(), &keys, NOW + 300),
            Err(OidcError::Time)
        );
        for (name, value) in [
            ("exp", json!(NOW + MAX_TOKEN_SECS + 1)),
            ("exp", json!("later")),
            ("iat", json!(NOW + CLOCK_SKEW_SECS + 1)),
            ("nbf", json!(NOW + CLOCK_SKEW_SECS + 1)),
            ("nbf", json!("soon")),
        ] {
            let token = issuer.token(&with(name, value))?;
            assert_eq!(
                verify(&token, &spec(), &keys, NOW),
                Err(OidcError::Time),
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_forged_or_altered_token_is_refused() -> Outcome {
        let issuer = Issuer::new()?;
        let keys = issuer.keys()?;
        let forged = Issuer::new()?.token(&claims())?;
        assert_eq!(
            verify(&forged, &spec(), &keys, NOW),
            Err(OidcError::Signature)
        );
        for alg in ["none", "HS256", "RS512", "es256"] {
            let token = issuer.sign(&json!({ "alg": alg, "kid": "k1" }), &claims())?;
            assert_eq!(
                verify(&token, &spec(), &keys, NOW),
                Err(OidcError::Algorithm),
                "{alg}"
            );
        }
        // RS256 named over an elliptic curve key.
        let mixed = issuer.sign(&json!({ "alg": "RS256", "kid": "k1" }), &claims())?;
        assert_eq!(
            verify(&mixed, &spec(), &keys, NOW),
            Err(OidcError::Algorithm)
        );
        let extended = json!({ "alg": "ES256", "kid": "k1", "crit": ["b64"] });
        let extended = issuer.sign(&extended, &claims())?;
        assert_eq!(
            verify(&extended, &spec(), &keys, NOW),
            Err(OidcError::Malformed)
        );
        let good = issuer.token(&claims())?;
        for bad in [
            "",
            "a.b",
            "a.b.c.d",
            &format!("{good}.x"),
            &format!(".{good}"),
        ] {
            assert!(verify(bad, &spec(), &keys, NOW).is_err());
        }
        Ok(())
    }

    #[test]
    fn keys_are_found_by_one_id_only() -> Outcome {
        let issuer = Issuer::new()?;
        let token = issuer.token(&claims())?;
        let other = KeySet::parse(&json!({ "keys": [issuer.key("k2")] }).to_string())?;
        assert_eq!(
            verify(&token, &spec(), &other, NOW),
            Err(OidcError::UnknownKey)
        );
        let twice = json!({ "keys": [issuer.key("k1"), issuer.key("k1")] });
        assert_eq!(
            verify(&token, &spec(), &KeySet::parse(&twice.to_string())?, NOW),
            Err(OidcError::UnknownKey)
        );
        assert!(KeySet::parse("{\"keys\":[]}").is_err());
        assert!(KeySet::parse("not json").is_err());
        Ok(())
    }

    #[test]
    fn a_policy_with_a_pattern_or_plain_http_is_refused() {
        assert!(spec().check().is_ok());
        let change = |f: fn(&mut OidcSpec)| {
            let mut s = spec();
            f(&mut s);
            s.check()
        };
        assert!(change(|s| s.subject = "repo:acme/*".into()).is_err());
        assert!(change(|s| s.audience = String::new()).is_err());
        assert!(change(|s| s.issuer = "http://token.example.com".into()).is_err());
        assert!(change(|s| s.keys_url = "https://token.example.com:8443/keys".into()).is_err());
    }

    #[test]
    fn a_full_list_refuses_rather_than_forgets() -> Outcome {
        let mut seen = SeenTokens::default();
        for i in 0..MAX_SEEN {
            let token = Verified {
                expires_at: NOW + 10,
                digest: hex_encode(&sha256(&i.to_be_bytes())),
            };
            seen.accept(&token, NOW)?;
        }
        let one_more = Verified {
            expires_at: NOW + 20,
            digest: hex_encode(&sha256(b"one more")),
        };
        assert_eq!(seen.accept(&one_more, NOW), Err(OidcError::Full));
        assert_eq!(seen.accept(&one_more, NOW + 10), Ok(()));
        Ok(())
    }
}
