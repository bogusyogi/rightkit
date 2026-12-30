use super::*;

#[test]
fn app_identity_miss_keeps_attempted_pid_and_broad_compatibility_label() {
    let miss = FocusPinMiss::NoAppIdentity {
        attempted_pid: 2359,
        cause: RunningApplicationIdentityMiss::NotFound,
    };
    assert_eq!(miss.label(), "no_app_identity");
    assert_eq!(miss.detail_label(), "running_app_not_found");
    assert_eq!(miss.attempted_pid(), Some(2359));
}
