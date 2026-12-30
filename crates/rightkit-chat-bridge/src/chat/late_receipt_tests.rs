//! A received message whose chat answers late (#437): the sender hears `queued`, never a guess
//! and never `delivered` without proof, the message reaches the chat once, and the final receipt
//! follows. Each scenario runs in a process of its own (a hub is one per process): a real store,
//! the hub's own control reader, and a stand-in `agy` that sleeps before it answers.
use super::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SCENARIO: &str = "RIGHTKIT_LATE_SCENARIO";
const CHAT: &str = "11111111-2222-3333-4444-555555555555";
/// Past the 15 s the receiving side waits for a verdict, so the answer is late.
const AGY_SECS: u64 = 19;

fn run_child(scenario: &str) {
    let scratch = std::env::temp_dir().join(format!("rk-late-{scenario}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("scratch");
    let done = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "chat::late_receipt_tests::scenario_process",
            "--exact",
            "--nocapture",
        ])
        .env(SCENARIO, scenario)
        .env("HOME", &scratch)
        .env("TMPDIR", &scratch)
        .env("XDG_STATE_HOME", scratch.join("state"))
        .env("XDG_DATA_HOME", scratch.join("data"))
        .env("XDG_CONFIG_HOME", scratch.join("config"))
        .env_remove("CLAUDE_CODE_MESSAGING_SOCKET")
        .output()
        .expect("child test process");
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        done.status.success(),
        "{scenario}:\n{}\n{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
}

#[test]
fn a_slow_delivery_is_queued_then_reported_delivered_once() {
    run_child("delivered");
}

#[test]
fn a_slow_delivery_that_ends_held_is_never_reported_delivered() {
    run_child("held");
}

#[test]
fn a_repeat_that_outwaits_a_running_delivery_is_queued_not_unknown() {
    run_child("outwaited");
}

/// The scenario's own state folder (`HOME` is the parent's scratch folder).
struct ScratchHost;

impl rightkit_app_host::AppHost for ScratchHost {
    fn state_root(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("chat-state"))
    }
}

#[test]
fn an_update_an_older_computer_cannot_read_is_not_posted_again() {
    run_child("older");
}

#[test]
fn scenario_process() {
    if std::env::var_os(SCENARIO).is_some() {
        rightkit_app_host::install(Box::new(ScratchHost));
    }
    match std::env::var(SCENARIO).as_deref() {
        Ok("delivered") => slow_delivery("SUCCESS", 0, "delivered"),
        Ok("held") => slow_delivery("ERROR", 1, "held"),
        Ok("outwaited") => outwaited(),
        Ok("older") => older_computer(),
        _ => {}
    }
}

#[derive(Clone)]
struct Host;

impl hub::ControlHost for Host {
    const HANDLER_FAILED: &'static str = "handler failed";
    fn active(&self) -> bool {
        true
    }
}

/// This process as the running hub: its heartbeat and its control reader.
fn start_hub(store: &Store) {
    hub::HUB_PROCESS.store(true, std::sync::atomic::Ordering::Release);
    store.write_relay_status("dell").expect("heartbeat");
    std::thread::spawn(|| {
        let mut open = None;
        loop {
            let _ = hub::control_pass(&Host, &mut open);
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

/// A CLI conversation in Antigravity's index and an `agy` that answers after `AGY_SECS`.
fn slow_agy(status: &str, exit: i32) -> PathBuf {
    let home = account_home();
    let index = home.join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(&index).expect("index folder");
    let db = rightkit_db::DbOptions::new(index.join("conversation_summaries.db"))
        .open_writer()
        .expect("index");
    db.execute_batch(&format!(
        "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, \
         last_modified_time TEXT, workspace_uris TEXT, status TEXT); \
         INSERT INTO conversation_summaries VALUES ('{CHAT}', 't', '', '[]', '')"
    ))
    .expect("conversation");
    let bin = home.join(".local").join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let ran = home.join("agy-runs");
    let agy = bin.join("agy");
    std::fs::write(
        &agy,
        format!(
            "#!/bin/sh\necho run >> '{}'\nsleep {AGY_SECS}\necho '{{\"status\":\"{status}\"}}'\nexit {exit}\n",
            ran.display()
        ),
    )
    .expect("agy");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).expect("executable");
    ran
}

fn chat() -> LocalSession {
    let mut chat = hub::test_lane::chat(CHAT);
    chat.kind = "antigravity".to_string();
    chat
}

fn post() -> Envelope {
    Envelope::new(
        Sender {
            device: "Mac".to_string(),
            session: "s-1".to_string(),
            name: "Claude chat on Mac".to_string(),
            harness: "claude".to_string(),
            device_id: "mac-device-id".to_string(),
        },
        Target {
            device: "Dell".to_string(),
            session: CHAT.to_string(),
        },
        "hello",
    )
    .expect("envelope")
}

/// The states of the updates queued for the sending computer.
fn updates(store: &Store) -> Vec<String> {
    store
        .list_records::<receipts::Outbox>(receipts::OUTBOX_DIR)
        .into_iter()
        .map(|(_, item)| item.update.state)
        .collect()
}

fn runs(ran: &Path) -> usize {
    std::fs::read_to_string(ran).map_or(0, |text| text.lines().count())
}

fn wait_for_update(store: &Store) -> Vec<String> {
    let began = Instant::now();
    while updates(store).is_empty() {
        assert!(began.elapsed() < Duration::from_secs(30), "no late update");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Time for a second, wrong one to show.
    std::thread::sleep(Duration::from_millis(500));
    updates(store)
}

fn slow_delivery(status: &str, exit: i32, last: &str) {
    let ran = slow_agy(status, exit);
    let store = Store::open_default().expect("store");
    start_hub(&store);
    let _lane = hub::test_lane::hold();
    hub::test_lane::publish_for(&store, vec![chat()]);
    let env = post();

    let began = Instant::now();
    let first = receive_within(&store, &env, None);
    assert_eq!(
        first.state,
        ReceiptState::Queued,
        "after {:?}: {}",
        began.elapsed(),
        first.detail
    );
    assert!(
        began.elapsed() < Duration::from_secs(AGY_SECS),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(
        updates(&store),
        Vec::<String>::new(),
        "nothing is proven yet"
    );

    // The sender's retry of the same id: no second delivery, and the first's real receipt.
    let again = receive_within(&store, &env, None);
    assert_eq!(again.state.as_str(), last, "{}", again.detail);
    assert_eq!(wait_for_update(&store), vec![last.to_string()]);
    assert_eq!(runs(&ran), 1, "delivered to the chat once");
    let third = receive_within(&store, &env, None);
    assert_eq!(third.state.as_str(), last, "{}", third.detail);
    assert_eq!(runs(&ran), 1);
}

/// Another delivery of the id is running in this hub and stays past the repeat's whole wait.
fn outwaited() {
    let store = Store::open_default().expect("store");
    start_hub(&store);
    let _lane = hub::test_lane::hold();
    hub::test_lane::publish_for(&store, vec![chat()]);
    let env = post();
    assert!(matches!(
        store.begin_delivery(CHAT, &env).expect("record"),
        store::Delivery::New
    ));
    let held = receiving_turn(CHAT, &env, Instant::now()).expect("nobody else has it");
    let repeat = receive_within(&store, &env, None);
    drop(held);
    assert_eq!(repeat.state, ReceiptState::Queued, "{}", repeat.detail);
    assert_eq!(
        updates(&store),
        Vec::<String>::new(),
        "nothing is proven yet"
    );
}

fn scratch_store(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!("chat-late-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp store");
    Store::new(&dir)
}

/// The receiver's late end reaches the sending chat under its own word: only a message the chat
/// or its queue has is `delivered`.
#[test]
fn each_late_end_is_stored_by_the_sender_under_its_own_word() {
    let cases = [
        (ReceiptState::Delivered, "delivered"),
        // Queued with no row in the chat's own queue: it waits in the hook inbox here.
        (ReceiptState::Queued, "held"),
        (ReceiptState::Sent, "sent"),
        (ReceiptState::Held, "held"),
        (ReceiptState::Refused, "refused"),
    ];
    for (state, word) in cases {
        let receiver = scratch_store(&format!("{}-to", state.as_str()));
        let sender = scratch_store(&format!("{}-from", state.as_str()));
        let env = post();
        let link = links::Link {
            device: "Dell".to_string(),
            device_id: Some("dell-id".to_string()),
            ..links::Link::default()
        };
        receipts::note_outbound(&sender, &env, &link);
        receipts::late_delivered(&receiver, CHAT, &env, state, receipts::LATE_AFTER_MS);
        let update = receiver
            .list_records::<receipts::Outbox>(receipts::OUTBOX_DIR)
            .pop()
            .expect("an update")
            .1
            .update;
        let caller = mesh::Caller {
            device_id: "dell-id".to_string(),
            name: "Dell".to_string(),
            owner: true,
            role: MemberRole::Computer,
        };
        assert_eq!(
            receipts::apply_remote_from(&sender, update, Some(&caller)),
            Ok(true),
            "{word}"
        );
        let stored: Vec<String> = sender
            .receipts_after("s-1", 0)
            .into_iter()
            .map(|u| u.state)
            .collect();
        assert_eq!(stored, vec![word.to_string()]);
    }
}

#[test]
fn a_message_in_the_chat_s_own_queue_is_delivered() {
    let store = scratch_store("own-queue");
    let env = post();
    receipts::watch_codex_queue(&store, &env, "queue-row-1", "Codex chat");
    receipts::late_delivered(
        &store,
        CHAT,
        &env,
        ReceiptState::Queued,
        receipts::LATE_AFTER_MS,
    );
    assert_eq!(updates(&store), vec!["delivered".to_string()]);
}

/// A paired computer on chat-bridge 0.3.11, which has no `sent` or `held`: this is what its
/// `chat.receipt` answers to either, word for word (run against the published 0.3.11).
struct OlderComputer;

impl mesh::MeshChat for OlderComputer {
    fn peers(&self) -> Vec<mesh::MeshPeer> {
        vec![mesh::MeshPeer {
            device_id: "mac-device-id".to_string(),
            name: "Mac".to_string(),
        }]
    }

    fn call(
        &self,
        _device_id: &str,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, mesh::MeshFailure> {
        Ok(serde_json::json!({
            "ok": false,
            "code": "invalid-receipt",
            "error": "unknown receipt state held",
        }))
    }
}

fn older_computer() {
    mesh::set_provider(std::sync::Arc::new(OlderComputer));
    let store = Store::open_default().expect("store");
    receipts::late_delivered(
        &store,
        CHAT,
        &post(),
        ReceiptState::Held,
        receipts::LATE_AFTER_MS,
    );
    assert_eq!(updates(&store), vec!["held".to_string()]);
    receipts::drain_outbox(&store);
    assert_eq!(updates(&store), Vec::<String>::new(), "not posted again");
}
