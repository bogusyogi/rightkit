//! The three documents and how they are made.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::signed::{encode, PublicKeys, Sign, Signed};

/// The only scope there is.
pub const CHAT_SCOPE: &str = "chat";
/// The longest a cloud key may live.
pub const MAX_CLOUD_SECS: u64 = 90 * 24 * 60 * 60;
/// The longest a session credential may live.
pub const MAX_SESSION_SECS: u64 = 24 * 60 * 60;
/// The most ids a removal list carries.
pub const MAX_REMOVED: usize = 2048;

pub(crate) const CLOUD_FORMAT: &str = "rightkit-circle-key/cloud/1";
pub(crate) const SESSION_FORMAT: &str = "rightkit-circle-key/session/1";
pub(crate) const REMOVALS_FORMAT: &str = "rightkit-circle-key/removals/1";

/// What the owner device signs for a cloud key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudGrant {
    /// The id a removal names.
    pub id: String,
    pub scope: String,
    /// The cloud key's Ed25519 public key, hex.
    pub sign_key: String,
    pub issued_at: u64,
    pub expires_at: u64,
}

impl CloudGrant {
    /// Signs a grant for the cloud key `sign_key` with an owner device's key, ending `ttl` seconds after `now`.
    pub fn issue(owner: &impl Sign, sign_key: &[u8; 32], id: String, now: u64, ttl: u64) -> Signed {
        let grant = CloudGrant {
            id,
            scope: CHAT_SCOPE.to_string(),
            sign_key: hex::encode(sign_key),
            issued_at: now,
            expires_at: now.saturating_add(ttl.min(MAX_CLOUD_SECS)),
        };
        grant.signed(owner)
    }

    pub fn signed(&self, owner: &impl Sign) -> Signed {
        Signed::sign(CLOUD_FORMAT, json(self), owner)
    }
}

/// What the cloud key signs for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionGrant {
    /// [`session_id`] of the two keys: the session's address.
    pub id: String,
    /// The id of the [`CloudGrant`].
    pub parent: String,
    pub scope: String,
    /// Hex.
    pub sign_key: String,
    /// Hex X-Wing public key.
    pub enc_key: String,
    pub issued_at: u64,
    pub expires_at: u64,
}

/// The address of a session: 32 hex characters derived from both its public keys.
pub fn session_id(keys: &PublicKeys) -> String {
    let digest = Sha256::digest(encode(
        "rightkit-circle-key/session-id/1",
        &[&keys.sign, &keys.enc],
    ));
    hex::encode(&digest[..16])
}

/// A session's credential: the grant of its cloud key and its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    pub grant: Signed,
    pub session: Signed,
}

impl Chain {
    /// The cloud key signs a credential for a session that made `session` itself. It lasts `ttl` seconds, at most
    /// 24 hours and never past the end of `grant`. `None` when the grant is not readable or has ended.
    pub fn issue(
        cloud: &impl Sign,
        grant: &Signed,
        session: &PublicKeys,
        now: u64,
        ttl: u64,
    ) -> Option<Chain> {
        let parent: CloudGrant = serde_json::from_str(&grant.body).ok()?;
        let expires_at = now
            .saturating_add(ttl.min(MAX_SESSION_SECS))
            .min(parent.expires_at);
        if expires_at <= now {
            return None;
        }
        let body = SessionGrant {
            id: session_id(session),
            parent: parent.id,
            scope: CHAT_SCOPE.to_string(),
            sign_key: hex::encode(session.sign),
            enc_key: hex::encode(&session.enc),
            issued_at: now,
            expires_at,
        };
        Some(Chain {
            grant: grant.clone(),
            session: body.signed(cloud),
        })
    }
}

impl SessionGrant {
    pub fn signed(&self, cloud: &impl Sign) -> Signed {
        Signed::sign(SESSION_FORMAT, json(self), cloud)
    }
}

/// A list of removed ids an owner device signs. What a checker holds is every id of every list, so `seq` only says
/// which of one device's lists came later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removals {
    pub seq: u64,
    pub issued_at: u64,
    /// Ids of cloud grants or of sessions.
    pub removed: Vec<String>,
}

impl Removals {
    pub fn signed(&self, owner: &impl Sign) -> Signed {
        Signed::sign(REMOVALS_FORMAT, json(self), owner)
    }
}

fn json(value: &impl Serialize) -> String {
    // Plain structs of strings and integers cannot fail to serialise.
    serde_json::to_string(value).unwrap_or_default()
}
