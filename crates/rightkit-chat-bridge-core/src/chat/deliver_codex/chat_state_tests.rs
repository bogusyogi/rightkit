use super::*;

fn hook(seen_secs: u64, age_secs: u64, ended: bool) -> codex_hook::HookActivity {
    codex_hook::HookActivity {
        seen_secs,
        age_secs,
        ended,
    }
}

#[test]
fn a_turn_that_ended_after_a_hook_that_lost_its_stop_record_is_idle() {
    let state = chat_state(
        RunState::Finished,
        Some(1_010),
        Some(hook(1_000, 300, false)),
    );
    assert_eq!(state, ChatState::Idle);
}

#[test]
fn a_hook_run_newer_than_the_last_turn_end_is_still_busy() {
    let state = chat_state(
        RunState::Finished,
        Some(1_000),
        Some(hook(1_005, 30, false)),
    );
    assert_eq!(state, ChatState::Busy);
}

#[test]
fn a_hook_run_in_the_same_second_as_the_turn_end_is_still_busy() {
    let state = chat_state(
        RunState::Finished,
        Some(1_000),
        Some(hook(1_000, 30, false)),
    );
    assert_eq!(state, ChatState::Busy);
}

#[test]
fn a_running_rollout_is_busy_whatever_the_hook_says() {
    let state = chat_state(RunState::Running, Some(1_010), Some(hook(1_000, 30, true)));
    assert_eq!(state, ChatState::Busy);
}

#[test]
fn a_recent_hook_with_no_readable_rollout_is_busy() {
    let state = chat_state(RunState::Unknown, None, Some(hook(1_000, 30, false)));
    assert_eq!(state, ChatState::Busy);
}

#[test]
fn a_stop_recorded_after_a_lost_stop_hook_is_stopped() {
    let state = chat_state(RunState::Stopped, Some(1_010), Some(hook(1_000, 30, false)));
    assert_eq!(state, ChatState::Stopped);
}

fn secs(at: &str) -> u64 {
    let at = rightkit_time::DateTime::parse_rfc3339(at).expect("a time");
    u64::try_from(at.unix_seconds()).expect("after 1970")
}

fn rollout(name: &str, lines: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chat-state-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a test folder");
    let path = dir.join("rollout.jsonl");
    std::fs::write(
        &path,
        lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
    )
    .expect("a rollout");
    path
}

const COMPLETE: &str = r#"{"timestamp":"2026-12-12T16:03:02.343Z","type":"event_msg","payload":{"type":"task_complete"}}"#;

const LATER_ROW: &str = r#"{"timestamp":"2026-12-12T16:20:00.000Z","type":"response_item","payload":{"type":"message"}}"#;

#[test]
fn a_turn_end_is_read_with_its_own_time() {
    let path = rollout("own-time", &[COMPLETE]);
    let (state, at, _) = read_rollout_run_state(&path, None);
    assert_eq!(state, RunState::Finished);
    assert_eq!(at, Some(secs("2026-12-12T16:03:02Z")));
}

#[test]
fn a_later_row_that_is_no_turn_event_keeps_the_turn_end_time() {
    let path = rollout("later-row", &[COMPLETE]);
    let (state, at, resume) = read_rollout_run_state(&path, None);
    let length = std::fs::metadata(&path).expect("a length").len();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("the rollout");
    std::io::Write::write_all(&mut file, format!("{LATER_ROW}\n").as_bytes()).expect("a row");
    drop(file);
    let earlier = Earlier {
        length,
        state,
        at,
        resume,
    };
    let (again, again_at, _) = read_rollout_run_state(&path, Some(earlier));
    assert_eq!(again, RunState::Finished);
    assert_eq!(again_at, Some(secs("2026-12-12T16:03:02Z")));
    let (whole, whole_at, _) = read_rollout_run_state(&path, None);
    assert_eq!(whole, RunState::Finished);
    assert_eq!(whole_at, Some(secs("2026-12-12T16:03:02Z")));
}

#[test]
fn an_older_turn_end_a_newer_hook_run_and_a_later_row_is_busy() {
    let path = rollout("older-end", &[COMPLETE, LATER_ROW]);
    let (state, at, _) = read_rollout_run_state(&path, None);
    let seen = secs("2026-12-12T16:10:00Z");
    assert_eq!(
        chat_state(state, at, Some(hook(seen, 60, false))),
        ChatState::Busy
    );
}

#[test]
fn the_lost_stop_hook_of_pulse_861_is_idle() {
    let path = rollout("pulse-861", &[COMPLETE]);
    let (state, at, _) = read_rollout_run_state(&path, None);
    let seen = secs("2026-12-12T16:02:52Z");
    assert_eq!(
        chat_state(state, at, Some(hook(seen, 298, false))),
        ChatState::Idle
    );
}

#[test]
fn a_parked_message_follows_the_chat_state_and_the_hidden_delivery_setting() {
    assert_eq!(parked_step(ChatState::Idle, true), ParkedStep::Queue);
    assert_eq!(parked_step(ChatState::Idle, false), ParkedStep::Leave);
    assert_eq!(parked_step(ChatState::Stopped, true), ParkedStep::Leave);
    for state in [ChatState::Busy, ChatState::Quiet, ChatState::Unknown] {
        assert_eq!(parked_step(state, true), ParkedStep::Wait, "{state:?}");
    }
}

#[test]
fn the_same_second_tie_waits_then_wakes_once_the_turn_end_is_later() {
    let path = rollout("tie", &[COMPLETE]);
    let (state, at, _) = read_rollout_run_state(&path, None);
    let tie = secs("2026-12-12T16:03:02Z");
    let busy = chat_state(state, at, Some(hook(tie, 60, false)));
    assert_eq!(parked_step(busy, true), ParkedStep::Wait);
    let earlier = chat_state(state, at, Some(hook(tie - 10, 60, false)));
    assert_eq!(parked_step(earlier, true), ParkedStep::Queue);
}

#[test]
fn an_ended_hook_run_is_idle() {
    let state = chat_state(RunState::Unknown, None, Some(hook(1_000, 30, true)));
    assert_eq!(state, ChatState::Idle);
}
