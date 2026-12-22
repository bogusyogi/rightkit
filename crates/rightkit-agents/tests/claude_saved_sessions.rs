//! Saved sessions (rightkit#2417): a transcript written by Claude Code is listed, read, renamed
//! and forked.
#![cfg(feature = "claude")]

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_agents::claude_sessions::{
    fork_session, list_sessions, read_session, rename_session, session_info,
};
use serde_json::json;

/// A config folder of its own, removed on drop.
struct ConfigDir(PathBuf);

impl Drop for ConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config_with_one_session(name: &str) -> ConfigDir {
    let dir = std::env::temp_dir().join(format!("rk-sessions-{name}-{}", std::process::id()));
    let project = dir.join("projects").join("work");
    fs::create_dir_all(&project).unwrap();
    let lines = [
        json!({"type": "user", "uuid": "u1", "sessionId": "s-1", "cwd": "work",
               "gitBranch": "main", "message": {"role": "user", "content": "fix the bug"}}),
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1", "sessionId": "s-1",
               "message": {"role": "assistant", "content": "done"}}),
        json!({"type": "assistant", "uuid": "side", "isSidechain": true, "sessionId": "s-1",
               "message": {"role": "assistant", "content": "subagent"}}),
    ];
    let transcript: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(project.join("s-1.jsonl"), transcript).unwrap();
    ConfigDir(dir)
}

#[test]
fn a_saved_session_is_listed_and_read() {
    let config = config_with_one_session("read");
    let sessions = list_sessions(&config.0, Some(Path::new("work"))).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, "s-1");
    assert_eq!(sessions[0].git_branch.as_deref(), Some("main"));
    assert_eq!(sessions[0].first_prompt.as_deref(), Some("fix the bug"));
    assert!(list_sessions(&config.0, Some(Path::new("elsewhere")))
        .unwrap()
        .is_empty());

    let messages = read_session(&config.0, "s-1").unwrap();
    let ids: Vec<&str> = messages.iter().map(|m| m.uuid.as_str()).collect();
    assert_eq!(ids, ["u1", "a1"]);
    assert_eq!(messages[1].parent_uuid.as_deref(), Some("u1"));
    assert!(read_session(&config.0, "../s-1").is_err());
}

#[test]
fn a_fork_is_renamed_without_touching_its_source() {
    let config = config_with_one_session("fork");
    let fork = fork_session(&config.0, "s-1").unwrap();
    assert_ne!(fork, "s-1");
    rename_session(&config.0, &fork, "Second try").unwrap();

    let renamed = session_info(&config.0, &fork).unwrap();
    assert_eq!(renamed.custom_title.as_deref(), Some("Second try"));
    assert_eq!(read_session(&config.0, &fork).unwrap().len(), 2);
    assert_eq!(session_info(&config.0, "s-1").unwrap().custom_title, None);
}
