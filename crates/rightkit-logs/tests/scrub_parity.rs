//! Parity with the CodeRight support-bundle redactor
//! (`engine/crates/support_bundle/src/lib.rs`, `redact_text`): every
//! free-text pattern it applies has a positive and a no-false-positive case
//! here. Owner gap M15 O5.
//!
//! Expected strings name the placeholders `scrub.rs` emits. Patterns that
//! CodeRight covers but `scrub_text` deliberately does not (absolute paths
//! outside a user directory) are pinned as shape-preserving.

use rightkit_logs::scrub::{redact_quoted, scrub_text, scrub_text_with, scrub_value, ScrubOptions};

// Paths: CodeRight redacts absolute paths whole. `scrub_text` masks only the
// user segment of a home directory and keeps the rest of the shape, so
// reports stay diagnosable (scrub.rs module contract). This test pins that
// divergence.

#[test]
fn non_user_absolute_path_keeps_shape() {
    let text = "open /Volumes/D/claude now";
    assert_eq!(scrub_text(text), text);
}

// Opt-in full-path redaction (`ScrubOptions::redact_paths`), CodeRight parity:
// every absolute path token becomes `[path]`. The default keeps path shape.

fn redact_paths() -> ScrubOptions {
    ScrubOptions {
        redact_paths: true,
        ..Default::default()
    }
}

#[test]
fn absolute_path_tokens_are_redacted_whole() {
    assert_eq!(
        scrub_text_with(
            "open /Volumes/D/claude/app.rs:4 and C:\\Work\\x.txt and \\\\server\\share\\f.bin and ~/notes.txt",
            &redact_paths()
        ),
        "open [path] and [path] and [path] and [path]"
    );
}

#[test]
fn quoted_or_bracketed_path_is_redacted() {
    assert_eq!(
        scrub_text_with("failed (\"/var/log/app.log\")", &redact_paths()),
        "failed (\"[path]\")"
    );
}

#[test]
fn urls_ratios_and_comment_markers_are_kept_with_path_redaction() {
    let text = "see https://x/y and ratio 1/2 and //comment here";
    assert_eq!(scrub_text_with(text, &redact_paths()), text);
}

// Shared JS/Rust parity vectors: the identical (input, expected) pairs run in
// `packages/logs/src/index.test.ts` against `scrubLogText`, and a subset in
// `crash.test.ts` against `scrubWindowCrashText`.

/// The shared vector file `tests/scrub-parity.v1.json` (shipped with the crate) is the single source the
/// JS suites (`packages/logs/src/index.test.ts`, `crash.test.ts`) also run, so both scrubbers are held
/// to the same expectations (PK11-3).
#[test]
fn shared_vector_file_matches_scrub_text() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scrub-parity.v1.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read the shared vectors"))
            .expect("vectors are JSON");
    assert_eq!(doc["schema"], 1);
    let vectors = doc["vectors"].as_array().expect("a vectors array");
    assert!(
        vectors.len() >= 30,
        "the shared file lost entries: {}",
        vectors.len()
    );
    for v in vectors {
        let name = v["name"].as_str().expect("every vector has a name");
        let input: String = match v["input"].as_str() {
            Some(s) => s.to_string(),
            None => v["inputParts"]
                .as_array()
                .expect("input or inputParts")
                .iter()
                .map(|p| p.as_str().expect("inputParts are strings"))
                .collect(),
        };
        assert_eq!(
            scrub_text(&input),
            v["expected"].as_str().expect("expected"),
            "{name}"
        );
    }
}

// Quoted/Debug redaction: double-quoted Debug spans are dropped like backticks.

#[test]
fn debug_double_quoted_values_are_redacted() {
    assert_eq!(
        redact_quoted("Err value: Custom(\"send the numbers\") at `x`"),
        "Err value: Custom(\"<redacted:16>\") at `<redacted:1>`"
    );
    assert_eq!(
        redact_quoted("x \"a\\\"b\" y"),
        "x \"<redacted:4>\" y",
        "an escaped quote does not close the span"
    );
    let unmatched = "say \"hi there";
    assert_eq!(redact_quoted(unmatched), unmatched);
}

#[test]
fn scrub_value_composes_quoted_url_and_text_scrubbing() {
    let mut value = serde_json::json!({
        "note": "failed \"secret words\" for ada@example.com via https://h.example/x?code=abc123",
        "count": 3,
    });
    scrub_value(&mut value);
    assert_eq!(
        value["note"],
        "failed \"<redacted:12>\" for [redacted:email] via https://h.example/x?[redacted]"
    );
    assert_eq!(value["count"], 3);
}
