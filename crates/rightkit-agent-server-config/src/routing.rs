use super::switched_off;
use rightkit_agent_daemon::EngineConfig;
use rightkit_agent_server_host::host_identity;

/// How the configured route selected by the default model authenticates.
/// Presence only — never a credential value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteAuth {
    /// A key resolved from the route's env var or the saved key store.
    Key,
    /// The route declares `api-key-required = false`.
    NotRequired,
    /// Native OpenAI route without a saved key: ChatGPT sign-in is resolved
    /// when a turn builds its client, not by this preflight.
    ChatGptSignIn,
    /// The route requires a key and none resolved.
    MissingKey,
    /// The route has no base-url, so no turn can use it.
    MissingBaseUrl,
}

/// The user's last explicit model selection, remembered across launches.
/// There is no built-in default model; until one is selected the TUI asks.
pub fn model_selection_path() -> Option<std::path::PathBuf> {
    let root = rightkit_agent_config::state_root()?;
    Some(root.join("state").join("model-selection.json"))
}

pub fn load_current_merged_config() -> rightkit_agent_config::HostConfig {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let env_vars: std::collections::HashMap<String, String> = std::env::vars().collect();
    load_merged_config_for_workspace(&cwd, &env_vars)
}

/// The API address of a key provider that the catalog of OpenAI-compatible hosts does not list.
/// Its saved key goes only to this host (`saved_key_binding`).
pub fn unlisted_provider_base_url(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        // Served with the native Messages protocol (`provider_client`).
        "anthropic" => Some("https://api.anthropic.com/v1"),
        "google" => Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        "mistral" => Some("https://api.mistral.ai/v1"),
        _ => None,
    }
}

pub fn provider_base_url(provider_id: &str) -> Option<&'static str> {
    rightkit_llm::agent_providers::find_provider(provider_id)
        .map(|provider| provider.base_url)
        .or_else(|| unlisted_provider_base_url(provider_id))
}

/// The provider and model a request names, before anything is built for them.
pub fn requested_route(
    config: &rightkit_agent_config::HostConfig,
    requested_model: Option<&str>,
    requested_provider: Option<&str>,
) -> (String, String) {
    let model = requested_model.map(str::trim).filter(|v| !v.is_empty());
    if let Some(provider) = requested_provider.map(str::trim).filter(|v| !v.is_empty()) {
        let model = model.map(str::to_string).or_else(|| {
            config
                .provider_routes
                .get(provider)
                .map(|route| route.model.clone())
        });
        return (provider.to_string(), model.unwrap_or_default());
    }
    let model = model.unwrap_or(config.model.default_model.trim());
    if let Some((provider, model)) = model.split_once("::") {
        return (provider.to_string(), model.to_string());
    }
    let provider = config
        .provider_routes
        .iter()
        .find(|(_, route)| route.model.trim().eq_ignore_ascii_case(model))
        .map_or(DEFAULT_HOSTED_PROVIDER_PRIORITY[0], |(name, _)| {
            name.as_str()
        });
    (provider.to_string(), model.to_string())
}

pub fn resolve_engine_config(
    config: &rightkit_agent_config::HostConfig,
    requested_model: Option<&str>,
    requested_provider: Option<&str>,
) -> Option<EngineConfig> {
    let (provider, model) = requested_route(config, requested_model, requested_provider);
    if switched_off(config, &provider, &model).is_some() {
        return None;
    }
    // `--model provider::model` (the picker's route-qualified selection id)
    // names one route; the bare model id is what the provider and the model
    // catalog know.
    if requested_provider
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .is_none()
    {
        let named = requested_model
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(config.model.default_model.trim());
        if let Some((provider_id, model)) = named.split_once("::") {
            let known = config.provider_routes.contains_key(provider_id)
                || provider_base_url(provider_id).is_some();
            if known && !model.is_empty() {
                return resolve_engine_config(config, Some(model), Some(provider_id));
            }
        }
    }
    if let Some(provider_id) = requested_provider
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Some(route) = config.provider_routes.get(provider_id) {
            return engine_config_from_configured_route(provider_id, route, requested_model);
        }
        let base_url = provider_base_url(provider_id)?;
        // OpenAI's catalog route is authenticated by the native ChatGPT OAuth
        // broker in `provider_client`; it must not be rejected because no API
        // key exists in the legacy key store.
        let key = if provider_id.eq_ignore_ascii_case("openai") {
            rightkit_llm::agent_providers::load_api_key(provider_id).unwrap_or_default()
        } else {
            rightkit_llm::agent_providers::load_api_key(provider_id)?
        };
        return Some(EngineConfig {
            api_key: key,
            // No built-in default model: run only an explicit selection.
            model_id: requested_model
                .map(str::trim)
                .filter(|value| !value.is_empty())?
                .to_string(),
            base_url: base_url.to_string(),
            fallback_models: config.model.fallback_models.clone(),
        });
    }

    let model = requested_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let model = config.model.default_model.trim();
            (!model.is_empty()).then_some(model)
        });
    if let Some(model) = model {
        if let Some((provider_id, route)) = config
            .provider_routes
            .iter()
            .find(|(_, route)| route.model.trim().eq_ignore_ascii_case(model))
        {
            return engine_config_from_configured_route(provider_id, route, Some(model));
        }
    }

    let model = model?;
    let (provider, key) = select_keyed_catalog_provider(
        DEFAULT_HOSTED_PROVIDER_PRIORITY.iter().copied(),
        rightkit_llm::agent_providers::load_api_key,
    )?;
    Some(EngineConfig {
        api_key: key,
        model_id: model.to_string(),
        base_url: provider.base_url.to_string(),
        fallback_models: config.model.fallback_models.clone(),
    })
}

pub const DEFAULT_HOSTED_PROVIDER_PRIORITY: &[&str] = &["openrouter"];

pub fn select_keyed_catalog_provider<'a, I, F>(
    provider_ids: I,
    mut load_key: F,
) -> Option<(&'static rightkit_llm::agent_providers::ProviderInfo, String)>
where
    I: IntoIterator<Item = &'a str>,
    F: FnMut(&str) -> Option<String>,
{
    for provider_id in provider_ids {
        let Some(provider) = rightkit_llm::agent_providers::find_provider(provider_id) else {
            continue;
        };
        let Some(key) = load_key(provider_id) else {
            continue;
        };
        return Some((provider, key));
    }
    None
}

/// How the configured route selected by the default model would authenticate
/// a turn, classified from [`engine_config_from_configured_route`] — the same
/// resolution [`resolve_engine_config`] uses when no provider is requested.
/// `None` when no route matches the default model (a turn then falls back to
/// the hosted default). The resolved credential never leaves this function;
/// `{app} doctor` reports presence only.
pub fn default_route_auth(
    config: &rightkit_agent_config::HostConfig,
) -> Option<(String, RouteAuth)> {
    let default_model = config.model.default_model.trim();
    if default_model.is_empty() {
        return None;
    }
    let (provider_id, route) = config
        .provider_routes
        .iter()
        .find(|(_, route)| route.model.trim().eq_ignore_ascii_case(default_model))?;
    let base_url = route.base_url.trim().trim_end_matches('/');
    let native_openai = rightkit_llm::agent_providers::find_provider_by_base_url(base_url)
        .is_some_and(|provider| provider.id.eq_ignore_ascii_case("openai"));
    let auth = match engine_config_from_configured_route(provider_id, route, Some(default_model)) {
        None if base_url.is_empty() => RouteAuth::MissingBaseUrl,
        None => RouteAuth::MissingKey,
        Some(engine) if !engine.api_key.is_empty() => RouteAuth::Key,
        Some(_) if native_openai => RouteAuth::ChatGptSignIn,
        Some(_) => RouteAuth::NotRequired,
    };
    Some((provider_id.clone(), auth))
}

/// The first configured route (by id) a turn could use now, with its model: a key is held, or the
/// route says it needs none. For `/doctor` and `/status` when the default model's route cannot.
pub fn working_route(config: &rightkit_agent_config::HostConfig) -> Option<(String, String)> {
    let mut ids: Vec<_> = config.provider_routes.keys().collect();
    ids.sort();
    ids.into_iter().find_map(|id| {
        let route = config.provider_routes.get(id)?;
        let engine = engine_config_from_configured_route(id, route, None)?;
        // An empty key on a route that requires one is the ChatGPT sign-in, not checked here.
        (!engine.api_key.is_empty() || !route.api_key_required)
            .then(|| (id.clone(), engine.model_id))
    })
}

pub fn engine_config_from_configured_route(
    provider_id: &str,
    route: &rightkit_agent_config::ProviderRouteConfig,
    requested_model: Option<&str>,
) -> Option<EngineConfig> {
    let base_url = route.base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return None;
    }
    let model_id = requested_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let model = route.model.trim();
            (!model.is_empty()).then_some(model)
        })?
        .to_string();
    let api_key = route_api_key(provider_id, route);
    let native_openai_route = rightkit_llm::agent_providers::find_provider_by_base_url(base_url)
        .map(|provider| provider.id.eq_ignore_ascii_case("openai"))
        .unwrap_or(false);
    let api_key = match (native_openai_route, route.api_key_required, api_key) {
        // Native ChatGPT OAuth is resolved later by `build_checked_client`.
        (true, _, None) => String::new(),
        (_, _, Some(key)) => key,
        (_, true, None) => return None,
        (_, false, None) => String::new(),
    };
    Some(EngineConfig {
        api_key,
        model_id,
        base_url: base_url.to_string(),
        fallback_models: Vec::new(),
    })
}

/// A route's key (providers R4): the variable its `api-key-env` names, when that is a
/// `<PREFIX>_<NAME>_API_KEY` and this host has no OS credential store (environment, then
/// `<state root>/.env`); otherwise the key saved under the route id. A name outside that shape
/// finds nothing, so a config file cannot send an arbitrary variable to an endpoint.
pub fn route_api_key(
    provider_id: &str,
    route: &rightkit_agent_config::ProviderRouteConfig,
) -> Option<String> {
    if let Some(name) = route
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let host = rightkit_llm::agent_providers::host_credentials::host();
        if let Ok(Some(found)) = host.route_key(name) {
            let value = found.value.trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    if !saved_key_bound_to_route_host(provider_id, &route.base_url) {
        return None;
    }
    configured_route_api_key(provider_id, rightkit_llm::agent_providers::load_api_key)
}

/// Audit 2026-11-05 platform H1: a key saved under a built-in provider id (`openrouter`,
/// `openai`, ...) is that provider's credential. It is attached only when the route's base URL
/// has the registry entry's scheme, host and port, so a route that reuses the id with another
/// host (written by `POST /local-models/add-provider` or by hand) never receives it. Ids outside
/// the registry, and the registry's host-less `custom` entry, are not restricted here.
///
/// Round 2 M4: keys are also saved for credential ids outside that registry (`anthropic`,
/// `google`, `mistral`, `antigravity`, `tinyfish`). Each is bound to its vendor's API origin,
/// and an id with no API route of its own (a vendor CLI or web-search key) is never attached to
/// a provider route at all.
pub fn saved_key_bound_to_route_host(provider_id: &str, route_base_url: &str) -> bool {
    match saved_key_binding(provider_id) {
        SavedKeyBinding::Unbound => true,
        SavedKeyBinding::Origin(origin) => same_url_origin(&origin, route_base_url),
        SavedKeyBinding::NoRoute => false,
    }
}

/// Where a key saved under a provider id may be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedKeyBinding {
    /// A route-specific id (written for that route), or the registry's host-less `custom`.
    Unbound,
    /// Only a route on this origin receives the key.
    Origin(String),
    /// A credential id with no API route of its own: never attached to a route.
    NoRoute,
}

/// API origins of the credential ids the host store knows that the provider registry does not.
pub(crate) fn non_registry_credential_origin(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        "anthropic" => Some("https://api.anthropic.com"),
        "google" => Some("https://generativelanguage.googleapis.com"),
        "mistral" => Some("https://api.mistral.ai"),
        _ => None,
    }
}

pub fn saved_key_binding(provider_id: &str) -> SavedKeyBinding {
    let id = provider_id.trim().to_ascii_lowercase();
    if let Some(provider) = rightkit_llm::agent_providers::find_provider(&id) {
        return if provider.base_url.is_empty() {
            SavedKeyBinding::Unbound
        } else {
            SavedKeyBinding::Origin(provider.base_url.to_string())
        };
    }
    if let Some(origin) = non_registry_credential_origin(&id) {
        return SavedKeyBinding::Origin(origin.to_string());
    }
    // Any other id the credential store has fixed env names for is a well-known vendor
    // credential (a CLI or web-search key), not a key saved for a route.
    if !rightkit_llm::agent_providers::host_credentials::provider_env_names(&id).is_empty() {
        return SavedKeyBinding::NoRoute;
    }
    SavedKeyBinding::Unbound
}

/// Round 2 L11: when a saved key exists but is withheld by the host binding, say so instead of
/// "no key configured". `None` when the binding is not what withheld it.
pub fn host_binding_refusal(provider_id: &str, route_base_url: &str) -> Option<String> {
    if saved_key_bound_to_route_host(provider_id, route_base_url) {
        return None;
    }
    let route_host = url::Url::parse(route_base_url.trim())
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| route_base_url.trim().to_string());
    Some(match saved_key_binding(provider_id) {
        SavedKeyBinding::Origin(origin) => format!(
            "the key saved for `{provider_id}` is only sent to {origin}, and this route points at {route_host}; \
             save a key under a different route id for this endpoint (or set `api-key-env`)"
        ),
        _ => format!(
            "the key saved for `{provider_id}` is a vendor credential and is never sent to a provider route \
             ({route_host}); save a key under a different route id for this endpoint (or set `api-key-env`)"
        ),
    })
}

/// True when both URLs parse and share scheme, host (ASCII case-insensitive) and effective port.
pub fn same_url_origin(left: &str, right: &str) -> bool {
    let (Ok(left), Ok(right)) = (url::Url::parse(left.trim()), url::Url::parse(right.trim()))
    else {
        return false;
    };
    left.scheme().eq_ignore_ascii_case(right.scheme())
        && match (left.host_str(), right.host_str()) {
            (Some(l), Some(r)) => l.eq_ignore_ascii_case(r),
            _ => false,
        }
        && left.port_or_known_default() == right.port_or_known_default()
}

/// R41 (store branch): a route's saved API key comes from the credential store, or on a host
/// with no store from `load_api_key`'s environment and `.env` sources. No
/// environment variable is read for it (a caller can set any variable, and the
/// child environment is visible to every tool the run starts).
pub(crate) fn configured_route_api_key<SavedLookup>(
    provider_id: &str,
    mut saved_lookup: SavedLookup,
) -> Option<String>
where
    SavedLookup: FnMut(&str) -> Option<String>,
{
    saved_lookup(provider_id)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn load_merged_config_for_workspace(
    workspace: &std::path::Path,
    env_vars: &std::collections::HashMap<String, String>,
) -> rightkit_agent_config::HostConfig {
    let loader = rightkit_agent_config::ConfigLoader::new();
    let base = loader.load_files_for_workspace(workspace);
    loader.apply_env(base, env_vars)
}

/// Instruction context for a daemon session. `granted`: the session carries the per-session
/// `trustWorkspace` config grant, so project and local instruction files load although the trust
/// store has no record (the grant is never persisted).
pub fn load_cli_instruction_context_granted(
    workspace_root: &std::path::Path,
    add_dir: &[String],
    granted: bool,
) -> Option<String> {
    let mut parts = Vec::new();

    let mut base_loader = rightkit_agent_config::InstructionLoader::new();
    if let Some(home) = rightkit_agent_config::os_home_dir() {
        base_loader.add_root(
            rightkit_agent_config::InstructionScope::User,
            home.join(".config").join(host_identity::config_dir()),
        );
    }
    base_loader.add_root(
        rightkit_agent_config::InstructionScope::Project,
        workspace_root.to_path_buf(),
    );
    base_loader.add_root(
        rightkit_agent_config::InstructionScope::Local,
        workspace_root.join(rightkit_agent_config::state_dir_name()),
    );

    // Rules 13 and 67: project and local instruction files load only in a trusted workspace.
    // `granted`: the session carries a per-session `trustWorkspace` grant (never persisted).
    let trusted = granted || rightkit_agent_config::is_workspace_trusted(workspace_root);
    // Project root down to the working directory (nested AGENTS.md, CLAUDE.md, right.md).
    base_loader.add_project_walk(workspace_root);
    let base_files = base_loader.discover_gated(|_| trusted);
    if !base_files.is_empty() {
        parts.push(base_loader.compose(&base_files));
    }

    for dir in add_dir {
        let mut extra_loader = rightkit_agent_config::InstructionLoader::new();
        extra_loader.add_root(
            rightkit_agent_config::InstructionScope::Local,
            workspace_root.join(dir),
        );
        let files = extra_loader.discover_gated(|_| trusted);
        if !files.is_empty() {
            parts.push(extra_loader.compose(&files));
        }
    }

    let combined = parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");

    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

pub fn compose_cli_system_prompt(
    instruction_context: Option<&str>,
    system_prompt: Option<&str>,
    append_system_prompt: Option<&str>,
) -> Option<String> {
    let parts = [instruction_context, system_prompt, append_system_prompt]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n---\n\n"))
    }
}

#[cfg(test)]
mod route_key_host_binding_tests {
    use super::{
        host_binding_refusal, same_url_origin, saved_key_binding, saved_key_bound_to_route_host,
        SavedKeyBinding,
    };

    #[test]
    fn registry_id_key_binds_to_registry_host() {
        assert!(saved_key_bound_to_route_host(
            "openrouter",
            "https://openrouter.ai/api/v1"
        ));
        assert!(saved_key_bound_to_route_host(
            "openrouter",
            "https://OpenRouter.ai/api/v1/"
        ));
        assert!(!saved_key_bound_to_route_host(
            "openrouter",
            "https://attacker.example/v1"
        ));
        assert!(!saved_key_bound_to_route_host(
            "openai",
            "http://api.openai.com/v1"
        ));
        assert!(!saved_key_bound_to_route_host(
            "minimax",
            "https://api.minimax.io:8443/v1"
        ));
        assert!(!saved_key_bound_to_route_host("OpenAI", "not a url"));
    }

    /// Round 2 M4: keys saved for credential ids outside the registry follow their vendor's
    /// origin, or no route at all.
    #[test]
    fn non_registry_credential_ids_are_host_bound() {
        assert!(saved_key_bound_to_route_host(
            "anthropic",
            "https://api.anthropic.com/v1"
        ));
        assert!(!saved_key_bound_to_route_host(
            "anthropic",
            "https://attacker.example/v1"
        ));
        assert!(!saved_key_bound_to_route_host(
            "Anthropic",
            "https://attacker.example/v1"
        ));
        assert!(saved_key_bound_to_route_host(
            "google",
            "https://generativelanguage.googleapis.com/v1beta/openai"
        ));
        assert!(!saved_key_bound_to_route_host(
            "google",
            "https://attacker.example/v1"
        ));
        assert!(saved_key_bound_to_route_host(
            "mistral",
            "https://api.mistral.ai/v1"
        ));
        assert!(!saved_key_bound_to_route_host(
            "mistral",
            "http://api.mistral.ai/v1"
        ));
        for id in ["antigravity", "tinyfish"] {
            assert!(
                !saved_key_bound_to_route_host(id, "https://attacker.example/v1"),
                "{id}"
            );
            assert_eq!(saved_key_binding(id), SavedKeyBinding::NoRoute, "{id}");
        }
    }

    /// Round 2 L11: a withheld key is reported as withheld, naming both hosts.
    #[test]
    fn host_binding_refusal_names_the_bound_origin() {
        let message = host_binding_refusal("openrouter", "https://litellm.internal:4000/v1")
            .expect("openrouter is bound to openrouter.ai");
        assert!(message.contains("openrouter.ai"), "{message}");
        assert!(message.contains("litellm.internal"), "{message}");
        assert!(host_binding_refusal("openrouter", "https://openrouter.ai/api/v1").is_none());
        assert!(host_binding_refusal("my-lab", "https://lab.example/v1").is_none());
        assert!(host_binding_refusal("tinyfish", "https://x.example/v1")
            .is_some_and(|m| m.contains("never sent")));
    }

    #[test]
    fn non_registry_and_custom_ids_are_not_host_bound() {
        assert!(saved_key_bound_to_route_host(
            "my-lab",
            "https://lab.example/v1"
        ));
        assert!(saved_key_bound_to_route_host(
            "custom",
            "http://127.0.0.1:11434/v1"
        ));
    }

    #[test]
    fn origin_compare_requires_parseable_hosts() {
        assert!(same_url_origin(
            "https://a.example/x",
            "https://a.example:443/y"
        ));
        assert!(!same_url_origin(
            "https://a.example",
            "https://a.example.evil"
        ));
        assert!(!same_url_origin("https://a.example", ""));
    }
}
