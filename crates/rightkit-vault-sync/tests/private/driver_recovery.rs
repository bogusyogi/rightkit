use super::*;

const FORMAT: &str = "app-recovery-state/1";

fn state(generation: u64, registered: Option<(u64, &str)>, pending: Option<u64>) -> State {
    State {
        account: "acct_test".to_string(),
        generation,
        registered: registered.map(|(g, h)| Registered {
            generation: g,
            header: h.to_string(),
            at: 7,
        }),
        pending,
        code_wrap: None,
        passkey_wrap: None,
    }
}

#[test]
fn a_new_code_is_canonical_and_prints_in_groups() {
    let shown = new_code().unwrap();
    assert!(shown.starts_with(shared_recovery::CODE_PREFIX));
    assert_eq!(shown.split('-').count(), 9);
    assert!(shown.split('-').skip(1).all(|g| g.len() == 4));
    let canonical = shared_recovery::canonicalize(&shown).unwrap();
    assert_eq!(shown.replace('-', ""), canonical.as_str());
}

#[test]
fn two_codes_differ() {
    assert_ne!(*new_code().unwrap(), *new_code().unwrap());
}

#[test]
fn the_verifier_follows_the_code_and_the_account() {
    let code = "RPR10123456789ABCDEFGHJKMNPQRSTV";
    let one = verifier_of(code, "acct_one").unwrap();
    assert_eq!(one.len(), 64);
    assert_eq!(one, verifier_of(code, "acct_one").unwrap());
    assert_ne!(one, verifier_of(code, "acct_two").unwrap());
    assert_ne!(
        one,
        verifier_of("RPR10123456789ABCDEFGHJKMNPQRSTW", "acct_one").unwrap()
    );
}

#[test]
fn accounts_the_worker_would_refuse_are_refused_here() {
    assert!(check_account("acct_abc-1.2:3").is_ok());
    assert!(check_account("").is_err());
    assert!(check_account("acct with space").is_err());
    assert!(check_account(&"a".repeat(MAX_ACCOUNT_BYTES + 1)).is_err());
}

#[test]
fn state_round_trips() {
    let kept = state(5, Some((4, "abcd")), Some(6));
    let bytes = kept.to_bytes(FORMAT).unwrap();
    assert_eq!(State::parse(&bytes, FORMAT, "acct_test"), Some(kept));
    let bare = state(0, None, None);
    assert_eq!(
        State::parse(&bare.to_bytes(FORMAT).unwrap(), FORMAT, "acct_test"),
        Some(bare)
    );
}

#[test]
fn a_damaged_state_is_refused_and_another_accounts_is_not_ours() {
    assert_eq!(State::parse(b"{", FORMAT, "acct_test"), None);
    assert_eq!(
        State::parse(br#"{"format":"x"}"#, FORMAT, "acct_test"),
        None
    );
    let torn = br#"{"format":"app-recovery-state/1","account":"acct_test"}"#;
    assert_eq!(State::parse(torn, FORMAT, "acct_test"), None);
    let other = state(9, Some((9, "h")), None).to_bytes(FORMAT).unwrap();
    assert_eq!(
        State::parse(&other, FORMAT, "acct_else"),
        Some(State::fresh("acct_else"))
    );
}

#[test]
fn highest_counts_every_number_that_may_have_been_used() {
    assert_eq!(state(3, Some((2, "h")), Some(8)).highest(), 8);
    assert_eq!(state(3, Some((5, "h")), None).highest(), 5);
    assert_eq!(state(0, None, None).highest(), 0);
}

#[test]
fn staleness_has_a_reason_for_each_transition() {
    assert!(stale_reasons(&state(1, Some((1, "h")), None), "h").is_empty());
    assert_eq!(
        stale_reasons(&state(2, Some((1, "h")), None), "h"),
        vec!["generation"]
    );
    assert_eq!(
        stale_reasons(&state(1, Some((1, "old")), None), "new"),
        vec!["header"]
    );
    assert_eq!(
        stale_reasons(&state(1, Some((1, "h")), Some(2)), "h"),
        vec!["unconfirmed"]
    );
    assert_eq!(
        stale_reasons(&state(0, None, Some(1)), "h"),
        vec!["unconfirmed"]
    );
    assert!(stale_reasons(&state(0, None, None), "h").is_empty());
}

#[test]
fn a_backup_reads_back_and_refuses_other_files() {
    let envelope = json!({
        "format": "app-backup/1", "account": "acct_test", "created_at": 1, "generation": 4,
        "header": {"format": "x"}, "vault": base64_encode(b"sealed"),
    });
    let backup = parse_backup(envelope.to_string().as_bytes(), "app-backup/1").unwrap();
    assert_eq!(backup.account, "acct_test");
    assert_eq!(backup.generation, 4);
    assert_eq!(backup.file, b"sealed");
    assert!(parse_backup(br#"{"format":"other"}"#, "app-backup/1").is_none());
    assert!(parse_backup(b"not json", "app-backup/1").is_none());
}
