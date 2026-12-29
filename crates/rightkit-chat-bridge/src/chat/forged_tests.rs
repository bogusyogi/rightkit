use super::*;

fn link(device: &str, ssh: &str, key: Option<&str>) -> links::Link {
    links::Link {
        device: device.to_string(),
        ssh: ssh.to_string(),
        chat_key: key.map(str::to_string),
        ..links::Link::default()
    }
}

fn fresh(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!("chat-forged-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp store");
    Store::new(&dir)
}

/// A receiver whose ssh link to the sender pins the sender's device id and chat key, and a
/// post from that sender, signed for the receiver when `signed`.
fn linked_pair(name: &str, signed: bool) -> (Store, Envelope) {
    linked_pair_with_mode(name, signed, "")
}

fn linked_pair_with_mode(name: &str, signed: bool, mode: &str) -> (Store, Envelope) {
    let sender = fresh(&format!("{name}-from"));
    let receiver = fresh(&format!("{name}-to"));
    let mut to_sender = link("Mac", "mac.local", chat_public_key(&sender).as_deref());
    to_sender.device_id = Some(local_device_id(&sender));
    receiver.save_links(&[to_sender]).expect("links");
    let env = Envelope::new(
        Sender {
            device: "Mac".to_string(),
            session: "s-1".to_string(),
            name: "Claude chat on Mac".to_string(),
            harness: "claude".to_string(),
            device_id: local_device_id(&sender),
        },
        Target {
            device: "Dell".to_string(),
            session: "s-2".to_string(),
        },
        "hello",
    )
    .expect("envelope");
    let mut to_receiver = link("Dell", "dell", None);
    to_receiver.device_id = Some(local_device_id(&receiver));
    let mut env = env;
    env.verified = !mode.is_empty();
    env.mode = mode.to_string();
    let env = if signed {
        seal(&sender, &to_receiver, env)
    } else {
        env
    };
    (receiver, env)
}

#[test]
fn a_post_signed_by_the_pinned_key_is_not_refused() {
    let (receiver, env) = linked_pair("signed", true);
    assert!(!env.sig.is_empty(), "the sender has a chat key");
    assert_eq!(forged_sender_detail(&receiver, &env), None);
}

#[test]
fn an_unsigned_post_naming_a_keyed_computer_is_refused_through_receive() {
    let (receiver, env) = linked_pair("unsigned", false);
    assert!(forged_sender_detail(&receiver, &env).is_some());
    let receipt = receive(&receiver, &env);
    assert_eq!(receipt.state, ReceiptState::Refused);
    assert!(
        receipt.detail.contains("claims to be from \"Mac\""),
        "{}",
        receipt.detail
    );
}

#[test]
fn the_device_id_in_another_case_still_names_the_computer() {
    let (receiver, mut env) = linked_pair("case", false);
    env.from.device_id = env.from.device_id.to_uppercase();
    assert!(forged_sender_detail(&receiver, &env).is_some());
}

#[test]
fn this_computer_s_own_id_in_another_case_is_its_own() {
    let (receiver, mut env) = linked_pair("own", false);
    env.from.device_id = local_device_id(&receiver).to_uppercase();
    assert!(claims_this_computer(&receiver, &env));
    assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
}

#[test]
fn a_post_with_no_linked_device_id_is_not_judged_by_its_name() {
    let (receiver, mut env) = linked_pair("noid", false);
    env.from.device_id = String::new();
    assert_eq!(forged_sender_detail(&receiver, &env), None);
    env.from.device_id = "an-unlinked-computer".to_string();
    assert_eq!(forged_sender_detail(&receiver, &env), None);
}

#[test]
fn the_twin_s_pinned_key_counts_when_the_device_link_pins_none() {
    let dev = link("Mac", "mesh:dev-1", None);
    let ssh = link("Mac", "mac.local", Some("bb"));
    assert!(forged_by(&dev, Some(&ssh), |_| false).is_some());
    assert!(forged_by(&dev, Some(&ssh), |l| l.ssh == "mac.local").is_none());
    assert!(forged_by(&dev, Some(&ssh), |l| l.ssh == "mesh:dev-1").is_some());
}

#[test]
fn an_unmeshed_post_naming_a_device_link_only_computer_is_let_through() {
    // B may post here over its own ssh link when the device link fails, signed with a key
    // this computer never pinned: delivered marked unverified, not refused.
    assert!(forged_by(&link("Mac", "mesh:dev-1", None), None, |_| false).is_none());
}

/// Paired computers for the test thread that set them; other tests' threads see none, so the
/// one process-wide provider does not change their links. `chat.deliver` answers delivered.
struct TestMesh;

thread_local! {
    static TEST_PEERS: std::cell::RefCell<Vec<mesh::MeshPeer>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// `Some(calls so far)`: the link drops after each delivery is written.
    static TEST_DROPS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

impl mesh::MeshChat for TestMesh {
    fn peers(&self) -> Vec<mesh::MeshPeer> {
        TEST_PEERS.with(|p| p.borrow().clone())
    }
    fn call(
        &self,
        _device_id: &str,
        method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, mesh::MeshFailure> {
        if method == mesh::DELIVER && TEST_DROPS.with(|d| d.get().is_some()) {
            TEST_DROPS.with(|d| d.set(d.get().map(|calls| calls + 1)));
            return Err(mesh::MeshFailure::new(
                "request_failed",
                "the link dropped",
                true,
            ));
        }
        if method == mesh::DELIVER {
            return Ok(json!({"status": "delivered", "detail": "Delivered."}));
        }
        Err(mesh::MeshFailure {
            code: "test_unanswered".to_string(),
            message: "not answered in this test".to_string(),
            may_have_arrived: false,
        })
    }
}

fn paired(peers: &[(&str, &str)]) {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| mesh::set_provider(std::sync::Arc::new(TestMesh)));
    TEST_PEERS.with(|p| {
        *p.borrow_mut() = peers
            .iter()
            .map(|(id, name)| mesh::MeshPeer {
                device_id: (*id).to_string(),
                name: (*name).to_string(),
            })
            .collect();
    });
}

#[test]
fn a_signed_ssh_fallback_keeps_its_sender_and_separate_mode_proof() {
    let (receiver, mut env) = linked_pair_with_mode("fallback-signed", true, "prompting");
    paired(&[("mesh-fallback", "Mac")]);
    let named = sender_link(&receiver, &env).expect("linked sender");
    assert_eq!(mesh::mesh_id(&named), Some("mesh-fallback"));
    assert_eq!(forged_sender_detail(&receiver, &env), None);
    let origin = origin_in(Some(&receiver), &env);
    assert!(!origin.unverified);
    assert!(origin.sender_verified);
    assert_eq!(sender_mode_in(Some(&receiver), &env), Some("prompting"));
    env.mode = "bypass".to_string();
    assert_eq!(sender_mode_in(Some(&receiver), &env), None);
    env.body.push('!');
    assert!(!origin_in(Some(&receiver), &env).sender_verified);
    assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
    paired(&[]);
}

#[test]
fn a_twin_without_a_pinned_key_cannot_vouch_for_a_chat() {
    let (receiver, env) = linked_pair_with_mode("fallback-unpinned", true, "prompting");
    let mut links = receiver.links();
    links[0].chat_key = None;
    receiver.save_links(&links).expect("links");
    paired(&[("mesh-unpinned", "Mac")]);
    assert_eq!(forged_sender_detail(&receiver, &env), None);
    let origin = origin_in(Some(&receiver), &env);
    assert!(origin.unverified);
    assert!(!origin.sender_verified);
    assert_eq!(sender_mode_in(Some(&receiver), &env), None);
    paired(&[]);
}

#[test]
fn the_twin_s_key_refuses_an_unsigned_post_through_the_store() {
    let (receiver, env) = linked_pair("twin-store", false);
    let mut links = receiver.links();
    links[0].device = "TwinBox".to_string();
    receiver.save_links(&links).expect("links");
    paired(&[("mesh-twin-store", "TwinBox")]);
    // The sender is named by its device link; only its ssh twin pins the key.
    let named = sender_link(&receiver, &env).expect("the sender's link");
    assert_eq!(mesh::mesh_id(&named), Some("mesh-twin-store"));
    assert!(forged_sender_detail(&receiver, &env).is_some());
    assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
    paired(&[]);
}

#[test]
fn a_namesake_listed_first_never_takes_the_twin_of_the_computer_its_id_names() {
    let (receiver, _) = linked_pair("same-name", false);
    let mut links = receiver.links();
    links[0].device = "SameBox".to_string();
    receiver.save_links(&links).expect("links");
    let pinned = links[0]
        .device_id
        .clone()
        .expect("the ssh link pins the sender's id");
    let (a, b) = (
        link("SameBox", "mesh:mesh-same-a", None),
        link("SameBox", "mesh:mesh-same-b", None),
    );
    links::remember_chat_id(&receiver, &b, &pinned);
    for order in [
        [("mesh-same-a", "SameBox"), ("mesh-same-b", "SameBox")],
        [("mesh-same-b", "SameBox"), ("mesh-same-a", "SameBox")],
    ] {
        paired(&order);
        assert!(links::twin_of(&receiver, &a).is_none(), "{order:?}");
        assert_eq!(
            links::twin_of(&receiver, &b).map(|t| t.ssh),
            Some("mac.local".to_string()),
            "{order:?}"
        );
    }
    paired(&[]);
}

#[test]
fn a_namesake_whose_known_id_conflicts_with_the_ssh_pin_takes_no_twin_or_key() {
    let (receiver, mut env) = linked_pair("conflict", false);
    let mut links = receiver.links();
    links[0].device = "ConflictBox".to_string();
    receiver.save_links(&links).expect("links");
    let other = link("ConflictBox", "mesh:mesh-conflict", None);
    links::remember_chat_id(&receiver, &other, "another-computer-chat-id");
    paired(&[("mesh-conflict", "ConflictBox")]);
    assert!(links::twin_of(&receiver, &other).is_none());
    env.from.device_id = "mesh-conflict".to_string();
    assert!(forged_sender_detail(&receiver, &env).is_none());
    paired(&[]);
}

#[test]
fn an_ambiguous_name_decides_no_twin() {
    let (receiver, _) = linked_pair("ambiguous", false);
    let mut links = receiver.links();
    links[0].device = "TwoBox".to_string();
    links[0].device_id = None;
    receiver.save_links(&links).expect("links");
    paired(&[("mesh-two-a", "TwoBox"), ("mesh-two-b", "TwoBox")]);
    assert!(links::twin_of(&receiver, &link("TwoBox", "mesh:mesh-two-a", None)).is_none());
    assert!(links::twin_of(&receiver, &link("TwoBox", "mesh:mesh-two-b", None)).is_none());
    paired(&[]);
}

#[test]
fn this_computer_s_own_id_in_another_case_names_no_link() {
    let (receiver, mut env) = linked_pair("own-link", false);
    // A link to this computer itself (ssh to localhost) pins this computer's own id.
    let mut own = link("Loopback", "localhost", None);
    own.device_id = Some(local_device_id(&receiver));
    let mut links = receiver.links();
    links.push(own);
    receiver.save_links(&links).expect("links");
    env.from.device_id = local_device_id(&receiver).to_uppercase();
    assert!(sender_link(&receiver, &env).is_none());
}

#[test]
fn a_link_that_drops_mid_send_is_unknown_and_not_sent_again() {
    let store = fresh("dropped-link");
    paired(&[("mesh-drop-box", "DropBox")]);
    TEST_DROPS.with(|d| d.set(Some(0)));
    let dropped = links::find(&store, "DropBox").expect("a link");
    let env = Envelope::new(
        Sender {
            device: "Dell".into(),
            session: "s-1".into(),
            name: "Claude chat".into(),
            harness: "claude".into(),
            device_id: String::new(),
        },
        Target {
            device: "DropBox".into(),
            session: "s-9".into(),
        },
        "run it once",
    )
    .expect("an envelope");
    let (posted, _) = links::post_traced_in(&store, &dropped, &env);
    let calls = TEST_DROPS.with(|d| d.replace(None));
    paired(&[]);
    let receipt = posted.expect("a receipt, not a failure");
    assert_eq!(receipt["status"], "unknown", "{receipt}");
    assert_eq!(calls, Some(1));
}

#[test]
fn a_file_send_s_receipt_names_the_files_through_the_send() {
    // The send reads its sender's harness from a real roster sweep (`FromChat::read` ->
    // `harness_of_chat` -> `roster::local_sessions`), which walks the Desktop folders over the
    // process-wide memo that the roster's own tests swap; it takes their guard, so it never
    // runs in the middle of one of them.
    let _serial = roster::lock_fixtures::serial();
    let store = fresh("file-send");
    paired(&[("mesh-file-box", "FileBox")]);
    let file = std::env::temp_dir().join(format!("chat-file-send-{}.txt", std::process::id()));
    std::fs::write(&file, b"hello").expect("a file");
    let me = Identity {
        alias: "Dell".to_string(),
    };
    let from = Caller {
        id: "s-1".to_string(),
        name: "Claude chat".to_string(),
        reply_socket: None,
        detected: false,
    };
    let outcome = send_with_files_traced(
        &store,
        &me,
        &from,
        FileTarget::Reply {
            device: "FileBox",
            session: "s-9",
        },
        "see the file",
        std::slice::from_ref(&file),
        &|_| Ok(()),
        "m-file-send",
    )
    .expect("a receipt");
    paired(&[]);
    let _ = std::fs::remove_file(&file);
    assert_eq!(outcome.status, "delivered", "{}", outcome.detail);
    assert!(
        outcome
            .detail
            .contains("1 file(s) (5 bytes) went to that computer"),
        "{}",
        outcome.detail
    );
}

#[test]
fn an_ssh_link_before_its_key_is_pinned_lets_the_post_through() {
    assert!(forged_by(&link("Mac", "mac.local", None), None, |_| false).is_none());
    let dev = link("Mac", "mesh:dev-1", None);
    assert!(forged_by(&dev, Some(&link("Mac", "mac.local", None)), |_| false).is_none());
}

fn outcome(status: &str) -> SendOutcome {
    SendOutcome {
        msg_id: "m-1".to_string(),
        to: placeholder("Claude chat", "Mac"),
        status: status.to_string(),
        detail: "Delivered.".to_string(),
    }
}

#[test]
fn a_file_send_s_receipt_names_the_files_after_its_detail() {
    let done = with_file_receipt(outcome("delivered"), 2, 10);
    assert!(done.detail.starts_with("Delivered. "), "{}", done.detail);
    assert!(
        done.detail
            .contains("2 file(s) (10 bytes) went to that computer")
    );
    let held = with_file_receipt(outcome("held"), 1, 5);
    assert!(held.detail.contains("held there"), "{}", held.detail);
    assert_eq!(
        with_file_receipt(outcome("refused"), 1, 5).detail,
        "Delivered."
    );
}

#[test]
fn a_file_receipt_line_for_each_state() {
    for state in [
        ReceiptState::Delivered,
        ReceiptState::Queued,
        ReceiptState::Sent,
    ] {
        let line = file_receipt_line(state, 2, 10).expect("a line");
        assert!(
            line.contains("2 file(s) (10 bytes) went to that computer"),
            "{line}"
        );
    }
    for state in [
        ReceiptState::Refused,
        ReceiptState::Unknown,
        ReceiptState::Unsupported,
    ] {
        assert!(file_receipt_line(state, 1, 5).is_none());
    }
}
