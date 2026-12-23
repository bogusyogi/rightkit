//! Offline proof for `rightkit-ingest-engine` 0.1.0: the public API only.

use rightkit_ingest_engine::cloud_sync_settings::SyncSettings;
use rightkit_ingest_protocol::host::{
    install, CloudNames, IngestHostConfig, IngestText, LicenceNames,
};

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

fn main() {
    check(install(config()) == Ok(()), "a complete host installs");
    let dir = std::env::temp_dir().join(format!("ingest-engine-consumer-{}", std::process::id()));
    let first = SyncSettings::load(&dir);
    let named = dir.join("sync.json").is_file();
    let second = SyncSettings::load(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    check(!first.enabled, "sync is off until the user turns it on");
    check(named, "the settings file has the host's name");
    check(
        first.device_id == second.device_id,
        "the device id survives a reload",
    );
}
