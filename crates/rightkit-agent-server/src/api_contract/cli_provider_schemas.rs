// Named response schemas of the `/cli-providers` routes and the CLI delegation policy, written
// from what `api_drivers.rs` answers (bogusyogi/coderight#713). Included by `api_contract.rs`.
// The vendor-neutral types (`CliDiscovery`, `CliAccountProfile` and the rest) are on the wire
// with their Rust field names; the objects the handlers build are camelCase.

use super::*;

pub(super) fn cli_named(title: &str, required: &[&str], properties: Value) -> Value {
    let mut schema = sv_object(required, properties);
    schema["title"] = json!(title);
    schema
}

pub(super) fn cli_strings() -> Value {
    json!({"type": "array", "items": sv_str()})
}

pub(super) fn cli_auth_mode() -> Value {
    json!({"type": "string", "enum": ["native_cli_account", "byok_or_external_api", "unknown"]})
}

pub(super) fn cli_transport() -> Value {
    json!({"type": "string",
        "enum": ["claude_stream_json", "codex_app_server", "acp", "resumable_ndjson"]})
}

pub(super) fn cli_account_profile() -> Value {
    cli_named(
        "CliAccountProfile",
        &[
            "id",
            "provider_id",
            "label",
            "managed_home",
            "auth_mode",
            "signed_in",
        ],
        json!({
            "id": sv_str(), "provider_id": sv_str(), "label": sv_str(),
            "managed_home": sv_str(), "auth_mode": cli_auth_mode(), "signed_in": sv_bool(),
            "account_fingerprint": sv_str_or_null(), "last_verified_at": sv_str_or_null(),
        }),
    )
}

/// One row of `GET /cli-providers`. A provider whose probes timed out also says `unavailable`
/// and `timedOut`, and its `harness` carries a `reason` instead of an attestation.
pub(super) fn cli_provider_card() -> Value {
    let auth = cli_named(
        "CliProviderCardAuth",
        &[
            "mode",
            "signedIn",
            "detectedSignedIn",
            "launchReady",
            "source",
            "state",
        ],
        json!({
            "mode": cli_auth_mode(), "signedIn": sv_bool(), "detectedSignedIn": sv_bool(),
            "launchReady": sv_bool(), "source": sv_str(), "state": sv_str(),
            "accountLabel": sv_str_or_null(),
        }),
    );
    let harness = cli_named(
        "CliProviderCardHarness",
        &["eligibility"],
        json!({
            "eligibility": sv_str(), "attestationId": sv_str_or_null(),
            "isolationMode": sv_str(), "reason": sv_str(),
        }),
    );
    let models = cli_named(
        "CliProviderCardModels",
        &["available", "source", "items"],
        json!({"available": sv_bool(), "source": sv_str_or_null(), "items": cli_strings()}),
    );
    cli_named(
        "CliProviderCard",
        &[
            "providerId",
            "displayName",
            "installed",
            "executable",
            "binaryVersion",
            "executableSha256",
            "transport",
            "auth",
            "harness",
            "models",
            "repairActions",
        ],
        json!({
            "providerId": sv_str(), "displayName": sv_str(), "installed": sv_bool(),
            "executable": sv_str_or_null(), "binaryVersion": sv_str_or_null(),
            "executableSha256": sv_str_or_null(), "transport": cli_transport(),
            "auth": auth, "harness": harness, "models": models,
            "repairActions": cli_strings(),
            "unavailable": sv_bool(), "timedOut": sv_bool(),
        }),
    )
}

pub(super) fn cli_delegation_policy_schema() -> Value {
    let route = cli_named(
        "CliRuntimeSelection",
        &["kind"],
        json!({
            "kind": {"type": "string",
                "enum": ["provider", "profile", "inherit_root", "native_fallback"]},
            "provider_id": sv_str(), "profile_label": sv_str(),
        }),
    );
    cli_named(
        "CliDelegationPolicy",
        &[
            "allowedChildProviders",
            "roleRoutes",
            "permitModelProviderHints",
            "maxDepth",
            "maxParallelChildren",
            "maxParallelPerProvider",
        ],
        json!({
            "allowedChildProviders": cli_strings(),
            "defaultChildProvider": sv_str_or_null(),
            "roleRoutes": {"type": "object", "additionalProperties": route},
            "permitModelProviderHints": sv_bool(),
            "maxDepth": sv_int(),
            "maxParallelChildren": sv_int(),
            "maxParallelPerProvider": {"type": "object", "additionalProperties": sv_int()},
        }),
    )
}

pub(super) fn cli_provider_response_schema(method: &str, path: &str) -> Option<Value> {
    Some(match (method, path) {
        ("get", "/cli-providers") => cli_named(
            "CliProviderList",
            &["providers"],
            json!({"providers": {"type": "array", "items": cli_provider_card()}}),
        ),
        ("get", "/cli-providers/{provider}/discovery") => cli_named(
            "CliDiscovery",
            &["installed", "transport"],
            json!({
                "installed": sv_bool(), "executable": sv_str_or_null(),
                "binary_version": sv_str_or_null(), "executable_sha256": sv_str_or_null(),
                "protocol_version": sv_str_or_null(), "transport": cli_transport(),
            }),
        ),
        ("get", "/cli-providers/{provider}/auth-status") => cli_named(
            "CliAuthenticationStatus",
            &["signed_in", "auth_mode", "source_label", "observed_at"],
            json!({
                "signed_in": sv_bool(), "auth_mode": cli_auth_mode(),
                "account_label": sv_str_or_null(), "account_fingerprint": sv_str_or_null(),
                "source_label": sv_str(), "observed_at": sv_str(),
            }),
        ),
        ("get", "/cli-providers/{provider}/models") => cli_named(
            "CliModelCatalog",
            &["models", "source", "fetched_at"],
            json!({"models": cli_strings(), "source": sv_str(), "fetched_at": sv_str()}),
        ),
        ("get", "/cli-providers/{provider}/attestation") => cli_named(
            "CliHarnessAttestation",
            &[
                "id",
                "providerId",
                "executableSha256",
                "binaryVersion",
                "protocolVersion",
                "profileHash",
                "policyHash",
                "toolSchemaHash",
                "operatingSystem",
                "architecture",
                "isolationMode",
                "passedProbes",
                "failedProbes",
                "verifiedAt",
            ],
            json!({
                "id": sv_str(), "providerId": sv_str(), "executableSha256": sv_str(),
                "binaryVersion": sv_str(), "protocolVersion": sv_str(), "profileHash": sv_str(),
                "policyHash": sv_str(), "toolSchemaHash": sv_str(), "operatingSystem": sv_str(),
                "architecture": sv_str(), "isolationMode": sv_str(),
                "passedProbes": cli_strings(), "failedProbes": cli_strings(),
                "verifiedAt": sv_str(),
            }),
        ),
        ("post", "/cli-providers/{provider}/login") => cli_named(
            "CliProviderLogin",
            &["providerId", "profile"],
            json!({"providerId": sv_str(), "profile": cli_account_profile()}),
        ),
        ("post", "/cli-providers/{provider}/logout") => cli_named(
            "CliProviderLogout",
            &["loggedOut"],
            json!({"loggedOut": sv_bool()}),
        ),
        ("post", "/cli-providers/{provider}/verify-harness") => cli_named(
            "CliHarnessVerification",
            &[
                "providerId",
                "attestationId",
                "passed",
                "failedMandatoryProbes",
            ],
            json!({
                "providerId": sv_str(), "attestationId": sv_str(), "passed": sv_bool(),
                "failedMandatoryProbes": cli_strings(),
            }),
        ),
        ("get", "/sessions/{id}/cli-delegation-policy")
        | ("put", "/sessions/{id}/cli-delegation-policy") => cli_delegation_policy_schema(),
        _ => return None,
    })
}

#[cfg(test)]
mod cli_provider_schema_tests {
    use super::*;

    #[test]
    fn every_cli_provider_answer_has_a_named_schema_matching_the_rust_types() {
        for endpoint in daemon_api_endpoints() {
            if endpoint.path.starts_with("/cli-providers")
                || endpoint.path.ends_with("/cli-delegation-policy")
            {
                let method = endpoint.method.to_ascii_lowercase();
                let schema = cli_provider_response_schema(&method, endpoint.path)
                    .unwrap_or_else(|| panic!("no schema for {method} {}", endpoint.path));
                assert!(schema["title"].is_string(), "{method} {}", endpoint.path);
            }
        }
        let policy = serde_json::to_value(
            rightkit_agents::driver_host::cli_runtime::CliDelegationPolicy::default(),
        )
        .expect("policy");
        let fields: std::collections::BTreeSet<&String> =
            policy.as_object().expect("object").keys().collect();
        let schema = cli_delegation_policy_schema();
        let described = schema["properties"].as_object().expect("properties");
        assert_eq!(fields, described.keys().collect());
    }
}
