use serde::{Deserialize, Serialize};

/// A single tool invocation requested by the model. `arguments_json` is the raw,
/// untrusted JSON the model produced — it is parsed/validated at dispatch time, never trusted here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments_json: String,
    /// What the provider attached to this call and expects back unchanged with it (some routes
    /// sign their calls and refuse a history without the signature). Never read, only returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_content: Option<serde_json::Value>,
}
