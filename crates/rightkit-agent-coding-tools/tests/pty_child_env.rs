//! A PTY child gets no credential variable of the host, on either transport. One test in its own
//! binary: it sets a process variable and then switches the process to the streamed PTY.
#![cfg(all(
    feature = "host",
    any(windows, target_os = "linux", target_os = "macos")
))]

use rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter;
use rightkit_sandbox::execution::{
    CommandLaunchSpec, ExecutionChannel, ProcessLaunchAdapter, ProcessLaunchContext,
};
use std::time::Duration;
use tokio::io::AsyncReadExt;

const SECRET: &str = "not-for-children-4711";

/// The environment a PTY child lists, up to the line it prints after it.
async fn child_environment() -> String {
    let (program, argv) = if cfg!(windows) {
        ("cmd", ["/c", "set & echo ENV-END"])
    } else {
        ("sh", ["-c", "env; echo ENV''-END"])
    };
    let cwd = std::env::temp_dir().display().to_string();
    let spec = CommandLaunchSpec {
        program: program.into(),
        argv: argv.map(String::from).to_vec(),
        cwd: cwd.clone(),
        context: ProcessLaunchContext {
            workspace_root: cwd,
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
        env: Vec::new(),
    };
    let mut child = LocalProcessLaunchAdapter
        .spawn_channel(spec, ExecutionChannel::Pty(Default::default()))
        .await
        .expect("launch");
    let mut stdout = child.take_stdout().expect("stdout");
    let mut output = Vec::new();
    let mut chunk = [0u8; 4096];
    tokio::time::timeout(Duration::from_secs(20), async {
        while !String::from_utf8_lossy(&output).contains("ENV-END") {
            match stdout.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => output.extend_from_slice(&chunk[..read]),
            }
        }
    })
    .await
    .expect("the child lists its environment");
    let _ = child.cancel().await;
    String::from_utf8_lossy(&output).into_owned()
}

#[tokio::test]
async fn a_pty_child_gets_no_credential_of_the_host() {
    std::env::set_var("ANTHROPIC_API_KEY", SECRET);
    let own = child_environment().await;
    assert!(own.contains("ENV-END"), "{own}");
    assert!(!own.contains(SECRET), "own transport");

    assert!(rightkit_agent_coding_tools::shell::set_managed_pty_streamed(true));
    let streamed = child_environment().await;
    assert!(streamed.contains("ENV-END"), "{streamed}");
    assert!(!streamed.contains(SECRET), "streamed transport");
}
