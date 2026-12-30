//! Who can be reached (bogusyogi/prana#905): a live chat idle for hours, and a chat across
//! `/clear`, which gives it a new session id in the same process. Real processes, real
//! registry and key files, real sockets, the public send functions.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_chat_bridge::chat::{self, Caller, Identity, SendOutcome, Store, links::RemoteChats};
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

    /// The hub's delivery pass for held messages.
    fn pass(&self) {
        chat::release_stopped(&self.store, &chat::roster::local_sessions(&self.store));
    }

    fn peers(&self) -> Vec<chat::Peer> {
        chat::all_peers(&self.store, &self.me)
    }
}

/// The environment is the process's, so the cases run in one test, one after another.
#[test]
fn a_live_chat_stays_reachable_idle_and_across_clear() {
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

    // 2. `/clear`: the same process, a new session id. Another chat has the same name.
    let old = "22222222-0000-0000-0000-000000000001";
    let new = "22222222-0000-0000-0000-000000000002";
    let cleared = Chat::start(&here.root, "worker", old, 0);
    let _ = here.peers();
    cleared.register(new, 0);
    let sent = here.send(old, "by-the-old-id");
    check(
        sent.is_ok() && cleared.times_received("by-the-old-id") == 1,
        format!("the id from before /clear reaches the same chat: {sent:?}"),
    );
    // Claude may name the chat anew after `/clear`: the name it had then still reaches it.
    let before_rename = Chat::start(
        &here.root,
        "planner",
        "44444444-0000-0000-0000-000000000001",
        0,
    );
    let mut renamed = before_rename;
    let _ = here.peers();
    renamed.name = "planner two".to_string();
    renamed.register("44444444-0000-0000-0000-000000000002", 0);
    let sent = here.send("planner", "by-the-old-name");
    check(
        sent.is_ok() && renamed.times_received("by-the-old-name") == 1,
        format!("the name from before /clear reaches the same chat: {sent:?}"),
    );
    // A name a chat has now beats the one another chat had before.
    let namer = Chat::start(
        &here.root,
        "planner",
        "55555555-0000-0000-0000-000000000001",
        0,
    );
    let sent = here.send("planner", "to-the-present-planner");
    check(
        sent.is_ok()
            && namer.times_received("to-the-present-planner") == 1
            && renamed.times_received("to-the-present-planner") == 0,
        format!("a current name beats a former one: {sent:?}"),
    );
    // Two chats that only share a former name are not picked between.
    let mut namer = namer;
    let _ = here.peers();
    namer.name = "planner three".to_string();
    namer.register("55555555-0000-0000-0000-000000000002", 0);
    let shared = here.send("planner", "to-a-former-planner");
    check(
        matches!(shared, Err(chat::ChatError::Ambiguous { .. })),
        format!("a former name two chats share is ambiguous: {shared:?}"),
    );
    // A session id a chat has now beats the one another chat had before (the old conversation
    // resumed in another process).
    let listed = chat::roster::local_sessions(&here.store);
    let mut row = listed
        .iter()
        .find(|s| s.id == "55555555-0000-0000-0000-000000000002")
        .expect("listed")
        .clone();
    let mut other = row.clone();
    other.id = "44444444-0000-0000-0000-000000000001".to_string();
    other.name = "resumed".to_string();
    row.raw["formerSessions"] = json!([{"session": other.id, "name": "planner"}]);
    other.raw["formerSessions"] = json!([]);
    let link: chat::links::Link =
        serde_json::from_value(json!({"device": "desk", "ssh": "desk"})).expect("a link");
    let listing = chat::links::RemoteListing {
        device: "desk".to_string(),
        chats: chat::roster::local_entries(&[row, other]),
        notify_only: true,
    };
    let remote = RemoteChats {
        link,
        listing: Ok(listing),
        cached: None,
    };
    let both = chat::roster::merge(&[], "laptop", &[remote]);
    let found = chat::roster::resolve(&both, "desk:44444444-0000-0000-0000-000000000001");
    check(
        found.as_ref().is_ok_and(|p| p.name == "resumed"),
        format!("a current id beats a former one: {found:?}"),
    );
    // What a linked computer is given: its reply to the old id resolves there too.
    let listing = chat::links::RemoteListing {
        device: "desk".to_string(),
        chats: chat::roster::local_entries(&chat::roster::local_sessions(&here.store)),
        notify_only: true,
    };
    let listing: chat::links::RemoteListing =
        serde_json::from_slice(&serde_json::to_vec(&listing).expect("wire")).expect("wire");
    let link: chat::links::Link =
        serde_json::from_value(json!({"device": "desk", "ssh": "desk"})).expect("a link");
    let remote = RemoteChats {
        link,
        listing: Ok(listing),
        cached: None,
    };
    let seen = chat::roster::merge(&[], "laptop", &[remote]);
    let found = chat::roster::resolve(&seen, &format!("desk:{old}"));
    check(
        found.as_ref().is_ok_and(|p| p.session == new),
        format!("a linked computer finds the chat by its old id: {found:?}"),
    );

    // 3. The gap: the process runs and no registry file lists it.
    // The hub releases from a listing it took earlier.
    let outdated = chat::roster::local_sessions(&here.store);
    std::fs::remove_file(cleared.registry()).expect("the gap");
    check(
        here.peers().iter().any(|p| p.name == "worker"),
        "the chat stays listed between sessions".to_string(),
    );
    let by_name = here.send("worker", "sent-in-the-gap");
    check(
        by_name
            .as_ref()
            .is_ok_and(|o| o.status == "held" && o.detail.contains("hands it over")),
        format!("the sender is told the message waits: {by_name:?}"),
    );
    let by_id = here.send(new, "by-id-in-the-gap");
    check(
        by_id.as_ref().is_ok_and(|o| o.status == "held"),
        format!("an id is held in the gap too: {by_id:?}"),
    );
    here.pass();
    chat::release_stopped(&here.store, &outdated);
    let third = "22222222-0000-0000-0000-000000000003";
    cleared.register(third, 0);
    here.pass();
    here.pass();
    for text in ["sent-in-the-gap", "by-id-in-the-gap"] {
        let times = cleared.times_received(text);
        // With no reply hub in this process a released message is kept in the chat's inbox.
        let inbox = here
            .store
            .read_inbox(third)
            .iter()
            .filter(|m| format!("{m:?}").contains(text))
            .count();
        check(
            times + inbox == 1,
            format!("{text} is delivered once when the chat is back: {times} + {inbox}"),
        );
    }

    // The copy is under the id the chat reads now, never also under one it had before.
    for id in [old, new] {
        let stranded = here.store.read_inbox(id);
        check(
            !stranded
                .iter()
                .any(|m| format!("{m:?}").contains("in-the-gap")),
            format!("no copy is left under {id}: {}", stranded.len()),
        );
    }

    // 4. A second chat with the same name never gets the first one's messages.
    let namesake = Chat::start(
        &here.root,
        "worker",
        "33333333-0000-0000-0000-000000000001",
        0,
    );
    let _ = here.peers();
    let ambiguous = here.send("worker", "which-worker");
    check(
        matches!(ambiguous, Err(chat::ChatError::Ambiguous { .. })),
        format!("two chats of one name are never picked between: {ambiguous:?}"),
    );
    std::fs::remove_file(cleared.registry()).expect("the gap");
    let still = here.send("worker", "which-worker-in-the-gap");
    check(
        matches!(still, Err(chat::ChatError::Ambiguous { .. })),
        format!("nor while one is between sessions: {still:?}"),
    );
    let held = here.send(third, "held-for-one-that-ends");
    check(
        held.as_ref().is_ok_and(|o| o.status == "held"),
        format!("held before it ends: {held:?}"),
    );

    // 5. The chat really ends: refused, and nothing reaches the other chat of its name.
    let mut cleared = cleared;
    cleared.end();
    here.pass();
    let waiting = here
        .store
        .list_records::<chat::stopped::Held>(chat::stopped::HELD_DIR);
    check(
        waiting.is_empty(),
        format!("what waited for the ended chat is dropped: {waiting:?}"),
    );
    let gone = here.send(third, "to-an-ended-chat");
    check(
        !matches!(&gone, Ok(o) if o.status != "refused"),
        format!("an ended chat is refused: {gone:?}"),
    );
    here.pass();
    for text in [
        "held-for-one-that-ends",
        "to-an-ended-chat",
        "by-id-in-the-gap",
        "which-worker",
    ] {
        let times = namesake.times_received(text);
        check(
            times == 0,
            format!("the other chat never gets {text}: {times}"),
        );
    }

    // 6. The hub dies between claiming a held message and pushing it: the claim it leaves goes
    //    to the id the process lists now, waits while it lists none, and is dropped with it.
    use chat::stopped::{HELD_DIR, Held, RELEASING_DIR};
    let die_while_releasing = |text: &str| {
        let (path, held) = here
            .store
            .list_records::<Held>(HELD_DIR)
            .into_iter()
            .find(|(_, h)| h.env.body.contains(text))
            .expect("held");
        let claim = here.store.record_path(RELEASING_DIR, &held.env.id);
        here.store.save_record(&claim, &held).expect("claim");
        std::fs::remove_file(path).expect("claimed");
    };
    let copies = |id: &str, text: &str| {
        here.store
            .read_inbox(id)
            .iter()
            .filter(|m| m.env.body.contains(text))
            .count()
    };
    let claims = || here.store.list_records::<Held>(RELEASING_DIR).len();
    let first = "66666666-0000-0000-0000-000000000001";
    let second = "66666666-0000-0000-0000-000000000002";
    let mut crashed = Chat::start(&here.root, "crasher", first, 0);
    let _ = here.peers();
    std::fs::remove_file(crashed.registry()).expect("the gap");
    let held = here.send("crasher", "claimed-then-crashed");
    check(
        held.as_ref().is_ok_and(|o| o.status == "held"),
        format!("held in the gap: {held:?}"),
    );
    die_while_releasing("claimed-then-crashed");
    here.pass();
    check(
        claims() == 1 && copies(first, "claimed-then-crashed") == 0,
        "the claim waits while the process lists no chat".to_string(),
    );
    crashed.register(second, 0);
    here.pass();
    here.pass();
    check(
        copies(second, "claimed-then-crashed") == 1 && copies(first, "claimed-then-crashed") == 0,
        format!(
            "recovered under the new id: {} new, {} old",
            copies(second, "claimed-then-crashed"),
            copies(first, "claimed-then-crashed")
        ),
    );
    check(claims() == 0, "the claim is gone".to_string());
    std::fs::remove_file(crashed.registry()).expect("the gap");
    let _ = here.send("crasher", "claimed-then-ended");
    die_while_releasing("claimed-then-ended");
    crashed.end();
    here.pass();
    check(
        claims() == 0 && copies(second, "claimed-then-ended") == 0,
        format!("a claim of an ended chat is dropped: {}", claims()),
    );

    let _ = std::fs::remove_dir_all(&here.root);
    assert!(failed.is_empty(), "{failed:#?}");
}
