//! Offline proof for `rightkit-ingest-protocol` 0.1.0: the public API only.

use rightkit_ingest_protocol::host::{
    host, install, CloudNames, HostConfigError, IngestHostConfig, IngestText, LicenceNames,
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
    let mut unnamed = config();
    unnamed.licence.credential_service = "";
    check(
        install(unnamed) == Err(HostConfigError::EmptyName("licence.credential_service")),
        "an empty credential service is refused",
    );
    let mut nested = config();
    nested.data_folder = "Example/nested";
    check(
        install(nested) == Err(HostConfigError::NotAFileName("data_folder")),
        "a data folder with a separator is refused",
    );
    check(install(config()) == Ok(()), "a complete host installs");
    check(
        host().engine_name == "example-engine",
        "the installed host is read back",
    );
}
