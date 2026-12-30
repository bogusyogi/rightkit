//! The engine's side: what the protocol server asks (`SshSigner`) and a ready implementation that applies policy,
//! asks the owner and signs (`GuardedSigner`).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::keys::{fingerprint, parse_public_blob, sha256, sign_with, Signature};
use crate::policy::{
    decide, Decision, KeyConstraints, PeerInfo, Refusal, RequestKind, SignContext, UserAuthClaim,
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
/// `key_*`, `client` and `data_sha256` are facts; `claimed` is the client's own text. `kind` says what the data
/// is: an SSHSIG's namespace (`git`, `file`, ...) is shown as the client's claim, like `claimed`.
#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub key_id: String,
    pub key_comment: String,
    pub key_fingerprint: String,
    pub host_key_fingerprint: Option<String>,
    pub session_bound: bool,
    /// The connection said the agent was forwarded to another machine.
    pub forwarded: bool,
    pub client: PeerInfo,
    /// Untrusted. Show it marked as the client's claim.
    pub claimed: Option<UserAuthClaim>,
    /// The classification of the data: session authentication, an SSHSIG in a namespace, or unknown.
    pub kind: RequestKind,
    /// SHA-256 of the exact data to sign, for a verification bound to the request (W4-05 plan hash).
    pub data_sha256: [u8; 32],
}

impl ApprovalPrompt {
    /// The prompt as lines of text for the owner, each safe to print: anything outside printable ASCII is `?`, so
    /// no key name or program path can add a line or reorder one. What was checked is stated as fact; what the
    /// requester said is marked as such; what nothing checked says so.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Key: {} ({})",
            printable(&self.key_comment),
            printable(&self.key_fingerprint)
        )];
        let program = match (&self.client.executable, self.client.pid) {
            (Some(path), Some(pid)) => format!("{} (process {pid})", printable(path)),
            (None, Some(pid)) => format!("process {pid}; the system did not name the program"),
            (Some(path), None) => printable(path),
            (None, None) => "not identified by the system".to_string(),
        };
        lines.push(format!("Program asking: {program}"));
        lines.push(match &self.host_key_fingerprint {
            Some(host) => format!(
                "Destination host key: {} (verified by session binding)",
                printable(host)
            ),
            None => "Destination: not verified".to_string(),
        });
        match &self.kind {
            RequestKind::SessionAuth => {
                if let Some(claim) = &self.claimed {
                    // The signature covers the name, so it is good for no other login.
                    lines.push(format!("Signs in as user: {}", printable(&claim.username)));
                }
            }
            RequestKind::SshSig { namespace } => lines.push(format!(
                "Signs data, not a login. Purpose given by the program: {}",
                printable(namespace)
            )),
            RequestKind::Unknown => lines.push("Signs data of an unknown kind".to_string()),
        }
        if self.forwarded {
            lines.push(
                "The agent is forwarded: the request can come from another machine".to_string(),
            );
        }
        lines
    }
}

fn printable(text: &str) -> String {
    text.chars()
        .take(256)
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .collect()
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
                    forwarded: context.forwarded,
                    client: context.client.clone(),
                    claimed: context.claimed.clone(),
                    kind: context.kind.clone(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{generate_ed25519, sha256, verify_signature};
    use crate::policy::{KeyConstraints, PeerInfo, RequestKind, SignContext};
    use crate::sshsig::{signed_data, HashAlgorithm};
    use std::error::Error;
    use std::sync::Mutex;
    use zeroize::Zeroizing;

    const NOW: u64 = 1_000;

    /// One key in a store, as the engine holds it.
    struct OneKey {
        entry: KeyEntry,
        secret: Zeroizing<[u8; 32]>,
    }

    impl KeySource for OneKey {
        fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
            Ok(vec![self.entry.clone()])
        }

        fn with_secret(
            &self,
            key_id: &str,
            f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
        ) -> Result<Signature, Refusal> {
            if key_id != self.entry.key_id {
                return Err(Refusal::UnknownKey);
            }
            f(self.secret.as_slice())
        }
    }

    /// An approver that answers one fixed outcome and keeps every prompt it was shown.
    struct Answer {
        outcome: ApprovalOutcome,
        prompts: Mutex<Vec<ApprovalPrompt>>,
    }

    impl Answer {
        fn new(outcome: ApprovalOutcome) -> Self {
            Answer {
                outcome,
                prompts: Mutex::new(Vec::new()),
            }
        }

        fn shown(&self) -> Result<Vec<ApprovalPrompt>, Box<dyn Error>> {
            let shown = self.prompts.lock().map_err(|_| "approver lock")?;
            Ok(shown.to_vec())
        }
    }

    impl Approver for Answer {
        fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
            if let Ok(mut shown) = self.prompts.lock() {
                shown.push(prompt.clone());
            }
            self.outcome
        }
    }

    type Guarded = GuardedSigner<OneKey, Answer>;

    /// A guarded signer over one fresh ed25519 key named `k1`, and that key's public blob.
    fn guarded(
        constraints: KeyConstraints,
        answer: Answer,
    ) -> Result<(Guarded, Vec<u8>), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let public_blob = key.public_blob.clone();
        let store = OneKey {
            entry: KeyEntry {
                key_id: "k1".to_string(),
                public_blob: public_blob.clone(),
                comment: "vault key".to_string(),
                exposable: true,
                constraints,
            },
            secret: Zeroizing::new(*key.secret),
        };
        Ok((
            GuardedSigner::new(store, answer).with_clock(|| NOW),
            public_blob,
        ))
    }

    fn context(kind: RequestKind) -> SignContext {
        SignContext {
            host_key_fingerprint: None,
            session_id: None,
            forwarded: false,
            client: PeerInfo::default(),
            claimed: None,
            kind,
        }
    }

    fn git() -> RequestKind {
        RequestKind::SshSig {
            namespace: "git".to_string(),
        }
    }

    fn file() -> RequestKind {
        RequestKind::SshSig {
            namespace: "file".to_string(),
        }
    }

    /// The signed-data preamble an SSHSIG request carries, for `namespace`.
    fn sshsig(namespace: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"commit body");
        Ok(signed_data(namespace, HashAlgorithm::Sha512, &digest).ok_or("encode")?)
    }

    #[test]
    fn sshsig_is_confirmed_and_the_owner_sees_its_namespace() -> Result<(), Box<dyn Error>> {
        let answer = Answer::new(ApprovalOutcome::Approved);
        let (signer, blob) = guarded(KeyConstraints::default(), answer)?;
        let data = sshsig(b"git")?;
        let sig = signer.sign("k1", &data, 0, &context(git()))?;
        assert!(verify_signature(
            &blob,
            &data,
            &sig.to_wire().ok_or("wire")?
        ));
        let shown = signer.approver.shown()?;
        assert_eq!(shown.len(), 1);
        let prompt = shown.first().ok_or("prompt")?;
        assert_eq!(prompt.kind, git());
        assert_eq!(prompt.data_sha256, sha256(&data));
        assert!(prompt.host_key_fingerprint.is_none());
        assert!(!prompt.session_bound);
        Ok(())
    }

    #[test]
    fn unclassified_data_is_confirmed_as_unknown() -> Result<(), Box<dyn Error>> {
        let answer = Answer::new(ApprovalOutcome::Approved);
        let (signer, _blob) = guarded(KeyConstraints::default(), answer)?;
        signer.sign("k1", b"not a request", 0, &context(RequestKind::Unknown))?;
        let shown = signer.approver.shown()?;
        assert_eq!(shown.len(), 1);
        assert_eq!(
            shown.first().map(|p| p.kind.clone()),
            Some(RequestKind::Unknown)
        );
        Ok(())
    }

    #[test]
    fn a_listed_namespace_signs_without_a_prompt() -> Result<(), Box<dyn Error>> {
        let constraints = KeyConstraints {
            sshsig_namespaces: vec!["git".to_string()],
            ..KeyConstraints::default()
        };
        let answer = Answer::new(ApprovalOutcome::Denied);
        let (signer, blob) = guarded(constraints, answer)?;
        let data = sshsig(b"git")?;
        let sig = signer.sign("k1", &data, 0, &context(git()))?;
        assert!(verify_signature(
            &blob,
            &data,
            &sig.to_wire().ok_or("wire")?
        ));
        assert!(signer.approver.shown()?.is_empty());
        Ok(())
    }

    #[test]
    fn an_unlisted_namespace_is_stopped_by_a_denial() -> Result<(), Box<dyn Error>> {
        let constraints = KeyConstraints {
            sshsig_namespaces: vec!["git".to_string()],
            ..KeyConstraints::default()
        };
        let answer = Answer::new(ApprovalOutcome::Denied);
        let (signer, _blob) = guarded(constraints, answer)?;
        let data = sshsig(b"file")?;
        assert_eq!(
            signer.sign("k1", &data, 0, &context(file())).err(),
            Some(Refusal::ApprovalDenied)
        );
        let shown = signer.approver.shown()?;
        assert_eq!(shown.len(), 1);
        assert_eq!(shown.first().map(|p| p.kind.clone()), Some(file()));
        Ok(())
    }

    #[test]
    fn a_timeout_or_no_owner_surface_never_signs() -> Result<(), Box<dyn Error>> {
        let cases = [
            (ApprovalOutcome::TimedOut, Refusal::ApprovalTimedOut),
            (ApprovalOutcome::Unavailable, Refusal::ApprovalUnavailable),
        ];
        for (outcome, refusal) in cases {
            let (signer, _blob) = guarded(KeyConstraints::default(), Answer::new(outcome))?;
            let data = sshsig(b"git")?;
            assert_eq!(
                signer.sign("k1", &data, 0, &context(git())).err(),
                Some(refusal)
            );
        }
        Ok(())
    }

    #[test]
    fn a_host_pinned_key_refuses_sshsig_and_unknown_without_a_prompt() -> Result<(), Box<dyn Error>>
    {
        let pinned = KeyConstraints {
            allowed_host_key_fingerprints: Some(vec!["SHA256:host".to_string()]),
            ..KeyConstraints::default()
        };
        let answer = Answer::new(ApprovalOutcome::Approved);
        let (signer, _blob) = guarded(pinned, answer)?;
        let data = sshsig(b"git")?;
        assert_eq!(
            signer.sign("k1", &data, 0, &context(git())).err(),
            Some(Refusal::KindNotAllowed)
        );
        assert_eq!(
            signer
                .sign("k1", b"raw", 0, &context(RequestKind::Unknown))
                .err(),
            Some(Refusal::KindNotAllowed)
        );
        assert!(signer.approver.shown()?.is_empty());
        Ok(())
    }

    #[test]
    fn unknown_keys_and_flags_are_refused_before_any_prompt() -> Result<(), Box<dyn Error>> {
        let answer = Answer::new(ApprovalOutcome::Approved);
        let (signer, _blob) = guarded(KeyConstraints::default(), answer)?;
        let data = sshsig(b"git")?;
        assert_eq!(
            signer.sign("other", &data, 0, &context(git())).err(),
            Some(Refusal::UnknownKey)
        );
        assert_eq!(
            signer.sign("k1", &data, 2, &context(git())).err(),
            Some(Refusal::UnsupportedFlags)
        );
        assert!(signer.approver.shown()?.is_empty());
        Ok(())
    }
}
