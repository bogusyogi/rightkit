//! What a provider extension declares about itself: the serializable shape the plugin loader reads
//! and the provider crate registers. No transport or credential code.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Wire protocol family understood by the native provider adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocol {
    OpenAiCompatible,
    Anthropic,
    /// The plugin owns request/response translation through its runtime
    /// transport. The string is a stable diagnostic identifier, not code.
    Custom {
        name: String,
    },
}

/// Provenance is retained instead of collapsing built-in, extension and
/// operator-configured endpoints into one URL string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EndpointOrigin {
    BuiltIn,
    Extension { extension_id: String },
    UserConfigured { config_key: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointDeclaration {
    pub base_url: String,
    pub origin: EndpointOrigin,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// Auth is a declaration, never a credential. Actual bytes resolve through
/// PL-002's `ExtensionCredentialResolver` seam in the provider crate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthResolverDeclaration {
    ApiKey { env_vars: Vec<String> },
    OAuth,
    Ambient { name: String },
    Extension { resolver_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretDeclaration {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    /// A label for policy/UI; it is not a value or a lookup result.
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthProbeDeclaration {
    pub kind: HealthProbeKind,
    #[serde(default)]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthProbeKind {
    None,
    Endpoint,
    Extension,
}
