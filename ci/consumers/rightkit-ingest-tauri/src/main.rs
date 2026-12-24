//! Offline proof for `rightkit-ingest-tauri` 0.1.0: the public API only.

use rightkit_ingest_protocol::host::{
    host, CloudNames, HostConfigError, IngestHostConfig, IngestText, LicenceNames,
};
use rightkit_ingest_tauri::shell_config::{self, ShellConfig, WindowSurface};
use rightkit_roots::mode::AppId;

fn config() -> IngestHostConfig {
    IngestHostConfig {
        product: "Example",
        data_folder: "Example",
        engine_name: "example-engine",
        engine_version: "1.0.0",
        app_version: "1.0.0",
        app_binary: "example",
        browser_marker: ".example-browser",
        user_agent: "Example/1.0",
        tls_client_env: "EXAMPLE_TLS_CLIENT",
        licence: LicenceNames {
            app_key: "example",
            host: "example.test",
            credential_service: "Example",
            device_account: "device-id",
            entitlements_arg: "--example-entitlements",
        },
        cloud: CloudNames {
            container: "iCloud.test.example",
            zone: "ExampleSync",
            subscription: "example.sync.v1",
            settings_file: "sync.json",
            requests_extras_key: "example.requests",
            default_device_name: "Example Mac",
        },
        text: IngestText::FIELD_NAMES,
    }
}

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

const SURFACES: &[WindowSurface] = &[WindowSurface {
    id: "app",
    width: 1200.0,
    height: 760.0,
}];

fn shell() -> ShellConfig {
    ShellConfig {
        host: config(),
        app_id: AppId::with_dir("example", "Example"),
        instance_id: "example",
        surfaces: SURFACES,
        fallback_surface: "app",
        log_family: "example",
        api_host: "example.test",
        api_user_agent: "Example/app",
        update_app_header: "X-Example-App",
        legal_manifest: "{}",
        legal_contract: "{}",
        legal_namespace: "example",
        engine_binary: "example-engine",
        cloudkit_helper_bundle: "ExampleCloudKitHelper.app",
        apple_credential_helper: "ExampleAppleCredentials",
        apple_team_id: "TEAMID0000",
        sync_consent_marker: "example.apple-sync.v1",
    }
}

fn main() {
    let (folders, files) =
        rightkit_ingest_tauri::contract::work_paths(std::path::Path::new("data"));
    check(
        folders.len() == 1 && files.len() == 2,
        "the work paths are one library folder and the two queue files",
    );
    let mut unnamed = shell();
    unnamed.instance_id = "";
    check(
        shell_config::install(unnamed) == Err(HostConfigError::EmptyName("instance_id")),
        "an empty instance id is refused",
    );
    let mut nested = shell();
    nested.engine_binary = "bin/example-engine";
    check(
        shell_config::install(nested) == Err(HostConfigError::NotAFileName("engine_binary")),
        "an engine name with a separator is refused",
    );
    check(
        shell_config::install(shell()) == Ok(()),
        "a complete shell installs",
    );
    check(
        shell_config::config().log_family == "example",
        "the installed shell is read back",
    );
    check(
        host().product == "Example",
        "the shell installs the host names",
    );
}
