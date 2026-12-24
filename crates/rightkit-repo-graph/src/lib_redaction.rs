//! Native Rust port of `blueprint/src/lib/redaction.mjs`.
//!
//! Lane LIB4 (r5 closure): this module has no prior native equivalent.
//! Ported behavior: `redact_for_egress` walks a `serde_json::Value` tree,
//! redacting object values whose key names look like secrets, and scrubbing
//! secret-shaped string values (tokens, private keys, URL passwords, raw
//! 40-char base64) unless the key is content-addressed (a commit SHA,
//! digest, fingerprint, etc.), as the legacy JS heuristics did. This is the
//! crate's one redaction of egress values.

use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

fn secret_key() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)token|secret|password|passwd|api[_-]?key|authorization|cookie|private[_-]?key|client_email",
        )
        .unwrap()
    })
}

fn secret_value() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:gh[pousr]_[A-Za-z0-9_]{20,}(?:[.-][A-Za-z0-9_-]+)*|github_pat_[A-Za-z0-9_]{30,}|npm_[A-Za-z0-9]{30,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY[A-Z ]*-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY[A-Z ]*-----|\z)|Bearer\s+[^\s"',}\]]+|sk-ant-[A-Za-z0-9_-]{20,}|sk-[A-Za-z0-9_-]{20,}|xox[abpr]-[A-Za-z0-9-]{10,}|eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{3,}\.[A-Za-z0-9._~/+=-]{5,})"#,
        )
        .unwrap()
    })
}

fn secret_url_password() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)((?:postgres|postgresql|mysql|mongodb(?:\+srv)?|redis)://[^:\s]*:)[^@\s]+@",
        )
        .unwrap()
    })
}

fn secret_raw_base64_40() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b[A-Za-z0-9/+=]{40}\b").unwrap())
}

/// An `Authorization:` header up to the end of its line, a quote left open
/// included, or to a quote that ends the line and so closes a string around the
/// whole header.
fn authorization_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(\bauthorization:[ \t]*)(?:[^\r\n"']|"[^"\r\n]*"|"[^"\r\n]+|'[^'\r\n]*'|'[^'\r\n]+)+"#).unwrap()
    })
}

fn base64_run() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Za-z0-9/+=]+").unwrap())
}

fn content_addressed_key() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)revision|fingerprint|digest|generation|content_?hash|^sha$|_sha$|checksum|integrity",
        )
        .unwrap()
    })
}

/// Redact secret-shaped fields and values from a JSON value tree, mirroring
/// `redactForEgress` in the legacy JS module.
///
/// `content_addressed` mirrors the JS default-parameter `contentAddressed`
/// (defaults to `false` at the top level; propagated per-field by key name
/// when recursing into an object).
pub fn redact_for_egress(value: &Value, content_addressed: bool) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_for_egress(item, content_addressed))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, item) in map.iter() {
                let redacted = if secret_key().is_match(key) {
                    Value::String("[REDACTED]".to_string())
                } else {
                    redact_for_egress(item, content_addressed_key().is_match(key))
                };
                out.insert(key.clone(), redacted);
            }
            Value::Object(out)
        }
        Value::String(s) => Value::String(redact_string(s, content_addressed)),
        other => other.clone(),
    }
}

fn redact_string(value: &str, content_addressed: bool) -> String {
    let mut out = secret_value().replace_all(value, "[REDACTED]").into_owned();
    out = authorization_line()
        .replace_all(&out, "${1}[REDACTED]")
        .into_owned();
    out = secret_url_password()
        .replace_all(&out, "${1}[REDACTED]@")
        .into_owned();
    if !content_addressed {
        out = secret_raw_base64_40()
            .replace_all(&out, "[REDACTED]")
            .into_owned();
        // A run of exactly 40 that `\b` misses: it ends in `=`, or `_` bounds it.
        out = base64_run()
            .replace_all(&out, |caps: &regex::Captures| {
                if caps[0].len() == 40 {
                    "[REDACTED]".to_string()
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn redacted(text: &str) -> String {
        redact_string(text, false)
    }

    #[test]
    fn a_bearer_token_and_an_authorization_line_leave_nothing_behind() {
        assert_eq!(
            redacted("Authorization: Bearer abc.def"),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redacted("send Bearer ab+cd/ef== now"),
            "send [REDACTED] now"
        );
        assert_eq!(
            redacted("authorization: Basic dXNlcg==\nnext"),
            "authorization: [REDACTED]\nnext"
        );
    }

    #[test]
    fn a_key_block_url_password_short_jwt_and_bounded_run_are_redacted() {
        assert_eq!(
            redacted("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----"),
            "[REDACTED]"
        );
        assert_eq!(
            redacted("postgres://postgres:postgres@db/x"),
            "postgres://postgres:[REDACTED]@db/x"
        );
        assert_eq!(redacted("redis://:hunter2@db"), "redis://:[REDACTED]@db");
        assert_eq!(
            redacted("eyJhbGciOiJub25lIn0.e30.c2lnbmF0dXJl"),
            "[REDACTED]"
        );
        let run = format!("{}=", "a".repeat(39));
        assert_eq!(redacted(&format!("KEY_{run} end")), "KEY_[REDACTED] end");
    }

    #[test]
    fn an_installation_token_and_an_unclosed_quote_keep_no_credential() {
        let token = format!("ghs_{}_eyJhbGci.eyJpc3Mi.c2ln-bmF0", "1".repeat(20));
        assert_eq!(redacted(&format!("use {token} now")), "use [REDACTED] now");
        assert_eq!(
            redacted("Authorization: \"Basic dXNlcg\nnext"),
            "Authorization: [REDACTED]\nnext"
        );
    }

    #[test]
    fn text_outside_ascii_is_kept_whole() {
        let value = json!({"note": "é — 漢字", "password": "é"});
        assert_eq!(
            redact_for_egress(&value, false),
            json!({"note": "é — 漢字", "password": "[REDACTED]"})
        );
    }
}
