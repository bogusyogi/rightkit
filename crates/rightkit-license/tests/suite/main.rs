//! The tests that share helpers, as one program.

#[cfg(feature = "client")]
mod client_account;
#[cfg(feature = "client")]
mod client_native;
#[cfg(feature = "client")]
mod client_store;
#[cfg(feature = "client")]
mod client_support;
#[cfg(feature = "update-auth")]
mod client_update_auth;
mod clock;
mod common;
mod dalek_parity;
mod engine;
mod lease;
mod lifecycle;
mod native_engine;
mod refresh;
mod token;
