//! A launch widened for the network still withholds a Strict workspace's secret files. One test in
//! its own binary: the switch is process-wide.
#![cfg(all(feature = "host", target_os = "linux"))]

use rightkit_agent_coding_tools::shell::{set_shell_withhold_secrets, NativeCommandSandboxAdapter};
use rightkit_sandbox::execution::{CommandLaunchSpec, ProcessLaunchAdapter, ProcessLaunchContext};

async fn cat(workspace: &str, file: &str) -> i32 {
    let spec = CommandLaunchSpec {
        program: "/bin/cat".into(),
        argv: vec![file.into()],
        cwd: workspace.into(),
        context: ProcessLaunchContext {
            workspace_root: workspace.into(),
            sandbox_profile: Some("media".into()),
            sandbox_required: true,
            network_required: true,
        },
        env: Vec::new(),
    };
    let mut child = NativeCommandSandboxAdapter
        .spawn(spec)
        .await
        .expect("launch");
    child.wait().await.expect("exit")
}

#[tokio::test]
async fn a_launch_with_network_cannot_read_a_strict_workspaces_secrets() {
    set_shell_withhold_secrets(true);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "KEY=1").unwrap();
    std::fs::write(dir.path().join("notes.txt"), "ok").unwrap();
    let root = dir.path().display().to_string();

    assert_eq!(cat(&root, "notes.txt").await, 0);
    assert_ne!(cat(&root, ".env").await, 0);
}
