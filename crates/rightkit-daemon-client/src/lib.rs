//! Local service clients. The LAN crate owns the wire contract and transport.
#![allow(clippy::result_large_err)] // Service errors include structured diagnostics.

mod client;
pub use client::{Client, ClientConfig, ClientPool, RetryPolicy, DEFAULT_DEADLINE};
