//! Vault access for a machine that runs without a person: a build runner, a server, a scheduled job.
//!
//! The owner enrols the machine from the app and gives it a [`credential::Body`]: which agents may run there, which
//! shared credentials they may use through which typed actions, and until when. Nothing here is a vault key, and
//! nothing a machine holds can be turned into one.
//!
//! * [`signed`]: the signed envelope every owner document travels in (Ed25519, domain separated, pinned signer).
//! * [`credential`]: the workload credential (scope, expiry, revocation id) and its structural checks.
//! * [`revocation`]: the owner's signed revocation list (a rising sequence number).
//! * [`seal`]: a secret sealed to the machine's X25519 key, and the broker's local key derivations.
//! * [`package`]: what the owner carries to the machine: the signed credential and the sealed shares.
//! * [`gate`]: the admission rule the broker applies to every agent call.
//! * [`oidc`]: checks a job's OIDC token (GitHub Actions, Kubernetes) against the policy the owner signed.
//! * [`text`]: hex, hashing, randomness and the canonical encoding.
//! * `owner` (feature `owner`): the enrol, issue, list and revoke commands of the owner's app.
//! * `broker` (feature `broker`): enrolment on the machine, its state directory and the service agents connect to.
//!
//! The modules above without a feature are pure or take the time as an argument: they read no clock and no file.
//! The document formats and key derivations keep the names RightPass shipped them under, so an enrolled machine keeps
//! working.
#![forbid(unsafe_code)]

#[cfg(feature = "broker")]
pub mod broker;
pub mod credential;
pub mod gate;
pub mod oidc;
#[cfg(feature = "owner")]
pub mod owner;
pub mod package;
pub mod revocation;
pub mod seal;
pub mod signed;
pub mod text;

/// The account name the enrolment pairing is bound to. It is not an account id, so a pairing request made for a roster
/// device can never be taken for a workload's, and the other way round.
pub const PAIRING_ACCOUNT: &str = "rightpass-workload";

/// The `format` of the machine's first message, which carries its keys and a commitment.
pub const REQUEST_FORMAT: &str = "rightpass-workload-request/1";
/// The `format` of the owner's answer to it.
pub const OFFER_FORMAT: &str = "rightpass-workload-offer/1";
/// The `format` of the machine's reveal, after which both sides show six digits.
pub const REVEAL_FORMAT: &str = "rightpass-workload-reveal/1";

// Check branch only: selects this crate for a hosted run; never merged.
