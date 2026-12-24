use rightkit_agent_orchestration_handoff::l1_port::continuity::{
    normalize, verify_context_receipt, ContinuityInput,
};
use rightkit_agent_orchestration_handoff::l1_port::pointer::Platform;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;

fn write_rows(path: &std::path::Path, rows: &[&str], tail: &[u8]) -> (u64, String) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::File::create(path).unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
    file.write_all(tail).unwrap();
    let prefix = rows
        .iter()
        .map(|row| format!("{row}\n"))
        .collect::<String>();
    let digest = hex::encode(Sha256::digest(prefix.as_bytes()));
    (prefix.len() as u64, digest)
}

fn input(path: &std::path::Path, platform: Platform, cutoff: u64, digest: &str) -> ContinuityInput {
    ContinuityInput::new(path, platform, "session-1", "/repo", cutoff, digest)
}

#[test]
fn rejects_prefix_hash_mismatch_before_parsing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, _) = write_rows(
        &path,
        &[r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"hello"}}"#],
        &[],
    );
    let error = normalize(&input(&path, Platform::Claude, cutoff, &"0".repeat(64))).unwrap_err();
    assert!(error.contains("sha256 mismatch"));
}

#[test]
fn appended_tail_is_outside_bound_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"keep this request"}}"#,
        ],
        br#"{"type":"user","sessionId":"wrong","cwd":"/other","message":{"content":"tail"}}
"#,
    );
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests.len(), 1);
    assert_eq!(context.user_requests[0].text, "keep this request");
    verify_context_receipt(&context).unwrap();
}

#[test]
fn claude_adapter_keeps_user_request_and_typed_tool_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"Please fix parser"}}"#,
            r#"{"type":"assistant","sessionId":"session-1","cwd":"/repo","message":{"content":[{"type":"tool_use","id":"call-1","name":"Read","input":{"path":"src/lib.rs"}}]}}"#,
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":[{"type":"tool_result","tool_use_id":"call-1","content":"ok"}]}}"#,
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests[0].text, "Please fix parser");
    assert!(context.events.iter().any(|event| event.kind == "tool_call"));
    assert!(context
        .events
        .iter()
        .any(|event| event.kind == "tool_result"));
    assert!(context.events.iter().all(|event| !event.trusted));
}

#[test]
fn codex_adapter_omits_runtime_and_private_reasoning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"session_meta","payload":{"id":"session-1","cwd":"/repo"}}"#,
            r#"{"type":"response_item","id":"event-7","timestamp":"t1","payload":{"type":"message","id":"message-8","role":"user","content":[{"type":"input_text","text":"Build it"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"reasoning"}}"#,
            r#"{"type":"response_item","payload":{"type":"event_msg","type":"event_msg"}}"#,
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Codex, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests[0].text, "Build it");
    assert!(context
        .omissions
        .iter()
        .any(|item| item.reason == "private_reasoning_omitted"));
    assert!(context
        .omissions
        .iter()
        .any(|item| item.reason == "runtime_event_omitted"));
}

#[test]
fn malformed_rows_are_explicit_and_secrets_are_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"token: sk-abcdefghijklmnop1234"}}"#,
            "not json",
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    assert!(context.user_requests[0].text.contains("[REDACTED]"));
    assert!(!context.user_requests[0]
        .text
        .contains("sk-abcdefghijklmnop1234"));
    assert!(context
        .omissions
        .iter()
        .any(|item| item.reason == "malformed_or_non_object_row"));
    verify_context_receipt(&context).unwrap();
}

#[test]
fn unlabelled_long_base64_blob_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let blob = "A".repeat(768);
    let row = format!(
        r#"{{"type":"user","sessionId":"session-1","cwd":"/repo","message":{{"content":"prefix {blob} suffix"}}}}"#
    );
    let (cutoff, digest) = write_rows(&path, &[&row], &[]);
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    let text = &context.user_requests[0].text;
    assert!(text.contains("[BINARY_BLOB_REMOVED]"));
    assert!(!text.contains(&blob));
}

#[test]
fn user_request_preserves_whitespace_while_redacting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"  keep\n  token: sk-abcdefghijklmnop1234  "}}"#,
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests[0].text, "  keep\n  [REDACTED]  ");
}

#[test]
fn secrets_under_joined_or_quoted_names_are_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    // One row per name, so no match can cover for another.
    for (content, value) in [
        ("AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI", "wJalrXUtnFEMI"),
        ("GITHUB_TOKEN=ghvalue123456", "ghvalue123456"),
        ("DB_PASSWORD=dbvalue123456", "dbvalue123456"),
        (r#"{"token": "jsonvalue123456"}"#, "jsonvalue123456"),
        (r#"{\"token\": \"escvalue123456\"}"#, "escvalue123456"),
        ("SECRET_KEY_BASE=basevalue123456", "basevalue123456"),
        ("API_KEY_PROD=prodvalue123456", "prodvalue123456"),
        ("DB_PASSWD=pwdvalue123456", "pwdvalue123456"),
        ("DB_PASSWORD=ab,commatail123", "commatail123"),
        (
            "JWT_SECRET=\"-----BEGIN PRIVATE KEY-----\nMIIEfakebody\n-----END PRIVATE KEY-----\"",
            "MIIEfakebody",
        ),
        (
            "\"secret\": \"-----BEGIN PRIVATE KEY-----\nMIIEfakebody\n-----END PRIVATE KEY-----\"",
            "MIIEfakebody",
        ),
    ] {
        let row = serde_json::json!({
            "type": "user",
            "sessionId": "session-1",
            "cwd": "/repo",
            "message": {"content": content},
        })
        .to_string();
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
        let text = &context.user_requests[0].text;
        assert!(!text.contains(value), "{content}: {text}");
    }
}

/// The rule this crate had first. Nothing it removes may show now.
#[test]
fn nothing_the_first_rule_removes_gets_through() {
    let first =
        regex::Regex::new(r"(?i)\b(password|passphrase|api[_-]?key|secret|token)\s*[:=]\s*\S{6,}")
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    for content in [
        "db_secret:\n  password: hunter2secret",
        "access_token: password: hunter2secret",
        r#"password="$PREFIX"hunter2secret"#,
        r#"PASSWORD='abcde'"'"'fghijk99'"#,
        r#"token:\"abcd\\\"efgh1234\""#,
        "password: SuperSecretKey!2024",
        r#"password="abc","#,
        r#"{"cmd":"export TOKEN=abcdef123456","path":"/a"}"#,
        "DB_PASSWORD=ab,commatail123",
        "secret: abc:defghij klmnop",
        r#"password="correct horse",token: hunter2secret"#,
        r#"password="correct horse",token : hunter2secret"#,
    ] {
        let row = serde_json::json!({
            "type": "user",
            "sessionId": "session-1",
            "cwd": "/repo",
            "message": {"content": content},
        })
        .to_string();
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
        let text = &context.user_requests[0].text;
        let allowed = first.replace_all(content, "[REDACTED]");
        for run in text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|run| run.len() >= 4)
        {
            assert!(
                run == "REDACTED" || allowed.contains(run),
                "{content}: {text}"
            );
        }
    }
}

#[test]
fn a_child_name_or_a_joined_part_never_hides_the_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    for content in [
        "db_secret:\n  DB_PASSWORD: hunter2secret",
        "access_token: DB_PASSWORD: hunter2secret",
        r#"{"db_token": {"password": "hunter2secret"}}"#,
        r#"{\"db_token\":{\"value\":\"hunter2secret\"}}"#,
        r#"DB_PASSWORD="$PREFIX"hunter2secret"#,
        r#"DB_PASSWORD='abcde'"'"'hunter2secret'"#,
        r#"DB_TOKEN:\"abcd\\\"hunter2secret\""#,
        r#"{"db_token": "abc:defghijk hunter2secret"}"#,
    ] {
        let row = serde_json::json!({
            "type": "user",
            "sessionId": "session-1",
            "cwd": "/repo",
            "message": {"content": content},
        })
        .to_string();
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
        let text = &context.user_requests[0].text;
        assert!(!text.contains("hunter2secret"), "{content}: {text}");
    }
}

#[test]
fn a_quoted_value_with_spaces_goes_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    for content in [
        r#"password="correct horse battery staple""#,
        "password: 'correct horse battery'",
        r#"token: \"correct horse battery\""#,
        r#"password="abcdef",token: "correct horse battery""#,
    ] {
        let row = serde_json::json!({
            "type": "user",
            "sessionId": "session-1",
            "cwd": "/repo",
            "message": {"content": content},
        })
        .to_string();
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
        assert_eq!(context.user_requests[0].text, "[REDACTED]", "{content}");
    }
}

#[test]
fn redaction_leaves_the_rest_of_compact_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    for (content, expected) in [
        (
            r#"{"next_token":null,"path":"/a/b","cmd":"ls x"}"#,
            r#"{"next_token":null,"path":"/a/b","cmd":"ls x"}"#,
        ),
        (
            r#"{"next_token":"abcdef123456","cmd":"ls x"}"#,
            r#"{"next_[REDACTED],"cmd":"ls x"}"#,
        ),
        (
            r#"{"cmd":"export DB_TOKEN=abcdef123456","path":"/a"}"#,
            r#"{"cmd":"export DB_[REDACTED]","path":"/a"}"#,
        ),
    ] {
        let row = serde_json::json!({
            "type": "user",
            "sessionId": "session-1",
            "cwd": "/repo",
            "message": {"content": content},
        })
        .to_string();
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
        assert_eq!(context.user_requests[0].text, expected);
    }
}

#[test]
fn codex_string_user_request_preserves_whitespace_and_omits_notifications() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"session_meta","payload":{"id":"session-1","cwd":"/repo"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":"  Keep exact whitespace.  "}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<subagent_notification>synthetic completion</subagent_notification>"}]}}"#,
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Codex, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests.len(), 1);
    assert_eq!(context.user_requests[0].text, "  Keep exact whitespace.  ");
}

#[test]
fn rows_from_subfolders_of_the_workspace_are_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-1.jsonl");
    let (cutoff, digest) = write_rows(
        &path,
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo","message":{"content":"start at root"}}"#,
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo/probes/sr0-d/render-composition","message":{"content":"in a subfolder"}}"#,
            r#"{"type":"user","sessionId":"session-1","cwd":"/repo/","message":{"content":"back at root"}}"#,
        ],
        &[],
    );
    let context = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap();
    assert_eq!(context.user_requests.len(), 3);
}

#[test]
fn rows_outside_the_workspace_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    for outside in ["/repo-other", "/elsewhere", "/"] {
        let path = dir.path().join("session-1.jsonl");
        let row = format!(
            r#"{{"type":"user","sessionId":"session-1","cwd":"{outside}","message":{{"content":"x"}}}}"#
        );
        let (cutoff, digest) = write_rows(&path, &[row.as_str()], &[]);
        let error = normalize(&input(&path, Platform::Claude, cutoff, &digest)).unwrap_err();
        assert!(error.contains("workspace mismatch"), "{outside}: {error}");
    }
}
