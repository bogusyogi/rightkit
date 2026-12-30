//! Tauri commands over the driver host's vendor CLI accounts
//! (`rightkit_agents::driver_host::cli_runtime`): list a provider's account profiles and start its
//! own sign-in. The host sets the driver host's options at start-up and renders the result.

use rightkit_agents::driver_host::cli_runtime::{
    self, CliAccountProfile, CliAuthMode, CliProviderId, LoginReceipt,
};
use serde::Serialize;

/// An account profile as the webview reads it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAccountProfileView {
    provider_id: String,
    profile_id: String,
    label: String,
    signed_in: bool,
    auth_mode: String,
    account_fingerprint: Option<String>,
    last_verified_at: Option<String>,
}

impl From<CliAccountProfile> for CliAccountProfileView {
    fn from(profile: CliAccountProfile) -> Self {
        let auth_mode = match profile.auth_mode {
            CliAuthMode::NativeCliAccount => "native_cli_account",
            CliAuthMode::ByokOrExternalApi => "byok_or_external_api",
            CliAuthMode::Unknown => "unknown",
        };
        Self {
            provider_id: profile.provider_id.as_str().to_string(),
            profile_id: profile.id.as_str().to_string(),
            label: profile.label,
            signed_in: profile.signed_in,
            auth_mode: auth_mode.to_string(),
            account_fingerprint: profile.account_fingerprint,
            last_verified_at: profile.last_verified_at,
        }
    }
}

#[tauri::command]
pub fn list_cli_account_profiles(provider: String) -> Vec<CliAccountProfileView> {
    let provider = CliProviderId::from(provider);
    cli_runtime::profile::list_profiles(&provider)
        .into_iter()
        .map(CliAccountProfileView::from)
        .collect()
}

#[tauri::command]
pub async fn login_cli_provider(provider: String, label: String) -> Result<LoginReceipt, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let provider = CliProviderId::from(provider);
        cli_runtime::login(&provider, &label).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("native login task failed: {error}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_view_names_its_auth_mode() {
        let view = CliAccountProfileView::from(CliAccountProfile {
            provider_id: CliProviderId::from("claude".to_string()),
            id: "work".into(),
            label: "Work".to_string(),
            managed_home: std::path::PathBuf::new(),
            signed_in: true,
            auth_mode: CliAuthMode::NativeCliAccount,
            account_fingerprint: None,
            last_verified_at: None,
        });
        assert_eq!(view.auth_mode, "native_cli_account");
        assert_eq!(view.profile_id, "work");
    }
}
