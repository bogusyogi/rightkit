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
//! * Sync support. Each collection has a key per epoch ([`Vault::rotate_collection`], [`Vault::export_collection_key`],
//!   [`Vault::import_collection_key`], [`Vault::adopt_collection`]); an item is a graph of revisions with random ids,
//!   bound to (vault, collection, item, revision id, epoch); more than one head is a conflict
//!   ([`Vault::conflicts`], [`Vault::resolve`]); [`Vault::delete`] writes a tombstone ([`Vault::purge_tombstones`]);
//!   [`Vault::export_revision`] and [`Vault::import_revision`] move a revision as a ciphertext
//!   [`RevisionEnvelope`].
//!
//! The file format (`rightkit-password-vault/2`, which still reads `/1`) and the key hierarchy are described in `keys`
//! and `vault`. They have not had an independent cryptographic review; see the README before storing anything real.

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
pub mod template;
pub mod totp;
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
#[cfg(feature = "root-key")]
pub use secret::RootKey;
pub use secret::SecretString;
pub use totp::TotpCode;
pub use vault::{
    Collection, CollectionKeyExport, Conflict, CustomField, EmergencyKit, FieldKind, HeadInfo,
    ImportOutcome, ImportReport, ItemDraft, ItemKind, ItemMeta, ItemPatch, ItemSummary,
    RevisionEnvelope, RootRotation, Section, TrashedItem, Vault, VersionInfo,
    MAX_LOCAL_RECORD_BYTES, MAX_VAULT_BYTES, MAX_VERSIONS, TOMBSTONE_RETENTION_SECS,
    TRASH_RETENTION_SECS,
};
