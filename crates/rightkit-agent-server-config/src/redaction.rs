use super::load_current_merged_config;
use rightkit_agent_server_host::host_identity;

/// Replace the string values of secret-bearing config keys with the shared
/// [`rightkit_llm::agent_providers::keystore::REDACTED`] placeholder. Non-string values
/// under a matching key are recursed into (a bool or number is not credential
/// material); non-matching keys are recursed into unconditionally.
pub fn redact_config_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if config_key_is_secret(key) {
                    match child {
                        serde_json::Value::String(_) => {
                            *child = serde_json::Value::String(
                                rightkit_llm::agent_providers::keystore::REDACTED.to_string(),
                            );
                        }
                        _ => redact_config_json(child),
                    }
                } else {
                    redact_config_json(child);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items.iter_mut() {
                redact_config_json(item);
            }
        }
        _ => {}
    }
}

/// Whether a config key names secret material. Matching is tolerant of the
/// serde casing variants the same field can serialize under
/// (snake_case/camelCase/kebab-case): separators are stripped and the name is
/// lowercased before matching.
pub(super) fn config_key_is_secret(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    ["apikey", "token", "secret", "password", "passwd"]
        .iter()
        .any(|marker| normalized.contains(marker))
}

/// Build the redacted merged-configuration view for `{app} config`.
/// Secret-bearing fields are replaced before the value ever reaches a
/// serializer; the raw config is never printed.
pub fn redacted_merged_config_view() -> Result<serde_json::Value, String> {
    let cfg = load_current_merged_config();
    let mut value = serde_json::to_value(&cfg)
        .map_err(|error| format!("config serialization failed: {error}"))?;
    redact_config_json(&mut value);
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "schema_version".to_string(),
            serde_json::json!(host_identity::schema("cli.config.v1")),
        );
        // Keys in a config file that no setting reads (a typo such as `[permisions]`): named
        // here, and only when there are any, so a clean config prints exactly what it did.
        let unknown = rightkit_agent_config::ConfigLoader::unknown_keys();
        if !unknown.is_empty() {
            object.insert(
                "unknown_keys".to_string(),
                serde_json::Value::Array(
                    unknown
                        .iter()
                        .map(|layer| {
                            serde_json::json!({
                                "layer": layer.layer,
                                "path": layer.path.display().to_string(),
                                "keys": layer.keys,
                            })
                        })
                        .collect(),
                ),
            );
        }
    }
    Ok(value)
}
