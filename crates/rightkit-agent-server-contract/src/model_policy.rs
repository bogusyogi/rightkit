use rightkit_agent_config::HostConfig;
use rightkit_agent_orchestration::coding::registry::AgentRegistry;

pub const ROLE_MODEL_MODE_SINGLE: &str = "single";
pub const ROLE_MODEL_MODE_SPLIT: &str = "split";
pub const ROLE_MODEL_SPLIT_FEATURE: &str = "role_model_split";
pub const PRO_FEATURE: &str = "pro";

pub fn split_entitled<F>(mut has_feature: F) -> bool
where
    F: FnMut(&str) -> bool,
{
    crate::host_options::role_model_split_open_to_all()
        || has_feature(ROLE_MODEL_SPLIT_FEATURE)
        || has_feature(PRO_FEATURE)
}

/// Re-exported so the daemon and the agent registry cannot disagree about who
/// serves a model. They used to: the registry hardcoded `openrouter` for every
/// agent while this function derived the real provider, so routing worked and
/// every UI reading `provider_id` lied.
pub fn provider_id_for_model_slug(slug: &str) -> &'static str {
    rightkit_agent_orchestration::coding::registry::provider_id_for_model_slug(slug)
}

pub fn role_model_mode(config: &HostConfig, split_entitled: bool) -> &'static str {
    let requested = config.orchestration.role_model_mode.trim();
    if requested.eq_ignore_ascii_case(ROLE_MODEL_MODE_SPLIT) && split_entitled {
        ROLE_MODEL_MODE_SPLIT
    } else {
        ROLE_MODEL_MODE_SINGLE
    }
}

pub fn uses_single_role_model(config: &HostConfig, split_entitled: bool) -> bool {
    role_model_mode(config, split_entitled) == ROLE_MODEL_MODE_SINGLE
}

/// The roles the user gave a model of their own, with it: `(role, model)`, sorted. Empty while
/// every role runs on the lead's model.
#[doc(hidden)]
pub fn configured_workers(config: &HostConfig, split_entitled: bool) -> Vec<(String, String)> {
    if uses_single_role_model(config, split_entitled) {
        return Vec::new();
    }
    let mut workers = config
        .orchestration
        .agents
        .iter()
        .map(|(role, worker)| (role.clone(), worker.model_id.trim().to_string()))
        .filter(|(_, model)| !model.is_empty())
        .collect::<Vec<_>>();
    workers.sort();
    workers
}

/// What a lead is told about its workers. Without it a lead never used one: what it reads stays
/// in its own context and is paid for again on every later step, at the lead's price.
#[doc(hidden)]
pub fn worker_note(workers: &[(String, String)]) -> Option<String> {
    if workers.is_empty() {
        return None;
    }
    let list = workers
        .iter()
        .map(|(role, model)| format!("`{role}` ({model})"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Workers on another, cheaper model: {list}; name the role in `spawn_subagent`. What you read yourself stays in your context and is paid for again on every later step. So when a step needs more than about 500 lines that you will not edit (surveying a codebase, checking modules for faults, tracing callers, digesting a long log), do not read them yourself: spawn workers in one reply, without `background`, one for each module; they run at the same time and each call returns its report. Tell each the paths, the question and the answer you want: `path:line`, the finding and the line quoted, 30 lines at most. Then read only the lines they point at and judge the findings yourself. Do small lookups and all edits yourself."
    ))
}

pub fn resolve_configured_model_alias(configured: &str, registry: &AgentRegistry) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        registry
            .get(trimmed)
            .map(|agent| agent.model_id.clone())
            .unwrap_or_else(|| trimmed.to_string())
    }
}

pub fn single_role_model_for_config(
    config: &HostConfig,
    registry: &AgentRegistry,
    engine_default_model: Option<&str>,
) -> Option<String> {
    let raw = config
        .orchestration
        .boss_model
        .trim()
        .to_string()
        .if_empty_then(|| config.model.default_model.trim().to_string())
        .if_empty_then(|| engine_default_model.unwrap_or_default().trim().to_string());
    let resolved = resolve_configured_model_alias(&raw, registry);
    (!resolved.trim().is_empty()).then(|| resolved.trim().to_string())
}

pub fn apply_effective_role_model_policy(
    registry: &mut AgentRegistry,
    config: &HostConfig,
    split_entitled: bool,
    engine_default_model: Option<&str>,
) {
    apply_effective_role_model_policy_with_override(
        registry,
        config,
        split_entitled,
        engine_default_model,
        None,
    );
}

pub fn apply_effective_role_model_policy_with_override(
    registry: &mut AgentRegistry,
    config: &HostConfig,
    split_entitled: bool,
    engine_default_model: Option<&str>,
    session_model_override: Option<&str>,
) {
    if !uses_single_role_model(config, split_entitled) {
        return;
    }
    let model_id = session_model_override
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .or_else(|| single_role_model_for_config(config, registry, engine_default_model));
    let Some(model_id) = model_id else {
        return;
    };
    let provider_id = provider_id_for_model_slug(&model_id);
    let descriptors = registry.all().to_vec();
    for mut descriptor in descriptors {
        descriptor.model_id = model_id.clone();
        descriptor.provider_id = provider_id.to_string();
        registry.register(descriptor);
    }
}

trait EmptyStringExt {
    fn if_empty_then<F>(self, fallback: F) -> String
    where
        F: FnOnce() -> String;
}

impl EmptyStringExt for String {
    fn if_empty_then<F>(self, fallback: F) -> String
    where
        F: FnOnce() -> String,
    {
        if self.trim().is_empty() {
            fallback()
        } else {
            self
        }
    }
}
