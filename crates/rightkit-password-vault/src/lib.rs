//! A local encrypted credential vault.
//!
//! * [`Vault`]: one encrypted file. `create` returns it with an [`EmergencyKit`]; `open` then `unlock`
//!   needs the password and the device [`SecretKey`]; `lock` drops every key.
//! * Items ([`ItemDraft`], [`ItemSummary`]) are sealed whole, each revision under a fresh key. A secret
//!   leaves only through [`Vault::reveal`], one named field at a time, as a [`SecretString`].
//! * [`Origin`] and [`Vault::matches_for`]: exact https-origin matching, nothing looser.
//! * [`policy`]: `authorize`, the pure decision for an agent or workload request against signed grants.
//! * [`generate_password`].
//! * [`WebBinding`], [`AppId`], [`validate_rp_id`] and [`corpus_check`]: the credential matcher (exact origin plus explicit
//!   aliases, IDN homograph refusal, explicit app identifiers, WebAuthn RP ID validation) and its phishing corpus.
//! * `engine` (feature `engine`): the vault as a `rightkit-job-queue` command set for an app's engine process.
//!   `engine::AgentHook`: the extension point `rightkit-vault-agent` plugs into; the vault crate itself knows no
//!   connector.
//! * `broker` (feature `broker`): the engine's command set hosted as a local service. `client` (feature `client`): the
//!   CLI's side of it, with the host verified and the CLI output contract.
//!
//! The file format (`rightkit-password-vault/1`) and the key hierarchy are described in `keys`. They have
//! not had an independent cryptographic review; see the README before storing anything real.

#[cfg(feature = "broker")]
pub mod broker;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "protected-unlock")]
pub mod device;
#[cfg(feature = "engine")]
pub mod engine;
mod error;
mod generator;
mod keys;
mod matcher;
mod origin;
pub mod policy;
mod secret;
mod vault;

#[cfg(feature = "protected-unlock")]
pub use device::{DeviceError, DeviceState, DeviceUnlock};
pub use error::{Error, Result};
pub use generator::{generate_password, PasswordOptions};
pub use keys::{KdfParams, SecretKey};
pub use matcher::{
    corpus_check, decide_app, fills_on_web, validate_rp_id, AppCase, AppId, AppSpec, Decision,
    MatchPolicy, PublicSuffixList, Refusal, RpCase, RpId, Scheme, WebBinding, WebCase, WebOrigin,
    APP_CORPUS, MAX_ALIASES, RP_CORPUS, WEB_CORPUS,
};
pub use origin::{fills_on, Origin};
pub use secret::SecretString;
pub use vault::{Collection, EmergencyKit, ItemDraft, ItemKind, ItemSummary, Vault};
