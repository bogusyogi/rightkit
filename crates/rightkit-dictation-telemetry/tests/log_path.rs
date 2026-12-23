//! Where the telemetry log goes. The data root is set once per process, so this has its own binary.

use rightkit_dictation_telemetry::telemetry::log_path;

const TEST_APP_DATA_DIR_NAME: &str = "RightKitDictationTest";

#[test]
fn telemetry_log_path_is_installed_user_app_data_source() {
    let root = std::env::temp_dir()
        .join(format!(
            "rightkit-telemetry-log-path-{}",
            std::process::id()
        ))
        .join(TEST_APP_DATA_DIR_NAME);
    assert!(rightkit_dictation_core::app_paths::set_app_data_root(
        root.clone()
    ));
    let path = log_path();
    assert_eq!(
        path.file_name().and_then(|name| name.to_str()),
        Some("events.jsonl")
    );
    assert_eq!(
        path.parent()
            .and_then(std::path::Path::file_name)
            .and_then(|name| name.to_str()),
        Some(TEST_APP_DATA_DIR_NAME)
    );
    assert_eq!(path.parent(), Some(root.as_path()));
}
