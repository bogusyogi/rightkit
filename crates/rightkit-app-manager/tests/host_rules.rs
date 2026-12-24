//! The startup sources of this system, and an installed app's leftovers part by part.

use rightkit_app_manager::apps::startup_items::read_system_startup_items;

#[cfg(windows)]
#[test]
fn windows_reads_the_registry_and_never_asks_for_a_home() {
    read_system_startup_items(|| unreachable!("no home folder is read on Windows"));
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn other_unix_systems_ask_for_the_home() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ASKED: AtomicBool = AtomicBool::new(false);
    read_system_startup_items(|| {
        ASKED.store(true, Ordering::SeqCst);
        std::env::temp_dir()
    });
    assert!(ASKED.load(Ordering::SeqCst));
}

#[cfg(target_os = "macos")]
#[test]
fn the_launch_agents_of_the_answered_home_are_listed() {
    fn home() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rk-startup-{}", std::process::id()))
    }
    let agents = home().join("Library/LaunchAgents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("agent.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>rightkit.test.agent</string>
<key>RunAtLoad</key><true/>
</dict></plist>
"#,
    )
    .unwrap();
    let report = read_system_startup_items(home);
    let _ = std::fs::remove_dir_all(home());
    assert!(
        report
            .rows
            .iter()
            .any(|row| row.name == "rightkit.test.agent")
    );
}

#[cfg(windows)]
mod leftover_parts_tests {
    use std::sync::Mutex;

    use rightkit_app_manager::apps::registry::NoRegistry;
    use rightkit_app_manager::apps_windows::leftovers::ScanRegistry;
    use rightkit_app_manager::apps_windows::pages::leftover_parts;
    use rightkit_app_manager::apps_windows::{AppEntry, Installed};

    const PATH: &str = r"HKCU\rightkit-test-no-such-app";

    fn installed() -> Installed {
        Installed {
            entry: AppEntry {
                name: "RightKitTestNoSuchApp".into(),
                path: PATH.into(),
                bundle_id: None,
                version: None,
                size_bytes: 1,
                last_used: None,
                running: false,
                protected: None,
            },
            uninstall: None,
            key_name: "rightkit-test-no-such-app".into(),
            publisher: None,
            folder: None,
            icon_source: None,
            run_folder: None,
        }
    }

    fn sources(app: &[Installed], path: &str) -> (Result<(), String>, Vec<String>) {
        let registry = ScanRegistry {
            registry: &NoRegistry,
            registry_kind: "Registry",
        };
        let seen = Mutex::new(Vec::new());
        let result = leftover_parts(app, path, &registry, "gone", &|part| {
            seen.lock().unwrap().push(part.source)
        });
        (result, seen.into_inner().unwrap())
    }

    #[test]
    fn a_path_no_installed_app_has_is_refused_with_nothing_reported() {
        let (result, seen) = sources(&[installed()], r"HKCU\another");
        assert_eq!(result, Err("gone".to_string()));
        assert!(seen.is_empty());
    }

    #[test]
    fn the_apps_own_part_comes_first() {
        let (result, seen) = sources(&[installed()], PATH);
        assert_eq!(result, Ok(()));
        assert_eq!(seen.first().map(String::as_str), Some("bundle"));
    }
}
