//! A reply to a chat whose Claude has exited (bogusyogi/prana#793). Linux only: the registry
//! file's `procStart` is written in Linux's own shape.

use super::*;

/// `procStart` as Claude writes it on Linux: field 22 of `/proc/<pid>/stat`.
fn ticks(pid: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("a live process");
    let after = &stat[stat.rfind(')').expect("a command name") + 1..];
    after.split_whitespace().nth(19).expect("start").to_string()
}

fn session(id: &str, name: &str) -> LocalSession {
    LocalSession {
        id: id.to_string(),
        kind: "claude".to_string(),
        name: name.to_string(),
        cwd: String::new(),
        status: "idle".to_string(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::Value::Null,
    }
}

fn caller(id: &str) -> Caller {
    Caller {
        id: id.to_string(),
        name: "Claude chat".to_string(),
        reply_socket: None,
        detected: true,
    }
}

struct Sent {
    store: Store,
    me: Identity,
    sender: String,
    recipient: String,
    message: String,
}

/// A chat with its own process and registry file sends a message, then exits.
fn sent_then_exited(case: u32) -> Sent {
    let sender = format!("7930000{case}-0000-4000-8000-{:012}", std::process::id());
    let recipient = format!("7931000{case}-0000-4000-8000-{:012}", std::process::id());
    let claude = account_home().join(".claude");
    let sessions = claude.join("sessions");
    let project = claude.join("projects").join(format!("p-{sender}"));
    std::fs::create_dir_all(&sessions).expect("sessions");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::write(project.join(format!("{sender}.jsonl")), "{}\n").expect("transcript");
    let dir = std::env::temp_dir().join(format!("chat-offline-{}", random_hex(8)));
    std::fs::create_dir_all(&dir).expect("a state folder");
    let store = Store::new(&dir);
    let me = Identity {
        alias: "box".to_string(),
    };

    let mut process = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("the chat's process");
    let pid = process.id();
    let registry = sessions.join(format!("{pid}.json"));
    let file = serde_json::json!({
        "pid": pid, "sessionId": sender, "entrypoint": "cli",
        "procStart": ticks(pid), "pidDomain": "linux:test",
    });
    std::fs::write(&registry, file.to_string()).expect("registry file");
    SENDER_PROCESSES.with(|found| found.borrow_mut().clear());
    CAPTURING_SENDER.set(true);
    let read = |path: &std::path::Path| std::fs::read(path);
    let (proven_caller, notes) = registry_chat_with(
        &[],
        std::slice::from_ref(&sessions),
        pid,
        &read,
        &deliver_claude::start_check,
        Duration::ZERO,
    );
    CAPTURING_SENDER.set(false);
    assert!(proven_caller.is_some_and(|c| c.detected), "{notes:?}");

    let message = new_trace_id();
    let peer = Peer {
        session: recipient.clone(),
        kind: "claude".to_string(),
        ..placeholder("the recipient", &me.alias)
    };
    let env = outgoing_envelope(EnvelopeAsk {
        store: &store,
        me: &me,
        from: &caller(&sender),
        peer: &peer,
        text: "question",
        attachment: None,
        id: &message,
        from_chat: None,
    })
    .expect("an envelope");
    let proof = sender_process_of(&sender);
    let receipt = deliver_local_via_proven(
        &store,
        &session(&recipient, "Same title"),
        &env,
        None,
        proof.as_ref(),
    );
    assert_eq!(receipt.state, ReceiptState::Held, "{}", receipt.detail);

    process.kill().expect("the chat exits");
    process.wait().expect("reaped");
    std::fs::remove_file(registry).expect("Claude removes its registry file");
    Sent {
        store,
        me,
        sender,
        recipient,
        message,
    }
}

impl Sent {
    fn reply(&self, answering: &str) -> Result<SendOutcome, ChatError> {
        send_local_reply_traced(
            &self.store,
            &self.me,
            &caller(&self.recipient),
            &self.sender,
            "answer",
            &new_trace_id(),
            answering,
        )
    }

    fn inbox_of(&self, id: &str) -> usize {
        self.store.read_inbox(id).len()
    }
}

#[test]
fn a_reply_waits_for_the_exited_chat_and_reaches_it_once_on_resume() {
    let sent = sent_then_exited(1);
    sent.store
        .write_relay_status(&sent.me.alias)
        .expect("a running hub");
    let other = "79320000-0000-4000-8000-000000000000";

    let outcome = sent.reply(&sent.message).expect("the reply is kept");
    assert_eq!(outcome.status, "held", "{}", outcome.detail);
    release_stopped(&sent.store, &[session(other, "Claude chat")]);
    assert_eq!(sent.inbox_of(&sent.sender), 0, "nothing before the resume");

    let resumed = [
        session(other, "Claude chat"),
        session(&sent.sender, "Claude chat"),
    ];
    release_stopped(&sent.store, &resumed);
    release_stopped(&sent.store, &resumed);
    assert_eq!(sent.inbox_of(&sent.sender), 1, "handed over once");
    assert_eq!(
        sent.inbox_of(other),
        0,
        "never to a chat with the same title"
    );
}

#[test]
fn a_reply_without_a_running_hub_is_kept_in_the_exited_chats_inbox() {
    let sent = sent_then_exited(2);
    let outcome = sent.reply(&sent.message).expect("the reply is kept");
    assert_eq!(outcome.status, "held", "{}", outcome.detail);
    assert_eq!(sent.inbox_of(&sent.sender), 1);
}

#[test]
fn a_reply_to_an_unknown_message_is_still_refused() {
    let sent = sent_then_exited(3);
    let refused = sent.reply("no-such-message").expect_err("refused");
    assert!(matches!(refused, ChatError::NotFound(_)), "{refused}");
    assert_eq!(sent.inbox_of(&sent.sender), 0);
}
