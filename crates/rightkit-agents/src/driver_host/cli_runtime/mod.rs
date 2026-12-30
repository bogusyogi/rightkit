//! Multi-provider CLI runtime.
//!
//! Identifiers, the adapter trait, qualification, recovery and the registry come from
//! `rightkit-agent-driver-host`; the provider adapters, their transports and the executor are
//! defined here.

pub mod built_in;
pub mod executor;
pub mod providers;
pub mod transports;

pub use executor::{
    fold_turn_result, AgentResult, AgentResultStatus, AuthenticatedCliExecutor, BridgeError,
    CliDriverHostBridge, CliExecutorLaunchContext, CliExecutorLaunchContextProvider,
    CliHandoffBrief, MutationPolicy, StartedBridgeSession,
};
pub use rightkit_agent_driver_host::driver_host::cli_runtime::*;
