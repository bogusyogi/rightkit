
use super::*;

/// A thread inbox with its `claimed` folder, and a chat store for the receipts.
fn thread(name: &str) -> (PathBuf, PathBuf, super::super::store::Store) {
    let root = std::env::temp_dir().join(format!("chat-body-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (dir, chat) = (root.join("inbox"), root.join("chat"));
    std::fs::create_dir_all(dir.join("claimed")).expect("an inbox");
    std::fs::create_dir_all(&chat).expect("a chat folder");
    let claimed = dir.join("claimed");
    (
        dir,
        claimed,
        super::super::store::Store::at_chat_folder(&chat),
    )
}

/// A body emitted `age` seconds ago: its `.sent` file and its `.pending` mark.
fn emitted(claimed: &Path, id: &str, age: u64, text: &str) -> u64 {
    let at = now_secs() - age;
    std::fs::write(claimed.join(format!("{id}.{at}.sent")), text).expect("a sent body");
    std::fs::write(claimed.join(format!("{id}.pending")), b"").expect("a pending mark");
    at
}

#[test]
fn a_body_whose_marker_is_in_the_transcript_is_confirmed() {
    let (dir, claimed, store) = thread("confirm");
    emitted(&claimed, "m-seen", 5, "the body");
    emitted(&claimed, "m-absent", 5, "the body");
    let transcript = dir.join("rollout.jsonl");
    let line = format!(
        "{{\"text\":\"[chat from Codex chat \\\"A\\\"{}chat reply m-seen --stdin]\"}}\n",
        super::super::envelope::body_marker("m-seen")
    );
    std::fs::write(&transcript, line).expect("a transcript");
    assert!(confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
    assert!(!claimed.join("m-seen.pending").exists());
    assert!(claimed.join("m-absent.pending").exists());
}

#[test]
fn a_marker_with_more_output_after_it_than_the_tail_holds_still_confirms() {
    let (dir, claimed, store) = thread("long-output");
    emitted(&claimed, "m-long", CLAIM_TIMEOUT_SECS + 1, "the body");
    emitted(&claimed, "m-lost", CLAIM_TIMEOUT_SECS + 1, "the body");
    let transcript = dir.join("rollout.jsonl");
    let marker = super::super::envelope::body_marker("m-long");
    let output = "x".repeat(super::super::receipts::TRANSCRIPT_TAIL as usize + 1);
    std::fs::write(&transcript, format!("{marker}\n{output}\n")).expect("a transcript");
    assert!(confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
    assert!(!claimed.join("m-long.pending").exists());
    assert!(claimed.join("m-lost.pending").exists());
}

/// A text as this computer writes it for Codex, and the transcript record that holds `shown`.
fn marked(id: &str, body: &str) -> String {
    format!(
        "[header{}reply]\n{}",
        super::super::envelope::body_marker(id),
        super::super::envelope::marked_body(id, body)
    )
}

fn record(shown: &str) -> String {
    serde_json::json!({"type":"response_item","payload":{"content":[{"text":shown}]}}).to_string()
}

#[test]
fn only_the_whole_body_in_one_record_confirms_a_marked_text() {
    let (dir, claimed, store) = thread("marked");
    let body = "first \"line\"\nsecond \u{e9} line\n";
    let ids = ["m-whole", "m-header", "m-altered", "m-cut", "m-split"];
    for id in ids {
        emitted(&claimed, id, 5, &marked(id, body));
    }
    let text = |id: &str| marked(id, body);
    let split = text("m-split");
    let (one, two) = split.split_at(split.find("second").expect("the body"));
    let lines = [
        record(&format!("preface\n{}", text("m-whole"))),
        record(&format!(
            "[header{}reply]",
            super::super::envelope::body_marker("m-header")
        )),
        record(&text("m-altered").replace("second", "sEcond")),
        record(&text("m-cut").replace("second \u{e9} line\n", "")),
        record(one),
        record(two),
    ];
    let transcript = dir.join("rollout.jsonl");
    std::fs::write(&transcript, lines.join("\n")).expect("a transcript");
    assert!(confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
    let waiting: Vec<&str> = ids
        .into_iter()
        .filter(|id| claimed.join(format!("{id}.pending")).exists())
        .collect();
    assert_eq!(waiting, ["m-header", "m-altered", "m-cut", "m-split"]);
}

#[test]
fn a_marked_body_older_than_the_tail_still_confirms() {
    let (dir, claimed, store) = thread("marked-long");
    let text = marked("m-early", "the body");
    emitted(&claimed, "m-early", CLAIM_TIMEOUT_SECS + 1, &text);
    let output = "x".repeat(super::super::receipts::TRANSCRIPT_TAIL as usize + 1);
    let transcript = dir.join("rollout.jsonl");
    std::fs::write(&transcript, format!("{}\n{output}\n", record(&text))).expect("a transcript");
    assert!(confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
    assert!(!claimed.join("m-early.pending").exists());
}

#[test]
fn a_marker_split_between_two_reads_is_found() {
    let (dir, _claimed, _store) = thread("split-marker");
    let transcript = dir.join("rollout.jsonl");
    let marker = "MARKER".to_string();
    for before in SCAN_CHUNK - 7..=SCAN_CHUNK + 1 {
        std::fs::write(&transcript, format!("{}{marker}", "x".repeat(before)))
            .expect("a transcript");
        assert_eq!(
            markers_in(&transcript, &[marker.clone(), "ABSENT".into()]).expect("read"),
            vec![true, false],
            "{before}"
        );
    }
}

#[test]
fn a_wake_line_with_the_id_but_no_marker_confirms_nothing() {
    let (dir, claimed, store) = thread("wake");
    emitted(&claimed, "m-wake", 5, "the body");
    let transcript = dir.join("rollout.jsonl");
    std::fs::write(&transcript, "a message m-wake is waiting\n").expect("a transcript");
    assert!(confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
    assert!(claimed.join("m-wake.pending").exists());
}

#[test]
fn nothing_pending_reads_no_transcript() {
    let (dir, claimed, store) = thread("none");
    let transcript = dir.join("rollout.jsonl");
    std::fs::write(&transcript, "x").expect("a transcript");
    assert!(!confirm_bodies(
        &store,
        &claimed,
        &transcript.to_string_lossy()
    ));
}

#[test]
fn an_unconfirmed_body_is_resent_once() {
    let (dir, claimed, _store) = thread("resend");
    let at = emitted(&claimed, "m-1", CLAIM_TIMEOUT_SECS + 1, "the body");
    let sent = claimed.join(format!("m-1.{at}.sent"));
    resend_unconfirmed(&dir, &claimed, &sent, now_secs());
    assert!(!claimed.join("m-1.pending").exists());
    assert!(claimed.join("m-1.resent").exists());
    assert!(!sent.exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("m-1.txt")).expect("the requeued body"),
        "the body"
    );

    // The second emission is also unconfirmed: it is not handed over a third time.
    std::fs::remove_file(dir.join("m-1.txt")).expect("the claim took it");
    let at = emitted(&claimed, "m-1", CLAIM_TIMEOUT_SECS + 1, "the body");
    let sent = claimed.join(format!("m-1.{at}.sent"));
    resend_unconfirmed(&dir, &claimed, &sent, now_secs());
    assert!(!dir.join("m-1.txt").exists());
    assert!(sent.exists());
    assert!(claimed.join("m-1.pending").exists());
    let listed = unconfirmed_in(&claimed, now_secs());
    assert_eq!(
        listed,
        vec![Unconfirmed {
            id: "m-1".to_string(),
            emitted_secs: at,
            text: "the body".to_string(),
        }]
    );
}

#[test]
fn an_unproven_caller_cannot_read_a_claude_chats_kept_body() {
    let root = std::env::temp_dir().join(format!("chat-kept-proof-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (inbox, session) in [
        ("claude-inbox", "claude-1"),
        ("codex-inbox", "thread-1"),
        ("hook-inbox/muse", "muse-1"),
    ] {
        let claimed = root.join(inbox).join(session).join("claimed");
        std::fs::create_dir_all(&claimed).expect("an inbox");
        emitted(&claimed, "m-1", 5, session);
    }
    let read = |session, proven| kept_body_under(&root, session, "m-1", proven);
    assert_eq!(read("claude-1", false), None);
    assert_eq!(read("claude-1", true).as_deref(), Some("claude-1"));
    assert_eq!(read("thread-1", false).as_deref(), Some("thread-1"));
    assert_eq!(read("muse-1", false).as_deref(), Some("muse-1"));
}

#[test]
fn a_kept_body_is_read_by_its_id_and_left_in_place() {
    let (_dir, claimed, _store) = thread("kept");
    let at = emitted(&claimed, "m-1", 5, "the body");
    std::fs::write(claimed.join(format!("m-2.{at}.claimed")), "in flight").expect("a claim");
    std::fs::write(claimed.join("m-3.refused"), "too large").expect("a refusal");
    assert_eq!(kept_body_in(&claimed, "m-1").as_deref(), Some("the body"));
    assert_eq!(kept_body_in(&claimed, "m-2").as_deref(), Some("in flight"));
    assert_eq!(kept_body_in(&claimed, "m-3"), None);
    assert_eq!(kept_body_in(&claimed, "m"), None);
    assert!(claimed.join(format!("m-1.{at}.sent")).exists());
    assert!(claimed.join("m-1.pending").exists());
}

#[test]
fn the_id_is_read_from_a_wake_line() {
    let line = super::super::envelope::wake_line_from("the sender", "m-1");
    assert_eq!(stale_wake_id(&line), Some("m-1"));
}

#[test]
fn a_young_or_confirmed_body_is_not_resent() {
    let (dir, claimed, _store) = thread("young");
    let at = emitted(&claimed, "m-young", 5, "the body");
    let sent = claimed.join(format!("m-young.{at}.sent"));
    resend_unconfirmed(&dir, &claimed, &sent, now_secs());
    assert!(!dir.join("m-young.txt").exists());
    assert!(claimed.join("m-young.pending").exists());
    assert!(unconfirmed_in(&claimed, now_secs()).is_empty());

    let at = emitted(&claimed, "m-done", CLAIM_TIMEOUT_SECS + 1, "the body");
    std::fs::remove_file(claimed.join("m-done.pending")).expect("confirmed");
    let sent = claimed.join(format!("m-done.{at}.sent"));
    resend_unconfirmed(&dir, &claimed, &sent, now_secs());
    assert!(!dir.join("m-done.txt").exists());
    assert!(unconfirmed_in(&claimed, now_secs()).is_empty());
}
