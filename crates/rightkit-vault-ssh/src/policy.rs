//! Per-key policy for signing: one pure decision function, no I/O and no clock of its own.
//!
//! The host binding comes only from a verified `session-bind@openssh.com` record. The user name, service and
//! algorithm inside the data being signed are the client's claims: they are carried for the approval prompt and
//! never used to decide.

use std::fmt;

/// Why a request was refused. It never leaves the engine: on the wire every refusal is `FAILURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The vault is locked or the key source is unavailable.
    Locked,
    /// No such key, or one the owner has not marked exposable.
    UnknownKey,
    Expired,
    /// A sign flag this agent does not honour (RSA hash selection, or anything else non-zero).
    UnsupportedFlags,
    /// A key type this agent does not sign (RSA among them).
    UnsupportedAlgorithm,
    /// The key needs a verified session binding and the request has none.
    SessionBindRequired,
    HostNotAllowed,
    /// The key pins host keys, and the data to sign is not a user-authentication request: only a bound session
    /// can prove the target, so an SSHSIG or unclassified request is refused.
    KindNotAllowed,
    /// The connection is an agent-forwarding hop and the key does not allow that.
    ForwardedNotAllowed,
    /// The data names a session this connection never bound while it bound others.
    SessionMismatch,
    /// The data names a different public key than the one asked to sign it.
    KeyMismatch,
    ApprovalDenied,
    ApprovalTimedOut,
    ApprovalUnavailable,
    /// The stored key bytes are unusable or do not belong to the public key.
    KeyMaterial,
    /// A malformed or oversize request.
    Malformed,
    /// Too many sign requests, or too many approvals queued, for this principal.
    RateLimited,
    Internal,
}

impl Refusal {
    /// A fixed code for receipts and the approval log. Never carries key or request data.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Locked => "locked",
            Refusal::UnknownKey => "unknown_key",
            Refusal::Expired => "expired",
            Refusal::UnsupportedFlags => "unsupported_flags",
            Refusal::UnsupportedAlgorithm => "unsupported_algorithm",
            Refusal::SessionBindRequired => "session_bind_required",
            Refusal::HostNotAllowed => "host_not_allowed",
            Refusal::KindNotAllowed => "kind_not_allowed",
            Refusal::ForwardedNotAllowed => "forwarded_not_allowed",
            Refusal::SessionMismatch => "session_mismatch",
            Refusal::KeyMismatch => "key_mismatch",
            Refusal::ApprovalDenied => "approval_denied",
            Refusal::ApprovalTimedOut => "approval_timed_out",
            Refusal::ApprovalUnavailable => "approval_unavailable",
            Refusal::KeyMaterial => "key_material",
            Refusal::Malformed => "malformed",
            Refusal::RateLimited => "rate_limited",
            Refusal::Internal => "internal",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Refusal {}

/// Who is on the other end of the socket, as the host's OS check reported it. The server does not check it; the
/// host's listener must already have refused anyone but the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerInfo {
    pub pid: Option<u32>,
    pub uid: Option<u32>,
    pub sid: Option<String>,
    pub executable: Option<String>,
}

/// What the client says it is asking for, parsed from a user-authentication request. Untrusted display text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAuthClaim {
    pub username: String,
    pub service: String,
    pub method: String,
    pub public_key_algorithm: String,
}

/// What the data to sign is, as the protocol server classifies it before policy runs. The classification comes
/// from the data's own format, so every name inside it is the client's claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestKind {
    /// A user-authentication request (RFC 4252 section 7), which can carry a verified session binding.
    SessionAuth,
    /// An OpenSSH SSHSIG signed-data preamble (PROTOCOL.sshsig): what `ssh-keygen -Y sign` and git's SSH signing
    /// send to an agent. `namespace` names the purpose, for example `git` or `file`.
    SshSig { namespace: String },
    /// Anything else. It is never signed without the owner's confirmation.
    Unknown,
}

/// What the server knows about one sign request.
#[derive(Debug, Clone)]
pub struct SignContext {
    /// `SHA256:` fingerprint of the host key from a verified session binding that the data's session identifier
    /// matched. `None` when the request is unbound.
    pub host_key_fingerprint: Option<String>,
    /// The bound session identifier that matched, set together with `host_key_fingerprint`.
    pub session_id: Option<Vec<u8>>,
    /// Some binding on this connection said the agent was forwarded.
    pub forwarded: bool,
    pub client: PeerInfo,
    /// The data's own claims, for display only. Present whenever the data parsed as a user-authentication
    /// request, bound or not. Never an input to `decide`.
    pub claimed: Option<UserAuthClaim>,
    /// The classification of the data to sign. Decides which rule of [`decide`] applies.
    pub kind: RequestKind,
}

/// Owner-set limits on one key. The default is the strict one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConstraints {
    /// `None`: any host. `Some`: only these `SHA256:` host-key fingerprints, which also requires a session
    /// binding. `Some(vec![])` allows no host at all. A pinned key also refuses every SSHSIG and unclassified
    /// request, because those carry no session binding.
    pub allowed_host_key_fingerprints: Option<Vec<String>>,
    pub require_session_bind: bool,
    pub confirm_each_use: bool,
    /// Unix seconds. The key is neither listed nor used at or after this time.
    pub expires_at: Option<u64>,
    pub allow_forwarded: bool,
    /// SSHSIG namespaces the owner has allowed to sign without a prompt (for example `git`). Any other SSHSIG
    /// namespace, and every unclassified request, needs the owner's confirmation. Empty by default.
    pub sshsig_namespaces: Vec<String>,
}

impl Default for KeyConstraints {
    fn default() -> Self {
        KeyConstraints {
            allowed_host_key_fingerprints: None,
            require_session_bind: true,
            confirm_each_use: true,
            expires_at: None,
            allow_forwarded: false,
            sshsig_namespaces: Vec::new(),
        }
    }
}

impl KeyConstraints {
    /// No constraint at all. Only for a key the owner chose to leave open; never the default. An SSHSIG or
    /// unclassified request still needs the owner's confirmation under this policy.
    pub fn unconstrained() -> Self {
        KeyConstraints {
            allowed_host_key_fingerprints: None,
            require_session_bind: false,
            confirm_each_use: false,
            expires_at: None,
            allow_forwarded: false,
            sshsig_namespaces: Vec::new(),
        }
    }

    pub fn is_expired(&self, now: u64) -> bool {
        self.expires_at.is_some_and(|exp| now >= exp)
    }

    fn needs_bind(&self) -> bool {
        self.require_session_bind || self.allowed_host_key_fingerprints.is_some()
    }
}

/// Is `s` shaped like the fingerprint `ssh-keygen -l` prints: `SHA256:` and 43 base64 characters. A constraint
/// that fails this can never match, so a typo refuses rather than allows; the engine should reject it on save.
pub fn fingerprint_is_well_formed(s: &str) -> bool {
    match s.strip_prefix("SHA256:") {
        Some(rest) => {
            rest.len() == 43
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
        }
        None => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// The owner must approve this use first.
    Confirm,
    Refuse(Refusal),
}

/// Decide one sign request for one key. Refusals are checked before confirmation, so a request that policy
/// would refuse never reaches the owner as a prompt.
///
/// - `SessionAuth`: the session-bind, host-pin and confirm-each-use rules as before.
/// - `SshSig`: refused on a host-pinned key. Otherwise allowed without a prompt only when the owner listed its
///   namespace in `sshsig_namespaces`; every other SSHSIG needs confirmation, whatever `confirm_each_use` says.
///   It carries no session, so `require_session_bind` does not apply to it.
/// - `Unknown`: refused on a host-pinned key. Otherwise it always needs confirmation.
pub fn decide(constraints: &KeyConstraints, ctx: &SignContext, now: u64) -> Decision {
    if constraints.is_expired(now) {
        return Decision::Refuse(Refusal::Expired);
    }
    if ctx.forwarded && !constraints.allow_forwarded {
        return Decision::Refuse(Refusal::ForwardedNotAllowed);
    }
    match &ctx.kind {
        RequestKind::SessionAuth => decide_session_auth(constraints, ctx),
        RequestKind::SshSig { namespace } => {
            if constraints.allowed_host_key_fingerprints.is_some() {
                return Decision::Refuse(Refusal::KindNotAllowed);
            }
            if constraints.sshsig_namespaces.iter().any(|n| n == namespace) {
                Decision::Allow
            } else {
                Decision::Confirm
            }
        }
        RequestKind::Unknown => {
            if constraints.allowed_host_key_fingerprints.is_some() {
                Decision::Refuse(Refusal::KindNotAllowed)
            } else {
                Decision::Confirm
            }
        }
    }
}

fn decide_session_auth(constraints: &KeyConstraints, ctx: &SignContext) -> Decision {
    if constraints.needs_bind() {
        let (Some(_session), Some(fingerprint)) = (&ctx.session_id, &ctx.host_key_fingerprint)
        else {
            return Decision::Refuse(Refusal::SessionBindRequired);
        };
        if let Some(allowed) = &constraints.allowed_host_key_fingerprints {
            if !allowed.iter().any(|a| a == fingerprint) {
                return Decision::Refuse(Refusal::HostNotAllowed);
            }
        }
    }
    if constraints.confirm_each_use {
        Decision::Confirm
    } else {
        Decision::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000;

    fn context(kind: RequestKind, bound: bool) -> SignContext {
        SignContext {
            host_key_fingerprint: bound.then(|| "SHA256:host".to_string()),
            session_id: bound.then(|| b"session".to_vec()),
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

    fn pinned(fingerprints: Vec<String>) -> KeyConstraints {
        KeyConstraints {
            allowed_host_key_fingerprints: Some(fingerprints),
            ..KeyConstraints::default()
        }
    }

    #[test]
    fn session_auth_needs_a_bound_session_by_default() {
        let strict = KeyConstraints::default();
        assert_eq!(
            decide(&strict, &context(RequestKind::SessionAuth, true), NOW),
            Decision::Confirm
        );
        assert_eq!(
            decide(&strict, &context(RequestKind::SessionAuth, false), NOW),
            Decision::Refuse(Refusal::SessionBindRequired)
        );
    }

    #[test]
    fn session_auth_host_pin_refuses_an_unlisted_host() {
        let other = pinned(vec!["SHA256:other".to_string()]);
        assert_eq!(
            decide(&other, &context(RequestKind::SessionAuth, true), NOW),
            Decision::Refuse(Refusal::HostNotAllowed)
        );
        let listed = pinned(vec!["SHA256:host".to_string()]);
        assert_eq!(
            decide(&listed, &context(RequestKind::SessionAuth, true), NOW),
            Decision::Confirm
        );
    }

    #[test]
    fn unconstrained_session_auth_is_allowed_without_a_prompt() {
        assert_eq!(
            decide(
                &KeyConstraints::unconstrained(),
                &context(RequestKind::SessionAuth, false),
                NOW
            ),
            Decision::Allow
        );
    }

    #[test]
    fn sshsig_confirms_unless_its_namespace_is_listed() {
        let strict = KeyConstraints::default();
        assert_eq!(
            decide(&strict, &context(git(), false), NOW),
            Decision::Confirm
        );
        let listed = KeyConstraints {
            sshsig_namespaces: vec!["git".to_string()],
            ..KeyConstraints::default()
        };
        assert_eq!(
            decide(&listed, &context(git(), false), NOW),
            Decision::Allow
        );
        let file = RequestKind::SshSig {
            namespace: "file".to_string(),
        };
        assert_eq!(
            decide(&listed, &context(file, false), NOW),
            Decision::Confirm
        );
    }

    #[test]
    fn sshsig_confirms_even_on_an_unconstrained_key() {
        assert_eq!(
            decide(
                &KeyConstraints::unconstrained(),
                &context(git(), false),
                NOW
            ),
            Decision::Confirm
        );
    }

    #[test]
    fn sshsig_is_refused_on_a_host_pinned_key_even_when_listed() {
        let listed_and_pinned = KeyConstraints {
            sshsig_namespaces: vec!["git".to_string()],
            ..pinned(vec!["SHA256:host".to_string()])
        };
        assert_eq!(
            decide(&listed_and_pinned, &context(git(), true), NOW),
            Decision::Refuse(Refusal::KindNotAllowed)
        );
        assert_eq!(
            decide(&pinned(Vec::new()), &context(git(), true), NOW),
            Decision::Refuse(Refusal::KindNotAllowed)
        );
    }

    #[test]
    fn unknown_always_confirms_and_is_refused_on_a_pinned_key() {
        assert_eq!(
            decide(
                &KeyConstraints::default(),
                &context(RequestKind::Unknown, false),
                NOW
            ),
            Decision::Confirm
        );
        assert_eq!(
            decide(
                &KeyConstraints::unconstrained(),
                &context(RequestKind::Unknown, false),
                NOW
            ),
            Decision::Confirm
        );
        assert_eq!(
            decide(
                &pinned(Vec::new()),
                &context(RequestKind::Unknown, true),
                NOW
            ),
            Decision::Refuse(Refusal::KindNotAllowed)
        );
    }

    #[test]
    fn expiry_and_forwarding_refuse_every_class() {
        let expiring = KeyConstraints {
            expires_at: Some(NOW),
            confirm_each_use: false,
            ..KeyConstraints::unconstrained()
        };
        for kind in [RequestKind::SessionAuth, git(), RequestKind::Unknown] {
            assert_eq!(
                decide(&expiring, &context(kind, true), NOW),
                Decision::Refuse(Refusal::Expired)
            );
        }
        let mut forwarded = context(git(), false);
        forwarded.forwarded = true;
        assert_eq!(
            decide(&KeyConstraints::default(), &forwarded, NOW),
            Decision::Refuse(Refusal::ForwardedNotAllowed)
        );
    }
}
