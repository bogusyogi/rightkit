//! Who can be reached (bogusyogi/prana#905): a live chat idle for hours. Real processes, real
//! registry and key files, real sockets, the public send functions.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_chat_bridge::chat::{self, Caller, Identity, SendOutcome, Store};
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
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Computer {
    root: PathBuf,
    store: Store,
    me: Identity,
}

impl Computer {
    fn send(&self, to: &str, text: &str) -> Result<SendOutcome, chat::ChatError> {
        let from = Caller {
            id: "cli".to_string(),
            name: "CLI".to_string(),
            reply_socket: Some(self.root.join("own.sock").to_string_lossy().into_owned()),
            detected: false,
        };
        chat::send_text_checked(&self.store, &self.me, &from, to, text, false)
    }
}

#[test]
fn a_live_chat_stays_reachable() {
    let root = std::env::temp_dir().join(format!("chat-reach-{}", std::process::id()));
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
        // Inside a Claude chat a Unix command posts to another chat itself, with no hub.
        std::env::set_var("CLAUDE_CODE_MESSAGING_SOCKET", root.join("own.sock"));
    }
    let store = Store::new(&root.join("state"));
    let me = chat::local_identity(&store).expect("this computer");
    let here = Computer { root, store, me };
    let mut failed = Vec::new();
    let mut check = |ok: bool, what: String| {
        if !ok {
            eprintln!("FAILED: {what}");
            failed.push(what);
        }
    };

    // 1. Listed live and idle for 8 hours.
    let idle = Chat::start(
        &here.root,
        "idle chat",
        "11111111-0000-0000-0000-000000000001",
        8,
    );
    let sent = here.send("idle chat", "after-eight-hours");
    check(
        sent.is_ok() && idle.times_received("after-eight-hours") == 1,
        format!("a live idle chat gets the message: {sent:?}"),
    );

    let _ = std::fs::remove_dir_all(&here.root);
    assert!(failed.is_empty(), "{failed:#?}");
}
