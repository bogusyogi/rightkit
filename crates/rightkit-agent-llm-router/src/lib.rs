#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design, as in rightkit-agent-orchestration
//! Agent-host adapters on top of `rightkit-agent-llm-providers`: the Anthropic client,
//! subscription sign-in, the credential broker, the model registry and (feature
//! `agent_router`) route selection.
//!
//! Apps normally depend on `rightkit-llm`, which re-exports everything here.

pub mod agent_providers;
#[cfg(feature = "agent_router")]
pub mod agent_router;

use rightkit_agent_llm_providers::{ModelPrice, PriceTable, Usage};
