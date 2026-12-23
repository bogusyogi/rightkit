//! The engine's structured logging writes JSONL to `<app_data>/logs/<engine name>.*.jsonl` and
//! nothing else. One test per file: the tracing subscriber is process-global.

use rightkit_ingest_engine::logging;
use rightkit_ingest_protocol::host::{
    install, CloudNames, IngestHostConfig, IngestText, LicenceNames,
};

/// Made-up names: no product, no real credential or zone.
const ENGINE_NAME: &str = "rightkit-test-engine";

const TEST_HOST: IngestHostConfig = IngestHostConfig {
    product: "Test Host",
    data_folder: "rightkit-test-host",
    engine_name: ENGINE_NAME,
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

#[test]
fn engine_log_lines_land_in_the_daily_jsonl_file() {
    install(TEST_HOST).expect("test host config");
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    assert!(root.is_absolute());

    // `init_quiet` fixes the file filter at warn and ignores RUST_LOG, so the probe below is
    // recorded whatever the environment says.
    let guard = logging::init_quiet(root).expect("logging init");
    tracing::warn!(target: "rightkit_ingest_engine::it", marker = "issue-96", "structured log probe");
    // Dropping the guard flushes the writer thread.
    drop(guard);

    let logs = logging::logs_dir(root).expect("logs dir");
    assert_eq!(logs, root.join("logs"));
    let files: Vec<_> = std::fs::read_dir(&logs)
        .expect("read logs dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(ENGINE_NAME) && n.ends_with(".jsonl"))
        })
        .collect();
    assert_eq!(
        files.len(),
        1,
        "expected one daily log file, found {files:?}"
    );

    let text = std::fs::read_to_string(&files[0]).expect("read log file");
    let probe = text
        .lines()
        .find(|line| line.contains("structured log probe"))
        .unwrap_or_else(|| panic!("probe line missing from log file:\n{text}"));
    let json: serde_json::Value = serde_json::from_str(probe).expect("each log line is JSON");
    assert!(json.is_object());
    assert!(
        probe.contains("issue-96"),
        "structured field was dropped: {probe}"
    );
}
