//! `host_providers` — LLM client layer for the host app.
//!
//! Everything in `rightkit_agent_llm_providers::agent_providers` is re-exported here, beside
//! the adapters this crate owns:
//! - [`anthropic_client`] — Anthropic Messages client
//! - [`subscription_auth`] — subscription sign-in and token storage
//! - [`credential_broker`] — which credential a call may use
//! - [`registry`] — model name to route mapping
//! - [`github`] — thin GitHub REST API client

pub use rightkit_agent_llm_providers::agent_providers::*;

pub mod anthropic_client;
mod anthropic_thinking;
pub mod credential_broker;
pub mod extension_registration;
pub mod github;
mod github_guard;
pub mod pricing;
pub mod reasoning_store;
pub mod registry;
pub mod registry_meta;
pub mod subscription_auth;
pub mod token_plan_auth;

// Re-exports of key types
pub use anthropic_client::{
    is_thinking_binding_mismatch, AnthropicCompatClient, CacheRetention, ThinkingBlockBinding,
};
pub use extension_registration::{
    ExtensionProviderRegistry, ExtensionRegistrationError, ExtensionRegistrationPolicy,
    ExtensionTrust,
};
pub use github::{GitHubClient, PrFile, PullRequest};
pub use pricing::{
    cache_price_per_1k, compaction_capability, context_window_tokens, estimate_cost,
    is_priced_model, long_context_tier, price_per_1k, projected_task_cost,
};
pub use registry::ModelRoute;
pub use subscription_auth::{
    CommandCodeOAuth, OpenAICodexOAuth, COMMAND_CODE_API_BASE, COMMAND_CODE_PROVIDER_BASE,
    OPENAI_AUTHORIZE_URL, OPENAI_CLIENT_ID, OPENAI_CODEX_BASE_URL, OPENAI_CODEX_DEFAULT_MODEL,
    OPENAI_REDIRECT_URI, OPENAI_SCOPE, OPENAI_TOKEN_URL,
};
pub use token_plan_auth::{
    refresh_mobile_token_plan, TokenPlanCredential, TokenPlanError, TokenPlanRefresh,
    TokenPlanRefreshClient, TokenPlanRefreshError, TokenPlanStore,
};
#[cfg(test)]
mod cut_and_malformed_streams;
