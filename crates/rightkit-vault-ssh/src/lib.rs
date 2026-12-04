//! The RightPass SSH signing agent (W4-06): the ssh-agent wire protocol, sign only, with per-key policy.
//!
//! The host (the engine process) owns the listener and the keys. This crate owns the protocol and the policy:
//!
//! - [`serve`] speaks `draft-miller-ssh-agent` over any `Read` and `Write` pair: `REQUEST_IDENTITIES`,
//!   `SIGN_REQUEST` for `ssh-ed25519` and `ecdsa-sha2-nistp256`, and `session-bind@openssh.com` (the host key's
//!   signature over the session identifier is verified before the binding counts). Every other request,
//!   including all add, remove, lock and unlock, is answered `FAILURE`. Frames are bounded by [`Limits`].
//! - [`SshSigner`] is what the engine implements, so a private key never reaches the protocol code.
//!   [`GuardedSigner`] is a ready implementation over a [`KeySource`] and an [`Approver`].
//! - [`decide`] and [`KeyConstraints`] are the per-key policy: allowed host-key fingerprints, require-session-bind,
//!   confirm-each-use, expiry and forwarding.
//! - [`sign_with`] is the one function that handles key bytes. It is for the engine, which reads the bytes from
//!   the unlocked vault for one call.
//!
//! RSA is refused, not forgotten: the only RSA code in the RustCrypto tree (`rsa` 0.9) has an unfixed timing side
//! channel (RUSTSEC-2023-0071). A client that offers only an RSA key gets `FAILURE`.
//!
//! No unit tests: the registry consumer `ci/consumers/rightkit-vault-ssh` proves the behaviour from outside.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod agent;
mod keys;
mod policy;
mod signer;
mod wire;

pub use agent::{serve, Limits, ServeError, ServeStats};
pub use keys::{
    fingerprint, parse_public_blob, public_blob_ed25519, public_blob_from_authorized_key,
    public_blob_p256, sha256, sign_with, verify_signature, KeyAlgorithm, PublicKey, Signature,
    ECDSA_P256, ED25519,
};
pub use policy::{
    decide, fingerprint_is_well_formed, Decision, KeyConstraints, PeerInfo, Refusal, SignContext,
    UserAuthClaim,
};
pub use signer::{
    system_now, ApprovalOutcome, ApprovalPrompt, Approver, GuardedSigner, Identity, KeyEntry,
    KeySource, SshSigner,
};
