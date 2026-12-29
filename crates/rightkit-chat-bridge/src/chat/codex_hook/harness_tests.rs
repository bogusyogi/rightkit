
use super::*;

/// An inbox with one claimed message and a heartbeat folder whose `s-late` says the Stop
/// turn continues, as `hook_output` leaves them for a run that handed a message back.
fn claimed_stop(name: &str) -> (PathBuf, PathBuf, Emission, StopBeat) {
    let root = std::env::temp_dir().join(format!("chat-emit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (dir, seen) = (root.join("inbox"), root.join("seen"));
    std::fs::create_dir_all(dir.join("claimed")).expect("an inbox");
    std::fs::create_dir_all(&seen).expect("a heartbeat folder");
    let path = dir
        .join("claimed")
        .join(format!("m-late.{}.claimed", now_secs()));
    std::fs::write(&path, b"the body").expect("a claimed message");
    write_heartbeat(&seen, "s-late", "StopContinued");
    let emission = Emission {
        dir: dir.clone(),
        held: vec![Claimed {
            id: "m-late".to_string(),
            path,
            text: "the body".to_string(),
        }],
    };
    let beat = StopBeat {
        seen: seen.clone(),
        session: "s-late".to_string(),
    };
    (dir, seen, emission, beat)
}

fn tag(seen: &Path) -> String {
    let beat = std::fs::read_to_string(seen.join("s-late")).expect("a heartbeat");
    parse_heartbeat(&beat)
        .map(|(_, t)| t.to_string())
        .unwrap_or_default()
}

/// A run whose clock started `ago`, as if the claim was on time and the run then stalled.
fn started_ago(ago: Duration) -> std::time::Instant {
    std::time::Instant::now()
        .checked_sub(ago)
        .expect("a past instant")
}

#[test]
fn a_run_that_turns_late_before_the_write_prints_nothing_and_gives_the_claim_back() {
    let (dir, seen, emission, beat) = claimed_stop("late");
    let mut out = Vec::new();
    let marked = std::cell::Cell::new(false);
    let late = emit(
        Some("{\"decision\":\"block\"}".to_string()),
        Some(emission),
        Some(beat),
        started_ago(EMIT_BUDGET + Duration::from_secs(1)),
        &mut out,
        &|_| marked.set(true),
    );
    assert_eq!(late, Some(vec!["m-late".to_string()]));
    assert!(out.is_empty(), "nothing is printed");
    assert!(!marked.get(), "nothing is marked seen");
    assert_eq!(
        std::fs::read(dir.join("m-late.txt")).expect("back"),
        b"the body"
    );
    assert!(!handed_to_chat(&dir.join("claimed"), "m-late", true));
    assert_eq!(tag(&seen), "StopEnded");
    // The next run claims it again.
    assert_eq!(claim(&dir, false).held.len(), 1);
}

#[test]
fn a_run_on_time_prints_and_marks_the_message_sent() {
    let (dir, seen, emission, beat) = claimed_stop("on-time");
    let mut out = Vec::new();
    let marked = std::cell::Cell::new(false);
    let late = emit(
        Some("out".to_string()),
        Some(emission),
        Some(beat),
        std::time::Instant::now(),
        &mut out,
        &|_| marked.set(true),
    );
    assert_eq!(late, None);
    assert_eq!(out, b"out\n");
    assert!(marked.get());
    assert!(handed_to_chat(&dir.join("claimed"), "m-late", false));
    assert_eq!(tag(&seen), "StopContinued");
}

#[test]
fn a_late_claude_stop_continue_with_no_claim_ends_the_turn() {
    // Claude's waiting-senders Stop claims nothing; its continue line is dropped when late.
    let (_, seen, _, beat) = claimed_stop("claude-stop");
    let mut out = Vec::new();
    let late = emit(
        Some("continue".to_string()),
        None,
        Some(beat),
        started_ago(EMIT_BUDGET * 2),
        &mut out,
        &|_| {},
    );
    assert_eq!(late, Some(Vec::new()));
    assert!(out.is_empty());
    assert_eq!(tag(&seen), "StopEnded");
}

#[test]
fn the_run_clock_starts_no_later_than_now() {
    let before = std::time::Instant::now();
    assert!(process_started() <= before + Duration::from_millis(50));
}

#[test]
fn a_run_past_the_budget_hands_nothing_over() {
    assert!(in_time(Duration::from_millis(5_900)));
    assert!(in_time(EMIT_BUDGET));
    assert!(!in_time(EMIT_BUDGET + Duration::from_millis(1)));
    // The 10-second wake turn of #855 is well past it.
    assert!(!in_time(Duration::from_millis(10_100)));
}

#[test]
fn antigravity_continues_only_for_a_pending_message_and_uses_native_steps() {
    let messages = vec!["first".to_string(), "second".to_string()];
    let text = format!("{}\nfirst\n\nsecond", preface());
    assert_eq!(agy_reply("Stop", &[]), serde_json::json!({}));
    assert_eq!(
        agy_reply("Stop", &messages),
        serde_json::json!({"decision":"continue","reason":text})
    );
    for event in ["SessionStart", "PreInvocation"] {
        assert_eq!(
            agy_reply(event, &messages),
            serde_json::json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]})
        );
    }
}

#[test]
fn agy_hook_emitted_rejects_invalid_paths() {
    assert!(!hook_emitted("antigravity", "../conversation", "m-1"));
    assert!(!hook_emitted("antigravity", "conversation", "../m-1"));
    assert!(!hook_emitted("not-a-harness", "conversation", "m-1"));
}

fn seen(pid: u32, name: &str, cmd: &[&str]) -> Seen {
    Seen {
        pid,
        name: name.to_string(),
        cmd: cmd.iter().map(|arg| arg.to_string()).collect(),
    }
}

#[test]
fn a_parent_that_is_not_the_harness_is_never_registered() {
    let ancestry = [seen(10, "claude.exe", &[]), seen(1, "explorer.exe", &[])];
    assert_eq!(pick_harness("muse", "s-1", &ancestry, &[]), None);
}

#[test]
fn the_nearest_harness_ancestor_is_taken() {
    let ancestry = [
        seen(10, "node", &[]),
        seen(20, "muse-bin-1.4.11", &[]),
        seen(30, "muse", &[]),
    ];
    assert_eq!(pick_harness("muse", "s-1", &ancestry, &[]), Some(20));
}

#[test]
fn with_the_ancestry_broken_the_live_harness_naming_the_session_is_taken() {
    let live = [
        seen(40, "muse", &["muse", "resume", "s-2"]),
        seen(41, "muse", &["muse", "resume", "s-1"]),
    ];
    assert_eq!(pick_harness("muse", "s-1", &[], &live), Some(41));
}

#[test]
fn the_only_live_harness_is_taken_and_two_that_do_not_name_the_session_are_not() {
    let one = [seen(50, "muse.exe", &[])];
    assert_eq!(pick_harness("muse", "s-1", &[], &one), Some(50));
    let two = [seen(50, "muse.exe", &[]), seen(51, "muse", &[])];
    assert_eq!(pick_harness("muse", "s-1", &[], &two), None);
    let other = [seen(60, "museum", &[])];
    assert_eq!(pick_harness("muse", "s-1", &[], &other), None);
}
