//! The host's questions to its licence owner: the Pro verdict, the signed token for a private
//! artifact lane, and the update-check and update-install headers. The host supplies its runtime
//! accessor, credential item names, header names, tiers and wording; every answer fails closed
//! when there is no runtime or no verified entitlement.

use std::collections::HashMap;

use rightkit_license::{
    install_update_headers_refreshing, update_check_header_pairs, update_check_headers_for_stored,
    verified_signed_token, UpdateCheckHeaderNames, UpdateLicense,
};

use super::license_runtime::LicenseRuntime;

/// One app's licence configuration.
#[derive(Clone, Copy)]
pub struct LicenseAccess {
    /// The installed runtime; `None` before installation.
    pub runtime: fn() -> Option<&'static LicenseRuntime>,
    /// Secure-storage service of the licence record.
    pub record_service: &'static str,
    /// Secure-storage account of the licence record.
    pub record_account: &'static str,
    /// The device identity read, made only after a record was found.
    pub device_id: fn() -> Result<String, String>,
    pub update_headers: UpdateCheckHeaderNames<'static>,
    /// Update tiers that install without an entitlement.
    pub free_tiers: &'static [&'static str],
    /// The error for a paid tier without a current signed entitlement.
    pub needs_pro: &'static str,
    /// The error for a paid tier when there is no runtime.
    pub unavailable: &'static str,
    /// The `(event, detail)` sink.
    pub log: fn(&str, &str),
}

impl LicenseAccess {
    /// The native Pro verdict, verified now. `false` without a runtime.
    pub fn has_pro(self) -> bool {
        (self.runtime)().is_some_and(|runtime| runtime.require_pro())
    }

    /// The signed entitlement token, only under a current Pro verdict. Never send it to a renderer.
    pub fn signed_entitlement_token(self) -> Option<String> {
        let runtime = (self.runtime)()?;
        verified_signed_token(runtime.require_pro(), runtime.native_source.as_ref())
    }

    fn read_update_license(self) -> Result<Option<UpdateLicense>, String> {
        rightkit_license::read_update_license(
            || {
                rightkit_credentials::keyring_store(self.record_service)?
                    .get_text(self.record_account)
            },
            self.device_id,
            self.log,
        )
    }

    /// The update-check headers as pairs; empty when no active licence can be read.
    pub async fn update_check_request_headers(self) -> Vec<(String, String)> {
        let license = tauri::async_runtime::spawn_blocking(move || self.read_update_license())
            .await
            .map_err(|error| format!("join secure_license_get: {error}"))
            .and_then(|read| read);
        update_check_header_pairs(license.ok().flatten(), self.update_headers)
    }

    /// The update-check headers for a command. The host authorizes its caller first.
    pub async fn license_update_headers(self) -> Result<Option<HashMap<String, String>>, String> {
        tauri::async_runtime::spawn_blocking(move || {
            update_check_headers_for_stored(|| self.read_update_license(), self.update_headers)
        })
        .await
        .map_err(|error| format!("join license_update_headers: {error}"))?
    }

    /// The install headers for `tier`: a paid tier refreshes, then needs a verified signed token.
    pub fn install_headers(self, tier: &str) -> Result<Option<HashMap<String, String>>, String> {
        install_update_headers_refreshing(
            tier,
            self.free_tiers,
            self.needs_pro,
            self.unavailable,
            self.runtime,
            |runtime| {
                if let Err(error) = runtime.client.refresh() {
                    (self.log)("license_refresh_failed", &error.to_string());
                }
            },
            || self.signed_entitlement_token(),
        )
    }

    /// [`Self::install_headers`] on the blocking pool. The host authorizes its caller first.
    pub async fn license_update_install_headers(
        self,
        tier: String,
    ) -> Result<Option<HashMap<String, String>>, String> {
        tauri::async_runtime::spawn_blocking(move || self.install_headers(&tier))
            .await
            .map_err(|error| format!("join license_update_install_headers: {error}"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> LicenseAccess {
        LicenseAccess {
            runtime: || None,
            record_service: "test.license",
            record_account: "activation",
            device_id: || Err("no device".to_string()),
            update_headers: UpdateCheckHeaderNames {
                app_header: "X-Test-App",
                app_value: "test",
                device_header: "X-Test-Device",
            },
            free_tiers: &["patch"],
            needs_pro: "needs pro",
            unavailable: "unavailable",
            log: |_, _| {},
        }
    }

    #[test]
    fn no_runtime_grants_nothing() {
        let access = access();
        assert!(!access.has_pro());
        assert_eq!(access.signed_entitlement_token(), None);
        assert_eq!(access.install_headers("patch"), Ok(None));
        assert_eq!(
            access.install_headers("minor"),
            Err("unavailable".to_string())
        );
    }
}
