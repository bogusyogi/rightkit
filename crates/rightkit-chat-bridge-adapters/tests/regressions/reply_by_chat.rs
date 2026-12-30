//! A computer names itself by its own host name, which can differ from the name the link to it
//! carries here. A reply must still find that link, by asking which one lists the sender's chat.
//! `RIGHTKIT_CHAT_SSH` stands in for the other computer's answer, so this runs only with
//! `test-overrides`.
#![cfg(all(unix, feature = "test-overrides"))]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use rightkit_chat_bridge_adapters::chat::store::Store;
use rightkit_chat_bridge_adapters::chat::{Identity, reply_address};

const CHILD: &str = "RK_REPLY_DIR";

/// Runs in a process of its own, where the variables are set from the start.
#[test]
fn child_reply() {
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let me = Identity {
        alias: "here".into(),
    };
    let store = Store::at_chat_folder(&dir);
    assert_eq!(
        reply_address(&store, &me, "their-host-name", "session-1"),
        Ok("Desk:session-1".to_string())
    );
}

#[test]
fn a_reply_finds_the_link_when_the_sender_calls_itself_something_else() {
    let dir = std::env::temp_dir().join(format!("rk-reply-by-chat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    std::fs::write(
        dir.join("links.json"),
        r#"[{"device":"Desk","ssh":"desk"}]"#,
    )
    .expect("links");
    let ssh = dir.join("other-computer.sh");
    std::fs::write(
        &ssh,
        "#!/bin/sh\necho '{\"device\":\"their-host-name\",\"chats\":[{\"session\":\"session-1\",\"kind\":\"claude\",\"name\":\"work\",\"cwd\":\"/w\"}]}'\n",
    )
    .expect("script");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).expect("mode");
    let done = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "child_reply", "--nocapture", "--test-threads=1"])
        .env(CHILD, &dir)
        .env("HOME", &dir)
        .env("RIGHTKIT_CHAT_SSH", &ssh)
        .output()
        .expect("run child");
    assert!(
        done.status.success(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
