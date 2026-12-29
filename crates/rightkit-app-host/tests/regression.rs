//! Behavioral regression tests for `rightkit-app-host`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_app_host::qa_home::validate_fixture_home;
use rightkit_app_host::{
    AppHost, DEFAULT_PROFILES_DIR, NeutralHost, host, install, published_state, setting_bool,
    settings, state_directory, state_root,
};
use serde_json::{Value, json};

static ENV_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rightkit-app-host-reg-{}-{}-{id}",
            std::process::id(),
            label
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct EnvGuard {
    key: String,
    previous: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &str, value: impl AsRef<OsStr>) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
        unsafe { std::env::set_var(key, value) };
        Self {
            key: key.to_string(),
            previous,
        }
    }

    fn remove(key: &str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
        unsafe { std::env::remove_var(key) };
        Self {
            key: key.to_string(),
            previous,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => {
                // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
                unsafe { std::env::set_var(&self.key, value) };
            }
            None => {
                // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
                unsafe { std::env::remove_var(&self.key) };
            }
        }
    }
}

#[test]
fn neutral_host_provides_safe_empty_defaults() {
    assert_eq!(DEFAULT_PROFILES_DIR, "ClaudeProfiles");
    let neutral = NeutralHost;
    assert_eq!(neutral.state_root(), None);
    assert_eq!(neutral.product_name(), "RightKit");
    assert_eq!(neutral.settings(), Value::Null);
    assert_eq!(neutral.published_state(), None);
}

#[test]
fn install_is_write_once_and_wires_all_host_accessors() {
    // This is the sole test in the binary that touches the global HOST OnceLock.
    struct TestHost {
        root: PathBuf,
    }

    impl AppHost for TestHost {
        fn state_root(&self) -> Option<PathBuf> {
            Some(self.root.clone())
        }

        fn product_name(&self) -> &str {
            "RegressionApp"
        }

        fn settings(&self) -> Value {
            json!({
                "enabled": true,
                "disabled": false,
                "not_a_bool": "yes"
            })
        }

        fn published_state(&self) -> Option<Value> {
            Some(json!({ "ready": true }))
        }
    }

    let expected_root = std::env::temp_dir().join("rightkit-app-host-installed-state");
    assert!(install(Box::new(TestHost {
        root: expected_root.clone(),
    })));
    // Second install must fail and leave the first host intact.
    assert!(!install(Box::new(NeutralHost)));

    assert_eq!(host().product_name(), "RegressionApp");
    assert_eq!(state_root(), Some(expected_root.clone()));
    assert_eq!(state_directory().expect("state dir"), expected_root);
    assert_eq!(published_state(), Some(json!({ "ready": true })));
    assert_eq!(settings().get("enabled"), Some(&Value::Bool(true)));

    assert!(setting_bool("enabled", false));
    assert!(!setting_bool("disabled", true));
    // Absent or non-boolean switches fall back to the caller-supplied default.
    assert!(setting_bool("missing_key", true));
    assert!(!setting_bool("missing_key", false));
    assert!(setting_bool("not_a_bool", true));
    assert!(!setting_bool("not_a_bool", false));
}

#[test]
fn validate_fixture_home_handles_unset_empty_relative_missing_file_and_root() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const VAR: &str = "RIGHTKIT_APP_HOST_REG_QA_BASIC";

    // Unset -> Ok(None).
    let _unset = EnvGuard::remove(VAR);
    assert_eq!(validate_fixture_home(VAR), Ok(None));
    drop(_unset);

    // Empty -> Ok(None).
    let _empty = EnvGuard::set(VAR, "");
    assert_eq!(validate_fixture_home(VAR), Ok(None));
    drop(_empty);

    // Relative path -> Err.
    let _rel = EnvGuard::set(VAR, "relative/fixture-home");
    let err = validate_fixture_home(VAR).expect_err("relative path must fail");
    assert!(
        err.contains("not an absolute path"),
        "unexpected err: {err}"
    );
    drop(_rel);

    // Missing absolute path -> Err.
    let dir = TempDir::new("basic");
    let missing = dir.path.join("does-not-exist");
    let _miss = EnvGuard::set(VAR, &missing);
    let err = validate_fixture_home(VAR).expect_err("missing path must fail");
    assert!(err.contains("cannot be resolved"), "unexpected err: {err}");
    drop(_miss);

    // Regular file (not a directory) -> Err.
    let file = dir.path.join("not-a-dir.txt");
    std::fs::write(&file, b"hi").expect("write file");
    let _file = EnvGuard::set(VAR, &file);
    let err = validate_fixture_home(VAR).expect_err("file path must fail");
    assert!(err.contains("not a folder"), "unexpected err: {err}");
    drop(_file);

    // Filesystem root -> Err.
    let root = dir
        .path
        .ancestors()
        .last()
        .expect("path has root")
        .to_path_buf();
    let _root = EnvGuard::set(VAR, &root);
    let err = validate_fixture_home(VAR).expect_err("filesystem root must fail");
    assert!(err.contains("filesystem root"), "unexpected err: {err}");
}

#[test]
fn validate_fixture_home_rejects_account_home_and_app_folders_but_accepts_isolated_dir() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const VAR: &str = "RIGHTKIT_APP_HOST_REG_QA_HOME";

    let sandbox = TempDir::new("home-boundary");
    let fake_home = sandbox.path.join("account-home");
    let library_sub = fake_home.join("Library").join("Application Support");
    let appdata_sub = fake_home.join("AppData").join("Local");
    let isolated = sandbox.path.join("isolated-fixture");
    std::fs::create_dir_all(&library_sub).expect("create Library");
    std::fs::create_dir_all(&appdata_sub).expect("create AppData");
    std::fs::create_dir_all(&isolated).expect("create isolated fixture");

    let _home = EnvGuard::set("HOME", &fake_home);
    let _userprofile = EnvGuard::set("USERPROFILE", &fake_home);

    // The account's own home is refused. It comes from the account record, not from HOME, which a
    // launcher may point at the fixture.
    #[cfg(unix)]
    {
        let account = rightkit_fs::app_dirs::account_home().expect("account home");
        let _g = EnvGuard::set(VAR, &account);
        let err = validate_fixture_home(VAR).expect_err("account home must be rejected");
        assert!(err.contains("account's own home"), "unexpected err: {err}");
    }

    // Inside Library is refused.
    let _g = EnvGuard::set(VAR, &library_sub);
    let err = validate_fixture_home(VAR).expect_err("Library subfolder must be rejected");
    assert!(err.contains("account's own home"), "unexpected err: {err}");
    drop(_g);

    // Inside AppData is refused.
    let _g = EnvGuard::set(VAR, &appdata_sub);
    let err = validate_fixture_home(VAR).expect_err("AppData subfolder must be rejected");
    assert!(err.contains("account's own home"), "unexpected err: {err}");
    drop(_g);

    // An isolated sibling folder is accepted.
    let _g = EnvGuard::set(VAR, &isolated);
    assert_eq!(validate_fixture_home(VAR), Ok(Some(isolated.clone())));
    drop(_g);

    // A launcher that rewrites HOME/USERPROFILE to the fixture itself is still accepted.
    let _home_rewritten = EnvGuard::set("HOME", &isolated);
    let _up_rewritten = EnvGuard::set("USERPROFILE", &isolated);
    let _g = EnvGuard::set(VAR, &isolated);
    assert_eq!(validate_fixture_home(VAR), Ok(Some(isolated)));
}
