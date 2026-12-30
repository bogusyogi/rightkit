//! Passkey authenticator core for Right Suite apps (W2-02): the pure, platform-neutral part of
//! a FIDO2 / WebAuthn software authenticator. The Windows plugin (W2-03), the Apple extension (W2-04), the
//! Android provider (W2-05) and the browser extension (W2-06) each do their own prompting and OS plumbing
//! and call this for everything that has to be byte-exact. The reusable parts of the Windows plugin itself (its
//! rules, engine connection, COM server, signature check, prompt and registration) are in [`plugin`].
//!
//! * [`create`] / [`create_with`]: a discoverable ES256 (P-256, COSE -7) credential, `none` attestation,
//!   `authenticatorData = rpIdHash || flags || signCount || AAGUID || credIdLen || credId || COSE_Key` in
//!   canonical CBOR, and the attestation object.
//! * [`candidates`], [`chooser_entries`] and [`get`]: the allow-list filter or discoverable list, the
//!   account chooser rows, and an assertion: DER ECDSA over `authenticatorData || clientDataHash`.
//! * [`PasskeyCredential`]: the stored passkey and its versioned, unknown-field-preserving JSON record.
//! * Client extensions: `credProps`, `prf` (WebAuthn Level 3 PRF, HMAC-SHA-256 over a
//!   per-credential secret) and `largeBlob` (up to 2048 bytes). Inputs and outputs are typed; outputs come
//!   back in [`ClientExtensionResults`], never in `authenticatorData`. [`CreationExtensions::from_json`],
//!   [`RequestExtensions::from_json`] and [`ClientExtensionResults::to_json`] are their WebAuthn JSON form.
//! * [`ExchangedPasskey`]: a passkey as FIDO Credential Exchange carries it, to and from [`PasskeyCredential`].
//!
//! ## Rules this core enforces
//!
//! * **Caller and RP ID** go through the credential matcher of `rightkit-password-vault`
//!   ([`WebOrigin::parse`], `validate_rp_id`): https only (loopback http only under the policy), the RP ID
//!   is the origin's host or a dotted suffix of it, never a public suffix, a single label or an IP. A
//!   native app must be one of the relying party's verified app bindings. This runs before any key is
//!   read, and again for every assertion, which also compares the result with the credential's stored RP
//!   ID.
//! * **UP and UV** are set only from the [`UserProof`] the caller passes. Nothing is inferred from the
//!   relying party's requirement: `Required` without proof of verification is an error, never a flag.
//!   Every ceremony needs at least presence.
//! * **BE and BS**: synced credentials are BE=1 with BS set by the caller; device-bound are 0/0. BS
//!   without BE is impossible.
//! * **Signature counter**: 0 forever for backup-eligible (synced) credentials, +1 per assertion for
//!   device-bound ones, refused at `u32::MAX` rather than wrapped.
//! * **Attestation** is `none` with an all-zero AAGUID: nothing is faked.
//! * **Algorithms**: ES256 only ([`supported_algorithms`]); a relying party that offers no -7 is refused.
//! * **Extensions**: an extension this core does not implement is ignored and never echoed.
//!
//! The core reads no clock, opens no file and holds no state; the private key and the PRF secrets never
//! leave [`PasskeyCredential`] except in its record.

// On Windows `plugin::win` needs unsafe code and `forbid` cannot be lifted for one module, so there every other file
// forbids it itself.
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod cbor;
mod ceremony;
mod context;
mod credential;
mod error;
mod exchange;
mod extensions;
pub mod plugin;
mod webauthn_json;

pub use ceremony::{
    candidates, chooser_entries, create, create_with, der_signature_from_raw, get,
    supported_algorithms, AssertionResult, AttestationResult, Backup, ChooserEntry, Creation,
    CreationOptions, NewMaterial, RequestOptions, AAGUID,
};
pub use context::{Caller, ClientContext, ClientData, UserProof, UserVerification};
pub use credential::{
    CounterPolicy, PasskeyCredential, ALG_ES256, GENERATED_ID_LEN, MAX_CREDENTIAL_ID_LEN,
    MAX_USER_HANDLE_LEN, MIN_CREDENTIAL_ID_LEN, RECORD_VERSION,
};
pub use error::PasskeyError;
pub use exchange::{ExchangedHmac, ExchangedLargeBlob, ExchangedPasskey};
pub use extensions::{
    ClientExtensionResults, CreationExtensions, CreationPrf, CredProps, LargeBlobRequest,
    LargeBlobResult, PrfEval, PrfOutput, PrfRequest, PrfResults, RequestExtensions,
    MAX_LARGE_BLOB_LEN,
};
/// The matcher types the context is built from, re-exported so a consumer links exactly one copy.
pub use rightkit_password_vault::{AppId, MatchPolicy, PublicSuffixList, Refusal, WebOrigin};
