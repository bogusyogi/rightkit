//! The library here is compiled as a shipped app compiles it, without `cfg(test)`. `entry_path`
//! only derives a path, so nothing is written.
#![cfg(all(unix, not(feature = "host-env")))]

use std::path::PathBuf;

use rightkit_autostart::autostart::{entry_path, AutostartOptions, AutostartSpec};

#[test]
fn a_shipped_app_ignores_rightkit_shell_home() {
    std::env::set_var("RIGHTKIT_SHELL_HOME", "/nonexistent/redirected");
    std::env::set_var("HOME", "/nonexistent/home");
    std::env::remove_var("XDG_CONFIG_HOME");
    let spec = AutostartSpec {
        app_id: "com.example.shipped".into(),
        app_name: "Demo".into(),
        executable: PathBuf::from("/opt/demo/demo"),
        options: AutostartOptions::default(),
        legacy_plugin_name: None,
    };
    let entry = entry_path(&spec).expect("unix has a login entry file");
    assert!(
        entry.starts_with("/nonexistent/home"),
        "the variable moved the login entry to {}",
        entry.display()
    );
}
