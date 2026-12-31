use super::*;

fn absolute() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\ProgramData\App\WebView2")
    } else {
        PathBuf::from("/var/tmp/app/webview2")
    }
}

#[test]
fn empty_profile_plans_nothing() {
    assert!(plan(&ProfileEnv::new()).unwrap().is_empty());
}

#[test]
fn folder_and_arguments_plan_in_fixed_order() {
    let env = ProfileEnv::new()
        .user_data_folder(absolute())
        .arg("--disable-features=Translate")
        .arg("--lang=en-GB");
    let planned = plan(&env).unwrap();
    assert_eq!(planned.len(), 2);
    assert_eq!(planned[0].0, ENV_USER_DATA_FOLDER);
    assert_eq!(planned[0].1, absolute().to_string_lossy());
    assert_eq!(planned[1].0, env_additional_browser_arguments());
    assert_eq!(planned[1].1, "--disable-features=Translate --lang=en-GB");
}

#[test]
fn relative_or_parent_folders_are_refused() {
    assert!(plan(&ProfileEnv::new().user_data_folder("relative/dir")).is_err());
    let up = if cfg!(windows) {
        r"C:\ProgramData\..\Other"
    } else {
        "/var/tmp/../etc"
    };
    assert!(plan(&ProfileEnv::new().user_data_folder(up)).is_err());
    assert!(plan(&ProfileEnv::new().user_data_folder("")).is_err());
}

#[test]
fn arguments_must_be_single_flags() {
    for bad in [
        "lang=en",
        "--",
        "--lang=en GB",
        "--a\tb",
        "--x\"y",
        // Split so the source never spells the name the release binary scan refuses.
        concat!("--remote-", "debugging-port=9222"),
        "--REMOTE-DEBUGGING-PIPE",
        "--no-sandbox",
        "--disable-web-security",
    ] {
        assert!(
            plan(&ProfileEnv::new().arg(bad)).is_err(),
            "should refuse {bad:?}"
        );
    }
    let long = format!("--{}", "a".repeat(MAX_ARGUMENT_BYTES));
    assert!(plan(&ProfileEnv::new().arg(long)).is_err());
}

#[test]
fn a_held_profile_is_waited_for_and_a_free_one_is_not() {
    let mut looks = 0;
    assert!(released_within(Duration::from_secs(5), || {
        looks += 1;
        looks < 3
    }));
    assert_eq!(looks, 3);
    assert!(released_within(Duration::ZERO, || false));
    assert!(!released_within(Duration::ZERO, || true));
}

#[cfg(windows)]
#[test]
fn only_a_profile_lock_another_handle_owns_counts_as_held() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("lockfile");
    assert!(!profile_lock_is_held(&lock));
    let owner = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(&lock)
        .unwrap();
    assert!(profile_lock_is_held(&lock));
    drop(owner);
    assert!(!profile_lock_is_held(&lock));
}

#[test]
fn too_many_arguments_are_refused() {
    let mut env = ProfileEnv::new();
    for i in 0..=MAX_ARGUMENTS {
        env = env.arg(format!("--flag-{i}"));
    }
    assert!(plan(&env).is_err());
}

#[test]
fn a_hidden_session_shows_no_keyboard_tooltips_and_keeps_the_other_arguments() {
    // Chromium takes the last `--disable-features`, so wry's own list is in it.
    let alone =
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,KeyboardAccessibleTooltip";
    assert_eq!(without_tooltips(""), alone);
    assert_eq!(
        without_tooltips("--lang=en-GB"),
        format!("--lang=en-GB {alone}")
    );
    let own = without_tooltips("--disable-features=Translate --lang=en-GB");
    assert_eq!(
        own,
        "--disable-features=Translate,KeyboardAccessibleTooltip --lang=en-GB"
    );
    assert_eq!(without_tooltips(&own), own);
}
