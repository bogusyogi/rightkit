//! "Prove you own your Cloudflare account" on a phone (R9, Contracts v1.4): OAuth authorization code with PKCE S256,
//! once for every host. A host calls [`begin`], opens the address in the system's browser sheet, hands the address the
//! browser came back to and the pending record to [`finish`], and passes the proof to a recovery request. It reads
//! neither string.
//!
//! The pending record and the proof are encoded, not encrypted: the flow has to outlive the process, so there is no key
//! here that could seal them. A host that writes one down seals it under its own key store, and never shows or logs it.
//! State, verifier, the address and its read-only scopes are `rightkit-cloudflare-setup`'s
//! (`ConsentRequest::recovery_url`).

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_cloudflare_setup::connect::{ConnectError, ConsentRequest};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::Failure;

/// Longest pending record or proof taken back.
const MAX_SEALED: usize = 8192;

/// What a host does next: open `url`, and keep `pending` until the browser comes back.
pub struct Begun {
    pub url: String,
    pub pending: Zeroizing<String>,
}

/// What `/recover/cf-prove` is given.
pub struct Proof {
    pub oauth_code: Zeroizing<String>,
    pub code_verifier: Zeroizing<String>,
    pub redirect_uri: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingRecord {
    state: String,
    pending_verifier: String,
    redirect_uri: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofRecord {
    oauth_code: String,
    code_verifier: String,
    redirect_uri: String,
}

fn seal<T: Serialize>(record: &T) -> Result<Zeroizing<String>, Failure> {
    let plain = Zeroizing::new(
        serde_json::to_vec(record).map_err(|_| Failure::internal("Cloudflare record"))?,
    );
    Ok(Zeroizing::new(Base64UrlUnpadded::encode_string(&plain)))
}

fn open<T: DeserializeOwned>(sealed: &str) -> Result<T, Failure> {
    let refused = || Failure::malformed("that Cloudflare sign-in is not one this app started");
    if sealed.len() > MAX_SEALED {
        return Err(refused());
    }
    let plain = Zeroizing::new(Base64UrlUnpadded::decode_vec(sealed).map_err(|_| refused())?);
    serde_json::from_slice(&plain).map_err(|_| refused())
}

/// Starts one sign-in: the address to open and the record to hand back to [`finish`].
pub fn begin(client_id: &str, redirect_uri: &str) -> Result<Begun, Failure> {
    let consent = ConsentRequest::new().map_err(|_| Failure::internal("random source"))?;
    let url = consent
        .recovery_url(client_id, redirect_uri)
        .map_err(|_| Failure::malformed("Cloudflare connect settings"))?;
    let pending = seal(&PendingRecord {
        state: consent.state,
        pending_verifier: consent.code_verifier,
        redirect_uri: redirect_uri.to_string(),
    })?;
    Ok(Begun { url, pending })
}

/// Checks the address the browser came back to against the pending record and answers the proof. Refused: another
/// scheme or host, another or missing state, `error=...`, and no code.
pub fn finish(callback_url: &str, pending: &str) -> Result<Zeroizing<String>, Failure> {
    let pending: PendingRecord = open(pending)?;
    let mismatch = || Failure::caller_refused("the Cloudflare answer does not match this request");
    let without_fragment = callback_url
        .split_once('#')
        .map_or(callback_url, |(before, _)| before);
    let after = without_fragment
        .strip_prefix(pending.redirect_uri.as_str())
        .ok_or_else(mismatch)?;
    let query = after
        .strip_prefix('/')
        .unwrap_or(after)
        .strip_prefix('?')
        .ok_or_else(mismatch)?;
    let consent = ConsentRequest {
        state: pending.state,
        code_verifier: pending.pending_verifier,
    };
    let declined = || Failure::caller_refused("Cloudflare did not grant access");
    let code = consent.code_from_return(query).map_err(|e| match e {
        ConnectError::Refused => declined(),
        _ => mismatch(),
    })?;
    if query
        .split('&')
        .any(|pair| pair == "error" || pair.starts_with("error="))
    {
        return Err(declined());
    }
    seal(&ProofRecord {
        oauth_code: code,
        code_verifier: consent.code_verifier.clone(),
        redirect_uri: pending.redirect_uri,
    })
}

/// Reads a proof [`finish`] made.
pub fn open_proof(proof: &str) -> Result<Proof, Failure> {
    let record: ProofRecord = open(proof)?;
    Ok(Proof {
        oauth_code: Zeroizing::new(record.oauth_code),
        code_verifier: Zeroizing::new(record.code_verifier),
        redirect_uri: record.redirect_uri,
    })
}

#[cfg(test)]
mod tests {
    use rightkit_cloudflare_setup::connect::code_challenge;

    use super::*;

    type R = Result<(), Failure>;

    const REDIRECT: &str = "ward://cloudflare";

    fn started() -> Result<(Begun, PendingRecord), Failure> {
        let begun = begin("made-up-client", REDIRECT)?;
        let record = open(&begun.pending)?;
        Ok((begun, record))
    }

    fn refused(callback: &str, pending: &str) -> Option<&'static str> {
        finish(callback, pending).err().map(|f| f.detail)
    }

    #[test]
    fn the_address_asks_only_to_read_and_hides_the_verifier() -> R {
        let (begun, record) = started()?;
        let url = &begun.url;
        assert!(url.starts_with(
            "https://dash.cloudflare.com/oauth2/auth?response_type=code&client_id=made-up-client&"
        ));
        assert!(url.contains("redirect_uri=ward%3A%2F%2Fcloudflare&"));
        assert!(
            url.contains("scope=account-settings.read%20memberships.read%20workers-scripts.read&")
        );
        assert!(!url.contains("write"));
        assert!(!url.contains("offline_access"));
        let challenge = code_challenge(&record.pending_verifier);
        assert!(url.contains(&format!("&code_challenge={challenge}&")));
        assert!(!url.contains(&record.pending_verifier));
        assert!(!begun.pending.contains(&record.pending_verifier));
        Ok(())
    }

    #[test]
    fn a_matching_answer_becomes_a_proof_of_its_code_and_verifier() -> R {
        let (begun, record) = started()?;
        let state = record.state.as_str();
        for callback in [
            format!("{REDIRECT}?code=a%2Fb&state={state}"),
            format!("{REDIRECT}/?state={state}&code=a%2Fb#tail"),
        ] {
            let proof = open_proof(&finish(&callback, &begun.pending)?)?;
            assert_eq!(proof.oauth_code.as_str(), "a/b");
            assert_eq!(proof.code_verifier.as_str(), record.pending_verifier);
            assert_eq!(proof.redirect_uri, REDIRECT);
        }
        Ok(())
    }

    #[test]
    fn a_wrong_state_scheme_host_refusal_or_missing_code_is_refused() -> R {
        let (begun, record) = started()?;
        let state = record.state.as_str();
        let mismatch = Some("the Cloudflare answer does not match this request");
        let declined = Some("Cloudflare did not grant access");
        for (callback, detail) in [
            (format!("{REDIRECT}?code=x&state=other"), mismatch),
            (format!("{REDIRECT}?code=x"), mismatch),
            (format!("other://cloudflare?code=x&state={state}"), mismatch),
            (format!("ward://elsewhere?code=x&state={state}"), mismatch),
            (
                format!("ward://cloudflare.example?code=x&state={state}"),
                mismatch,
            ),
            (
                format!("{REDIRECT}?error=access_denied&state={state}"),
                declined,
            ),
            (
                format!("{REDIRECT}?code=x&error=access_denied&state={state}"),
                declined,
            ),
            (format!("{REDIRECT}?state={state}"), declined),
            (format!("{REDIRECT}?code=&state={state}"), declined),
        ] {
            assert_eq!(refused(&callback, &begun.pending), detail, "{callback}");
        }
        Ok(())
    }

    #[test]
    fn a_pending_record_is_not_a_proof_and_unusable_settings_start_nothing() -> R {
        let (begun, _) = started()?;
        assert!(open_proof(&begun.pending).is_err());
        assert!(finish("ward://cloudflare?code=x&state=y", "not a record").is_err());
        for (client, redirect) in [
            ("", REDIRECT),
            ("c", "http://ward.example"),
            ("c", "ward:cloudflare"),
            ("c", "ward://cloudflare?x=1"),
        ] {
            assert!(begin(client, redirect).is_err(), "{redirect}");
        }
        Ok(())
    }
}
