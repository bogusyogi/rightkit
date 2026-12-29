#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design, as in rightkit-agent-orchestration
//! Request, response, error and price types of `rightkit-llm`, and (feature
//! `agent_providers`) the OpenAI-compatible provider protocol for agent hosts.
//!
//! Apps normally depend on `rightkit-llm`, which re-exports everything here.

#[cfg(feature = "agent_providers")]
pub mod agent_providers;
pub mod breaker;
#[cfg(feature = "cli")]
pub mod cli_error;
pub mod error;
mod failover_event;
pub mod health;
pub mod image;
pub mod pricing;
pub mod raw;
pub mod reassembler;
pub mod types;

pub use error::{Attempt, LlmError};
pub use failover_event::FailoverEvent;
pub use pricing::{Match as PriceMatch, ModelPrice, PriceError, PriceOverride, PriceTable};
pub use raw::{RawExchange, RawHandle};
pub use types::*;
