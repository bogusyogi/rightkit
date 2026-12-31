//! Cloudflare Workers (`wasm32-unknown-unknown` + D1) host over `rightkit-vault-sync-server`.
//!
//! On `wasm32`, exports the Cloudflare Workers `fetch` handler wired to `D1SyncStore` (`DB_0`).
//! On non-wasm targets, compiles as a minimal `rlib` so workspace checks pass without wasm bindings.

// Unsafe code is refused on non-wasm targets and inside `d1_store`; wasm-bindgen's `#[event(fetch)]`
// macro emits extern "C" FFI glue on `wasm32`.
#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

pub mod migrations;

#[cfg(target_arch = "wasm32")]
mod d1_auth;
#[cfg(target_arch = "wasm32")]
mod d1_ledger;
#[cfg(target_arch = "wasm32")]
mod d1_store;
#[cfg(target_arch = "wasm32")]
mod entry;
#[cfg(target_arch = "wasm32")]
mod live;
#[cfg(target_arch = "wasm32")]
mod r2_store;
#[cfg(target_arch = "wasm32")]
mod webcrypto;

pub use rightkit_vault_sync_server::PROTOCOL_V2;

/// Crate version exposed for native workspace checks.
#[cfg(not(target_arch = "wasm32"))]
pub fn worker_crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
