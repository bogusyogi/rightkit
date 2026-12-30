//! The rules.

use std::collections::BTreeSet;

use crate::credential::{
    session_id, Chain, CloudGrant, Removals, SessionGrant, CHAT_SCOPE, CLOUD_FORMAT,
    MAX_CLOUD_SECS, MAX_REMOVED, MAX_SESSION_SECS, REMOVALS_FORMAT, SESSION_FORMAT,
};
use crate::signed::{PublicKeys, Signed};

/// How far ahead of the checker's clock an issue time may be.
pub const CLOCK_SKEW_SECS: u64 = 300;

/// Why a document was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not the expected document, or its signature is wrong.
    BadDocument,
    /// The signer is not an owner device.
    NotOwner,
    /// The session was not signed by the key its parent grants.
    WrongParent,
    /// The scope is not `chat`.
    Scope,
    /// Longer than allowed, or the child ends after its parent.
    TooLong,
    NotYetValid,
    Expired,
    Removed,
    /// An older removal list, or a different one with a number already seen.
    OldRemovals,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::BadDocument => "the credential is not valid",
            Refused::NotOwner => "not signed by an owner device",
            Refused::WrongParent => "the session was not signed by its cloud key",
            Refused::Scope => "the credential is not for chat",
            Refused::TooLong => "the credential lasts longer than allowed",
            Refused::NotYetValid => "the credential is not valid yet",
            Refused::Expired => "the credential has ended",
            Refused::Removed => "the key was removed",
            Refused::OldRemovals => "the removal list is older than the one already held",
        })
    }
}

impl std::error::Error for Refused {}

/// A session that passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// The cloud grant it came from.
    pub parent: String,
    pub keys: PublicKeys,
    pub expires_at: u64,
}

/// The owner devices and the newest removal list seen. Keep [`Checker::removals`] across restarts and give it back
/// with [`Checker::apply_removals`], or an old list would be accepted again.
#[derive(Clone, Debug, Default)]
pub struct Checker {
    owners: Vec<[u8; 32]>,
    held: Option<(u64, Signed)>,
    removed: BTreeSet<String>,
}

impl Checker {
    /// `owners` are the Ed25519 public keys of the owner's active devices.
    pub fn new(owners: Vec<[u8; 32]>) -> Checker {
        Checker {
            owners,
            ..Checker::default()
        }
    }

    pub fn removals(&self) -> Option<&Signed> {
        self.held.as_ref().map(|(_, doc)| doc)
    }

    pub fn is_removed(&self, id: &str) -> bool {
        self.removed.contains(id)
    }

    /// Takes a newer removal list signed by an owner device. The same list again changes nothing.
    pub fn apply_removals(&mut self, doc: &Signed) -> Result<(), Refused> {
        let signer = doc.verified(REMOVALS_FORMAT).ok_or(Refused::BadDocument)?;
        if !self.owners.contains(&signer) {
            return Err(Refused::NotOwner);
        }
        let list: Removals = read(&doc.body)?;
        if list.removed.len() > MAX_REMOVED {
            return Err(Refused::BadDocument);
        }
        match &self.held {
            Some((seq, held)) if list.seq == *seq && held == doc => return Ok(()),
            Some((seq, _)) if list.seq <= *seq => return Err(Refused::OldRemovals),
            _ => {}
        }
        self.removed = list.removed.into_iter().collect();
        self.held = Some((list.seq, doc.clone()));
        Ok(())
    }

    /// Checks a session's credential at time `now`.
    pub fn check(&self, chain: &Chain, now: u64) -> Result<Session, Refused> {
        let owner = chain
            .grant
            .verified(CLOUD_FORMAT)
            .ok_or(Refused::BadDocument)?;
        if !self.owners.contains(&owner) {
            return Err(Refused::NotOwner);
        }
        let parent: CloudGrant = read(&chain.grant.body)?;
        let signer = chain
            .session
            .verified(SESSION_FORMAT)
            .ok_or(Refused::BadDocument)?;
        if hex::encode(signer) != parent.sign_key {
            return Err(Refused::WrongParent);
        }
        let child: SessionGrant = read(&chain.session.body)?;
        if child.parent != parent.id {
            return Err(Refused::WrongParent);
        }
        if parent.scope != CHAT_SCOPE || child.scope != CHAT_SCOPE {
            return Err(Refused::Scope);
        }
        if parent.expires_at.saturating_sub(parent.issued_at) > MAX_CLOUD_SECS
            || child.expires_at.saturating_sub(child.issued_at) > MAX_SESSION_SECS
            || child.expires_at > parent.expires_at
        {
            return Err(Refused::TooLong);
        }
        let ahead = now.saturating_add(CLOCK_SKEW_SECS);
        if parent.issued_at > ahead || child.issued_at > ahead {
            return Err(Refused::NotYetValid);
        }
        if now >= parent.expires_at || now >= child.expires_at {
            return Err(Refused::Expired);
        }
        if self.removed.contains(&parent.id) || self.removed.contains(&child.id) {
            return Err(Refused::Removed);
        }
        let keys = PublicKeys {
            sign: <[u8; 32]>::try_from(
                hex::decode(&child.sign_key).map_err(|_| Refused::BadDocument)?,
            )
            .map_err(|_| Refused::BadDocument)?,
            enc: hex::decode(&child.enc_key).map_err(|_| Refused::BadDocument)?,
        };
        if child.id != session_id(&keys) {
            return Err(Refused::BadDocument);
        }
        Ok(Session {
            id: child.id,
            parent: parent.id,
            keys,
            expires_at: child.expires_at,
        })
    }
}

fn read<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, Refused> {
    serde_json::from_str(body).map_err(|_| Refused::BadDocument)
}
