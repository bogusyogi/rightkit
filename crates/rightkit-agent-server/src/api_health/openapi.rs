use super::*;

pub(crate) fn health_openapi_components() -> Map<String, Value> {
    rightkit_agent_engine_api_platform::openapi::health_openapi_components(allowed_sandbox_tiers())
}
