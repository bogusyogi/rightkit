//! The service-name rule is the daemon's.

#[test]
fn service_name_rule_is_owned_here() {
    assert!(rightkit_daemon::valid_service_name("speech-1"));
    assert!(!rightkit_daemon::valid_service_name("Speech"));
    assert!(!rightkit_daemon::valid_service_name(""));
    assert!(rightkit_daemon::valid_service_name(
        &"a".repeat(rightkit_daemon::MAX_SERVICE_NAME_LEN)
    ));
    assert!(!rightkit_daemon::valid_service_name(
        &"a".repeat(rightkit_daemon::MAX_SERVICE_NAME_LEN + 1)
    ));
}
