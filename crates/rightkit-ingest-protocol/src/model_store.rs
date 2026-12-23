//! Wire types for the engine's model-store requests and events.
//!
//! The shared model store runs in the engine sidecar; the shell only forwards
//! its Tauri commands. These are the DTOs the frontend already receives
//! (`src/lib/modelStore.ts`), so the serde names are unchanged.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A credential-grade string carried in an `EngineRequest` (the Pro
/// entitlement token, the secure device id). `Debug` prints a fixed
/// placeholder and there is no `Display`, so a stray `{:?}` of a request or a
/// frame cannot leak it. It is serialised only onto the engine's stdin pipe.
/// Never log it, put it in an event or error text, or persist it. The bytes live in the
/// owner's `rightkit_credentials::Secret` (zeroed on drop); this type adds only the wire form.
#[derive(Clone)]
pub struct SecretValue(rightkit_credentials::Secret);

impl SecretValue {
    pub fn new(value: String) -> Self {
        Self(rightkit_credentials::Secret::from_string(value))
    }

    /// The raw value, for the one call that needs it.
    pub fn expose(&self) -> &str {
        // Built from a `String`, so the bytes are always UTF-8.
        self.0.expose_str().unwrap_or_default()
    }
}

impl Serialize for SecretValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

impl<'de> Deserialize<'de> for SecretValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatusDto {
    pub id: String,
    pub label: String,
    pub version: String,
    /// "ready" | "partial" | "missing" | "in_progress"
    pub state: String,
    pub dir: String,
    pub files_ok: usize,
    pub files_total: usize,
    /// Relative paths still needing (re-)download.
    pub needed: Vec<String>,
    pub bytes_on_disk: u64,
    pub size_hint_bytes: u64,
    pub can_download: bool,
    pub requires_auth: bool,
    pub download_configured: bool,
    pub in_progress: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStoreStatusDto {
    /// `<RightSuite>/models` — where shared models live on this machine.
    pub store_root: String,
    /// What the ASR engine actually uses right now: the settings override,
    /// the shared store, the app-seeded copy, or nothing.
    pub effective_model_dir: Option<String>,
    /// "settings" | "shared_store" | "other_app" | "app_seed" | "none"
    pub effective_source: String,
    pub models: Vec<ModelStatusDto>,
    /// Name of the Right Suite app whose copy of the ASR model is used in
    /// place, when no copy lives in the shared store. Additive: absent in
    /// older engine frames.
    #[serde(default)]
    pub found_in: Option<String>,
}

/// Payload of the frontend's `model-store://progress` event.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProgressEvent {
    pub model_id: String,
    /// "verify" | "download" | "install" | "done" | "error"
    pub phase: String,
    pub file: Option<String>,
    pub received: u64,
    pub total: u64,
}

impl ModelProgressEvent {
    /// The terminal failure marker: phase "error", no file, no byte counts.
    pub fn error(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            phase: "error".to_string(),
            file: None,
            received: 0,
            total: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secret_value_debug_never_shows_the_secret() {
        let secret = SecretValue::new("tok-live-123".to_string());
        let shown = format!("{secret:?}");
        assert_eq!(shown, "SecretValue(<redacted>)");
        assert!(!shown.contains("tok-live-123"));
    }

    #[test]
    fn secret_value_exposes_and_serialises_its_plain_string() {
        let secret = SecretValue::new("device-7".to_string());
        assert_eq!(secret.expose(), "device-7");
        assert_eq!(serde_json::to_value(&secret).unwrap(), json!("device-7"));
    }

    #[test]
    fn secret_value_deserialises_an_empty_string_and_refuses_other_json_types() {
        let empty: SecretValue = serde_json::from_value(json!("")).unwrap();
        assert_eq!(empty.expose(), "");
        assert!(serde_json::from_value::<SecretValue>(json!(5)).is_err());
        assert!(serde_json::from_value::<SecretValue>(json!(null)).is_err());
    }

    #[test]
    fn model_progress_error_is_the_terminal_failure_marker() {
        let event = ModelProgressEvent::error("whisper-small");
        assert_eq!(event.model_id, "whisper-small");
        assert_eq!(event.phase, "error");
        assert_eq!(event.file, None);
        assert_eq!((event.received, event.total), (0, 0));
    }

    #[test]
    fn model_progress_serialises_with_camel_case_keys() {
        let event = ModelProgressEvent {
            model_id: "m".into(),
            phase: "download".into(),
            file: None,
            received: 3,
            total: 9,
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({"modelId": "m", "phase": "download", "file": null, "received": 3, "total": 9})
        );
    }

    #[test]
    fn model_status_dto_uses_the_camel_case_wire_keys() {
        let dto = ModelStatusDto {
            id: "m".into(),
            label: "Model".into(),
            version: "1".into(),
            state: "ready".into(),
            dir: "/d".into(),
            files_ok: 2,
            files_total: 2,
            needed: vec![],
            bytes_on_disk: 10,
            size_hint_bytes: 12,
            can_download: true,
            requires_auth: false,
            download_configured: true,
            in_progress: false,
        };
        let value = serde_json::to_value(&dto).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut expected = vec![
            "id",
            "label",
            "version",
            "state",
            "dir",
            "filesOk",
            "filesTotal",
            "needed",
            "bytesOnDisk",
            "sizeHintBytes",
            "canDownload",
            "requiresAuth",
            "downloadConfigured",
            "inProgress",
        ];
        expected.sort_unstable();
        assert_eq!(keys, expected);
    }

    #[test]
    fn model_store_status_found_in_is_optional_on_the_wire() {
        let status: ModelStoreStatusDto = serde_json::from_value(json!({
            "storeRoot": "/s",
            "effectiveModelDir": null,
            "effectiveSource": "none",
            "models": []
        }))
        .unwrap();
        assert_eq!(status.found_in, None);
        assert_eq!(status.effective_source, "none");
        assert!(status.models.is_empty());
    }
}
