//! The RightPass SSH signing agent (W4-06): the ssh-agent wire protocol, sign only, with per-key policy.
//!
//! The host (the engine process) owns the keys. This crate owns the protocol, the policy and the system agent's
//! socket:
//!
//! - [`SystemAgent`] is the agent the user's own `ssh` talks to through `SSH_AUTH_SOCK`: an owner-only Unix socket,
//!   off until started, where every signature is approved by the owner. The per-principal agent endpoints and the
//!   Windows named pipe stay the host's own.
//! - [`serve`] speaks `draft-miller-ssh-agent` over any `Read` and `Write` pair: `REQUEST_IDENTITIES`,
//!   `SIGN_REQUEST` for `ssh-ed25519` and `ecdsa-sha2-nistp256`, and `session-bind@openssh.com` (the host key's
//!   signature over the session identifier is verified before the binding counts). Every other request,
//!   including all add, remove, lock and unlock, is answered `FAILURE`. Frames are bounded by [`Limits`].
//! - Each sign request is classified as [`RequestKind::SessionAuth`], [`RequestKind::SshSig`] (an OpenSSH
//!   signed-data preamble, as git's SSH signing sends it) or [`RequestKind::Unknown`].
//! - [`SshSigner`] is what the engine implements, so a private key never reaches the protocol code.
//!   [`GuardedSigner`] is a ready implementation over a [`KeySource`] and an [`Approver`].
//! - [`decide`] and [`KeyConstraints`] are the per-key policy: allowed host-key fingerprints, require-session-bind,
//!   confirm-each-use, SSHSIG namespaces allowed without a prompt, expiry and forwarding.
//! - [`sign_with`] is the one function that handles key bytes. It is for the engine, which reads the bytes from
//!   the unlocked vault for one call. [`sign_message`] calls it for an SSHSIG; [`generate_ed25519`] uses the RNG.
//! - [`public_line`] writes an `authorized_keys` line for a public blob, refusing a comment with a newline.
//!
//! RSA is refused, not forgotten: when this crate was written, the only RSA code in the RustCrypto tree (`rsa` 0.9)
//! had a timing side channel (RUSTSEC-2023-0071). `rsa` 0.10 fixes it, but nobody has decided to accept RSA keys here.
//! A client that offers only an RSA key gets `FAILURE`.
//!
//! Unit tests cover the parsers, the policy classes, the classification and a generated key, offline on synthetic
//! data.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod agent;
mod keys;
mod policy;
mod signer;
mod sshsig;
mod system;
mod wire;

pub use agent::{serve, Limits, ServeError, ServeStats};
pub use keys::{
    fingerprint, generate_ed25519, parse_public_blob, public_blob_ed25519,
    public_blob_from_authorized_key, public_blob_p256, public_line, sha256, sign_with,
    verify_signature, GeneratedKey, KeyAlgorithm, PublicKey, Signature, ECDSA_P256, ED25519,
};
pub use policy::{
    decide, fingerprint_is_well_formed, Decision, KeyConstraints, PeerInfo, Refusal, RequestKind,
    SignContext, UserAuthClaim,
};
pub use signer::{
    system_now, ApprovalOutcome, ApprovalPrompt, Approver, GuardedSigner, Identity, KeyEntry,
    KeySource, SshSigner,
};
pub use sshsig::{parse_signed_data, sign_message, verify_message, HashAlgorithm, SshSigRequest};
pub use system::{SystemAgent, SystemAgentError};
