//! The made-up configuration every test of this crate runs under.

use std::sync::Once;

use rightkit_ingest_protocol::host::{CloudNames, IngestHostConfig, IngestText, LicenceNames};
use rightkit_roots::mode::AppId;

use crate::shell_config::{install, ShellConfig, WindowSurface};

/// Made-up names for a test process: nothing here is a real app's name or host.
pub(crate) fn test_config() -> ShellConfig {
    ShellConfig {
        host: IngestHostConfig {
            product: "Ingest Test",
            data_folder: "ingest-test",
            engine_name: "ingest-test-engine",
            engine_version: "0.0.0-test",
            app_version: "0.0.0-test",
            app_binary: "ingest-test",
            browser_marker: "ingest-test-profile",
            user_agent: "ingest-test/0",
            tls_client_env: "INGEST_TEST_TLS",
            licence: LicenceNames {
                app_key: "ingest-test-key",
                host: "licence.ingest-test.invalid",
                credential_service: "ingest-test-licence",
                device_account: "ingest-test-device",
                entitlements_arg: "--ingest-test-entitlements",
            },
            cloud: CloudNames {
                container: "iCloud.ingest-test",
                zone: "IngestTestZone",
                subscription: "ingest-test-subscription",
                settings_file: "icloud-sync.json",
                requests_extras_key: "ingestTestExtras",
                default_device_name: "Test Mac",
            },
            text: IngestText::FIELD_NAMES,
        },
        app_id: AppId::new("ingest-test"),
        instance_id: "ingest-test-instance",
        surfaces: &[WindowSurface {
            id: "main",
            width: 800.0,
            height: 600.0,
        }],
        fallback_surface: "main",
        log_family: "ingest-test",
        api_host: "api.ingest-test.invalid",
        api_user_agent: "ingest-test-client/0",
        update_app_header: "x-ingest-test-app",
        legal_manifest: "{}",
        legal_contract: "{}",
        legal_namespace: "ingest-test-legal",
        engine_binary: "ingest-test-engine",
        cloudkit_helper_bundle: "IngestTestCloudKit",
        apple_credential_helper: "IngestTestCredentials",
        apple_team_id: "TESTTEAM00",
        sync_consent_marker: "ingest-test-sync",
    }
}

/// Isolates this test process's user folders under a temporary root and installs
/// the made-up config. Every test that reads the config calls this first; the
/// first call does the work and the rest see it done.
pub(crate) fn install_for_tests() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Not removed afterwards: no safe end-of-process hook exists, so the folder stays under temp.
        let root = std::env::temp_dir().join(format!("ingest-test-{}", std::process::id()));
        rightkit_ingest_protocol::isolate_user_folders(&root);
        install(test_config()).expect("the test config installs");
    });
}
