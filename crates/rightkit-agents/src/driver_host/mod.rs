//! Native driver host: vendor harnesses, agent runtime and the CLI adapters.
//!
//! The protocol-independent core lives in `rightkit-agent-driver-host` and is re-exported
//! here under the same paths.

#![allow(
    hidden_glob_reexports,
    dead_code,
    unused_variables,
    unused_imports,
    unused_mut,
    clippy::type_complexity,
    clippy::match_like_matches_macro,
    clippy::manual_contains,
    clippy::match_result_ok,
    clippy::needless_borrow,
    clippy::ptr_arg
)]

pub mod agy_harness;
pub mod claude_harness;
pub mod cli_runtime;

pub use rightkit_agent_driver_host::driver_host::*;
pub(crate) use rightkit_agent_driver_host::driver_host::{
    binary_lookup, claude, claude_permission, claude_usage_scan, codex, contracts, dedupe,
    rate_limit_state,
};
/// The wire-key helpers plus the record macro, under the path the harness records use.
pub(crate) mod wire_keys {
    pub(crate) use rightkit_agent_driver_host::session_keyed_serde;
}
