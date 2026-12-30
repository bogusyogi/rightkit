use super::exit_code_for;

const REFUSALS: &[&str] = &["bad_input", "not_found", "unsupported", "locked"];
const UNKNOWN: &[&str] = &["unreachable", "unknown"];

fn exit(runner: i32, printed: &str) -> i32 {
    exit_code_for(runner, printed.as_bytes(), REFUSALS, UNKNOWN)
}

#[test]
fn refusal_codes_exit_2() {
    for code in REFUSALS {
        let printed = format!(r#"{{"error":{{"code":"{code}","message":"m"}}}}"#);
        assert_eq!(exit(1, &printed), 2, "code {code}");
    }
}

#[test]
fn unknown_codes_exit_3() {
    assert_eq!(
        exit(1, r#"{"error":{"code":"unreachable","message":"m"}}"#),
        3
    );
    assert_eq!(exit(1, r#"{"error":{"code":"unknown","message":"m"}}"#), 3);
}

#[test]
fn other_or_missing_codes_stay_1() {
    assert_eq!(exit(1, r#"{"error":{"code":"internal","message":"m"}}"#), 1);
    assert_eq!(exit(1, r#"{"error":{"message":"no code"}}"#), 1);
    assert_eq!(exit(1, "not json"), 1);
    assert_eq!(exit(1, ""), 1);
}

#[test]
fn other_runner_codes_pass_through() {
    assert_eq!(
        exit(0, r#"{"error":{"code":"bad_input","message":"m"}}"#),
        0
    );
    assert_eq!(exit(2, "not json"), 2);
    assert_eq!(exit(3, "not json"), 3);
}
