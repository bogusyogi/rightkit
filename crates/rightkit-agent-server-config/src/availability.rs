use rightkit_agent_server_host::host_identity;

pub fn provider_is_off(config: &rightkit_agent_config::HostConfig, provider: &str) -> bool {
    config
        .model
        .disabled_providers
        .iter()
        .any(|off| off == provider)
}

pub fn model_is_off(
    config: &rightkit_agent_config::HostConfig,
    provider: &str,
    model: &str,
) -> bool {
    let qualified = format!("{provider}/{model}");
    config.model.disabled.iter().any(|off| {
        // `model` may already carry the provider it is asked of.
        *off == qualified || (off == model && model.split('/').next() == Some(provider))
    })
}

/// Why this route may not be used, with the command that allows it again.
pub fn switched_off(
    config: &rightkit_agent_config::HostConfig,
    provider: &str,
    model: &str,
) -> Option<String> {
    let app = host_identity::app();
    if provider_is_off(config, provider) {
        return Some(format!(
            "provider `{provider}` is turned off; turn it on with `{app} provider enable {provider} --yes`"
        ));
    }
    model_is_off(config, provider, model).then(|| {
        let name = model
            .strip_prefix(&format!("{provider}/"))
            .unwrap_or(model);
        format!("model `{provider}/{name}` is turned off; turn it on with `{app} model enable {provider}/{name} --yes`")
    })
}
