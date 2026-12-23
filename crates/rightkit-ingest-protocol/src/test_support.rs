//! Fixtures shared by the crate's unit tests. Every test installs this one host config, so the
//! process-wide host (the first install wins) is the same in every test of the binary.

use crate::host::{CloudNames, IngestHostConfig, LicenceNames};
use std::path::PathBuf;
use std::sync::OnceLock;

pub(crate) fn host_config() -> IngestHostConfig {
    IngestHostConfig {
        product: "Test Product",
        data_folder: "TestProduct",
        engine_name: "test-engine",
        engine_version: "0.0.0-test",
        app_version: "0.0.0-test",
        app_binary: "test-product",
        browser_marker: "browser.marker",
        user_agent: "test-agent/0",
        tls_client_env: "TEST_TLS_CLIENT_PATH",
        licence: LicenceNames {
            app_key: "test-app-key",
            host: "licence.test.invalid",
            credential_service: "test-credential-service",
            device_account: "test-device-account",
            entitlements_arg: "--test-entitlements",
        },
        cloud: CloudNames {
            container: "iCloud.test.container",
            zone: "TestZone",
            subscription: "test-subscription",
            settings_file: "sync-settings.json",
            requests_extras_key: "test-requests",
            default_device_name: "Test Device",
        },
    }
}

/// This test process's own folder. Every folder the crate resolves stays under it.
pub(crate) fn test_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("ingest-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the test folder is made");
        crate::isolate_user_folders(&root);
        root
    })
    .clone()
}

/// Install the fixture config, as every process does first, in the test's own folder.
pub(crate) fn install_host() {
    test_root();
    crate::host::install(host_config()).expect("the fixture host config is valid");
}
