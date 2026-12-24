//! What the updater's provider sends where: a patch carries no licence header, anything outside
//! the configured hosts and path gets nothing, and an update needs a licence.

use std::sync::Arc;

use rightkit_license::{
    DeviceIdError, DeviceIdSource, LicenseRevision, LicenseSetup, UpdateBinding, UpdateRoute,
};
use tauri::Url;

use super::*;

struct FixedDevice;

impl DeviceIdSource for FixedDevice {
    fn device_id(&self) -> Result<String, DeviceIdError> {
        Ok("device".into())
    }

    fn device_id_hash(&self) -> Result<String, DeviceIdError> {
        Ok("0".repeat(64))
    }
}

#[test]
fn a_patch_carries_no_licence_header_and_an_update_needs_a_licence() {
    let config = update_auth_config(&UpdateConfig {
        product: "mailright",
    })
    .expect("a product the suite contract lists");
    let host = rightkit_license::suite_api::artifact_hosts("mailright").expect("listed")[0];
    let client = LicenseClient::new(LicenseSetup::Disabled, Arc::new(FixedDevice))
        .expect("a disabled client");
    let provider = UpdateAuthProvider::new(&client, config);
    let url = |text: &str| Url::parse(text).unwrap();
    let artifact = url(&format!("https://{host}/mailright/installers/setup.exe"));
    let patch = UpdateBinding {
        revision: LicenseRevision::none(),
        route: UpdateRoute::Public,
        release_id: "0.1.1".into(),
        staged: None,
    };

    let headers = provider.authorize(&patch, &artifact).expect("public route");
    assert!(headers.is_empty());
    let elsewhere = url("https://evil.example/mailright/x");
    assert_eq!(
        provider.authorize(&patch, &elsewhere).unwrap_err(),
        UpdateAuthError::HostNotAllowed
    );
    let other_app = url(&format!("https://{host}/otherapp/setup.exe"));
    assert_eq!(
        provider.authorize(&patch, &other_app).unwrap_err(),
        UpdateAuthError::PathNotAllowed
    );

    let private = UpdateBinding {
        route: UpdateRoute::Private,
        ..patch
    };
    assert!(provider.authorize(&private, &artifact).is_err());
}

#[test]
fn a_product_the_suite_contract_does_not_list_has_no_update_hosts() {
    assert!(update_auth_config(&UpdateConfig {
        product: "examplemail",
    })
    .is_err());
}
