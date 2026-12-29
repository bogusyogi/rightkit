use super::*;
use crate::chat::envelope::Sender;
use crate::chat::envelope::Target;

/// A store in a temporary folder of its own, removed on drop (after a failure too).
pub(in crate::chat) struct Scratch(PathBuf);

impl Scratch {
    pub(in crate::chat) fn new(name: &str) -> (Scratch, Store) {
        let dir = std::env::temp_dir().join(format!("chat-reads-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("chat")).expect("temp store");
        let store = Store::new(&dir);
        (Scratch(dir), store)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_users_words_are_stamped_only_after_the_owner_turns_it_on() {
    let (_scratch, store) = Scratch::new("stamp-default");
    assert!(!store.stamp_user_words());
    store.set_stamp_user_words(true).expect("the policy file");
    assert!(store.stamp_user_words());
}

#[test]
fn a_policy_file_with_a_byte_order_mark_is_read() {
    let (scratch, _store) = Scratch::new("policy-bom");
    let path = scratch.0.join("policy.json");
    fs::write(&path, b"\xEF\xBB\xBF{\"enabled\":true}").expect("policy file");

    match read_policy_file(&path).0 {
        PolicyFile::Object(map) => assert_eq!(map["enabled"], true),
        _ => panic!("the policy file was read as untrusted"),
    }
}

#[test]
fn a_damaged_delivery_record_refuses_a_delivery_instead_of_forgetting_it() {
    let (_scratch, store) = Scratch::new("damaged-delivery");
    let path = store.delivered_path("s-1");
    fs::create_dir_all(path.parent().expect("a folder")).expect("delivered folder");
    fs::write(&path, b"{").expect("damaged record");

    assert!(store.begin_delivery("s-1", &message()).is_err());
    assert_eq!(fs::read(&path).expect("record kept"), b"{");
}

/// A folder where the file belongs: reading it fails, and not as "not found".
fn unreadable(path: &Path) {
    fs::create_dir_all(path).expect("folder in place of the file");
}

pub(in crate::chat) fn message() -> Envelope {
    Envelope::new(
        Sender {
            device: "there".to_string(),
            session: "s-1".to_string(),
            name: "chat on there".to_string(),
            harness: String::new(),
            device_id: String::new(),
        },
        Target {
            device: "here".to_string(),
            session: "s-2".to_string(),
        },
        "hello",
    )
    .expect("envelope")
}

/// Leave `env` in the record of chat `s-2` as in progress in a process that is gone.
pub(in crate::chat) fn abandoned(store: &Store, env: &Envelope) {
    assert_eq!(
        store.begin_delivery("s-2", env).expect("claim"),
        Delivery::New
    );
    // No process has this pid.
    let path = store.delivered_path("s-2");
    let text = fs::read_to_string(&path).expect("record").replace(
        &format!("\"pid\":{}", std::process::id()),
        "\"pid\":2147483646",
    );
    fs::write(&path, text).expect("record");
}

#[test]
fn an_abandoned_message_a_hook_holds_gets_no_second_copy() {
    let (_scratch, store) = Scratch::new("hooked");
    let env = message();
    abandoned(&store, &env);
    let waiting = store.root().join("claude-inbox").join("s-2");
    fs::create_dir_all(&waiting).expect("hook inbox");
    fs::write(waiting.join(format!("{}.txt", env.id)), b"hello").expect("waiting");
    assert!(crate::chat::keep_unanswered(&store, "s-2", &env));
    assert!(store.read_inbox("s-2").is_empty());
    assert!(matches!(
        store.peek_delivery("s-2", &env),
        Delivery::Done { state, .. } if state == "queued"
    ));
}

#[test]
fn an_unreadable_state_file_is_not_changed() {
    let (_scratch, store) = Scratch::new("state");
    unreadable(&store.root().join("state.json"));
    let mut ran = false;
    let result = store.update_state("state.json", |_: &mut Vec<String>| ran = true);
    assert!(result.is_err());
    assert!(!ran, "the change ran on an empty value");
}

#[test]
fn a_links_file_that_does_not_parse_is_an_error_and_stays() {
    let (_scratch, store) = Scratch::new("links");
    fs::write(store.links_path(), b"not json").expect("links");
    assert!(crate::chat::links::remove(&store, "Mac").is_err());
    assert_eq!(fs::read(store.links_path()).expect("kept"), b"not json");
}

#[test]
fn an_unreadable_inbox_cursor_stops_the_append_and_the_reads() {
    let (_scratch, store) = Scratch::new("inbox");
    unreadable(&store.cursor_path("s-2"));
    assert!(store.append_inbox("s-2", &message()).is_err());
    assert!(store.read_inbox("s-2").is_empty(), "a line was appended");
    assert!(store.take_unread_ack("s-2", None, false).is_err());
    assert!(store.ack_inbox("s-2", 0).is_err());
}

#[test]
fn an_unreadable_inbox_file_is_an_error_for_unread_messages() {
    let (_scratch, store) = Scratch::new("inbox-unread");
    unreadable(&store.inbox_path("s-3"));
    assert!(store.take_unread_ack("s-3", None, true).is_err());
}

#[test]
fn two_first_runs_in_one_folder_share_one_id() {
    let (_scratch, store) = Scratch::new("cwd-id");
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| store.cwd_session_id("/work/project", "claude"));
        let b = scope.spawn(|| store.cwd_session_id("/work/project", "claude"));
        (a.join().expect("first run"), b.join().expect("second run"))
    });
    assert_eq!(first.expect("first id"), second.expect("second id"));
}

#[test]
fn a_damaged_inbox_line_is_counted_and_the_messages_around_it_are_read() {
    let (_scratch, store) = Scratch::new("inbox-damaged");
    assert_eq!(store.inbox_damaged("s-2").expect("no inbox yet"), 0);
    store.append_inbox("s-2", &message()).expect("first");
    append_text(&store.inbox_path("s-2"), "{broken\n").expect("damage");
    store.append_inbox("s-2", &message()).expect("second");

    assert_eq!(store.read_inbox("s-2").len(), 2);
    assert_eq!(store.inbox_damaged("s-2").expect("readable"), 1);
    unreadable(&store.inbox_path("s-9"));
    assert!(store.inbox_damaged("s-9").is_err());
}

#[test]
fn shortening_an_inbox_keeps_its_damaged_lines_aside() {
    let (_scratch, mut store) = Scratch::new("inbox-damaged-cap");
    store.append_inbox("s-2", &message()).expect("first");
    append_text(&store.inbox_path("s-2"), "{broken\n").expect("damage");
    store.inbox_cap = 1;
    store.append_inbox("s-2", &message()).expect("second");

    assert_eq!(
        fs::read(store.damaged_path("s-2")).expect("set aside"),
        b"{broken\n"
    );
    assert_eq!(store.read_inbox("s-2").len(), 1);
    assert_eq!(store.inbox_damaged("s-2").expect("readable"), 1);
}

#[test]
fn an_unreadable_inbox_does_not_move_the_cursor() {
    let (_scratch, store) = Scratch::new("inbox-ack");
    unreadable(&store.inbox_path("s-3"));
    assert!(store.ack_inbox("s-3", 1).is_err());
    assert!(!store.cursor_path("s-3").exists(), "the cursor moved");
}

#[test]
fn an_unreadable_receipt_cursor_is_an_error() {
    let (_scratch, store) = Scratch::new("receipts");
    unreadable(&store.receipt_cursor_path("s-1"));
    assert!(store.ack_receipts("s-1", 0).is_err());
    assert!(store.take_receipt_notice("s-1", now_ms(), 0, 1).is_err());
}

#[test]
fn a_queued_file_that_is_no_envelope_is_set_aside() {
    let (_scratch, store) = Scratch::new("outbound");
    let file = store.outbound_dir().join("0000000000000001.json");
    fs::create_dir_all(store.outbound_dir()).expect("outbound");
    fs::write(&file, b"not json").expect("queued file");
    assert!(store.outbound().is_empty());
    let aside = file.with_extension("unreadable");
    assert_eq!(fs::read(aside).expect("kept"), b"not json");
}

#[cfg(unix)]
#[test]
fn a_queued_file_that_cannot_be_read_stays() {
    let (_scratch, store) = Scratch::new("outbound-link");
    let file = store.outbound_dir().join("0000000000000001.json");
    fs::create_dir_all(store.outbound_dir()).expect("outbound");
    // The store follows no link, so reading this one fails.
    std::os::unix::fs::symlink("nowhere", &file).expect("link");
    assert!(store.outbound().is_empty());
    assert!(fs::symlink_metadata(&file).is_ok(), "the file was removed");
}

#[test]
fn an_unanswered_message_whose_delivery_died_is_kept_in_the_inbox() {
    let (_scratch, store) = Scratch::new("abandoned");
    let env = message();
    abandoned(&store, &env);
    crate::chat::keep_unanswered(&store, "s-2", &env);
    assert_eq!(store.read_inbox("s-2").len(), 1);
    assert!(matches!(
        store.peek_delivery("s-2", &env),
        Delivery::Done { state, .. } if state == "held"
    ));
}

#[test]
fn an_oversized_policy_file_lists_no_extra_claude_homes() {
    let (scratch, store) = Scratch::new("policy-homes-size");
    let padded = format!(
        "{{\"claudeHomes\":[\"/tmp/extra/.claude\"],\"pad\":\"{}\"}}",
        "x".repeat(5 * 1024 * 1024)
    );
    fs::write(scratch.0.join("chat").join("policy.json"), padded).expect("policy file");
    assert!(store.claude_homes().is_empty());
}

#[test]
fn a_policy_file_within_the_cap_lists_its_claude_homes() {
    let (scratch, store) = Scratch::new("policy-homes-listed");
    fs::write(
        scratch.0.join("chat").join("policy.json"),
        r#"{"claudeHomes":["/tmp/extra/.claude",""]}"#,
    )
    .expect("policy file");
    assert_eq!(
        store.claude_homes(),
        vec![PathBuf::from("/tmp/extra/.claude")]
    );
}
