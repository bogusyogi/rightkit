//! Glue between `{app}-providers` and the engine's `LlmClient` trait.
//!
//! `ProviderLlmClient` wraps `OpenAiCompatClient` and implements `LlmClient`
//! so the `SessionEngine` can talk to a real OpenAI-compatible provider.
//! It also holds the tool registry so tool definitions are sent with each request.
//! Large/plugin-contributed schemas are deferred until `tool_search` scopes them,
//! keeping the stable tools block small while failing closed for unscoped tools.

use crate::membrane_binding::{ContextDropMarkerV1, ContextReceiptV1, MembraneOutcomeV1};
use crate::observation::{provider_turn_evidence_observation, HostObservationProvenanceV1};
use async_trait::async_trait;
use futures_util::StreamExt;
use rightkit_agent_coding_tools::registry::{
    tool_defs_for_messages_checked, PromotedToolState, ToolCatalogGenerationTracker,
    ToolPromotionEvent,
};
use rightkit_agent_coding_tools::ToolRegistry;
use rightkit_agent_daemon::EngineConfig;
use rightkit_agent_engine_core::llm::{
    LlmClient, LlmRequestMetadata, LlmResponse, LlmResponseStream, LlmStreamEvent,
};
use rightkit_agent_engine_protocol::TranscriptMessage;
use rightkit_agent_server_log::lock_recover;
use rightkit_llm::agent_providers::client::{
    ProviderRequestIdentityV1, RequestAuthorityBindingV1, RequestAuthorityErrorV1,
    RequestAuthorityInputV1, RequestAuthorityResponseV1, RequestAuthorityStateV1,
    RequestAuthorityV1,
};
use rightkit_llm::agent_providers::registry::ModelRegistry;
use rightkit_llm::agent_providers::registry_meta::RegistryMeta;
#[cfg(test)]
use rightkit_llm::agent_providers::subscription_auth::ModelAuth;
use rightkit_llm::agent_providers::{
    strip_think_tags, transcript_to_wire, AnthropicCompatClient, OpenAiCompatClient, ProviderError,
    ProviderRequestMetadata,
};
use rightkit_llm::agent_providers::{
    CapacityError, PreparedModalityV1, PreparedProviderRequestV1, PreparedRequestGateV1,
};
use rightkit_llm::agent_providers::{ExtensionProviderRegistry, ExtensionRegistrationPolicy};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[path = "provider_client/pulled_task_context.rs"]
mod pulled_task_context;
pub use pulled_task_context::*;

mod workspace_memory;

#[path = "provider_client/provider_llm_client_impl.rs"]
mod provider_llm_client_impl;
pub(crate) use provider_llm_client_impl::*;
pub use provider_llm_client_impl::{compaction_policy_for_model, lower_policy_to_window};

#[path = "provider_client/normalize_provider_stream.rs"]
mod normalize_provider_stream;

/// Live context supplied by the host at request time. Session storage stays in the daemon.
pub trait RequestContextHost: Send + Sync {
    fn uses_direct_context(&self) -> bool;
    fn context_degraded_reason(&self) -> Option<&str>;
    fn session_workspace(&self, session_id: &str) -> Option<String>;
    fn session_conduit(&self, session_id: &str)
        -> Option<Arc<rightkit_agent_engine_core::Conduit>>;
}
