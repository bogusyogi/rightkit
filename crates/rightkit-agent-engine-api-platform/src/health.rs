use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceQuery {
    pub workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSandboxSettingsRequest {
    pub tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSettingsRecord {
    pub tier: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderKeyStorageStatus {
    pub keychain_failure_observed: bool,
}

/// The client-API contract version the daemon serves. A client accepts the daemon only when this
/// and [`PROTOCOL_VERSION`] sit inside its compiled range; the app `version` is displayed, never compared.
pub const CONTRACT_VERSION: u32 = 1;
/// The daemon discovery-record protocol version (`daemon.port` `ProtocolVersion`).
pub const PROTOCOL_VERSION: u16 = 1;

/// The unauthenticated `GET /health` body: exactly these five fields (client API R37). Everything
/// else (`port`, `databasePath`, storage pool, provider-key posture) is behind the bearer on
/// `/machine/info` and `/machine/status`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HealthResponse {
    pub ok: bool,
    pub service: String,
    pub version: String,
    pub contract_version: u32,
    pub protocol_version: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_response_is_exactly_five_camel_case_fields() {
        let response = HealthResponse {
            ok: true,
            service: "engine".into(),
            version: "1.2.3".into(),
            contract_version: CONTRACT_VERSION,
            protocol_version: PROTOCOL_VERSION,
        };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "ok": true,
                "service": "engine",
                "version": "1.2.3",
                "contractVersion": CONTRACT_VERSION,
                "protocolVersion": PROTOCOL_VERSION,
            })
        );
        let back: HealthResponse = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(back.contract_version, CONTRACT_VERSION);

        // The unauthenticated body carries nothing else; a wider one is refused.
        let mut wide = value;
        wide["databasePath"] = serde_json::json!("/tmp/db");
        assert!(serde_json::from_value::<HealthResponse>(wide).is_err());
    }

    #[test]
    fn provider_key_storage_status_serialises_camel_case() {
        let value = serde_json::to_value(ProviderKeyStorageStatus {
            keychain_failure_observed: false,
        })
        .unwrap();
        assert_eq!(value["keychainFailureObserved"], false);
    }
}
