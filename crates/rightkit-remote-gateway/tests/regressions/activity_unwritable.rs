//! A call whose Activity record cannot be written answers `audit_failed`, not its result.

use rightkit_remote_gateway::{Call, HostTools, execute, set_host_tools};
use serde_json::json;
use std::path::PathBuf;

struct TestHost(PathBuf);

impl rightkit_app_host::AppHost for TestHost {
    fn state_root(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

#[test]
fn a_call_that_cannot_be_recorded_answers_audit_failed() {
    let state = std::env::temp_dir().join(format!("unrecorded-call-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(&state).expect("state folder");
    assert!(rightkit_app_host::install(Box::new(TestHost(
        state.clone()
    ))));
    assert!(set_host_tools(HostTools {
        run: |_, call, _| (call.tool == "memory.search").then(|| Ok(json!({ "returned": 3 }))),
        changes_things: |_| false,
        settings_place: "Settings",
        app_name: "test app",
    }));
    let call = Call {
        client: "cli".into(),
        tool: "memory.search".into(),
        ..Call::default()
    };
    let activity = state.join("remote-activity.jsonl");

    let answer = execute(&call).expect("a writable Activity file changes nothing");
    assert_eq!(answer, json!({ "returned": 3 }));
    let written = std::fs::read_to_string(&activity).expect("the call was recorded");
    assert_eq!(written.lines().count(), 1);

    std::fs::remove_file(&activity).expect("remove the Activity file");
    std::fs::create_dir(&activity).expect("a folder at the Activity path");
    let answer = execute(&call);
    let _ = std::fs::remove_dir_all(&state);
    assert_eq!(answer.map_err(|refusal| refusal.code), Err("audit_failed"));
}
