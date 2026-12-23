//! The made-up host every test of this crate runs under.

use rightkit_ingest_protocol::host::{CloudNames, IngestHostConfig, IngestText, LicenceNames};

/// Made-up names for the engine's unit tests: no product, no real credential or zone.
const TEST_HOST: IngestHostConfig = IngestHostConfig {
    product: "Test Host",
    data_folder: "rightkit-test-host",
    engine_name: "rightkit-test-engine",
    engine_version: "0.0.0-test",
    app_version: "0.0.0-test",
    app_binary: "rightkit-test-host",
    browser_marker: ".rightkit-test-browser",
    user_agent: "RightkitTestHost/0.1",
    tls_client_env: "RIGHTKIT_TEST_TLS_CLIENT",
    licence: LicenceNames {
        app_key: "rightkit-test-host",
        host: "licence.test.invalid",
        credential_service: "rightkit-test-host",
        device_account: "device-id",
        entitlements_arg: "--rightkit-test-entitlements",
    },
    cloud: CloudNames {
        container: "iCloud.test.invalid.rightkit",
        zone: "RightkitTestSync",
        subscription: "rightkit.test.sync.v1",
        settings_file: "sync-settings.json",
        requests_extras_key: "rightkit.test.requests",
        default_device_name: "Rightkit Test Device",
    },
    text: IngestText::FIELD_NAMES,
};

/// Install the test host. The first install wins for the whole test program; every test
/// that reads a host name calls this first, because the host is never guessed.
pub(crate) fn install_test_host() {
    rightkit_ingest_protocol::host::install(TEST_HOST).expect("test host config");
}
