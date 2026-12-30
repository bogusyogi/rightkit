//! Provider protocol layer: the OpenAI-compatible client, its wire types, keys, model
//! metadata and record/replay. The Anthropic client, subscription sign-in, registry and
//! router live in `rightkit-agent-llm-router`.

pub mod cache_rules;
pub mod client;
pub mod health;
pub mod history_transform;
pub mod host;
pub mod host_credentials;
#[doc(hidden)]
pub mod http;
pub mod key_migration;
pub mod keystore;
pub mod model_metadata;
#[doc(hidden)]
pub mod partial_tool_args;
#[doc(hidden)]
pub mod reasoning_store;
pub mod replay;
mod route_learning;
pub mod secret_mask;
mod seen_text;
pub mod tool_emulation;
pub mod transport;

// Re-exports of key types
pub use client::{
    find_provider, find_provider_by_base_url, is_subscription_billed_route, load_api_key,
    provider_model_id, strip_think_tags, token_plan_provider_for_base_url, transcript_to_wire,
    CacheKeyMode, CapacityError, CapacityProfileV1, CompletedTurn, OpenAiCompatClient,
    PreparedModalityV1, PreparedProviderRequestV1, PreparedRequestGateV1, ProviderInfo,
    ProviderRequestMetadata, ProviderResponseStream, ProviderStreamEvent, RouteCompat,
    CRA10_ESTIMATOR_BASIS, CRA10_ESTIMATOR_BASIS_ID, CRA10_ESTIMATOR_BASIS_VERSION,
    IMAGE_PLACEHOLDER_MARKER, IMAGE_TOKEN_COST, PROVIDERS,
};
pub use health::{HealthState, RouteHealth};
pub use host::{
    codex_originator, configured_context_window, set_app_label, set_codex_originator,
    set_context_window_resolver, set_host_options, set_input_transformation_logger,
    set_keychain_service, set_openrouter_attribution, ProviderHostOptions,
};
pub use host_credentials::{
    credential_env_names, is_credential_env_name, provider_env_names, CredentialStoreState,
    HostCredentials, HostKey, HostKeySource,
};
#[cfg(feature = "agent_providers-os-keyring")]
pub use host_credentials::{probe_credential_store, HostKeyStore};
pub use key_migration::{
    provider_key_storage_health, read_key, remove_key, status_source, write_key, KeySource,
    ProviderKeyStorageHealth,
};
#[cfg(feature = "agent_providers-os-keyring")]
pub use keystore::{keychain_disabled, KeyStore, OsKeyStore};
pub use keystore::{KeyStoreBackend, KeyStoreError};
pub use model_metadata::{
    capability_of, table as model_metadata_table, ModelCapability, ModelTier,
};
pub use transport::{CompletionDelta, ProtocolFamily, ProviderError, RateLimitMetadata};
