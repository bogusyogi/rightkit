use super::*;

// The confinement switch is process-wide; the tests that flip it run one at a time.
static CONFINEMENT: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn run_confined(
    config: &SandboxConfig,
    program: &Path,
    args: &[&str],
) -> std::io::Result<bool> {
    let mut command = std::process::Command::new(program);
    command.args(args);
    config.confine(&mut command)?;
    Ok(command.status()?.success())
}

fn each_confinement(check: impl Fn()) {
    let _guard = CONFINEMENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = crate::shell::sandbox_policy_confinement();
    for policy in [false, true] {
        crate::shell::set_sandbox_policy_confinement(policy);
        check();
    }
    crate::shell::set_sandbox_policy_confinement(before);
}

#[test]
fn local_config_runs_bin_sh() {
    let workspace = tempfile::tempdir().expect("workspace");
    each_confinement(|| {
        let config = local_sandbox_config_with_grant_and_home(
            workspace.path(),
            crate::sandbox::SandboxTier::WorkspaceWrite,
            None,
            None,
        );
        let ran = run_confined(&config, Path::new("/bin/sh"), &["-c", "true"]);
        assert!(
            matches!(ran, Ok(true)),
            "/bin/sh -c true under the local config (policy confinement {}): {ran:?}",
            crate::shell::sandbox_policy_confinement()
        );
    });
}

#[test]
fn read_only_path_is_not_executable() {
    let workspace = tempfile::tempdir().expect("workspace");
    let readable = tempfile::tempdir().expect("read-only root");
    std::fs::copy("/bin/true", readable.path().join("true")).expect("copy /bin/true");
    each_confinement(|| {
        let config = local_sandbox_config_with_grant_and_home(
            workspace.path(),
            crate::sandbox::SandboxTier::WorkspaceWrite,
            None,
            None,
        )
        .allow_read(readable.path());
        let policy = crate::shell::sandbox_policy_confinement();
        let named = run_confined(&config, Path::new("/bin/true"), &[]);
        assert!(
            matches!(named, Ok(true)),
            "a program under a path named for execute runs (policy confinement {policy}): {named:?}"
        );
        let unnamed = run_confined(&config, &readable.path().join("true"), &[]);
        assert!(
            matches!(&unnamed, Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied),
            "a program under a read-only path is refused (policy confinement {policy}): {unnamed:?}"
        );
    });
}
