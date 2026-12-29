use super::*;

fn inbox(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("chat-parked-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("thread-1").join("claimed")).expect("an inbox");
    root
}

fn waiting(root: &Path, id: &str) {
    let label = super::super::brand::brand().chat_label();
    std::fs::write(
        root.join("thread-1").join(format!("{id}.txt")),
        format!("[{label} from Codex chat \"Gate boss\"; id {id}; reply: x]\nthe body"),
    )
    .expect("a message");
}

#[test]
fn only_a_message_the_busy_route_parked_is_listed() {
    let root = inbox("only-parked");
    waiting(&root, "m-held");
    waiting(&root, "m-busy");
    park_in(&root, "thread-1", "m-busy");
    let listed = parked_in(&root, Duration::ZERO);
    assert_eq!(
        listed,
        vec![Parked {
            thread: "thread-1".to_string(),
            id: "m-busy".to_string(),
            sender: "Codex chat \"Gate boss\"".to_string(),
        }]
    );
    assert!(parked_in(&root, Duration::from_secs(3600)).is_empty());
}

#[test]
fn a_parked_message_is_taken_for_its_wake_line_once() {
    let root = inbox("once");
    waiting(&root, "m-1");
    park_in(&root, "thread-1", "m-1");
    assert!(take_parked_in(&root, "thread-1", "m-1"));
    assert!(!take_parked_in(&root, "thread-1", "m-1"));
    assert!(parked_in(&root, Duration::ZERO).is_empty());
}

#[test]
fn a_parked_message_a_hook_run_claimed_is_never_taken_and_its_record_goes() {
    let root = inbox("claimed");
    waiting(&root, "m-1");
    park_in(&root, "thread-1", "m-1");
    let claimed = root.join("thread-1").join("claimed").join("m-1.5.claimed");
    std::fs::write(&claimed, b"").expect("a claim");
    assert!(parked_in(&root, Duration::ZERO).is_empty());
    assert!(!root.join("thread-1").join("parked").join("m-1").exists());
    park_in(&root, "thread-1", "m-1");
    assert!(!take_parked_in(&root, "thread-1", "m-1"));
}

#[test]
fn a_parked_message_already_handed_over_is_never_taken() {
    let root = inbox("gone");
    park_in(&root, "thread-1", "m-1");
    assert!(!take_parked_in(&root, "thread-1", "m-1"));
    assert!(parked_in(&root, Duration::ZERO).is_empty());
}

#[test]
fn an_unsafe_name_is_never_parked_or_taken() {
    let root = inbox("unsafe");
    park_in(&root, "../thread-1", "m-1");
    park_in(&root, "thread-1", "../m-1");
    assert!(!root.join("thread-1").join("parked").exists());
    assert!(!take_parked_in(&root, "thread-1", "../m-1"));
}
