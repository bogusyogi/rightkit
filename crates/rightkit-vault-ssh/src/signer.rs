//! The engine's side: what the protocol server asks (`SshSigner`) and a ready implementation that applies policy,
//! asks the owner and signs (`GuardedSigner`).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::keys::{fingerprint, parse_public_blob, sha256, sign_with, Signature};
use crate::policy::{
    decide, Decision, KeyConstraints, PeerInfo, Refusal, SignContext, UserAuthClaim,
};

/// A key the agent will list. `key_id` is the engine's own identifier and never goes on the wire.
#[derive(Debug, Clone)]
pub struct Identity {
    pub key_id: String,
    pub public_blob: Vec<u8>,
    pub comment: String,
}

/// What the protocol server needs from the engine. The private key is behind it: nothing here returns key bytes.
pub trait SshSigner: Send + Sync {
    /// The keys to list: only keys the owner marked exposable and that are usable now. A locked vault answers an
    /// empty list.
    fn identities(&self) -> Vec<Identity>;

    /// Sign `data` with `key_id`. `flags` is the request's flag word. The implementation owns every policy
    /// decision (use [`decide`]) and any approval; the server has already bound the request to a verified session
    /// where the client sent a binding.
    fn sign(
        &self,
        key_id: &str,
        data: &[u8],
        flags: u32,
        context: &SignContext,
    ) -> Result<Signature, Refusal>;
}

/// One key as the engine stores it: public parts and policy, never the private bytes.
#[derive(Debug, Clone)]
pub struct KeyEntry {
    pub key_id: String,
    pub public_blob: Vec<u8>,
    pub comment: String,
    /// The owner's "make this key available to the agent endpoint" switch. Off: not listed, not signable.
    pub exposable: bool,
    pub constraints: KeyConstraints,
}

/// The engine's key store as `GuardedSigner` sees it.
pub trait KeySource: Send + Sync {
    /// Every key's public parts and policy. `Err(Refusal::Locked)` when the vault is locked.
    fn keys(&self) -> Result<Vec<KeyEntry>, Refusal>;

    /// Read the private bytes for `key_id` inside the engine, call `f` once with them, drop and zeroize them, and
    /// return what `f` returned. `Err(Refusal::Locked)` if the vault locked meanwhile.
    fn with_secret(
        &self,
        key_id: &str,
        f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
    ) -> Result<Signature, Refusal>;
}

/// Everything the owner's prompt may show about one use. Only `host_key_fingerprint` (from a verified binding),
/// `key_*`, `client` and `data_sha256` are facts; `claimed` is the client's own text.
#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub key_id: String,
    pub key_comment: String,
    pub key_fingerprint: String,
    pub host_key_fingerprint: Option<String>,
    pub session_bound: bool,
    pub client: PeerInfo,
    /// Untrusted. Show it marked as the client's claim.
    pub claimed: Option<UserAuthClaim>,
    /// SHA-256 of the exact data to sign, for a verification bound to the request (W4-05 plan hash).
    pub data_sha256: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Approved,
    Denied,
    TimedOut,
    /// No owner surface is reachable (locked screen, no window). Never treated as approval.
    Unavailable,
}

/// The approval queue, as the engine implements it. `approve` blocks until the owner decides or the host's own
/// deadline passes; the protocol thread is the caller, so the deadline must be bounded.
pub trait Approver: Send + Sync {
    fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome;
}

type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

/// Seconds since the Unix epoch. A clock that cannot be read answers `u64::MAX`, so every expiry has passed: the
/// failure is closed, never open.
pub fn system_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(u64::MAX)
}

/// An `SshSigner` over a `KeySource` and an `Approver`: it lists the exposable, unexpired keys, applies
/// [`decide`], waits for the owner when the key says so, checks again afterwards, then signs with [`sign_with`].
pub struct GuardedSigner<K: KeySource, A: Approver> {
    keys: K,
    approver: A,
    clock: Clock,
}

impl<K: KeySource, A: Approver> GuardedSigner<K, A> {
    pub fn new(keys: K, approver: A) -> Self {
        GuardedSigner {
            keys,
            approver,
            clock: Box::new(system_now),
        }
    }

    /// A different clock, for the host's own time source or a fixed one.
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    fn entry(&self, key_id: &str) -> Result<KeyEntry, Refusal> {
        self.keys
            .keys()?
            .into_iter()
            .find(|e| e.key_id == key_id && e.exposable)
            .ok_or(Refusal::UnknownKey)
    }
}

impl<K: KeySource, A: Approver> SshSigner for GuardedSigner<K, A> {
    fn identities(&self) -> Vec<Identity> {
        let now = (self.clock)();
        let Ok(entries) = self.keys.keys() else {
            return Vec::new();
        };
        entries
            .into_iter()
            .filter(|e| e.exposable && !e.constraints.is_expired(now))
            .map(|e| Identity {
                key_id: e.key_id,
                public_blob: e.public_blob,
                comment: e.comment,
            })
            .collect()
    }

    fn sign(
        &self,
        key_id: &str,
        data: &[u8],
        flags: u32,
        context: &SignContext,
    ) -> Result<Signature, Refusal> {
        if flags != 0 {
            return Err(Refusal::UnsupportedFlags);
        }
        let entry = self.entry(key_id)?;
        match decide(&entry.constraints, context, (self.clock)()) {
            Decision::Refuse(reason) => return Err(reason),
            Decision::Allow => {}
            Decision::Confirm => {
                let prompt = ApprovalPrompt {
                    key_id: entry.key_id.clone(),
                    key_comment: entry.comment.clone(),
                    key_fingerprint: fingerprint(&entry.public_blob),
                    host_key_fingerprint: context.host_key_fingerprint.clone(),
                    session_bound: context.session_id.is_some(),
                    client: context.client.clone(),
                    claimed: context.claimed.clone(),
                    data_sha256: sha256(data),
                };
                match self.approver.approve(&prompt) {
                    ApprovalOutcome::Approved => {}
                    ApprovalOutcome::Denied => return Err(Refusal::ApprovalDenied),
                    ApprovalOutcome::TimedOut => return Err(Refusal::ApprovalTimedOut),
                    ApprovalOutcome::Unavailable => return Err(Refusal::ApprovalUnavailable),
                }
            }
        }
        // The wait can be long. Read the key again: it may have been removed, hidden, constrained further or
        // expired meanwhile, and an approval does not outlive any of that. Confirmation is already given, so a
        // second `Confirm` is fine; only a refusal stops the signature.
        let entry = self.entry(key_id)?;
        if let Decision::Refuse(reason) = decide(&entry.constraints, context, (self.clock)()) {
            return Err(reason);
        }
        if parse_public_blob(&entry.public_blob).is_none() {
            return Err(Refusal::UnsupportedAlgorithm);
        }
        let public_blob = entry.public_blob;
        self.keys.with_secret(key_id, &mut |secret: &[u8]| {
            sign_with(&public_blob, secret, data)
        })
    }
}
