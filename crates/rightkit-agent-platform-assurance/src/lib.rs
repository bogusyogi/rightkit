#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)] // errors carry structured diagnostic context (field, unit, evidence) by design
//! Execution contracts and controls, inventories, host adapters and platform release layers.
//! `rightkit-agent-orchestration` re-exports every module here under the same name.

/// Lowercase hex SHA-256 of `bytes`.
pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

pub mod l3_inventory;
pub mod l4_platform;
pub mod p5_core;
pub mod p6_inventory;
pub mod p7_host;
