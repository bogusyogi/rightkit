//! With the exec-boundary guard on, the shell tool reads the script a command runs and refuses it
//! when that script holds a catastrophic command (rightkit#1986, coderight#457). Its own binary,
//! because the host option is set once per process.
#![cfg(all(unix, feature = "host"))]

use rightkit_agent_coding_tools::context::ToolContext;
use rightkit_agent_coding_tools::shell::{set_shell_exec_boundary_guard, ShellTool};
use rightkit_agent_coding_tools::tool_trait::Tool;
use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

#[tokio::test]
async fn a_script_holding_a_catastrophic_command_is_not_launched() {
    set_shell_exec_boundary_guard(true);
    let root = std::env::temp_dir().join(format!("rk-exec-boundary-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    // The script leaves before its dangerous line, so a guard that failed would run nothing.
    std::fs::write(root.join("x.sh"), "exit 0\nrm -rf /*\n").unwrap();
    let ctx = ToolContext::new(
        "exec-boundary",
        &root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    );

    let result = ShellTool
        .execute(serde_json::json!({ "command": "sh x.sh" }), &ctx)
        .await;
    let _ = std::fs::remove_dir_all(&root);

    assert!(result.is_error, "{}", result.content);
    assert!(
        result
            .content
            .contains("`sh x.sh` runs a file that contains a catastrophic command"),
        "{}",
        result.content
    );
}
