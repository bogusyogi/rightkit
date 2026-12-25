//! Secret redaction + text compaction (caps mirrored from the host bounder).

use regex::Regex;
use rightkit_logs::secrets::{self, Shape};
use std::sync::LazyLock;

pub const MAX_EVENT_CHARS: usize = 6_000;
pub const MAX_TOOL_CALL_CHARS: usize = 1_200;
pub const MAX_TOOL_RESULT_CHARS: usize = 1_600;
pub const MAX_ASSISTANT_CHARS: usize = 4_000;

/// Unlabelled base64. Rust `regex` has no look-behind; anchor the blob with a leading
/// non-base64 char (or start of input) and keep it in the replacement.
static BASE64_BLOB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(^|[^A-Za-z0-9+/=])([A-Za-z0-9+/]{512,}={0,2})"#).unwrap());

/// Redact secret-like content (the shapes of `rightkit_logs::secrets`). Private-key blocks and
/// long base64 blobs collapse to `[BINARY_BLOB_REMOVED]`; credential shapes, with the word that
/// names them, to `[REDACTED]`.
pub fn redact(text: &str) -> String {
    let found = secrets::find(text.as_bytes(), |value, quoted| quoted || value.len() >= 6);
    let out = secrets::replace(text, &found, true, |shape| match shape {
        Shape::PrivateKey => "[BINARY_BLOB_REMOVED]",
        _ => "[REDACTED]",
    });
    BASE64_BLOB
        .replace_all(&out, "${1}[BINARY_BLOB_REMOVED]")
        .into_owned()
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
