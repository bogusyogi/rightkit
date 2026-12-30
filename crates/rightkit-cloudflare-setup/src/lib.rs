//! Shared Cloudflare Workers setup client for Right Suite apps.
//!
//! Calls `api.cloudflare.com` directly without a setup relay, wrangler, or Node:
//! - Reuses `rightkit-oauth` (`OAuthConfig::cloudflare`, loopback + PKCE S256, tokens in the OS
//!   credential store, default browser only).
//! - Provisions one or more prebuilt Workers with SHA-256 verified files, D1 databases (and
//!   optional SQL migrations), R2 buckets, Durable Object namespaces and versioned migrations,
//!   plain-text vars, secrets, cron schedules, and Realtime TURN keys.
//! - Tags every Worker it creates and refuses to modify any untagged Worker or any pre-existing D1
//!   database / R2 bucket without proof of ownership.
//! - Supports setting or changing plain-text vars on a managed Worker without a full reinstall.
//! - Stops with [`SetupError::PaidPlanRequired`] rather than moving to a paid Cloudflare plan.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod auth;
pub mod connect;
mod drive;
pub mod error;
mod http;
pub mod setup;
pub mod spec;

pub use api::{
    CloudflareAccount, CloudflareApiClient, CreatedTurnKey, D1DatabaseInfo, TurnKeyInfo,
    UploadWorkerRequest, WorkerScriptSummary, WorkerSettings, DEFAULT_API_BASE_URL,
    DEFAULT_TURN_BASE_URL,
};
#[cfg(not(target_arch = "wasm32"))]
pub use auth::{CloudflareAuthConfig, CloudflareSession, CLOUDFLARE_DEFAULT_SCOPES};
pub use error::SetupError;
pub use setup::{CloudflareSetupClient, SecretSink, SetupReport, WorkerSetupOutcome};
pub use spec::{
    sha256_hex, D1BindingSpec, DurableObjectBinding, DurableObjectMigration, PinnedWorkerFile,
    R2BindingSpec, RenamedClass, SecretPolicy, SecretSource, SecretSpec, SetupPlan, SqlMigration,
    TurnKeySpec, WorkerBundle, WorkerModulePart, WorkerSpec, MANAGED_TURN_KEY_UID_BINDING,
    OWNERSHIP_BINDING_NAME, PENDING_D1_BINDING, PENDING_R2_BINDING, PENDING_TURN_KEY_UID_BINDING,
    PREVIOUS_TURN_KEY_UID_BINDING,
};

pub use connect::{ConnectError, ConsentRequest, CONNECT_SCOPES, RECOVERY_SCOPES};
pub use drive::{apply_over, Call, Reply};
pub use http::Secret;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
