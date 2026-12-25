#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design, as in rightkit-agent-orchestration
//! `rightkit-llm`: BYOK LLM provider clients for Right Suite apps.
//!
//! - [`anthropic::AnthropicProvider`] (Messages API) and
//!   [`openai::OpenAiCompatProvider`] (chat completions: OpenAI, OpenRouter, Groq,
//!   DeepSeek, Together, Mistral, xAI, Gemini endpoint, Ollama, LM Studio, llama.cpp server).
//! - [`tools::ToolExecutor`]: runs a model tool-use loop under a gate and a budget, with result
//!   re-entry.
//! - Image and video-frame input: [`ContentBlock::Image`], [`crate::image::Frame`].
//! - `provider-image` feature: `provider_image::scale_image_to_max_edge` scales a PNG or JPEG
//!   to a provider's longest-edge limit.
//! - Streaming with cancellation, tool use, forced-tool structured output.
//! - [`failover::FailoverChain`]: retryable-only route failover by default (configurable
//!   with [`failover::FailoverOn`]), first-token timeout, circuit breaker.
//! - [`pricing::PriceTable`] (exact match; prefix match and overrides are explicit),
//!   [`catalogue::PriceCatalogue`] (versioned, dated, qualified rows for every paid kind),
//!   and [`cache`] (prompt-cache breakpoints + ledger).
//! - Raw response capture for an on-device payload ledger: [`raw`], `with_raw_capture` on the
//!   HTTP providers, [`RawExchange`] on the observer's [`CallRecord`] and on `Truncated` and
//!   `Malformed` errors. Off by default; non-streaming calls only.
//! - `cli` feature: `provider::cli::CliProvider` drives an installed, signed-in
//!   assistant CLI (Claude Code, Codex) as a bounded child process; no API key.
//!   `provider::cli::CancelHandle` kills a running call's process tree mid-run.
//! - Per physical attempt observer ([`attempt`]: `SubmissionReceipt` and retry notices) and
//!   separate retry budgets ([`attempt::separate_budget_retry`]); image calls classed for retry
//!   and billing ([`generation::ImageFailureClass`]); o200k token counts with feature `tokens`.
//! - Credentials come from a [`credentials::CredentialSource`]; production wiring
//!   uses `rightkit-credentials` through the `SecretStore` trait.

#[cfg(feature = "agent_providers")]
pub mod agent_providers;
#[cfg(feature = "agent_router")]
pub mod agent_router;
pub mod anthropic;
pub mod attempt;
pub mod breaker;
pub mod cache;
pub mod catalogue;
pub mod credentials;
pub mod error;
pub mod failover;
pub mod generation;
pub mod health;
pub mod image;
pub mod model_profile;
pub mod openai;
pub mod presets;
pub mod pricing;
pub mod provider;
#[cfg(feature = "provider-image")]
pub mod provider_image;
pub mod raw;
pub mod reassembler;
#[cfg(feature = "tokens")]
pub mod tokens;
pub mod tools;
pub mod types;

pub use crate::image::{Frame, ImageSource};
pub use attempt::{separate_budget_retry, AttemptNotice, SubmissionReceipt};
pub use catalogue::{
    CatalogueError, CatalogueRow, PriceCatalogue, PriceComponent, PriceKind, PriceUnit,
    Qualification,
};
pub use credentials::{CredentialSource, SecretStoreCredentials, StaticCredentials};
pub use error::{Attempt, LlmError};
pub use failover::{FailoverChain, FailoverEvent, FailoverOn, FailoverPolicy, Route};
pub use generation::{classify_image_error, ImageFailure, ImageFailureClass};
pub use pricing::{Match as PriceMatch, ModelPrice, PriceError, PriceOverride, PriceTable};
pub use provider::Provider;
#[cfg(feature = "provider-image")]
pub use provider_image::scale_image_to_max_edge;
pub use raw::{RawExchange, RawHandle};
/// The HTTP client this crate's providers are built on, re-exported so a host can build a
/// [`Client`] (timeout, retry, proxy, redaction, address policy) without a direct
/// `rightkit-http` dependency.
pub use rightkit_http as http;
pub use rightkit_http::{AddressPolicy, Client, ClientConfig, HttpError, ProxyMode, RetryPolicy};
pub use tools::{
    AllowAll, AllowTools, GateDecision, StopCause, ToolBudget, ToolCallRecord, ToolExecutor,
    ToolGate, ToolHandler, ToolInvocation, ToolLoopError, ToolLoopOutcome, ToolOutcome,
    ToolRegistry, ToolSetupError, ToolTally,
};
pub use types::*;

// Check branch only: selects this crate for a hosted run; never merged.
