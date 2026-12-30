//! The rules.

use std::collections::{BTreeMap, BTreeSet};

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

/// Removed ids, each with the time after which it may be forgotten.
pub type Removed = BTreeMap<String, u64>;

/// One list this checker still keeps as the signed proof of its ids.
#[derive(Clone, Debug)]
struct Kept {
    signer: [u8; 32],
    issued_at: u64,
    ids: BTreeSet<String>,
    signed: Signed,
}

/// The owner devices and every id any of their removal lists has named. An id once removed stays removed: a later
/// list that lacks it changes nothing. Keep [`Checker::removed`] across restarts and give it back with
/// [`Checker::restore`], or a removed key would be accepted again.
#[derive(Clone, Debug, Default)]
pub struct Checker {
    owners: Vec<[u8; 32]>,
    /// Devices that were on the list once: their removal lists still count, their grants do not.
    former: Vec<[u8; 32]>,
    /// The ids of the computers on the list now, which only a device that is still on it may remove.
    computers: BTreeSet<String>,
    lists: Vec<Kept>,
    removed: Removed,
}

/// The time by which every grant that a list of `issued_at` can name has ended.
fn forgettable(issued_at: u64) -> u64 {
    issued_at.saturating_add(MAX_CLOUD_SECS + CLOCK_SKEW_SECS)
}

impl Checker {
    /// `owners` are the Ed25519 public keys of the owner's active devices.
    pub fn new(owners: Vec<[u8; 32]>) -> Checker {
        Checker {
            owners,
            ..Checker::default()
        }
    }

    /// The owner devices are now these. What is removed stays removed.
    pub fn set_owners(&mut self, owners: Vec<[u8; 32]>) {
        self.owners = owners;
    }

    /// The signing keys of every device that was ever on the list. A removal only takes access away, so a removal
    /// list one of them signed is taken although the device has left. They own nothing else.
    pub fn set_former(&mut self, former: Vec<[u8; 32]>) {
        self.former = former;
    }

    /// The computers on the list are now these. No removal list takes one of them out.
    pub fn set_computers(&mut self, computers: Vec<String>) {
        self.computers = computers.into_iter().collect();
    }

    /// The signed lists that together name what is removed, to pass on to other computers. A list is dropped when
    /// a later one of the same signer names all its ids.
    pub fn removals(&self) -> impl Iterator<Item = &Signed> {
        self.lists.iter().map(|kept| &kept.signed)
    }

    /// Everything removed, to keep across a restart.
    pub fn removed(&self) -> &Removed {
        &self.removed
    }

    /// Adds what was kept. Never takes an id away.
    pub fn restore(&mut self, removed: &Removed) {
        for (id, until) in removed {
            let held = self.removed.entry(id.clone()).or_default();
            *held = (*held).max(*until);
        }
    }

    pub fn is_removed(&self, id: &str) -> bool {
        self.removed.contains_key(id)
    }

    /// Takes a removal list signed by an owner device, of any number, at time `now`. `true` when it said something
    /// new. An id heard of for the first time is kept for a grant's longest life from `now`, whatever time the list
    /// gives: the clock of the device that signed it may be behind.
    pub fn apply_removals(&mut self, doc: &Signed, now: u64) -> Result<bool, Refused> {
        let signer = doc.verified(REMOVALS_FORMAT).ok_or(Refused::BadDocument)?;
        if !self.owners.contains(&signer) && !self.former.contains(&signer) {
            return Err(Refused::NotOwner);
        }
        let list: Removals = read(&doc.body)?;
        if list.removed.len() > MAX_REMOVED {
            return Err(Refused::BadDocument);
        }
        let until = forgettable(list.issued_at);
        let mut new = false;
        for id in &list.removed {
            // A computer on the list is removed through the list only, whoever signed this: one broken computer
            // could otherwise refuse all the others for ever.
            if self.computers.contains(id) {
                continue;
            }
            let held = self.removed.entry(id.clone()).or_insert_with(|| {
                new = true;
                forgettable(now)
            });
            if *held < until {
                *held = until;
                new = true;
            }
        }
        let kept = Kept {
            signer,
            issued_at: list.issued_at,
            ids: list.removed.into_iter().collect(),
            signed: doc.clone(),
        };
        let covers = |a: &Kept, b: &Kept| {
            a.signer == b.signer && a.issued_at >= b.issued_at && a.ids.is_superset(&b.ids)
        };
        if !kept.ids.is_empty() && !self.lists.iter().any(|held| covers(held, &kept)) {
            self.lists.retain(|held| !covers(&kept, held));
            self.lists.push(kept);
            new = true;
        }
        Ok(new)
    }

    /// Forgets ids whose grants must have ended by `now`, except those `keep` names.
    pub fn forget(&mut self, now: u64, keep: impl Fn(&str) -> bool) {
        self.removed.retain(|id, until| *until > now || keep(id));
        let removed = &self.removed;
        self.lists
            .retain(|kept| kept.ids.iter().any(|id| removed.contains_key(id)));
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
        one_encoding(&chain.grant.body, &parent)?;
        let signer = chain
            .session
            .verified(SESSION_FORMAT)
            .ok_or(Refused::BadDocument)?;
        if hex::encode(signer) != parent.sign_key {
            return Err(Refused::WrongParent);
        }
        let child: SessionGrant = read(&chain.session.body)?;
        one_encoding(&chain.session.body, &child)?;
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
        if self.is_removed(&parent.id) || self.is_removed(&child.id) {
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

/// A signed body is the one way its values are written: room for padding would let a credential grow without end.
fn one_encoding(body: &str, value: &impl serde::Serialize) -> Result<(), Refused> {
    match serde_json::to_string(value) {
        Ok(written) if written == body => Ok(()),
        _ => Err(Refused::BadDocument),
    }
}

fn read<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, Refused> {
    serde_json::from_str(body).map_err(|_| Refused::BadDocument)
}
