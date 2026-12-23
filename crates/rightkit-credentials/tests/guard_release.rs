//! An environment guard refuses every operation. This is the only test of this binary, so its
//! environment change races with nothing.

use rightkit_credentials::{Config, Error, GuardMode, Namespace, Store};

#[test]
fn a_deny_guard_refuses_every_operation_without_touching_the_os_store() {
    let guard = format!("RK_SECRETS_TEST_DENY_PROFILE_{}", std::process::id());
    std::env::set_var(&guard, "1");
    let store = Store::open(
        Config::new(Namespace::new("dev.rightkit.secrets.test.guard-profile").unwrap())
            .guard_env(&guard)
            .guard_mode(GuardMode::Deny),
    );
    assert!(store.guard_active());
    assert!(matches!(store.get("x"), Err(Error::Guarded { .. })));
    assert!(matches!(
        store.set_str("x", "v"),
        Err(Error::Guarded { .. })
    ));
    std::env::remove_var(&guard);
}
