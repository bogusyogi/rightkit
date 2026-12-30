//! The level-1 account service (contract C4), mounted at `/api/account/v1`.
//!
//! It stores `{account_id, login_identity, sync_worker_url}` and, for the email route, a check value
//! of the already-hashed account password and an optional authenticator seed. It issues the access
//! ticket (C3) a user's vault Worker checks, drives the one-time Cloudflare set-up and revokes the
//! permission, and proves Cloudflare ownership for recovery. It never sees a master password, a key
//! or vault data.
//!
//! The core is portable: hosts supply storage ([`AccountStore`]), outbound HTTPS ([`Outbound`]) and
//! resource creation ([`Provisioner`]).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

/// The account client, its own crate so that apps can depend on it from a registry.
#[cfg(feature = "client")]
pub use rightkit_account_client as client;

#[cfg(feature = "service")]
mod cloudflare;
#[cfg(feature = "service")]
mod error;
#[cfg(feature = "service")]
mod oidc;
#[cfg(feature = "service")]
mod provision;
#[cfg(feature = "service")]
mod service;
#[cfg(feature = "service")]
mod store;
#[cfg(feature = "service")]
mod totp;

#[cfg(all(feature = "worker-host", target_arch = "wasm32"))]
mod entry;

#[cfg(feature = "service")]
pub use cloudflare::{CF_API_BASE, CF_REVOKE_URL, CF_TOKEN_URL};
#[cfg(feature = "service")]
pub use error::{Error, Result};
#[cfg(feature = "service")]
pub use oidc::OidcProvider;
#[cfg(feature = "service")]
pub use provision::{
    BundleSource, CloudflareSetupProvisioner, ProvisionRequest, Provisioner, CLEANUP_CRON,
    VAULT_APP,
};
#[cfg(feature = "service")]
pub use service::{
    AccountConfig, AccountRequest, AccountResponse, AccountService, API_PREFIX, MAX_BODY_BYTES,
};
#[cfg(feature = "service")]
pub use store::{sql, Account, AccountStore, MemoryAccountStore, SCHEMA_SQL};
#[cfg(feature = "service")]
pub use totp::totp_code;

#[cfg(feature = "service")]
use async_trait::async_trait;

#[cfg(feature = "service")]
/// One outbound HTTPS call. Secrets travel in `headers` or `body`; a host must not log either.
pub struct HttpCall {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<Vec<u8>>,
}

#[cfg(feature = "service")]
pub struct HttpReply {
    pub status: u16,
    pub body: Vec<u8>,
}

#[cfg(feature = "service")]
#[async_trait(?Send)]
pub trait Outbound {
    async fn send(&self, call: HttpCall) -> Result<HttpReply>;
}
