use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSession {
    pub id: Option<String>,
    pub role: Option<String>,
    #[serde(default)]
    pub workspace_root: String,
    #[serde(default = "default_title")]
    pub title: String,
    pub model: Option<String>,
    /// Explicit provider route pin. Mutually exclusive with
    /// `inferenceSelection` (which carries its own connection authority);
    /// absent means the daemon resolves configured defaults/routes.
    pub provider_id: Option<String>,
    pub inference_selection: Option<crate::inference_runtime::InferenceSelection>,
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    #[serde(default)]
    pub active_skills: Vec<String>,
    pub toolset: Option<String>,
    /// Tool profile for this session's own tools only; children do not inherit it.
    #[serde(default)]
    pub own_toolset: Option<String>,
    pub execution_backend: Option<String>,
    pub execution_workspace_id: Option<String>,
    pub driver_kind: Option<String>,
    /// Claude account this chat runs on (`GET /accounts` id). Recorded as the session's selection
    /// when the session is created; absent means the project default applies.
    #[serde(default)]
    pub account_id: Option<String>,
    pub mcp_channel: Option<String>,
    pub spec_id: Option<String>,
    pub effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: Option<bool>,
    #[serde(default)]
    pub safe_mode: bool,
    /// Fable max-effort mode: force high effort + inject the constraint-rich directive.
    #[serde(default)]
    pub fable_mode: Option<bool>,
    /// Override for the brief-default system prompt directive.
    #[serde(default)]
    pub brief_default: Option<bool>,
    /// Permission mode for this session, overriding the workspace config.
    ///
    /// Needed for unattended callers. The mode otherwise comes only from a
    /// config file on disk, and the default (`ask`) fails closed when nothing
    /// is subscribed to answer — so a headless run could not perform a single
    /// gated action without the caller first editing the user's config.
    /// Accepts the same spellings as the config key: `plan`, `ask`,
    /// `accept-edits`, `auto-safe`, `bypass`.
    pub permission_mode: Option<String>,
    /// CLI run limits and prompt/runtime overrides.
    #[serde(default)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    pub budget_ceiling_usd: Option<f64>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub append_system_prompt: Option<String>,
    /// JSON Schema the final answer must satisfy (`run --output-schema`).
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub bare: bool,
    #[serde(default)]
    pub no_mcp: bool,
    #[serde(default)]
    pub add_dir: Vec<String>,
    #[serde(default)]
    pub mcp_config: Option<String>,
    /// Per-session workspace-trust grant (`run --trust-workspace`). Honoured on create only, never
    /// persisted and never written to the trust store; it does not enable bypass mode.
    #[serde(default)]
    pub trust_workspace: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindSessionSpecRequest {
    pub spec_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaySummaryQuery {
    pub since_index: Option<usize>,
    pub limit: Option<usize>,
}

fn default_title() -> String {
    "New session".into()
}

pub(crate) fn load_workspace_config_with_env(
    workspace: &FsPath,
) -> rightkit_agent_config::HostConfig {
    // One loader for both paths (issue 445 review): the granted path differs only in the
    // grant bit, so the two cannot drift.
    crate::daemon_state::load_workspace_config_granted(workspace, false)
}
