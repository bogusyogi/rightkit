//! Per-app OS credential storage for Right Suite apps.
//!
//! * macOS Keychain / Windows Credential Manager / Linux Secret Service behind one [`Store`], per-app [`Namespace`].
//! * Passive [`Store::exists`]: never requests secret bytes, never prompts.
//! * Explicit [`Interaction`]: runtime calls are non-interactive; only a user action opts in.
//! * Guards (`RIGHTKIT_NO_KEYCHAIN` plus per-app variables) deny every operation; there is no in-memory store and no dummy data (rightkit#1437).
//! * [`Store::get_or_create_key`] provisions DB keys; [`migrate_between`] and friends move
//!   legacy items. [`Secret`] never prints.
//! * Android: an AES-GCM key in `AndroidKeyStore` encrypts each secret and only the ciphertext is
//!   kept in app-private storage ([`android`]); the JNI access is an injected `KeystoreBridge`.
//! * `apple_helper` drives the synced-credentials Swift helper (RightKitAppleCredentials).
//! * `os_auth` (feature `os-auth`): one blocking OS user-presence prompt (LocalAuthentication,
//!   Windows Hello, an Android biometric bridge; typed `Unsupported` elsewhere). It gates a UI
//!   action and returns no secret.
//! * [`vault_request`]: the typed requests a vault answers (sign in, fill a field, fill a card,
//!   attach a credential to one call, protected input, takeover), their results, the takeover and
//!   protected-input state tables, the placement record and the per-agent profile identity. Shapes and
//!   pure rules only; no type there can hold a secret value.

mod backend;
mod chunked;
mod error;
#[cfg_attr(not(windows), allow(dead_code))]
mod keyring_compat;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod locked;
mod migrate;
mod namespace;
mod rotation;
mod secret;
pub mod secure_prompt;
mod store;

pub mod android;
pub mod apple_helper;
pub mod card_provider;
pub mod database_key;
#[cfg(feature = "db-adapter")]
pub mod db_adapter;
pub mod handoff;
pub mod key_slot;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(feature = "os-auth")]
pub mod os_auth;
#[cfg(feature = "protected-key")]
pub mod protected_key;
pub mod slots;
pub mod vault_request;
#[cfg(windows)]
mod windows;
#[cfg(all(windows, any(feature = "os-auth", feature = "protected-key")))]
mod winrt;

pub use backend::{system_backend, Backend, ConditionalDelete, Interaction, UnavailableBackend};
pub use chunked::{
    ChunkedBackend, INLINE_MAX as CHUNK_INLINE_MAX,
    KEYRING_INLINE_UNITS as CHUNK_KEYRING_INLINE_UNITS,
};
pub use error::{Error, Result};
pub use migrate::{
    migrate_between, migrate_plaintext_file, EnvImport, EnvMap, EnvReader, FileMigration,
    MigrationReport, Source,
};
pub use namespace::{
    macos_credential_identity, windows_credential_identity, Namespace, WindowsTarget,
};
pub use rotation::{RotationStatus, ROTATION_PENDING_SUFFIX};
pub use secret::Secret;
pub use store::{
    create_rotation_lock_dir, keyring_store, Config, Diagnostics, GuardMode, Store, WriteIntent,
    UNIVERSAL_GUARD_ENV,
};

#[cfg(test)]
mod test_backend;
