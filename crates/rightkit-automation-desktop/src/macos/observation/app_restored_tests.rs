use super::*;

#[test]
fn running_application_identity_miss_labels_are_specific_and_content_free() {
    assert_eq!(
        RunningApplicationIdentityMiss::InvalidPid.label(),
        "invalid_pid"
    );
    assert_eq!(
        RunningApplicationIdentityMiss::NotFound.label(),
        "running_app_not_found"
    );
    assert_eq!(
        RunningApplicationIdentityMiss::Terminated.label(),
        "running_app_terminated"
    );
    assert_eq!(
        RunningApplicationIdentityMiss::MissingBundleIdentifier.label(),
        "missing_bundle_identifier"
    );
    assert_eq!(
        RunningApplicationIdentityMiss::MissingBundleUrl.label(),
        "missing_bundle_url"
    );
    assert_eq!(
        RunningApplicationIdentityMiss::MissingBundlePath.label(),
        "missing_bundle_path"
    );
}
