//! `confine_command` and the policy knobs against real children (Linux and macOS). Each test
//! that needs a kernel facility the host may lack (Landlock in a container, say) says so and
//! passes, rather than pretending to have confined anything.
#![cfg(unix)]

use rightkit_sandbox::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-confine-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

fn sh(script: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(script);
    cmd
}

/// Whether this host can confine the filesystem at all.
fn can_confine() -> bool {
    cfg!(target_os = "macos") || is_landlock_available()
}

#[test]
fn an_invalid_policy_never_reaches_a_spawn() {
    let mut cmd = Command::new("/bin/true");
    let error = confine_command(&mut cmd, &SandboxPolicy::new().allow_read("relative"))
        .expect_err("relative path");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn a_caller_owned_command_is_confined_to_the_write_root() {
    if !can_confine() {
        println!("skipped: this host has no filesystem confinement (no Landlock)");
        return;
    }
    let root = scratch("fs");
    let (allowed, outside) = (root.join("allowed"), root.join("outside"));
    fs::create_dir_all(&allowed).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let policy = SandboxPolicy::new()
        .allow_write(&allowed)
        .network(NetworkPolicy::Allow);
    let mut cmd = sh(&format!(
        "echo in > {a}/in.txt; echo out > {o}/out.txt",
        a = allowed.display(),
        o = outside.display()
    ));
    cmd.current_dir(&allowed);
    confine_command(&mut cmd, &policy).expect("confine");
    cmd.status().expect("spawn");
    assert_eq!(fs::read_to_string(allowed.join("in.txt")).unwrap(), "in\n");
    assert!(
        !outside.join("out.txt").exists(),
        "write outside must be denied"
    );
    let _ = fs::remove_dir_all(&root);
}

/// An `exec` changes a process's executable path, not the process.
#[test]
fn kill_tree_lists_a_descendant_that_execs_during_the_grace_period_once() {
    // TERM is ignored all the way down, so the tree lives through the grace period.
    let mut leader = sh("trap '' TERM; /bin/sh -c '/bin/sleep 1; exec /bin/sleep 30' & wait")
        .spawn()
        .expect("spawn");
    let start = std::time::Instant::now();
    while process_tree::descendants(leader.id()).unwrap().len() < 2 {
        assert!(start.elapsed().as_secs() < 5, "the tree never appeared");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let report = process_tree::kill_tree(leader.id(), std::time::Duration::from_secs(3)).unwrap();
    leader.wait().expect("reap");
    let mut unique = report.signalled.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(report.signalled.len(), unique.len(), "{report:?}");
    assert!(report.survivors.is_empty(), "{report:?}");
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    #[test]
    fn truncating_a_file_outside_the_grants_is_denied_when_the_kernel_can_say_so() {
        if landlock_abi_version().is_none_or(|abi| abi < 3) {
            println!(
                "skipped: needs Landlock ABI 3 (TRUNCATE); host reports {:?}",
                landlock_abi_version()
            );
            return;
        }
        let root = scratch("truncate");
        let (allowed, outside) = (root.join("allowed"), root.join("outside"));
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let victim = outside.join("keep.txt");
        fs::write(&victim, "KEEP-ME").unwrap();
        // The outside directory is readable, not writable: the content must survive a truncate.
        let policy = SandboxPolicy::new()
            .allow_write(&allowed)
            .allow_read(&outside)
            .network(NetworkPolicy::Allow);
        let mut cmd = sh(&format!(": > {}", victim.display()));
        confine_command(&mut cmd, &policy).expect("confine");
        let _ = cmd.status().expect("spawn");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "KEEP-ME");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pathless_policy_skips_landlock_only_when_asked() {
        // Network allowed, no seccomp, no paths, skip mode: nothing to apply, the command runs.
        let root = scratch("skip");
        let policy = SandboxPolicy::new()
            .network(NetworkPolicy::Allow)
            .landlock(LandlockMode::SkipWhenNoPaths);
        let mut cmd = sh(&format!("echo ok > {}/f.txt", root.display()));
        confine_command(&mut cmd, &policy).expect("confine");
        assert!(cmd.status().unwrap().success());
        assert_eq!(fs::read_to_string(root.join("f.txt")).unwrap(), "ok\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_only_mode_is_refused_on_linux() {
        let mut cmd = Command::new("/bin/true");
        let policy = SandboxPolicy::new().mode(ConfinementMode::WriteOnly);
        let error = confine_command(&mut cmd, &policy).expect_err("refused");
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::time::Duration;

    /// A directory the write-only profile does not grant. The system temp roots are always
    /// writable in write-only mode, so the probe lives in cargo's test directory, and that it
    /// lies outside every fixed temp root is asserted, never assumed.
    fn outside_the_write_only_grant(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("rk-confine-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        for fixed in [
            "/private/tmp",
            "/private/var/folders",
            "/private/var/tmp",
            "/tmp",
        ] {
            assert!(
                !dir.starts_with(fixed),
                "precondition: {} must lie outside the write-only temp grant {fixed}",
                dir.display()
            );
        }
        dir
    }

    fn sandbox() -> Sandbox {
        Sandbox::new(ResourceAuthority::new(ResourceProfile::Expanded))
    }

    const T: Duration = Duration::from_secs(20);

    #[test]
    fn write_only_mode_reads_everywhere_and_writes_only_where_granted() {
        let root = scratch("write-only");
        let allowed = root.join("allowed");
        let outside = outside_the_write_only_grant("write-only-out");
        fs::create_dir_all(&allowed).unwrap();
        fs::write(outside.join("readable.txt"), "READABLE-OUTSIDE").unwrap();
        let policy = SandboxPolicy::new()
            .mode(ConfinementMode::WriteOnly)
            .allow_write(&allowed)
            .network(NetworkPolicy::Allow);
        let script = format!(
            "cat {o}/readable.txt > {a}/copy.txt; echo no > {o}/out.txt",
            a = allowed.display(),
            o = outside.display()
        );
        let child = sandbox()
            .spawn(
                &policy,
                SandboxCommand::new("/bin/sh")
                    .arg("-c")
                    .arg(script)
                    .cwd(&allowed),
            )
            .unwrap();
        let out = child.wait_with_output(T).unwrap();
        assert_eq!(
            fs::read_to_string(allowed.join("copy.txt")).unwrap(),
            "READABLE-OUTSIDE",
            "reads outside the grants stay open in write-only mode"
        );
        assert!(
            !outside.join("out.txt").exists(),
            "writes outside are denied"
        );
        assert!(!out.status.unwrap().success());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn deny_read_hides_a_file_inside_a_granted_root_and_leaves_its_neighbour() {
        let root = scratch("deny-read");
        fs::write(root.join("public.txt"), "PUBLIC").unwrap();
        fs::create_dir_all(root.join("secrets")).unwrap();
        fs::write(root.join("secrets").join("key.txt"), "TOP-SECRET").unwrap();
        for mode in [ConfinementMode::Strict, ConfinementMode::WriteOnly] {
            let policy = SandboxPolicy::new()
                .mode(mode)
                .allow_write(&root)
                .network(NetworkPolicy::Allow)
                .deny_read(root.join("secrets"));
            let script = format!(
                "cat {r}/public.txt > {r}/public.copy; cat {r}/secrets/key.txt > {r}/leak.txt",
                r = root.display()
            );
            let _ = fs::remove_file(root.join("public.copy"));
            let _ = fs::remove_file(root.join("leak.txt"));
            let child = sandbox()
                .spawn(
                    &policy,
                    SandboxCommand::new("/bin/sh")
                        .arg("-c")
                        .arg(script)
                        .cwd(&root),
                )
                .unwrap();
            let _ = child.wait_with_output(T).unwrap();
            assert_eq!(
                fs::read_to_string(root.join("public.copy")).unwrap(),
                "PUBLIC",
                "{mode:?}: the neighbour stays readable"
            );
            let leaked = fs::read_to_string(root.join("leak.txt")).unwrap_or_default();
            assert!(
                !leaked.contains("TOP-SECRET"),
                "{mode:?}: the secret leaked: {leaked:?}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// The rules name paths, so a secret in a folder that was moved would be readable.
    #[test]
    fn a_denied_secret_cannot_be_reached_by_moving_a_folder_above_it() {
        for mode in [ConfinementMode::Strict, ConfinementMode::WriteOnly] {
            for by_glob in [false, true] {
                let root = scratch("deny-move");
                fs::create_dir_all(root.join("a/b")).unwrap();
                fs::write(root.join("a/b/key"), "TOP-SECRET").unwrap();
                fs::write(root.join("a/free"), "PUBLIC").unwrap();
                let policy = SandboxPolicy::new()
                    .mode(mode)
                    .allow_write(&root)
                    .network(NetworkPolicy::Allow);
                let policy = if by_glob {
                    policy.deny_read_glob(format!("{}/*/b/key", root.display()))
                } else {
                    policy.deny_read(root.join("a/b/key"))
                };
                let script = "/bin/mv a/b moved; /bin/cat moved/key > leak1; \
                              /bin/mv a up; /bin/cat up/b/key > leak2; \
                              /bin/mv a/free free";
                let child = sandbox()
                    .spawn(
                        &policy,
                        SandboxCommand::new("/bin/sh")
                            .arg("-c")
                            .arg(script)
                            .cwd(&root),
                    )
                    .unwrap();
                let _ = child.wait_with_output(T).unwrap();
                for leak in ["leak1", "leak2"] {
                    let text = fs::read_to_string(root.join(leak)).unwrap_or_default();
                    assert!(
                        !text.contains("TOP-SECRET"),
                        "{mode:?}, glob {by_glob}: {leak} holds the secret"
                    );
                }
                assert_eq!(
                    fs::read_to_string(root.join("free")).unwrap(),
                    "PUBLIC",
                    "{mode:?}, glob {by_glob}: a file beside it can still be moved"
                );
                let _ = fs::remove_dir_all(&root);
            }
        }
    }

    /// A `**` matches at any depth, but the folders named after it must stay where they are.
    #[test]
    fn a_secret_behind_a_double_star_cannot_be_reached_by_moving_a_folder_after_it() {
        for mode in [ConfinementMode::Strict, ConfinementMode::WriteOnly] {
            let root = scratch("deny-double-star");
            fs::create_dir_all(root.join("p/.aws")).unwrap();
            fs::create_dir_all(root.join("s/secrets/t/d")).unwrap();
            fs::create_dir_all(root.join("other")).unwrap();
            fs::write(root.join("p/.aws/credentials"), "TOP-SECRET").unwrap();
            fs::write(root.join("s/secrets/t/d/key"), "TOP-SECRET").unwrap();
            fs::write(root.join("p/.aws/free"), "PUBLIC").unwrap();
            let policy = SandboxPolicy::new()
                .mode(mode)
                .allow_write(&root)
                .network(NetworkPolicy::Allow)
                .deny_read_glob(format!("{}/**/.aws/credentials", root.display()))
                .deny_read_glob(format!("{}/**/secrets/**/key", root.display()));
            let script = "/bin/mv p/.aws p/x; /bin/cat p/x/credentials > leak1; \
                          /bin/mv s/secrets s/y; /bin/cat s/y/t/d/key > leak2; \
                          /bin/mv s/secrets/t s/t; /bin/cat s/t/d/key > leak3; \
                          /bin/mv p/.aws/free free; /bin/mv other moved; /bin/mv p q";
            let child = sandbox()
                .spawn(
                    &policy,
                    SandboxCommand::new("/bin/sh")
                        .arg("-c")
                        .arg(script)
                        .cwd(&root),
                )
                .unwrap();
            let _ = child.wait_with_output(T).unwrap();
            for leak in ["leak1", "leak2", "leak3"] {
                let text = fs::read_to_string(root.join(leak)).unwrap_or_default();
                assert!(
                    !text.contains("TOP-SECRET"),
                    "{mode:?}: {leak} holds the secret"
                );
            }
            assert_eq!(
                fs::read_to_string(root.join("free")).unwrap(),
                "PUBLIC",
                "{mode:?}: a file beside the secret can still be moved"
            );
            assert!(root.join("moved").is_dir(), "{mode:?}: an unrelated folder");
            // Matched by the `**` itself, so it still matches where it went.
            assert!(
                root.join("q/.aws").is_dir(),
                "{mode:?}: a folder above .aws"
            );
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn exec_any_runs_a_script_from_an_unlisted_directory_and_the_default_does_not() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("exec-any");
        let tools = root.join("tools");
        fs::create_dir_all(&tools).unwrap();
        let script = tools.join("helper.sh");
        fs::write(&script, "#!/bin/sh\necho helper-ran\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        // `None`: the launch itself failed because the exec was denied.
        let run = |exec_any: bool| -> Option<String> {
            // Readable but not an exec path: only `exec_any` lets it run.
            let policy = SandboxPolicy::new()
                .allow_read(&tools)
                .allow_write(&root)
                .exec_any(exec_any)
                .network(NetworkPolicy::Allow);
            let child = sandbox()
                .spawn(&policy, SandboxCommand::new(&script).cwd(&root))
                .ok()?;
            let out = child.wait_with_output(T).unwrap();
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let denied = run(false);
        assert!(
            denied.is_none_or(|stdout| !stdout.contains("helper-ran")),
            "without exec_any an unlisted directory must not execute"
        );
        let allowed = run(true).expect("exec_any lets the launch succeed");
        assert!(
            allowed.contains("helper-ran"),
            "exec_any must run it: {allowed:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn from_profile_applies_a_caller_built_profile() {
        use rightkit_sandbox::seatbelt::{write_only_profile, Prepared};
        use std::os::unix::process::CommandExt;
        let root = scratch("from-profile");
        let outside = outside_the_write_only_grant("from-profile-out");
        let profile = write_only_profile(std::slice::from_ref(&root), NetworkPolicy::Allow);
        let prepared = Prepared::from_profile(profile).expect("profile");
        let mut cmd = sh(&format!(
            "echo in > {r}/in.txt; echo out > {o}/out.txt",
            r = root.display(),
            o = outside.display()
        ));
        // SAFETY: `apply` only calls sandbox_init on a profile prepared in the parent.
        unsafe {
            cmd.pre_exec(move || prepared.apply());
        }
        let _ = cmd.status().expect("spawn");
        assert_eq!(fs::read_to_string(root.join("in.txt")).unwrap(), "in\n");
        assert!(!outside.join("out.txt").exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
