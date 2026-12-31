//! A device signs in to the sync server with its own key, so no long-lived token has to be stored or pasted.
//!
//! ```text
//! POST /v2/device/challenge {account, device}                       -> {challenge, audience, expiresAt}
//! POST /v2/device/session   {account, device, challenge, signature} -> {token, expiresIn}
//! signature = Ed25519(device signing key, session_bytes(..))
//! ```
//!
//! The signed string has its own domain, so it can never be taken for an operation, a roster entry or a checkpoint. It
//! names the server's origin: a server that passes on another server's challenge gets a signature that is of no use
//! there. The server accepts it only from an active device of the account's roster, and a challenge only once.
use core::time::Duration;

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::codec::{hex_decode, hex_encode, Enc};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceSigner};

const DOMAIN: &str = "rightkit-vault-sync/device-session/1";

/// What the server asked to have signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionChallenge {
    pub challenge: [u8; 32],
    /// The origin the CALLER connected to (`https://host`), never the one the server names.
    pub audience: String,
    /// Unix milliseconds, as the server sent it.
    pub expires_at: u64,
}

/// `u64 suite` (0x0002), `str account`, `str device`, `bytes challenge` (32), `str audience`, `u64 expires_at` after the domain.
pub fn session_bytes(account: &str, device: &DeviceId, asked: &SessionChallenge) -> Vec<u8> {
    let mut e = Enc::new(DOMAIN);
    e.u64(u64::from(crate::hybrid::SUITE_HYBRID));
    e.str(account);
    e.str(device.as_str());
    e.bytes(&asked.challenge);
    e.str(&asked.audience);
    e.u64(asked.expires_at);
    e.finish()
}

/// Signs `asked` for `keys`' device.
pub fn sign_session(
    keys: &impl AsRef<DeviceSigner>,
    account: &str,
    asked: &SessionChallenge,
) -> Result<Vec<u8>> {
    let keys = keys.as_ref();
    if !crate::codec::valid_name(account) || !asked.audience.starts_with("https://") {
        return Err(Error::Invalid {
            what: "session challenge",
            reason: "needs a valid account and an https origin",
        });
    }
    Ok(keys.sign(&session_bytes(account, keys.id(), asked)))
}

/// Renew this long before the server's expiry.
const MARGIN: Duration = Duration::from_secs(60);
/// A device token is never kept longer than this, whatever expiry the server names.
const MAX_LIFE: Duration = Duration::from_secs(15 * 60);

#[derive(Deserialize)]
struct ChallengeAnswer {
    challenge: String,
    #[serde(rename = "expiresAt")]
    expires_at: u64,
}

#[derive(Deserialize)]
struct SessionAnswer {
    token: String,
    /// Seconds the token lives, so no clock is compared with the server's.
    #[serde(rename = "expiresIn")]
    expires_in: u64,
}

/// Sends one JSON body to a path of the server; the body of a 2xx answer, or `None`.
pub type Post<'a> = dyn Fn(&str, Vec<u8>) -> Option<Vec<u8>> + 'a;

/// Sign in at `audience`, the origin of the server that `post` reaches: `post(path, json body)` answers the body of a
/// 2xx answer. Returns the token and how long to use it, or `None` when the server refused or did not answer.
pub fn sign_in(
    post: &Post<'_>,
    audience: &str,
    account: &str,
    keys: &impl AsRef<DeviceSigner>,
) -> Option<(Zeroizing<String>, Duration)> {
    let keys = keys.as_ref();
    let device = keys.id().as_str();
    let ask = serde_json::json!({ "account": account, "device": device });
    let asked = post("/v2/device/challenge", ask.to_string().into_bytes())?;
    let asked: ChallengeAnswer = serde_json::from_slice(&asked).ok()?;
    let signature = sign_session(
        keys,
        account,
        &SessionChallenge {
            challenge: hex_decode(&asked.challenge)?.try_into().ok()?,
            // This client's own idea of the server, never the server's: a relayed challenge is of no use elsewhere.
            audience: audience.to_string(),
            expires_at: asked.expires_at,
        },
    )
    .ok()?;
    let proof = serde_json::json!({
        "account": account,
        "device": device,
        "challenge": asked.challenge,
        "signature": hex_encode(&signature),
    });
    let answer = Zeroizing::new(post("/v2/device/session", proof.to_string().into_bytes())?);
    let answer: SessionAnswer = serde_json::from_slice(&answer).ok()?;
    let life = Duration::from_secs(answer.expires_in).min(MAX_LIFE);
    Some((Zeroizing::new(answer.token), life.saturating_sub(MARGIN)))
}

#[cfg(test)]
#[path = "../tests/private/session.rs"]
mod tests;
