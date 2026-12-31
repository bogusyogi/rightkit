//! `chat peers` run from a Claude chat must not say a message wakes a chat that the send path
//! would hold (permission modes differ, or an idle Desktop chat's setting) or never push (the
//! sender's mode is unknown).
#![cfg(target_os = "linux")]

use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use rightkit_chat_bridge::chat::{self, cli, codex_hook};
use serde_json::{Value, json};

const CHILD: &str = "RK_LISTING_CHILD";
const DRIVER: &str = "RK_LISTING_DRIVER";
const SENDER: &str = "11111111-0000-0000-0000-00000000000a";
const RECEIVER: &str = "22222222-0000-0000-0000-00000000000b";
const IDLE: &str = "33333333-0000-0000-0000-00000000000c";
const NAME: &str = "listing_says_held::the_listing_says_what_the_send_will_do";

struct Host;

struct App(std::path::PathBuf);

impl rightkit_app_host::AppHost for App {
    fn state_root(&self) -> Option<std::path::PathBuf> {
        Some(self.0.clone())
    }
}

impl cli::CliHost for Host {
    fn engine_call(&self, _: &str, _: Value) -> Result<Value, cli::EngineFailure> {
        unreachable!("a local listing asks no engine")
    }
    fn engine_call_quick(&self, _: &str, _: Value) -> Result<Value, cli::EngineFailure> {
        unreachable!("a local listing asks no engine")
    }
    fn engine_call_bounded(
        &self,
        _: &str,
        _: Value,
        _: Duration,
    ) -> Result<Value, cli::EngineFailure> {
        unreachable!("a local listing asks no engine")
    }
    fn engine_call_waiting(
        &self,
        _: &str,
        _: Value,
        _: Duration,
    ) -> Result<Value, cli::EngineFailure> {
        unreachable!("a local listing asks no engine")
    }
    fn is_elevated(&self, _: &str) -> bool {
        false
    }
    fn chat_call_wait(&self) -> Duration {
        Duration::from_secs(1)
    }
    fn send_agent_files(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<(), (bool, String)> {
        unreachable!("a listing sends nothing")
    }
}

fn register(root: &Path, pid: u32, session: &str) {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
    let started = stat[stat.rfind(')').expect("name") + 1..]
        .split_whitespace()
        .nth(19)
        .expect("start")
        .to_string();
    let sessions = root.join("claude").join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions folder");
    let socket = root.join(format!("{pid}.sock"));
    drop(UnixListener::bind(&socket).expect("a socket"));
    let now = chat::envelope::now_ms();
    let namespace = std::fs::read_link("/proc/self/ns/pid").expect("a pid namespace");
    std::fs::write(
        sessions.join(format!("{pid}.json")),
        json!({
            "pid": pid, "sessionId": session, "name": session, "cwd": "/work",
            "startedAt": now, "procStart": started,
            "pidDomain": format!("linux:made-up:{}", namespace.display()),
            "peerProtocol": 1, "entrypoint": "claude-desktop", "kind": "interactive",
            "status": "idle", "messagingSocketPath": socket, "updatedAt": now,
            "statusUpdatedAt": now,
        })
        .to_string(),
    )
    .expect("registry file");
}

fn idle_desktop(root: &Path) {
    let folder = root.join(
        "rk-chat-test-home/ClaudeProfiles/b/AppData/Roaming/Claude/claude-code-sessions/account/org",
    );
    std::fs::create_dir_all(&folder).expect("a Desktop folder");
    std::fs::write(
        folder.join("local_idle.json"),
        json!({
            "sessionId": "local_idle", "cliSessionId": IDLE, "cwd": "/work", "title": "idle",
            "lastActivityAt": chat::envelope::now_ms(),
        })
        .to_string(),
    )
    .expect("a Desktop record");
}

fn listed(root: &Path, session: &str) -> Value {
    let out = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", NAME, "--nocapture"])
        .env(
            "CLAUDE_CODE_MESSAGING_SOCKET",
            root.join(format!("{}.sock", std::process::id())),
        )
        .env(CHILD, root.join("state"))
        .stderr(Stdio::inherit())
        .output()
        .expect("the listing");
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    let json = text
        .lines()
        .find_map(|line| line.find("{\"").map(|at| &line[at..]))
        .expect("a listing");
    let listing: Value = serde_json::from_str(json).expect("json");
    listing["peers"]
        .as_array()
        .expect("peers")
        .iter()
        .find(|row| row["session"] == session)
        .expect("the chat")
        .clone()
}

#[test]
fn the_listing_says_what_the_send_will_do() {
    if let Some(state) = std::env::var_os(CHILD) {
        rightkit_app_host::install(Box::new(App(state.into())));
        let args = ["peers", "--local"].map(String::from).to_vec();
        cli::run(args, true, &Host).expect("peers");
        return;
    }
    let Some(root) = std::env::var_os(DRIVER).map(std::path::PathBuf::from) else {
        drive();
        return;
    };
    rightkit_app_host::install(Box::new(App(root.join("state"))));
    let mut receiver = Command::new("sleep").arg("600").spawn().expect("a process");
    register(&root, std::process::id(), SENDER);
    register(&root, receiver.id(), RECEIVER);
    codex_hook::record_claude_mode(RECEIVER, Some("bypassPermissions"));

    codex_hook::record_claude_mode(SENDER, Some("default"));
    let differs = listed(&root, RECEIVER);
    codex_hook::record_claude_mode(SENDER, Some("bypassPermissions"));
    let same = listed(&root, RECEIVER);
    codex_hook::record_claude_mode(SENDER, None);
    let unknown = listed(&root, RECEIVER);
    std::fs::write(
        root.join("claude").join("settings.json"),
        json!({"crossSessionInbound": "accept"}).to_string(),
    )
    .expect("settings");
    let accepted = listed(&root, RECEIVER);
    idle_desktop(&root);
    std::fs::write(
        root.join("claude").join("settings.json"),
        json!({"crossSessionInbound": "hold"}).to_string(),
    )
    .expect("settings");
    let idle = listed(&root, IDLE);
    let _ = receiver.kill();
    let _ = receiver.wait();

    let word = |row: &Value| row["wake"].as_str().unwrap_or_default().to_string();
    assert!(word(&differs).starts_with("hold:"), "{differs}");
    assert!(word(&differs).contains("permission mode"), "{differs}");
    assert_eq!(word(&same), "wake", "{same}");
    assert!(word(&unknown).starts_with("wait:"), "{unknown}");
    assert_eq!(word(&accepted), "wake", "{accepted}");
    assert!(word(&idle).starts_with("hold"), "{idle}");
}

fn drive() {
    let root = std::env::temp_dir().join(format!("chat-listing-held-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("claude")).expect("a temp folder");
    let status = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", NAME, "--nocapture"])
        .env(DRIVER, &root)
        .env("HOME", &root)
        .env("TMPDIR", &root)
        .env("XDG_STATE_HOME", root.join("xdg-state"))
        .env("XDG_DATA_HOME", root.join("xdg-data"))
        .env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .env("CLAUDE_CONFIG_DIR", root.join("claude"))
        .env("CODEX_HOME", root.join("codex"))
        .status()
        .expect("the driver");
    let _ = std::fs::remove_dir_all(&root);
    assert!(status.success(), "{status}");
}
