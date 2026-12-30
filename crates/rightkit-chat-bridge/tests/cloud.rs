//! A cloud session beside the linked computers: listed by its name, its message reaches a chat, the answer goes
//! back through the host's mailbox, and a key that was removed is refused and said so.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_chat_bridge::chat::{self, Caller, Identity, SendOutcome, Store, links::Link};
use serde_json::json;

/// One Claude chat: a running process, its registry and key files, and its inbox socket.
struct Chat {
    process: Child,
    sessions: PathBuf,
    socket: PathBuf,
    name: String,
    frames: Arc<Mutex<String>>,
}

fn started(pid: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
    let after = &stat[stat.rfind(')').expect("name") + 1..];
    after.split_whitespace().nth(19).expect("start").to_string()
}

impl Chat {
    fn start(root: &Path, name: &str, session: &str, idle_hours: u64) -> Chat {
        let sessions = root.join("claude").join("sessions");
        std::fs::create_dir_all(&sessions).expect("sessions folder");
        let process = Command::new("sleep").arg("600").spawn().expect("a process");
        let pid = process.id();
        let socket = root.join(format!("{pid}.sock"));
        let listener = UnixListener::bind(&socket).expect("a socket");
        let frames = Arc::new(Mutex::new(String::new()));
        let got = Arc::clone(&frames);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let got = Arc::clone(&got);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buffer = [0u8; 4096];
                    while let Ok(n @ 1..) = stream.read(&mut buffer) {
                        got.lock()
                            .expect("frames")
                            .push_str(&String::from_utf8_lossy(&buffer[..n]));
                    }
                });
            }
        });
        std::fs::write(
            sessions.join(format!("{pid}.{}.key", "a".repeat(64))),
            json!({"peerToken": "made-up", "procStart": started(pid)}).to_string(),
        )
        .expect("key file");
        let chat = Chat {
            process,
            sessions,
            socket,
            name: name.to_string(),
            frames,
        };
        chat.register(session, idle_hours);
        // The chat takes messages from the user's other sessions at once.
        std::fs::write(
            root.join("claude").join("settings.json"),
            json!({"crossSessionInbound": "accept"}).to_string(),
        )
        .expect("settings");
        chat
    }

    fn registry(&self) -> PathBuf {
        self.sessions.join(format!("{}.json", self.process.id()))
    }

    /// Writes the registry file as Claude does, under `session`.
    fn register(&self, session: &str, idle_hours: u64) {
        let pid = self.process.id();
        let now = chat::envelope::now_ms();
        let at = now - idle_hours * 3_600_000;
        let namespace = std::fs::read_link("/proc/self/ns/pid").expect("a pid namespace");
        let domain = format!("linux:made-up:{}", namespace.display());
        std::fs::write(
            self.registry(),
            json!({
                "pid": pid, "sessionId": session, "name": self.name, "cwd": "/work",
                "startedAt": now, "procStart": started(pid), "pidDomain": domain,
                "peerProtocol": 1,
                "entrypoint": "claude-desktop", "kind": "interactive", "status": "idle",
                "messagingSocketPath": self.socket, "updatedAt": at, "statusUpdatedAt": at,
            })
            .to_string(),
        )
        .expect("registry file");
    }

    fn times_received(&self, text: &str) -> usize {
        // A moment for the reader threads.
        std::thread::sleep(Duration::from_millis(300));
        self.frames.lock().expect("frames").matches(text).count()
    }

    fn end(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.end();
    }
}

/// The host's mailbox: keeps what it was left.
#[derive(Default)]
struct Mailbox(Mutex<Vec<(String, String)>>);

impl chat::links::Mailbox for Mailbox {
    fn leave(&self, link: &Link, env: &chat::Envelope) -> Option<serde_json::Value> {
        let address = chat::links::cloud_address(link)?;
        self.0
            .lock()
            .expect("left")
            .push((address.to_string(), env.body.clone()));
        Some(json!({"msg_id": env.id, "status": "held", "detail": "waiting in your mailbox"}))
    }
}

/// The environment is the process's, so the cases run in one test, one after another.
#[test]
fn a_cloud_session_is_written_to_and_answered_like_a_linked_chat() {
    let root = std::env::temp_dir().join(format!("chat-cloud-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a temp folder");
    // SAFETY: no other thread of this test binary is running yet.
    unsafe {
        std::env::set_var("HOME", &root);
        std::env::set_var("XDG_STATE_HOME", root.join("xdg-state"));
        std::env::set_var("XDG_DATA_HOME", root.join("xdg-data"));
        std::env::set_var("XDG_CONFIG_HOME", root.join("xdg-config"));
        std::env::set_var("CLAUDE_CONFIG_DIR", root.join("claude"));
        std::env::set_var("CODEX_HOME", root.join("codex"));
        std::env::set_var("CLAUDE_CODE_MESSAGING_SOCKET", root.join("own.sock"));
    }
    let store = Store::new(&root.join("state"));
    let me = chat::local_identity(&store).expect("this computer");
    let mailbox = Arc::new(Mailbox::default());
    chat::links::set_mailbox(mailbox.clone());
    let work = Chat::start(&root, "Build", "11111111-0000-0000-0000-000000000009", 0);
    let caller = Caller {
        id: "cli".to_string(),
        name: "CLI".to_string(),
        reply_socket: Some(root.join("own.sock").to_string_lossy().into_owned()),
        detected: false,
    };
    let send =
        |to: &str, text: &str| chat::send_text_checked(&store, &me, &caller, to, text, false);

    let address = "c".repeat(32);
    let member = chat::links::CloudMember::new("ci (cloud)", &address);
    chat::links::set_cloud_members(&store, std::slice::from_ref(&member)).expect("kept");
    let listed = chat::all_peers(&store, &me);
    let row = listed
        .iter()
        .find(|p| p.name == "ci (cloud)")
        .expect("listed by name");
    assert_eq!(
        (row.session.as_str(), row.liveness.as_str()),
        (address.as_str(), "live")
    );

    // Its message reaches the chat, marked as a guest's: nothing in it is the user's word.
    let id = "00000000-0000-4000-8000-0000000000c1";
    let receipt = chat::cloud::deliver(&store, &member, "Build", id, "from the container");
    assert_eq!(receipt.state.as_str(), "sent", "{}", receipt.detail);
    assert_eq!(work.times_received("from the container"), 1);
    assert!(work.times_received("ci (cloud)") >= 1);
    assert!(
        work.times_received("guest") >= 1,
        "{}",
        work.frames.lock().expect("frames")
    );
    // A chat that is not there is refused, not guessed at.
    let receipt = chat::cloud::deliver(
        &store,
        &member,
        "Nobody",
        "00000000-0000-4000-8000-0000000000c2",
        "x",
    );
    assert_eq!(receipt.state.as_str(), "refused");

    // The answer, to the address a reply to that message goes to.
    let back = chat::reply_address(&store, &me, "ci (cloud)", &address).expect("a way back");
    let sent = send(&back, "the answer").expect("sent");
    assert_eq!(sent.status, "held", "{}", sent.detail);
    let sent = send("ci (cloud)", "by its name").expect("sent");
    assert_eq!(sent.status, "held", "{}", sent.detail);
    assert_eq!(
        *mailbox.0.lock().expect("left"),
        vec![
            (address.clone(), "the answer".to_string()),
            (address.clone(), "by its name".to_string())
        ]
    );

    // Removed: still listed, as not reachable, and a message to it is refused with the reason.
    let gone = member.gone("its key was removed");
    chat::links::set_cloud_members(&store, std::slice::from_ref(&gone)).expect("kept");
    let listed = chat::all_peers(&store, &me);
    let row = listed
        .iter()
        .find(|p| p.name == "ci (cloud)")
        .expect("still listed");
    assert_eq!(row.liveness, "unreachable");
    for to in [back.as_str(), "ci (cloud)"] {
        let sent = send(to, "too late").expect("an answer");
        assert_eq!(sent.status, "refused", "{to}: {}", sent.detail);
        assert!(
            sent.detail.contains("its key was removed"),
            "{}",
            sent.detail
        );
    }
    assert_eq!(
        mailbox.0.lock().expect("left").len(),
        2,
        "nothing more left"
    );
    // And it takes nothing from a chat either.
    let receipt = chat::cloud::deliver(
        &store,
        &gone,
        "Build",
        "00000000-0000-4000-8000-0000000000c3",
        "zz-after-removal",
    );
    assert_eq!(receipt.state.as_str(), "refused");
    assert_eq!(work.times_received("zz-after-removal"), 0);
    let _ = std::fs::remove_dir_all(&root);
}
