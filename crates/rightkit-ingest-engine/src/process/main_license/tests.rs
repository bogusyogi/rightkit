use super::*;

/// With no desktop app beside the engine, the entitlement is Free. The test binary sits in its
/// build folder, where no app named by the test host is installed, so nothing is launched.
#[test]
fn without_a_desktop_app_beside_the_engine_the_entitlement_is_free() {
    crate::test_host::install_test_host();
    let entitlements = load_verified_entitlements();
    assert!(matches!(entitlements.tier, LicenseTier::Free));
}
