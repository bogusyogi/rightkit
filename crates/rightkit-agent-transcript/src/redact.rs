//! Secret redaction + text compaction (caps mirrored from the host bounder).

use regex::{Captures, Regex};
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
        // `Authorization: Basic x`, also as JSON.
        (
            r#"(?i)(\bauthorization(?:\\*["'])?\s*:\s*(?:\\*["'])?basic\s+)[A-Za-z0-9._~+/=-]{8,}"#,
            "${1}[REDACTED]",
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

/// The password of `scheme://user:password@host`, up to the last `@` before the path.
static URL_PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(\b[A-Za-z][A-Za-z0-9+.-]*://[^\s/?#:@"']*:)([^\s/"']+)@"#)
        .expect("the URL password pattern")
});

/// `NAME=value`, `name: value` and `"name": "value"` where the name may say it is a secret;
/// [`is_secret`] decides whether it does.
static NAMED_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?P<name>[a-z0-9_-]*",
        r"(?:password|passwd|passphrase|pin|api[_-]?key|private[_-]?key|access[_-]?key",
        r"|secret|token|credential)[a-z0-9_-]*)",
        r#"(?:\\*["'])?\s*[:=]\s*"#,
        r#"(?:\\+"(?P<escaped>[^"\\\n]{4,})"#,
        r#"|"(?P<double>(?:\\.|[^"\\\n]){4,})""#,
        r#"|'(?P<single>[^'\n]{4,})'"#,
        r#"|(?P<bare>[^\s"',]{4,}))"#,
    ))
    .expect("the named value pattern")
});

/// Name words whose value a person chose, so digits alone are still the secret. `pin` is one
/// too, but only as a whole word.
const LOGIN_NAMES: &[&str] = &["password", "passwd", "passphrase"];
/// Name words of a generated secret: digits alone under one are a count or a lifetime.
const KEY_NAMES: &[&str] = &[
    "secret",
    "token",
    "apikey",
    "privatekey",
    "accesskey",
    "secretkey",
];
/// Values that say what kind of thing goes there, not the thing.
const PLAIN_VALUES: &[&str] = &[
    "true",
    "false",
    "null",
    "string",
    "number",
    "boolean",
    "required",
    "optional",
    "undefined",
    "none",
    "str",
];

/// Redact secret-like content. Private-key blocks and long base64 blobs
/// collapse to `[BINARY_BLOB_REMOVED]`; credential values to `[REDACTED]`, their names kept.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for (pattern, with) in SECRET_PATTERNS.iter() {
        out = pattern.replace_all(&out, *with).into_owned();
    }
    out = URL_PASSWORD
        .replace_all(&out, |found: &Captures| {
            // `host:8080?to=a@b` is a port and a query, not a password.
            let port_then_query = found[2].split_once(['?', '#']).is_some_and(|(port, _)| {
                !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
            });
            if port_then_query {
                found[0].to_string()
            } else {
                format!("{}{MASK}@", &found[1])
            }
        })
        .into_owned();
    mask_named_values(&out)
}

/// Mask each value that stands under a secret name. A match that is left alone is searched again
/// from the end of its name, so that `token_type=x&access_token=y` still loses `y`.
fn mask_named_values(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while let Some(found) = NAMED_VALUE.captures_at(text, at) {
        let Some(name) = found.name("name") else {
            break;
        };
        let Some(value) = ["escaped", "double", "single", "bare"]
            .iter()
            .find_map(|group| found.name(group))
        else {
            break;
        };
        at = name.end();
        // `secrets:` over `password: x`: the "value" is the next name, whose turn comes.
        let next_name = value.as_str().ends_with(':')
            && NAMED_VALUE
                .find_at(text, value.start())
                .is_some_and(|child| child.start() == value.start());
        if next_name
            || already_masked(&text[..name.start()], value.as_str())
            || !is_secret(name.as_str(), value.as_str())
        {
            continue;
        }
        out.push_str(&text[copied..value.start()]);
        out.push_str(MASK);
        copied = value.end();
        at = value.end();
    }
    out.push_str(&text[copied..]);
    out
}

/// Whether an earlier rule already masked `value`. After `://token:` the host follows the mask.
fn already_masked(before_name: &str, value: &str) -> bool {
    [MASK, BLOB].iter().any(|marker| {
        value.strip_prefix(marker).is_some_and(|rest| {
            rest.chars().all(|c| c.is_ascii_punctuation())
                || (rest.starts_with('@') && before_name.ends_with("://"))
        })
    })
}

/// Whether `value` under `name` is to be masked.
fn is_secret(name: &str, value: &str) -> bool {
    let words = name_words(name);
    let pin = words
        .iter()
        .any(|word| word.trim_end_matches(|c: char| c.is_ascii_digit()) == "pin");
    let login = pin || names_any(&words, LOGIN_NAMES);
    let key = names_any(&words, KEY_NAMES);
    // A count, a limit or a label. Its value has already met the shape rules.
    let plain_name = words.last().is_some_and(|last| {
        last.ends_with("tokens")
            || ["count", "limit", "expiry", "type", "id"].contains(&last.as_str())
    });
    if plain_name || !(login || key || names_any(&words, &["credential"])) {
        return false;
    }
    // `token: Bearer x`: the scheme word is not the secret.
    if value.eq_ignore_ascii_case("bearer") || value.chars().count() < if pin { 4 } else { 6 } {
        return false;
    }
    // Code punctuation after a word (`string)`, `null}`) is not part of it.
    let word = value.trim_end_matches([
        '(', ')', '[', ']', '{', '}', '<', '>', '|', '?', '.', ';', ':', ',',
    ]);
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) {
        return login || !key;
    }
    !PLAIN_VALUES
        .iter()
        .any(|plain| word.eq_ignore_ascii_case(plain))
}

/// The words of a name, lower-cased: split at `_`, `-` and at a change of case.
fn name_words(name: &str) -> Vec<String> {
    let bytes = name.as_bytes();
    let mut words: Vec<String> = Vec::new();
    let mut open = false;
    for (at, &b) in bytes.iter().enumerate() {
        if !b.is_ascii_alphanumeric() {
            open = false;
            continue;
        }
        let hump = b.is_ascii_uppercase() && at > 0 && {
            let before = bytes[at - 1];
            before.is_ascii_lowercase()
                || before.is_ascii_digit()
                || (before.is_ascii_uppercase()
                    && bytes.get(at + 1).is_some_and(u8::is_ascii_lowercase))
        };
        if !open || hump {
            words.push(String::new());
            open = true;
        }
        if let Some(word) = words.last_mut() {
            word.push(char::from(b.to_ascii_lowercase()));
        }
    }
    words
}

/// Whether a word, or two words that follow each other, is one of `wanted`: as it stands, with
/// digits or a plural `s` after it, or at the end of a compound (`PGPASSWORD`). A word that only
/// starts with one (`secretary`) is not it.
fn names_any(words: &[String], wanted: &[&str]) -> bool {
    let pairs = words.windows(2).map(|pair| pair.concat());
    words.iter().cloned().chain(pairs).any(|word| {
        let word = word.trim_end_matches(|c: char| c.is_ascii_digit());
        let single = word.strip_suffix('s').unwrap_or(word);
        wanted
            .iter()
            .any(|want| word.ends_with(want) || single.ends_with(want))
    })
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
