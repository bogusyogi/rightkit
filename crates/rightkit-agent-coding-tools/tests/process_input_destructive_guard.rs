//! Typed input to a background shell passes the same destructive guard as a shell command. The
//! shell reads typed text as a command, so a refused line must not reach the process.
#![cfg(unix)]

use rightkit_agent_coding_tools::background_shell::{spawn_background, BgStore, ProcessTool};
use rightkit_agent_coding_tools::context::ToolContext;
use rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile;
use rightkit_agent_coding_tools::tool_trait::Tool;
use rightkit_agent_engine_runtime_resources::ResourceProfile;
use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

#[tokio::test]
async fn typed_input_with_a_catastrophic_command_is_refused_in_bypass() {
    let _ = install_process_resource_profile(ResourceProfile::Expanded);
    let root = std::env::temp_dir().join(format!("rk-process-input-guard-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let store = BgStore::default();
    // `cat` stays open on its stdin, so only the guard can stop the typed line.
    let process_id = spawn_background("cat".into(), &root, &store, None).unwrap();
    let ctx = ToolContext::new(
        "process-input-guard",
        &root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    )
    .with_background_shells(store.clone())
    .with_durable_write_approval(true);

    let result = ProcessTool
        .execute(
            serde_json::json!({
                "operation": "input",
                "process_id": process_id,
                "input": "rm -rf /\n",
                "lease_epoch": 1,
                "input_sequence": 0,
            }),
            &ctx,
        )
        .await;
    let _ = std::fs::remove_dir_all(&root);

    assert!(result.is_error, "{}", result.content);
    assert!(
        result.content.contains("Blocked by destructive guard"),
        "{}",
        result.content
    );
}
