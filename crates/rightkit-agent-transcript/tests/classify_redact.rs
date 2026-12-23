use rightkit_agent_transcript::classify::{classify, Classification, ClassifyInput};
use rightkit_agent_transcript::redact::{compact_text, redact, MAX_EVENT_CHARS};

fn c(kind: &str, tool: Option<&str>, text: &str, is_error: bool) -> Classification {
    classify(ClassifyInput {
        kind,
        tool,
        text,
        is_error,
    })
}

#[test]
fn failing_tool_result_is_unresolved_failure() {
    assert_eq!(
        c("tool_result", None, "panic: ERROR boom", false),
        Classification::UnresolvedFailure
    );
    assert_eq!(
        c("tool_result", None, "fine output", true),
        Classification::UnresolvedFailure
    );
}

#[test]
fn mutation_tools_beat_planning_exclusion_order() {
    assert_eq!(
        c("tool_call", Some("edit"), "{}", false),
        Classification::Mutation
    );
    // Planning tools explicitly excluded from mutation per plan 5.2.
    assert_eq!(
        c("tool_call", Some("TodoWrite"), "[]", false),
        Classification::DecisionOrConstraint
    );
    assert_eq!(
        c("tool_call", Some("apply_patch"), "", false),
        Classification::DecisionOrConstraint
    );
}

#[test]
fn inline_shell_mutations_are_detected() {
    assert_eq!(
        c("tool_call", Some("bash"), "git push origin main", false),
        Classification::Mutation
    );
    assert_eq!(
        c("tool_call", Some("shell"), "pnpm add left-pad", false),
        Classification::Mutation
    );
}

#[test]
fn read_only_tools_and_defaults_are_squeezable() {
    assert_eq!(
        c("tool_call", Some("read"), "", false),
        Classification::SuccessfulReadonly
    );
    assert_eq!(
        c("tool_call", Some("bash"), "cargo test --quiet", false),
        Classification::SuccessfulReadonly
    );
    assert_eq!(
        c("thinking", None, "", false),
        Classification::SuccessfulReadonly
    );
}

#[test]
fn user_request_and_decision_patterns() {
    assert_eq!(
        c("user_message", None, "please fix the parser", false),
        Classification::OpenUserRequest
    );
    assert_eq!(
        c("user_message", None, "Never use npm install here", false),
        Classification::DecisionOrConstraint
    );
    assert_eq!(
        c(
            "assistant_message",
            None,
            "constraint: keep ids stable",
            false
        ),
        Classification::DecisionOrConstraint
    );
}

#[test]
fn failed_verification_claim_detected() {
    assert_eq!(
        c(
            "assistant_message",
            None,
            "I verified the fix but tests still fail broken",
            false
        ),
        Classification::FailedVerification
    );
}

// Credential-shaped fixtures are built at run time, so no file holds a token-shaped literal.
#[test]
fn openai_key_is_redacted() {
    let out = redact(&format!("key {}-abcd1234efgh5678ijkl end", "sk"));
    assert!(out.contains("[REDACTED]"), "got {out}");
    assert!(!out.contains("sk-abcd"));
}

#[test]
fn github_token_is_redacted() {
    let out = redact(&format!("see {}_abcdefghijklmnopqrstuvwx here", "ghp"));
    assert!(out.contains("[REDACTED]"));
}

#[test]
fn bearer_and_password_shapes_are_redacted() {
    let bearer = format!("Authorization: {} abcdef1234567890abcd", "Bearer");
    assert!(redact(&bearer).contains("[REDACTED]"));
    let password = format!("{}: hunter2hunter2", "password");
    assert!(redact(&password).contains("[REDACTED]"));
    let api_key = format!("{}=abcdef123456", "API_KEY");
    assert!(redact(&api_key).contains("[REDACTED]"));
}

#[test]
fn private_key_block_is_removed() {
    let kind = "RSA PRIVATE KEY";
    let pem = format!("-----BEGIN {kind}-----\nabc\ndef\n-----END {kind}-----");
    assert_eq!(redact(&pem), "[BINARY_BLOB_REMOVED]");
}

#[test]
fn base64_blob_is_removed_but_short_base64_survives() {
    let blob = format!("{}{}", "a".repeat(512), "end");
    assert!(redact(&blob).contains("[BINARY_BLOB_REMOVED]"));
    assert_eq!(redact("dGhpc2lzZmluZQ=="), "dGhpc2lzZmluZQ==");
}

#[test]
fn compaction_caps_by_chars_with_marker() {
    // Words, not a base64-like run, so redaction does not intervene.
    let text = "lorem ipsum dolor ".repeat(600);
    let out = compact_text(&text);
    assert!(out.ends_with("\n[TRUNCATED]"));
    assert_eq!(
        out.chars().count(),
        MAX_EVENT_CHARS + "\n[TRUNCATED]".chars().count()
    );
}

#[test]
fn nul_bytes_stripped_and_trim_applied() {
    assert_eq!(compact_text("\x00hi\x00  "), "hi");
}
