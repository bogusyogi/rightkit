//! The gate for tests that use a real per-user store (AppContainer profiles).
//!
//! Such a store cannot be pointed at a temporary copy, so these tests run only on CI
//! (`GITHUB_ACTIONS=true`) or with `RIGHTKIT_TEST_REAL_USER_STORES=1`.
#![allow(dead_code)]

/// The opt-in variable, one name for the whole repository.
pub const OPT_IN: &str = "RIGHTKIT_TEST_REAL_USER_STORES";

/// Whether `test` may use the real user's stores in this run. Prints the reason when it may not.
pub fn real_user_stores_allowed(test: &str) -> bool {
    let is = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
    if is("GITHUB_ACTIONS", "true") || is(OPT_IN, "1") {
        return true;
    }
    println!(
        "skipped {test}: it writes to the real user's AppContainer profiles; it runs only on CI \
         (GITHUB_ACTIONS=true) or with {OPT_IN}=1"
    );
    false
}

/// Deletes an AppContainer profile this test registered, however the test ends.
pub struct ProfileCleanup(String);

impl ProfileCleanup {
    /// Takes the name while the granted folders still exist.
    pub fn of(policy: &rightkit_sandbox::SandboxPolicy) -> Self {
        let profile = rightkit_sandbox::AppContainerProfile::for_policy(policy)
            .expect("the profile of the test's policy");
        Self::named(profile.name())
    }

    pub fn named(name: &str) -> Self {
        assert!(
            name.starts_with("rightkit.sandbox."),
            "a test may only delete sandbox profiles, not `{name}`"
        );
        Self(name.to_string())
    }
}

impl Drop for ProfileCleanup {
    fn drop(&mut self) {
        #[link(name = "userenv")]
        unsafe extern "system" {
            fn DeleteAppContainerProfile(name: *const u16) -> i32;
        }
        let name: Vec<u16> = self.0.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { DeleteAppContainerProfile(name.as_ptr()) };
    }
}
