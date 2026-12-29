use super::*;

fn store(name: &str) -> (std::path::PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("chat-notify-{name}-{}", random_hex(8)));
    std::fs::create_dir_all(&dir).expect("a state folder");
    let store = Store::new(&dir);
    (dir, store)
}

fn message(id: &str, notify: bool) -> Envelope {
    let mut env = store::read_fault_fixtures::message();
    env.id = id.to_string();
    env.notify = notify;
    env
}

#[test]
fn a_notice_is_still_one_after_a_restart_and_takes_no_reply() {
    let (dir, store) = store("reply");
    let chat = hub::test_lane::chat("receiver");
    for env in [message("m-notice", true), message("m-ask", false)] {
        save_reply_route_for(&store, &chat, &env).expect("a route");
        store.append_inbox(&chat.id, &env).expect("kept");
    }
    let store = Store::new(&dir);
    let why = answerable_route(&store, "m-notice").expect_err("no reply");
    assert!(why.contains("notify-only"), "{why}");
    assert!(answerable_route(&store, "m-ask").is_ok());
    let kept: Vec<bool> = store
        .read_inbox(&chat.id)
        .iter()
        .map(|e| e.env.notify)
        .collect();
    assert_eq!(kept, [true, false]);

    // A native answer names no message: it is dropped only when every message was a notice.
    let from = message("m", false).from.session;
    assert!(!only_notices(&store, &chat.id, &from, 0));
    let mut other = message("m-other", true);
    other.from.session = "only-notifies".to_string();
    save_reply_route_for(&store, &chat, &other).expect("a route");
    assert!(only_notices(&store, &chat.id, "only-notifies", 0));
    assert!(!only_notices(&store, &chat.id, "never-wrote", 0));
}

#[test]
fn a_notice_goes_only_to_a_computer_whose_listing_says_it_takes_them() {
    let (_dir, store) = store("older");
    let link = links::Link {
        device: "dell".to_string(),
        ssh: "dell".to_string(),
        ..links::Link::default()
    };
    let kept = link.clone();
    store.edit_links(move |all| all.push(kept)).expect("a link");
    let peer = reply_peer(&link, "s");
    let listed = |listing: serde_json::Value| {
        let listing = serde_json::from_value(listing).expect("a listing");
        links::remember_listing(&store, &link, &listing);
        notify_refusal(&store, &peer)
    };
    assert!(notify_refusal(&store, &peer).is_some(), "never listed");
    let older = serde_json::json!({"device": "dell", "chats": []});
    assert!(listed(older).is_some());
    let me = Identity {
        alias: "dell".to_string(),
    };
    assert_eq!(listed(mesh::listing_json_from(&store, &me, &[], &[])), None);
}
