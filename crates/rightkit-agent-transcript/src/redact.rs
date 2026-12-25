//! Secret redaction + text compaction (caps mirrored from the host bounder).

use regex::Regex;
use std::sync::LazyLock;

pub const MAX_EVENT_CHARS: usize = 6_000;
pub const MAX_TOOL_CALL_CHARS: usize = 1_200;
pub const MAX_TOOL_RESULT_CHARS: usize = 1_600;
pub const MAX_ASSISTANT_CHARS: usize = 4_000;

const MASK: &str = "[REDACTED]";
const BLOB: &str = "[BINARY_BLOB_REMOVED]";

/// Secret-shaped patterns and what replaces each.
static SECRET_PATTERNS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        // A private key, also one cut off before its end line.
        (
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
            BLOB,
        ),
        (r"\bsk-[A-Za-z0-9_-]{16,}\b", MASK),
        (r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{8,}\b", MASK),
        (r"\bgh[pousr]_[A-Za-z0-9_]{16,}\b", MASK),
        (r"\bgithub_pat_[A-Za-z0-9_]{19,}\b", MASK),
        (r"\bglpat-[A-Za-z0-9_-]{16,}", MASK),
        (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", MASK),
        (r"\bAIza[0-9A-Za-z_-]{30,}", MASK),
        (r"\bya29\.[0-9A-Za-z_-]{30,}", MASK),
        (r"\bxox[abeprs]-[A-Za-z0-9-]{10,}\b", MASK),
        (r"\b(?:npm|hf)_[A-Za-z0-9]{30,}\b", MASK),
        (r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{16,}", MASK),
        (
            r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\b",
            MASK,
        ),
        // `NAME=value`, `name: value` and `"name": "value"`, where the name says it is a secret.
        (
            r#"(?i)\b[a-z0-9_-]*(?:password|passwd|passphrase|api[_-]?key|private[_-]?key|access[_-]?key|secret|token|credential)[a-z0-9_-]*["']?\s*[:=]\s*(?:"[^"\n]{6,}"|'[^'\n]{6,}'|[^\s"',]{6,})"#,
            MASK,
        ),
        // Rust `regex` has no look-behind; keep the character before the blob.
        (
            r"(^|[^A-Za-z0-9+/=])(?:[A-Za-z0-9+/]{512,}={0,2})",
            "${1}[BINARY_BLOB_REMOVED]",
        ),
    ]
    .into_iter()
    .map(|(pattern, with)| (Regex::new(pattern).expect("a secret pattern"), with))
    .collect()
});

/// Redact secret-like content. Private-key blocks and long base64 blobs
/// collapse to `[BINARY_BLOB_REMOVED]`; credential shapes to `[REDACTED]`.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for (pattern, with) in SECRET_PATTERNS.iter() {
        out = pattern.replace_all(&out, *with).into_owned();
    }
    out
}

/// Truncate by Unicode characters (Python string slicing semantics), marking
/// truncation with a trailing `\n[TRUNCATED]`.
fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let cut: String = text.chars().take(limit).collect();
    cut + "\n[TRUNCATED]"
}

/// Compact event text: strip NUL bytes, redact secrets, trim, cap length.
pub fn compact_text(text: &str) -> String {
    let cleaned = text.replace('\x00', "");
    let redacted = redact(&cleaned);
    truncate_chars(redacted.trim(), MAX_EVENT_CHARS)
}

/// True when redaction markers are present in the text.
pub fn looks_redacted(text: &str) -> bool {
    text.contains("[REDACTED]") || text.contains("[BINARY_BLOB_REMOVED]")
}

#[cfg(test)]
mod secret_shape_tests {
    use super::redact;

    #[test]
    fn a_secret_under_any_of_these_shapes_is_masked() {
        for (text, secret) in [
            ("GITHUB_TOKEN=abc123def456", "abc123def456"),
            ("client_secret=Zx9-qWerty77", "Zx9-qWerty77"),
            (r#"{"password": "correct horse"}"#, "correct horse"),
            (
                "export AWS_ACCESS_KEY_ID=ASIAABCDEFGHIJKLMNOP",
                "ASIAABCDEFGHIJKLMNOP",
            ),
            ("glpat-abcdefghij0123456789", "glpat-abcdefghij0123456789"),
            (
                "-----BEGIN PRIVATE KEY-----\nMIIBVgIBADANBg",
                "MIIBVgIBADANBg",
            ),
        ] {
            let shown = redact(text);
            assert!(!shown.contains(secret), "{shown}");
        }
        for plain in ["the token count rose", "a password field", "risk-free"] {
            assert_eq!(redact(plain), plain);
        }
    }
}
