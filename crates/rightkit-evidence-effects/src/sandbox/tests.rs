#![cfg(target_os = "macos")]

use super::*;

#[test]
fn deny_network_profile_wraps_command_and_authenticates() {
    let dir = std::env::temp_dir().join("rightkit-effects-sandbox-test");
    let auth = authenticate(
        "/bin/echo",
        &["hello".to_string()],
        "/tmp",
        SandboxMode::DenyNetwork,
        &dir,
    )
    .expect("sandbox-exec is present on macOS CI/dev hosts");
    assert!(auth.wrapped_executable.ends_with("sandbox-exec"));
    assert!(auth.wrapped_args.contains(&"/bin/echo".to_string()));
    assert!(auth.network);
    assert!(!auth.network_enabled);
}

#[test]
fn only_the_allow_network_profile_reports_network_enabled() {
    let root = std::env::temp_dir().join(format!(
        "rightkit-effects-sandbox-network-enabled-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let cwd = root.to_string_lossy().into_owned();
    for (mode, enabled) in [
        (SandboxMode::DenyNetwork, false),
        (SandboxMode::DenyNetworkDenyProjectWrite, false),
        (SandboxMode::AllowNetworkDenyProjectWrite, true),
    ] {
        let auth = authenticate("/bin/echo", &[], &cwd, mode, &root.join("profiles"))
            .expect("sandbox-exec is present on macOS CI/dev hosts");
        assert!(auth.network, "{mode:?} must stay authenticated");
        assert_eq!(auth.network_enabled, enabled, "{mode:?}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn read_only_test_profile_blocks_project_writes() {
    let root = std::env::temp_dir().join(format!(
        "rightkit-effects-sandbox-read-only-test-{}",
        std::process::id()
    ));
    let scratch = root.with_extension("scratch");
    let symlink_root = root.with_extension("alias");
    let _ = std::fs::remove_file(&symlink_root);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(root.join("relative-overwrite"), b"original").unwrap();
    std::fs::write(root.join("absolute-overwrite"), b"original").unwrap();
    std::fs::write(root.join("relative-delete"), b"preserve").unwrap();
    std::fs::write(root.join("absolute-delete"), b"preserve").unwrap();
    let profile_dir = root.join("profiles");
    let canonical_root = root.canonicalize().unwrap();
    let non_directory = root.join("relative-overwrite");
    let rejected_root = authenticate(
        "/usr/bin/touch",
        &[],
        &non_directory.to_string_lossy(),
        SandboxMode::DenyNetworkDenyProjectWrite,
        &profile_dir,
    )
    .unwrap_err();
    assert!(matches!(
        rejected_root,
        SandboxGap::ProjectRootUnavailable(_)
    ));
    let run = |program: &str, args: &[String], cwd: &Path, scope_root: &Path| {
        let auth = authenticate(
            program,
            args,
            &scope_root.to_string_lossy(),
            SandboxMode::DenyNetworkDenyProjectWrite,
            &profile_dir,
        )
        .expect("sandbox-exec is present on supported macOS hosts");
        std::process::Command::new(&auth.wrapped_executable)
            .args(&auth.wrapped_args)
            .current_dir(cwd)
            .output()
            .unwrap()
    };
    for path in [
        "relative-create".to_owned(),
        root.join("absolute-create").to_string_lossy().into_owned(),
    ] {
        let relative = !Path::new(&path).is_absolute();
        let command_cwd = if relative { &root } else { Path::new("/") };
        let output = run(
            "/usr/bin/touch",
            std::slice::from_ref(&path),
            command_cwd,
            &root,
        );
        assert!(
                !output.status.success(),
                "write unexpectedly succeeded: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        let target = if relative {
            root.join(&path)
        } else {
            PathBuf::from(&path)
        };
        assert!(
                !target.exists(),
                "write created a project file: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} target={target:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
    }
    for path in [
        "relative-overwrite".to_owned(),
        root.join("absolute-overwrite")
            .to_string_lossy()
            .into_owned(),
    ] {
        let relative = !Path::new(&path).is_absolute();
        let command_cwd = if relative { &root } else { Path::new("/") };
        let output = run(
            "/usr/bin/tee",
            std::slice::from_ref(&path),
            command_cwd,
            &root,
        );
        assert!(
                !output.status.success(),
                "overwrite unexpectedly succeeded: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        let target = if relative {
            root.join(&path)
        } else {
            PathBuf::from(&path)
        };
        assert_eq!(
                std::fs::read(&target).unwrap(),
                b"original",
                "overwrite changed project file: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} target={target:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
    }
    for path in [
        "relative-delete".to_owned(),
        root.join("absolute-delete").to_string_lossy().into_owned(),
    ] {
        let relative = !Path::new(&path).is_absolute();
        let command_cwd = if relative { &root } else { Path::new("/") };
        let output = run("/bin/rm", std::slice::from_ref(&path), command_cwd, &root);
        assert!(
                !output.status.success(),
                "delete unexpectedly succeeded: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        let target = if relative {
            root.join(&path)
        } else {
            PathBuf::from(&path)
        };
        assert_eq!(
                std::fs::read(&target).unwrap(),
                b"preserve",
                "delete changed project file: scope_root={root:?} canonical_root={canonical_root:?} cwd={command_cwd:?} argv={path:?} target={target:?} status={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
    }
    let scratch_file = scratch.join("allowed-write");
    let output = run(
        "/usr/bin/touch",
        &[scratch_file.to_string_lossy().into_owned()],
        Path::new("/"),
        &root,
    );
    assert!(
            output.status.success(),
            "outside scratch write failed: scope_root={root:?} canonical_root={canonical_root:?} cwd=/ argv={scratch_file:?} status={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    assert!(
            scratch_file.is_file(),
            "outside scratch target was not created: scope_root={root:?} canonical_root={canonical_root:?} cwd=/ argv={scratch_file:?} status={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    std::os::unix::fs::symlink(&canonical_root, &symlink_root).unwrap();
    let aliased_relative = run(
        "/usr/bin/touch",
        &["symlink-relative-create".into()],
        &symlink_root,
        &symlink_root,
    );
    assert!(
            !aliased_relative.status.success(),
            "symlink-relative write unexpectedly succeeded: scope_root={symlink_root:?} canonical_root={canonical_root:?} cwd={symlink_root:?} argv=symlink-relative-create status={} stderr={}",
            aliased_relative.status,
            String::from_utf8_lossy(&aliased_relative.stderr)
        );
    assert!(
            !canonical_root.join("symlink-relative-create").exists(),
            "symlink-relative target was created: scope_root={symlink_root:?} canonical_root={canonical_root:?} cwd={symlink_root:?} argv=symlink-relative-create status={} stderr={}",
            aliased_relative.status,
            String::from_utf8_lossy(&aliased_relative.stderr)
        );
    let canonical_absolute_target = canonical_root.join("canonical-absolute-create");
    let canonical_absolute = run(
        "/usr/bin/touch",
        &[canonical_absolute_target.to_string_lossy().into_owned()],
        Path::new("/"),
        &symlink_root,
    );
    assert!(
            !canonical_absolute.status.success(),
            "canonical absolute write unexpectedly succeeded: scope_root={symlink_root:?} canonical_root={canonical_root:?} cwd=/ argv={canonical_absolute_target:?} status={} stderr={}",
            canonical_absolute.status,
            String::from_utf8_lossy(&canonical_absolute.stderr)
        );
    assert!(
            !canonical_absolute_target.exists(),
            "canonical absolute target was created: scope_root={symlink_root:?} canonical_root={canonical_root:?} cwd=/ argv={canonical_absolute_target:?} status={} stderr={}",
            canonical_absolute.status,
            String::from_utf8_lossy(&canonical_absolute.stderr)
        );
    let _ = std::fs::remove_file(symlink_root);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(scratch);
}

#[test]
fn unsupported_mode_is_never_silently_authenticated() {
    // Documented contract: an authenticate() failure must never be
    // upgraded to a receipt by the caller. This test only asserts the
    // gap type surface stays typed.
    let gap = SandboxGap::ToolMissing;
    assert!(gap.as_str().contains("sandbox_tool_missing"));
}

#[test]
fn no_profile_lets_another_process_act() {
    for mode in [
        SandboxMode::DenyNetwork,
        SandboxMode::DenyNetworkDenyProjectWrite,
        SandboxMode::AllowNetworkDenyProjectWrite,
    ] {
        let profile = render_profile(mode, "/tmp/project");
        for denied in [
            "(deny lsopen)",
            "(deny appleevent-send)",
            "(deny job-creation)",
        ] {
            assert!(profile.contains(denied), "{denied}\n{profile}");
        }
    }
}

#[test]
fn a_planted_link_at_the_profile_path_is_not_followed() {
    let dir = std::env::temp_dir().join(format!("rightkit-profile-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, b"keep").unwrap();
    let link = dir.join("profile.sb");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(write_profile_once(&link, "(version 1)\n").is_err());
    assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
    std::fs::remove_dir_all(&dir).unwrap();
}
