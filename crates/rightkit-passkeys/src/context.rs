#![forbid(unsafe_code)]

use base64ct::{Base64UrlUnpadded, Encoding};
use rightkit_password_vault::{
    decide_app, validate_rp_id, AppId, MatchPolicy, PublicSuffixList, RpId, WebOrigin,
};
use sha2::{Digest, Sha256};

use crate::error::PasskeyError;

const MIN_CHALLENGE: usize = 16;
const MAX_CHALLENGE: usize = 1024;

/// Who is calling, as the platform established it. The core trusts neither field to be honest about
/// itself: a web origin goes through [`WebOrigin::parse`] and [`validate_rp_id`], an app through the
/// verified bindings.
#[derive(Debug, Clone)]
pub enum Caller {
    /// A web page. `origin` is the origin the browser or OS attests for the calling frame
    /// (`https://host[:port]`).
    Web { origin: String },
    /// A native app. `app` is the identity the OS verified for the caller (package and signing
    /// certificate, bundle and team id, package family). `verified_apps` are the apps the relying
    /// party's own well-known file lists for the requested RP ID (Digital Asset Links, apple-app-site-
    /// association, the Windows equivalent), already fetched and checked by the platform layer. The call
    /// is refused unless `app` is one of them. An empty list refuses.
    App {
        app: AppId,
        verified_apps: Vec<AppId>,
    },
}

/// What the client data hash is built from.
#[derive(Debug, Clone)]
pub enum ClientData {
    /// The platform already built `clientDataJSON` (Android Credential Manager, a cross-origin frame, a
    /// browser) and passes its SHA-256.
    Hash([u8; 32]),
    /// Build `clientDataJSON` here from the validated origin and this challenge: `{"type":...,
    /// "challenge":...,"origin":...,"crossOrigin":false}`. Web callers only, and only for a top-level
    /// frame: a cross-origin frame must pass [`ClientData::Hash`].
    FromOrigin { challenge: Vec<u8> },
}

/// What the user actually did, passed by the caller that ran the prompt. The core never infers it.
/// `Verification` implies presence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UserProof {
    /// Nothing was proved. Every ceremony refuses.
    None,
    /// A gesture proved presence (UP).
    Presence,
    /// The user was verified now by biometric, PIN or device passcode (UV, and UP).
    Verification,
}

/// The relying party's `userVerification` requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UserVerification {
    Required,
    #[default]
    Preferred,
    Discouraged,
}

/// Everything about the call that is not the relying party's own options.
pub struct ClientContext<'a> {
    pub caller: Caller,
    /// The public suffix list. When unsure whether a name is a public suffix it must say yes.
    pub psl: &'a dyn PublicSuffixList,
    /// The strict default refuses http and loopback. `allow_loopback` is for local development.
    pub policy: MatchPolicy,
    pub client_data: ClientData,
    pub user: UserProof,
    /// Unix seconds, from the caller. The core reads no clock.
    pub now_unix: u64,
}

pub(crate) struct Resolved {
    pub(crate) rp_id: RpId,
    /// The normalised origin, for a web caller.
    pub(crate) origin: Option<String>,
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    for (slot, byte) in out.iter_mut().zip(digest.as_slice().iter()) {
        *slot = *byte;
    }
    out
}

/// Validates who is calling and for which relying party, and returns the canonical RP ID. Runs before
/// any key is touched.
pub(crate) fn resolve(
    client: &ClientContext<'_>,
    requested: Option<&str>,
) -> Result<Resolved, PasskeyError> {
    match &client.caller {
        Caller::Web { origin } => {
            let parsed = WebOrigin::parse(origin, &client.policy)?;
            // WebAuthn: an absent RP ID defaults to the origin's effective domain. It is validated like
            // any other (an origin that is itself a public suffix or an IP is refused).
            let rp = requested.unwrap_or_else(|| parsed.host());
            let rp_id = validate_rp_id(rp, &parsed, client.psl, &client.policy)?;
            Ok(Resolved {
                rp_id,
                origin: Some(parsed.to_string()),
            })
        }
        Caller::App { app, verified_apps } => {
            let rp = requested.ok_or(PasskeyError::RpIdRequired)?;
            // An app has no origin. Validate the RP ID as the host of a synthetic https origin: this runs
            // the same syntax, IP, single-label and public-suffix checks. Both the synthetic origin and
            // the raw RP ID must parse, so a string that only looks like a host is refused.
            let synthetic = WebOrigin::parse(&format!("https://{rp}"), &client.policy)?;
            let rp_id = validate_rp_id(rp, &synthetic, client.psl, &client.policy)?;
            if !decide_app(verified_apps, app).is_fill() {
                return Err(PasskeyError::AppNotBound);
            }
            Ok(Resolved {
                rp_id,
                origin: None,
            })
        }
    }
}

/// The client data hash for the ceremony, and the `clientDataJSON` when it was built here.
pub(crate) fn client_data(
    client: &ClientContext<'_>,
    kind: &str,
    resolved: &Resolved,
) -> Result<([u8; 32], Option<Vec<u8>>), PasskeyError> {
    match &client.client_data {
        ClientData::Hash(hash) => Ok((*hash, None)),
        ClientData::FromOrigin { challenge } => {
            let origin = resolved
                .origin
                .as_deref()
                .ok_or(PasskeyError::ClientDataUnavailable)?;
            if !(MIN_CHALLENGE..=MAX_CHALLENGE).contains(&challenge.len()) {
                return Err(PasskeyError::InvalidChallenge);
            }
            // The origin is already ASCII host characters, digits, ':' and brackets; refuse anything
            // that would need JSON escaping rather than escape it.
            if origin
                .bytes()
                .any(|b| !(0x21..=0x7e).contains(&b) || b == b'"' || b == b'\\')
            {
                return Err(PasskeyError::ClientDataUnavailable);
            }
            let json = format!(
                "{{\"type\":\"{kind}\",\"challenge\":\"{}\",\"origin\":\"{origin}\",\"crossOrigin\":false}}",
                Base64UrlUnpadded::encode_string(challenge)
            )
            .into_bytes();
            Ok((sha256(&json), Some(json)))
        }
    }
}

/// Presence is always required; verification when the relying party requires it. Flags are derived from
/// `proof` only, never from the requirement.
pub(crate) fn require_proof(
    proof: UserProof,
    requirement: UserVerification,
) -> Result<(), PasskeyError> {
    if proof < UserProof::Presence {
        return Err(PasskeyError::UserPresenceRequired);
    }
    if requirement == UserVerification::Required && proof < UserProof::Verification {
        return Err(PasskeyError::UserVerificationRequired);
    }
    Ok(())
}
