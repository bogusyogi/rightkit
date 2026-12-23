//! The engine process the engine's own tests start: [`engine_main`] under a neutral host identity,
//! the same one call an app's engine binary makes. The names belong to no product.
//!
//! `tests/engine_protocol.rs` runs this program as a real child process. `cargo test` builds it
//! into `target/<profile>/examples/`, where the test finds it.

use rightkit_ingest_engine::engine_main;
use rightkit_ingest_protocol::host::{CloudNames, IngestHostConfig, LicenceNames};
use rightkit_speech_client::HostRole;

/// Must equal `ENGINE_NAME` in `tests/engine_protocol.rs`, which checks the `hello` frame.
const HOST: IngestHostConfig = IngestHostConfig {
    product: "Test Host",
    data_folder: "rightkit-test-host",
    engine_name: "rightkit-test-engine",
    engine_version: env!("CARGO_PKG_VERSION"),
    app_version: env!("CARGO_PKG_VERSION"),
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
};

fn main() {
    engine_main(HOST, HostRole::Neutral);
}
