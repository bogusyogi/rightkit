use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::time::{SystemTime, UNIX_EPOCH};

/// A credential store in memory, so no test touches the operating system's store.
#[derive(Default)]
struct MemoryKeys {
    rows: std::sync::Mutex<std::collections::HashMap<(String, String), String>>,
    refusal: Option<&'static str>,
}

impl MemoryKeys {
    fn unreadable(reason: &'static str) -> Self {
        Self {
            refusal: Some(reason),
            ..Self::default()
        }
    }
}

impl KeyStoreBackend for MemoryKeys {
    fn get(&self, service: &str, key: &str) -> Result<String, KeyStoreError> {
        if let Some(reason) = self.refusal {
            return Err(KeyStoreError::Keyring(reason.to_string()));
        }
        self.rows
            .lock()
            .unwrap()
            .get(&(service.to_string(), key.to_string()))
            .cloned()
            .ok_or_else(|| KeyStoreError::NotFound {
                service: service.to_string(),
                key: key.to_string(),
            })
    }

    fn set(&self, service: &str, key: &str, value: &str) -> Result<(), KeyStoreError> {
        self.rows
            .lock()
            .unwrap()
            .insert((service.to_string(), key.to_string()), value.to_string());
        Ok(())
    }

    fn delete(&self, service: &str, key: &str) -> Result<(), KeyStoreError> {
        self.rows
            .lock()
            .unwrap()
            .remove(&(service.to_string(), key.to_string()));
        Ok(())
    }
}
use tower::ServiceExt;

fn temp_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("agent-server-{label}-{nanos}"))
}

#[test]
fn minimax_is_a_supported_persisted_provider() {
    assert!(validate_provider("minimax").is_ok());
}

#[test]
fn tinyfish_is_a_supported_persisted_provider() {
    assert!(validate_provider("tinyfish").is_ok());
}

#[test]
fn inference_catalog_cache_keys_revisions_and_uses_bounded_ttls() {
    assert_ne!(
        direct_catalog_cache_key("local", 1, 2),
        direct_catalog_cache_key("local", 2, 2)
    );
    assert_ne!(
        direct_catalog_cache_key("local", 1, 2),
        direct_catalog_cache_key("local", 1, 3)
    );
    assert_eq!(catalog_cache_ttl(true), std::time::Duration::from_secs(30));
    assert_eq!(catalog_cache_ttl(false), std::time::Duration::from_secs(2));
}

fn query_encode(raw: &str) -> String {
    raw.bytes()
        .flat_map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                vec![byte as char]
            }
            b' ' => vec!['%', '2', '0'],
            other => format!("%{other:02X}").chars().collect(),
        })
        .collect()
}

#[test]
fn settings_openapi_components_cover_orchestration_and_config_routes() {
    let components = settings_openapi_components();
    for name in [
        "OrchestrationSettingsResponse",
        "SaveSettings",
        "SaveSettingsResponse",
        "ConfigStatus",
        "ConfigFileStatus",
        "ReloadSettingsResponse",
        "ProviderKeyStatus",
        "SaveProviderKeyRequest",
        "ProviderKeyTestResponse",
        "SettingsRouting",
    ] {
        assert!(components.contains_key(name), "{name} schema missing");
    }
    assert_eq!(
        components["OrchestrationSettingsResponse"]["properties"]["routing"]["$ref"],
        "#/components/schemas/SettingsRouting"
    );
    assert_eq!(
        components["OrchestrationSettingsResponse"]["properties"]["roleModelSplitAvailable"]
            ["type"],
        "boolean"
    );
    assert_eq!(
        components["SaveSettings"]["properties"]["routing"]["$ref"],
        "#/components/schemas/SettingsRouting"
    );

    assert_eq!(
        orchestration_settings_response_schema()["$ref"],
        "#/components/schemas/OrchestrationSettingsResponse"
    );
    assert_eq!(
        save_settings_request_schema()["$ref"],
        "#/components/schemas/SaveSettings"
    );
    assert_eq!(
        config_status_response_schema()["$ref"],
        "#/components/schemas/ConfigStatus"
    );
    assert_eq!(
        reload_settings_request_schema()["$ref"],
        "#/components/schemas/ReloadSettingsRequest"
    );
    assert_eq!(
        reload_settings_response_schema()["$ref"],
        "#/components/schemas/ReloadSettingsResponse"
    );
    assert_eq!(
        save_provider_key_request_schema()["$ref"],
        "#/components/schemas/SaveProviderKeyRequest"
    );
    assert_eq!(
        provider_key_status_response_schema()["$ref"],
        "#/components/schemas/ProviderKeyStatus"
    );
    assert_eq!(
        components["OrchestrationSettingsResponse"]["properties"]["models"]["items"]["$ref"],
        "#/components/schemas/SettingsModelCatalogEntry"
    );
    assert_eq!(
        components["SaveSettings"]["properties"]["remote"]["$ref"],
        "#/components/schemas/SaveRemoteSettings"
    );
    assert_eq!(
        components["ReloadSettingsResponse"]["properties"]["settings"]["$ref"],
        "#/components/schemas/OrchestrationSettingsResponse"
    );
    assert_eq!(
        components["ProviderKeyStatus"]["properties"]["source"]["enum"][0],
        "env"
    );
}

#[tokio::test]
async fn settings_report_single_model_policy_when_role_split_is_not_entitled() {
    crate::scratch_state::use_scratch_state();
    let app = crate::api::build_router(DaemonState::new(""));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/settings/orchestration")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(json["roleModelMode"], "single");
    assert_eq!(json["roleModelSplitAvailable"], false);
}

#[tokio::test]
async fn config_status_reports_workspace_config_fingerprint() {
    crate::scratch_state::use_scratch_state();
    let workspace = temp_path("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let config_dir = workspace.join(rightkit_agent_config::state_dir_name());
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        "[orchestration]\n[orchestration.budget]\nmax-iterations = 123\n",
    )
    .unwrap();

    let app = crate::api::build_router(DaemonState::new(""));
    let uri = format!(
        "/settings/config-status?workspaceRoot={}",
        query_encode(&workspace.display().to_string())
    );
    let resp = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["workspaceRoot"], workspace.display().to_string());
    assert!(json["fingerprint"].as_str().unwrap().len() >= 16);
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[1]["scope"], "workspace");
    assert_eq!(files[1]["exists"], true);
    assert!(files[1]["path"].as_str().unwrap().ends_with(&format!(
        "{}{}config.toml",
        rightkit_agent_config::state_dir_name(),
        std::path::MAIN_SEPARATOR
    )));
    let _ = std::fs::remove_dir_all(&workspace);
}

#[tokio::test]
async fn settings_reload_reapplies_workspace_budget_to_running_store() {
    crate::scratch_state::use_scratch_state();
    let workspace = temp_path("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let config_dir = workspace.join(rightkit_agent_config::state_dir_name());
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
            config_dir.join("config.toml"),
            "[orchestration]\nboss-model = \"planner\"\n[orchestration.budget]\nmax-iterations = 77\nmax-workers = 9\n",
        )
        .unwrap();

    let state = DaemonState::new("");
    let app = crate::api::build_router(state.clone());
    let uri = format!(
        "/settings/reload?workspaceRoot={}",
        query_encode(&workspace.display().to_string())
    );
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["reloaded"], true);
    assert_eq!(json["settings"]["budget"]["maxIterations"], 77);
    assert_eq!(json["settings"]["budget"]["maxWorkers"], 9);
    assert_eq!(json["settings"]["primaryOrchestratorModelId"], "planner");
    let store = state.settings.lock().unwrap();
    assert_eq!(store.max_iterations, 77);
    assert_eq!(store.max_workers, 9);
    assert_eq!(store.primary_orchestrator_model_id, "planner");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[tokio::test]
async fn settings_mutations_reject_lower_trust_sources() {
    crate::scratch_state::use_scratch_state();
    let workspace = temp_path("workspace-untrusted-settings");
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace_query = query_encode(&workspace.display().to_string());
    let state = DaemonState::new("");
    let app = crate::api::build_router(state.clone());
    let cases = [
        (
            "PUT",
            "/settings/orchestration".to_string(),
            Some(serde_json::json!({
                "primaryOrchestratorModelId": "lower-trust-model",
                "remote": {"webEnabled": true}
            })),
        ),
        (
            "POST",
            format!("/settings/reload?workspaceRoot={workspace_query}"),
            None,
        ),
        (
            "PUT",
            format!("/settings/toolsets/lower-trust?workspaceRoot={workspace_query}"),
            Some(serde_json::json!({
                "name": "Lower trust",
                "allowedTools": ["shell"],
                "disallowedTools": []
            })),
        ),
        (
            "DELETE",
            format!("/settings/toolsets/lower-trust?workspaceRoot={workspace_query}"),
            None,
        ),
        (
            "PUT",
            "/provider-keys/openrouter".to_string(),
            Some(serde_json::json!({"apiKey": "sk-lower-trust"})),
        ),
    ];

    for (method, uri, body) in cases {
        let mut builder = Request::builder().method(method).uri(uri).header(
            rightkit_agent_daemon::authority::source_trust_header(),
            "remoteAgentUntrusted",
        );
        let body = if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let resp = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{method}");
    }

    assert_ne!(
        state.settings.lock().unwrap().primary_orchestrator_model_id,
        "lower-trust-model"
    );
    assert!(!workspace
        .join(rightkit_agent_config::state_dir_name())
        .join("config.toml")
        .exists());
    let _ = std::fs::remove_dir_all(&workspace);
}

// ── S:H13: provider credential resolution & probe classification ─────

#[test]
fn save_provider_key_accepts_snake_case_alias_for_cli_payload() {
    // The CLI historically posted {"api_key": ...}; without the serde
    // alias that payload died on a bodyless 422 before reaching the
    // handler. Both spellings must deserialize.
    let snake: Result<SaveProviderKey, _> = serde_json::from_value(json!({ "api_key": "sk-x" }));
    let camel: Result<SaveProviderKey, _> = serde_json::from_value(json!({ "apiKey": "sk-x" }));
    assert!(
        snake.is_ok(),
        "CLI snake_case api_key payload must deserialize"
    );
    assert!(
        camel.is_ok(),
        "desktop camelCase apiKey payload must deserialize"
    );
}

#[test]
fn provider_credential_resolution_serves_the_stored_key() {
    let backend = MemoryKeys::default();
    backend
        .set(
            rightkit_llm::agent_providers::key_migration::service(),
            "openrouter",
            "sk-stored-value",
        )
        .unwrap();
    let resolved = resolve_provider_credential_with(&backend, "openrouter").unwrap();
    assert_eq!(
        resolved,
        ResolvedProviderCredential::Present {
            secret: "sk-stored-value".to_string(),
            source: "keychain",
        },
        "a stored key is what the loader will use"
    );
}

#[test]
fn provider_credential_resolution_reports_unreadable_keychain_item() {
    // The macOS ACL story: the item exists but the OS refuses this build.
    // Distinct from missing, with actionable remedy attached.

    let backend = MemoryKeys::unreadable("acl refused");
    let resolved = resolve_provider_credential_with(&backend, "openrouter").unwrap();
    match resolved {
        ResolvedProviderCredential::Unreadable { remedy } => {
            assert!(
                remedy.is_some(),
                "unreadable must carry the remedy guidance"
            );
        }
        other => panic!("expected unreadable, got {other:?}"),
    }
}

#[test]
fn provider_credential_resolution_is_missing_without_any_source() {
    let backend = MemoryKeys::default();
    let resolved = resolve_provider_credential_with(&backend, "openrouter").unwrap();
    assert_eq!(resolved, ResolvedProviderCredential::Missing);
}

#[test]
fn provider_probe_classification_never_marks_missing_route_as_rejection() {
    // 200-range means the credential was accepted...
    assert_eq!(
        classify_provider_probe_status(200),
        ProviderCredentialProbe::Accepted
    );
    // ...401/403 mean it was explicitly rejected...
    assert_eq!(
        classify_provider_probe_status(401),
        ProviderCredentialProbe::Rejected
    );
    assert_eq!(
        classify_provider_probe_status(403),
        ProviderCredentialProbe::Rejected
    );
    // ...but a missing probe route must NEVER read as a bad key.
    assert_eq!(
        classify_provider_probe_status(404),
        ProviderCredentialProbe::ProbeUnavailable
    );
    assert_eq!(
        classify_provider_probe_status(405),
        ProviderCredentialProbe::ProbeUnavailable
    );
    assert_eq!(
        classify_provider_probe_status(500),
        ProviderCredentialProbe::ProviderError(500)
    );
}

#[test]
fn provider_probe_outcome_wire_marks_only_accepted_as_valid() {
    let (state, valid, _detail, status) = probe_outcome_wire(&ProviderCredentialProbe::Accepted);
    assert_eq!((state, valid, status), ("accepted", true, None));

    for outcome in [
        ProviderCredentialProbe::Rejected,
        ProviderCredentialProbe::ProbeUnavailable,
        ProviderCredentialProbe::Unsupported,
        ProviderCredentialProbe::ProviderError(503),
        ProviderCredentialProbe::Unreachable("down".to_string()),
    ] {
        let (state, valid, _detail, _status) = probe_outcome_wire(&outcome);
        assert!(!valid, "{state} must not claim a valid credential");
    }
}

#[tokio::test]
async fn provider_test_payload_reports_missing_without_a_probe() {
    // Full payload path against an injectable backend: no credential
    // anywhere must yield the explicit missing state — not an error and
    // not a network call.

    let backend = MemoryKeys::default();
    let payload = test_provider_key_payload_with(&backend, "openrouter")
        .await
        .expect("missing credential must produce a payload, not an error");
    assert_eq!(payload["state"], "missing");
    assert_eq!(payload["valid"], false);
    assert_eq!(payload["provider"], "openrouter");
}

#[tokio::test]
async fn provider_test_payload_reports_unreadable_with_remedy() {
    // The unreadable branch must reach the payload unchanged (also no
    // network): the user gets remedy guidance instead of a probe verdict.

    let backend = MemoryKeys::unreadable("acl refused");
    let payload = test_provider_key_payload_with(&backend, "openrouter")
        .await
        .expect("unreadable credential must produce a payload, not an error");
    assert_eq!(payload["state"], "unreadable");
    assert_eq!(payload["valid"], false);
    assert!(
        payload["remedy"].is_string(),
        "remedy guidance must be present"
    );
}

/// PUT writes the user config.toml, which every test in this process shares (it lives in the
/// scratch state folder). This puts back what a test wrote, also when the test fails.
struct ResetUserConfig(fn(&mut rightkit_agent_config::HostConfig));

impl Drop for ResetUserConfig {
    fn drop(&mut self) {
        let _ = rightkit_agent_config::ConfigLoader::new().update_user(self.0);
    }
}

async fn put_then_get_orchestration(label: &str, patch: Value) -> Value {
    crate::scratch_state::use_scratch_state();
    let workspace = temp_path(label);
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace_query = query_encode(&workspace.display().to_string());
    let app = crate::api::build_router(DaemonState::new(""));

    // Trusted local source: no lower-trust header.
    let put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/settings/orchestration")
                .header("content-type", "application/json")
                .body(Body::from(patch.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put.status(), StatusCode::OK);

    let get = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/settings/orchestration?workspaceRoot={workspace_query}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    let body = get.into_body().collect().await.unwrap().to_bytes();
    let _ = std::fs::remove_dir_all(&workspace);
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn settings_put_persists_and_reflects_per_agent_model_override() {
    let _reset = ResetUserConfig(|config| {
        config.orchestration.agents.remove("coder");
    });
    let json = put_then_get_orchestration(
        "workspace-model-override",
        json!({ "modelOverrides": { "coder": "test/override-model" } }),
    )
    .await;
    // The effective model of the "coder" agent: the override wins.
    let coder = json["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == "coder")
        .expect("coder model entry present");
    assert_eq!(coder["modelSlug"], "test/override-model");
}

#[tokio::test]
async fn settings_put_persists_and_reflects_routing_toggle() {
    // The "Capability router" toggle round-trips through PUT then GET.
    let _reset = ResetUserConfig(|config| {
        config.orchestration.routing = Default::default();
    });
    let json = put_then_get_orchestration(
        "workspace-routing-toggle",
        json!({ "routing": { "capabilityRouter": true, "aggressiveness": "aggressive" } }),
    )
    .await;
    assert_eq!(json["routing"]["capabilityRouter"], true);
    assert_eq!(json["routing"]["aggressiveness"], "aggressive");
}

#[cfg(unix)]
#[test]
fn a_no_store_host_reports_dotenv_and_environment_sources() {
    use rightkit_llm::agent_providers::{
        status_source, CredentialStoreState, HostCredentials, HostKeyStore, KeySource,
    };
    let dir = tempfile::tempdir().unwrap();
    let none = CredentialStoreState::None {
        reason: "no credential store".into(),
    };
    let host = std::sync::Arc::new(HostCredentials::load(none.clone(), Some(dir.path()), &[]));
    let store = HostKeyStore::new(host.clone());
    assert_eq!(status_source(&store, "openrouter"), KeySource::Missing);
    host.save_provider_key("openrouter", "sk-dotenv-fake").unwrap();
    assert_eq!(status_source(&store, "openrouter"), KeySource::DotEnv);
    assert_eq!(
        resolve_provider_credential_with(&store, "openrouter").unwrap(),
        ResolvedProviderCredential::Present {
            secret: "sk-dotenv-fake".to_string(),
            source: "dotenv",
        }
    );
    let env_host = std::sync::Arc::new(HostCredentials::load(
        none,
        None,
        &[("OPENROUTER_API_KEY".to_string(), "sk-env-fake".to_string())],
    ));
    let env_store = HostKeyStore::new(env_host);
    assert_eq!(
        status_source(&env_store, "openrouter"),
        KeySource::Environment
    );
}

#[test]
fn provider_credential_resolution_never_reads_the_environment() {
    let _guard = crate::test_support::process_env_lock();
    let prior = std::env::var_os("OPENROUTER_API_KEY");
    std::env::set_var("OPENROUTER_API_KEY", "sk-env-fake");
    let resolved = resolve_provider_credential_with(&MemoryKeys::default(), "openrouter");
    match prior {
        Some(value) => std::env::set_var("OPENROUTER_API_KEY", value),
        None => std::env::remove_var("OPENROUTER_API_KEY"),
    }
    assert_eq!(resolved.unwrap(), ResolvedProviderCredential::Missing);
}
