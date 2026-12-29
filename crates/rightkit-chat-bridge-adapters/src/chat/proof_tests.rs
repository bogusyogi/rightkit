use super::*;
use std::cell::Cell;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

const REGISTRY: &[u8] = br#"{"pid":46064,"sessionId":"s-46064","entrypoint":"cli"}"#;

fn dirs() -> Vec<PathBuf> {
    vec![PathBuf::from("sessions")]
}

fn no_start(_: u32, _: Option<&str>, _: Option<&str>) -> Option<Result<f64, &'static str>> {
    None
}

fn chat(pid: u32) -> Caller {
    Caller {
        id: format!("s-{pid}"),
        name: "Claude chat".to_string(),
        reply_socket: Some(format!("socket-{pid}")),
        detected: true,
    }
}

fn ancestor(pid: u32, name: &str) -> Ancestor {
    Ancestor {
        pid,
        name: name.to_string(),
    }
}

/// The Dell's ancestry: bash < the chat 46064 < a claude.exe registered as Muse < claude.exe.
fn walk() -> Vec<Ancestor> {
    vec![
        ancestor(700, "bash.exe"),
        ancestor(46064, "claude.exe"),
        ancestor(32988, "claude.exe"),
        ancestor(100, "claude.exe"),
    ]
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn claude_env(name: &str) -> Option<String> {
    (name == "CLAUDE_CODE_SESSION_ID").then(|| "s-46064".to_string())
}

#[test]
fn a_registry_file_read_mid_rewrite_is_read_again() {
    let reads = Cell::new(0);
    let read = |_: &Path| {
        reads.set(reads.get() + 1);
        Ok(if reads.get() == 1 {
            br#"{"pid":460"#.to_vec()
        } else {
            REGISTRY.to_vec()
        })
    };
    let (found, _) = registry_chat_with(&[], &dirs(), 46064, &read, &no_start, Duration::ZERO);
    assert_eq!(
        found.map(|c| (c.id, c.detected)),
        Some(("s-46064".to_string(), true))
    );
    assert_eq!(reads.get(), 2);
}

#[test]
fn a_refused_read_and_a_failed_start_check_are_tried_again() {
    let reads = Cell::new(0);
    let read = |_: &Path| {
        reads.set(reads.get() + 1);
        if reads.get() == 1 {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        } else {
            Ok(REGISTRY.to_vec())
        }
    };
    let checks = Cell::new(0);
    let check = |_: u32, _: Option<&str>, _: Option<&str>| {
        checks.set(checks.get() + 1);
        Some(if checks.get() == 1 {
            Err("the live process's start time could not be read")
        } else {
            Ok(0.5)
        })
    };
    let (found, _) = registry_chat_with(&[], &dirs(), 46064, &read, &check, Duration::ZERO);
    assert!(found.is_some_and(|c| c.detected));
    assert_eq!((reads.get(), checks.get()), (3, 2));
}

#[test]
fn a_registry_file_that_never_verifies_is_given_up_after_three_reads() {
    let reads = Cell::new(0);
    let read = |_: &Path| {
        reads.set(reads.get() + 1);
        Ok(b"{".to_vec())
    };
    let (found, notes) = registry_chat_with(&[], &dirs(), 46064, &read, &no_start, Duration::ZERO);
    assert!(found.is_none());
    assert_eq!(reads.get(), REGISTRY_TRIES);
    assert!(notes[0].ends_with("(read 3 times)"), "{notes:?}");
}

#[test]
fn a_missing_or_foreign_registry_file_is_read_once() {
    let reads = Cell::new(0);
    let missing = |_: &Path| {
        reads.set(reads.get() + 1);
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    };
    let (found, _) = registry_chat_with(&[], &dirs(), 46064, &missing, &no_start, Duration::ZERO);
    assert!(found.is_none());
    assert_eq!(reads.get(), 1);
    reads.set(0);
    let foreign = |_: &Path| {
        reads.set(reads.get() + 1);
        Ok(REGISTRY.to_vec())
    };
    let (found, _) = registry_chat_with(&[], &dirs(), 7, &foreign, &no_start, Duration::ZERO);
    assert!(found.is_none());
    assert_eq!(reads.get(), 1);
}

#[test]
fn a_harness_registration_on_another_process_is_not_a_harness() {
    let registered = vec![store::RegisteredSession {
        id: "m1".to_string(),
        kind: "muse".to_string(),
        name: String::new(),
        cwd: String::new(),
        pid: 32988,
        updated: 0,
    }];
    let claude = ancestor(32988, "claude.exe");
    assert_eq!(chat_process(&[], &registered, &[], &claude), None);
    let muse = ancestor(32988, "muse.exe");
    assert_eq!(
        chat_process(&[], &registered, &[], &muse),
        Some(ChatProcess::Harness("muse".to_string()))
    );
}

#[test]
fn a_harness_process_is_named_for_the_harness() {
    for name in ["muse", "muse.exe", "Muse-bin-1.4.11-R6667.1"] {
        assert!(codex_hook::is_harness_process("muse", name), "{name}");
    }
    for name in ["claude.exe", "amuse.exe", "musescore.exe", "bash.exe"] {
        assert!(!codex_hook::is_harness_process("muse", name), "{name}");
    }
}

#[test]
fn a_chat_whose_check_flaked_is_looked_at_again_before_a_harness_without_its_variable() {
    let looks = Cell::new(0);
    let process = |a: &Ancestor| match a.pid {
        46064 => {
            looks.set(looks.get() + 1);
            (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
        }
        32988 => Some(ChatProcess::Harness("muse".to_string())),
        _ => None,
    };
    let walked = walk();
    let (caller, note) =
        prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process).expect("proven");
    assert_eq!((caller.id.as_str(), caller.detected), ("s-46064", true));
    assert_eq!(note.as_deref(), Some("proven_on_second_look_pid_46064"));
}

#[test]
fn a_chat_whose_check_flaked_wins_over_the_chat_that_launched_it() {
    let looks = Cell::new(0);
    let process = |a: &Ancestor| match a.pid {
        46064 => {
            looks.set(looks.get() + 1);
            (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
        }
        32988 => Some(ChatProcess::One(chat(32988))),
        _ => None,
    };
    let walked = walk();
    let (caller, note) =
        prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process).expect("proven");
    assert_eq!((caller.id.as_str(), caller.detected), ("s-46064", true));
    assert_eq!(note.as_deref(), Some("proven_on_second_look_pid_46064"));
    // A nearer chat that still does not prove leaves the farther one, with no note.
    let never_nearer = |a: &Ancestor| match a.pid {
        32988 => Some(ChatProcess::One(chat(32988))),
        _ => None,
    };
    let (caller, note) =
        prove_caller_noting(&[], &no_env, Some(walked.as_slice()), &never_nearer).expect("proven");
    assert_eq!(caller.id, "s-32988");
    assert!(note.is_none());
}

#[test]
fn a_harness_without_its_variable_is_a_terminal_when_no_nearer_chat_proves() {
    let process = |a: &Ancestor| (a.pid == 32988).then(|| ChatProcess::Harness("muse".into()));
    let walked = walk();
    let (caller, note) =
        prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process).expect("terminal");
    assert_eq!(caller.id, CLI_CALLER_ID);
    assert_eq!(
        note.as_deref(),
        Some("harness_muse_pid_32988_without_variable")
    );
}

#[test]
fn a_chat_whose_check_flaked_is_looked_at_again_before_no_chat_is_found() {
    let looks = Cell::new(0);
    let process = |a: &Ancestor| {
        if a.pid != 46064 {
            return None;
        }
        looks.set(looks.get() + 1);
        (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
    };
    let walked = walk();
    let caller = prove_caller(&[], &claude_env, Some(walked.as_slice()), &process)
        .expect("proven, not refused");
    assert_eq!(caller.id, "s-46064");
    // Without the second look the chat variable has nothing to stand on and is refused.
    let never = |_: &Ancestor| None;
    assert!(prove_caller(&[], &claude_env, Some(walked.as_slice()), &never).is_err());
}

#[test]
fn the_second_look_keeps_the_socket_check_and_takes_only_a_proven_chat() {
    let looks = Cell::new(0);
    let process = |a: &Ancestor| match a.pid {
        46064 => {
            looks.set(looks.get() + 1);
            (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
        }
        32988 => Some(ChatProcess::Harness("muse".to_string())),
        _ => None,
    };
    let other_socket =
        |name: &str| (name == "CLAUDE_CODE_MESSAGING_SOCKET").then(|| "socket-999".to_string());
    let walked = walk();
    assert!(prove_caller(&[], &other_socket, Some(walked.as_slice()), &process).is_err());
    // A nearer process that becomes a harness on the second look proves nothing.
    let flips = Cell::new(0);
    let harness_later = |a: &Ancestor| match a.pid {
        46064 => {
            flips.set(flips.get() + 1);
            (flips.get() > 1).then(|| ChatProcess::Harness("muse".to_string()))
        }
        32988 => Some(ChatProcess::Harness("muse".to_string())),
        _ => None,
    };
    let caller =
        prove_caller(&[], &claude_env, Some(walked.as_slice()), &harness_later).expect("terminal");
    assert_eq!(caller.id, CLI_CALLER_ID);
}
