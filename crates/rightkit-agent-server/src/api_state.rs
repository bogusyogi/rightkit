use super::*;

include!("api_state_types.rs");
include!("api_state_subagents.rs");
include!("api_state_impl_01.rs");
include!("api_state_impl_02.rs");
include!("api_state_impl_03.rs");
include!("api_state_impl_04.rs");
include!("api_state_impl_05.rs");

#[cfg(test)]
mod route_match_tests {
    use super::*;

    #[test]
    fn a_route_matched_by_model_keeps_its_configured_id() {
        let mut config = rightkit_agent_config::HostConfig::default();
        config.provider_routes.insert(
            "anthropic".to_string(),
            rightkit_agent_config::ProviderRouteConfig {
                model: "claude-haiku-5-5".to_string(),
                ..Default::default()
            },
        );
        let (id, _) = matched_provider_route(&config, "claude-haiku-5-5", "Claude-Haiku-5-5")
            .expect("matched by model");
        assert_eq!(id, "anthropic");
        assert!(matched_provider_route(&config, "openai", "gpt-x").is_none());
    }
}
