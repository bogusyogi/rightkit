//! The host services a licensed desktop app registers at start-up, and what a part that cannot be
//! built costs. The legal receipt, the wizard settings and the licence client are required: the
//! others still start and the first failure is returned. Boot probation and the updater are not:
//! without them the app starts and the failure is printed. The updater needs the licence client.

use std::any::Any;
use std::sync::OnceLock;

use rightkit_license::LicenseClient;
use tauri::{AppHandle, Manager, Wry};

use super::license_client_setup::{build_license_client, LicenseClientSpec};
use super::{
    AppUpdateHostService, HostServices, LegalReceiptService, ServiceTrust, SettingsHostService,
};

/// The host's product values and which window each service trusts.
pub struct LicensedHostSpec {
    pub license: LicenseClientSpec,
    pub license_windows: &'static [&'static str],
    pub legal_windows: &'static [&'static str],
    pub logs_windows: &'static [&'static str],
    pub settings_windows: &'static [&'static str],
    pub update_windows: &'static [&'static str],
    /// The boot probation sentinel, a file name in the app's local data folder.
    pub boot_probation_file: &'static str,
}

fn trust(windows: &'static [&'static str]) -> ServiceTrust {
    ServiceTrust::for_labels(windows.iter().copied())
}

/// Build and install the services, then publish the licence client in `client_slot`.
///
/// # Errors
///
/// The services could not be built or installed, a client was already published, or a required
/// part could not be built (the rest is installed in that case).
pub fn start_licensed_host<U: Any + Send + Sync>(
    app: &AppHandle<Wry>,
    spec: &LicensedHostSpec,
    legal: impl FnOnce(&AppHandle<Wry>) -> Result<LegalReceiptService, String>,
    settings: impl FnOnce(&AppHandle<Wry>) -> Result<SettingsHostService, String>,
    update: impl FnOnce(&AppHandle<Wry>, &LicenseClient) -> Result<U, String>,
    client_slot: &OnceLock<LicenseClient>,
) -> Result<(), String> {
    let mut builder = HostServices::builder().logs(trust(spec.logs_windows));
    let mut failure: Option<String> = None;

    match legal(app) {
        Ok(service) => {
            builder = builder.legal(trust(spec.legal_windows), service);
        }
        Err(error) => {
            eprintln!("[legal] native receipt unavailable: {error}");
            failure.get_or_insert(error);
        }
    }
    match settings(app) {
        Ok(service) => {
            builder = builder.settings(service, trust(spec.settings_windows));
        }
        Err(error) => {
            eprintln!("[onboarding] wizard settings unavailable: {error}");
            failure.get_or_insert(error);
        }
    }

    match app.path().app_local_data_dir() {
        Ok(dir) => {
            let probation =
                rightkit_app_update::BootProbation::new(dir.join(spec.boot_probation_file));
            builder = builder.app_update(
                trust(spec.update_windows),
                AppUpdateHostService::new(probation),
            );
        }
        Err(error) => eprintln!("[update] boot probation unavailable: {error}"),
    }

    let client = match build_license_client(app, &spec.license) {
        Ok(client) => {
            builder = builder.license_client(trust(spec.license_windows), client.clone());
            match update(app, &client) {
                Ok(host) => {
                    builder = builder.update(trust(spec.update_windows), host);
                }
                Err(error) => eprintln!("[update] native updater unavailable: {error}"),
            }
            Some(client)
        }
        Err(error) => {
            failure.get_or_insert(error);
            None
        }
    };

    let services = builder
        .build()
        .map_err(|error| format!("host services are invalid: {error:?}"))?;
    services
        .install(app)
        .map_err(|error| format!("host services could not install: {error:?}"))?;
    if let Some(client) = client {
        client_slot
            .set(client)
            .map_err(|_| "licence client is already installed".to_string())?;
    }
    failure.map_or(Ok(()), Err)
}
