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
    let mut found = secrets::find(text.as_bytes(), |value, quoted| {
        // A PIN is four digits.
        quoted || value.len() >= 6 || value.iter().filter(|b| b.is_ascii_digit()).count() >= 4
    });
    // `Authorization: Basic x` keeps its scheme word; `Bearer` goes with its token.
    for secret in &mut found {
        if text[secret.from..secret.start]
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"))
        {
            secret.from = secret.start;
        }
    }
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

    #[test]
    fn harmless_coding_lines_stay() {
        for plain in [
            r#""max_tokens": 200000"#,
            "input_tokens: 1234567",
            "tokens = 128000",
            "token: string",
            "password: required",
            "access_token_expiry: 3600000",
            "TOKEN_LIMIT=1000000",
            "secretary: Mr Smithson",
            r#""token: string""#,
            r#""password: required""#,
            "login(token: String)",
            "password=undefined;",
            "api_key: optional",
            "secret: 123456789",
            "credential_type: service_account",
            "api_key_id=abcdefgh",
            "tokenCount: abcdefgh",
            "GET http://localhost:3000?email=someone@example.com",
            "GET https://example.com:8080/a@b",
        ] {
            assert_eq!(redact(plain), plain);
        }
    }

    #[test]
    fn the_value_goes_and_the_name_stays() {
        for (text, want) in [
            ("GITHUB_TOKEN=abc123def456", "GITHUB_TOKEN=[REDACTED]"),
            (r#""password": "hunter2!""#, r#""password": "[REDACTED]""#),
            (
                r#"{\"password\": \"hunter2hunter2\"}"#,
                r#"{\"password\": \"[REDACTED]\"}"#,
            ),
            ("client_secret=abcdef", "client_secret=[REDACTED]"),
            ("clientSecret: abcdef123", "clientSecret: [REDACTED]"),
            ("PGPASSWORD=abcdef123", "PGPASSWORD=[REDACTED]"),
            ("password=12345678", "password=[REDACTED]"),
            ("pin: 4821", "pin: [REDACTED]"),
            (
                "secrets:\n  password: hunter2secret",
                "secrets:\n  password: [REDACTED]",
            ),
            (
                "token_type=bearer&access_token=abc123def456",
                "token_type=bearer&access_token=[REDACTED]",
            ),
            (
                "postgres://user:pw12345@host/db",
                "postgres://user:[REDACTED]@host/db",
            ),
            (
                "https://token:x-oauth@github.com/o/r",
                "https://token:[REDACTED]@github.com/o/r",
            ),
            ("redis://:p@ss@cache:6379", "redis://:[REDACTED]@cache:6379"),
            (
                "Authorization: Basic dXNlcjpwYXNzd29yZA==",
                "Authorization: Basic [REDACTED]",
            ),
            (
                r#"{"Authorization": "Basic dXNlcjpw"}"#,
                r#"{"Authorization": "Basic [REDACTED]"}"#,
            ),
            (
                "export AWS_ACCESS_KEY_ID=ASIAABCDEFGHIJKLMNOP",
                "export AWS_ACCESS_KEY_ID=[REDACTED]",
            ),
            (
                "PRIVATE_KEY=\"-----BEGIN PRIVATE KEY-----\nMIIBVgIBADANBg",
                "PRIVATE_KEY=\"[BINARY_BLOB_REMOVED]",
            ),
        ] {
            assert_eq!(redact(text), want);
        }
    }
}
