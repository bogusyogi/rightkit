#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretSpan {
    pub start: usize,
    pub end: usize,
    pub class: &'static str,
}

const REDACTED: &str = "[redacted-secret]";

const KEY_KINDS: &[&str] = &["", "RSA ", "OPENSSH ", "EC ", "DSA ", "ENCRYPTED ", "PGP "];

const PREFIX_RULES: &[(&str, usize, &str)] = &[
    ("AKIA", 16, "aws_access_key"),
    ("ASIA", 16, "aws_access_key"),
    ("ghp_", 20, "github_token"),
    ("gho_", 20, "github_token"),
    ("ghu_", 20, "github_token"),
    ("ghs_", 20, "github_token"),
    ("ghr_", 20, "github_token"),
    ("github_pat_", 20, "github_token"),
    ("glpat-", 16, "gitlab_token"),
    ("sk-ant-", 16, "api_secret"),
    ("sk-proj-", 16, "api_secret"),
    ("sk-live-", 8, "api_secret"),
    ("sk-test-", 8, "api_secret"),
    ("sk_live_", 16, "api_secret"),
    ("rk_live_", 16, "api_secret"),
    ("xoxb-", 8, "chat_token"),
    ("xoxp-", 8, "chat_token"),
    ("xoxa-", 8, "chat_token"),
    ("xoxs-", 8, "chat_token"),
    ("xoxr-", 8, "chat_token"),
    ("AIza", 30, "api_key"),
    ("ya29.", 30, "oauth_token"),
    ("npm_", 30, "package_token"),
    ("hf_", 30, "api_secret"),
    ("shpat_", 20, "api_secret"),
    ("SG.", 30, "api_secret"),
    ("dop_v1_", 30, "api_secret"),
    ("sk-", 32, "api_secret"),
];

const ASSIGNMENT_NAMES: &[&str] = &[
    "api_key",
    "apikey",
    "api-key",
    "secret_key",
    "client_secret",
    "access_key",
    "access_token",
    "auth_token",
    "private_key",
    "password",
    "passwd",
    "secret",
    "token",
];

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/' | b'+' | b'=')
}

fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_')
}

fn run_len(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .take_while(|byte| is_token_byte(**byte))
        .count()
}

fn private_key_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    for kind in KEY_KINDS {
        let begin = format!("-----BEGIN {kind}PRIVATE KEY");
        let end_marker = format!("-----END {kind}PRIVATE KEY");
        for (start, _) in text.match_indices(&begin) {
            let end = text[start..]
                .find(&end_marker)
                .and_then(|at| {
                    let after = start + at + end_marker.len();
                    text[after..].find("-----").map(|close| after + close + 5)
                })
                .unwrap_or(text.len());
            spans.push(SecretSpan {
                start,
                end,
                class: "secret_key_material",
            });
        }
    }
}

fn prefix_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = text.as_bytes();
    for (prefix, min_tail, class) in PREFIX_RULES {
        for (start, _) in text.match_indices(prefix) {
            if !boundary_before(bytes, start) {
                continue;
            }
            let tail_from = start + prefix.len();
            let run = run_len(bytes, tail_from);
            if run >= *min_tail {
                spans.push(SecretSpan {
                    start,
                    end: tail_from + run,
                    class,
                });
            }
        }
    }
}

fn jwt_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = text.as_bytes();
    for (start, _) in text.match_indices("eyJ") {
        if !boundary_before(bytes, start) {
            continue;
        }
        let mut cursor = start;
        let mut segments = 0;
        loop {
            let run = bytes[cursor..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(**b, b'_' | b'-'))
                .count();
            if run < 8 {
                break;
            }
            segments += 1;
            cursor += run;
            if segments == 3 || bytes.get(cursor) != Some(&b'.') {
                break;
            }
            cursor += 1;
        }
        if segments == 3 {
            spans.push(SecretSpan {
                start,
                end: cursor,
                class: "jwt",
            });
        }
    }
}

fn bearer_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    for (at, _) in lower.match_indices("bearer ") {
        let start = at + "bearer ".len();
        let run = run_len(bytes, start);
        if run >= 20 {
            spans.push(SecretSpan {
                start,
                end: start + run,
                class: "bearer_token",
            });
        }
    }
}

fn looks_like_secret_value(value: &str) -> bool {
    value.len() >= 12
        && value.bytes().any(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b.is_ascii_alphabetic())
        && !value.starts_with("http")
}

fn assignment_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    for name in ASSIGNMENT_NAMES {
        for (at, _) in lower.match_indices(name) {
            let mut cursor = at + name.len();
            while cursor < bytes.len() && matches!(bytes[cursor], b'"' | b'\'' | b' ' | b'\t') {
                cursor += 1;
            }
            if cursor >= bytes.len() || !matches!(bytes[cursor], b'=' | b':') {
                continue;
            }
            cursor += 1;
            while cursor < bytes.len() && matches!(bytes[cursor], b'"' | b'\'' | b' ' | b'\t') {
                cursor += 1;
            }
            let run = run_len(bytes, cursor);
            if run == 0 {
                continue;
            }
            if looks_like_secret_value(&text[cursor..cursor + run]) {
                spans.push(SecretSpan {
                    start: cursor,
                    end: cursor + run,
                    class: "credential_assignment",
                });
            }
        }
    }
}

fn url_credential_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let bytes = text.as_bytes();
    for (at, _) in text.match_indices("://") {
        let start = at + 3;
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|b| !b.is_ascii_whitespace() && !matches!(**b, b'/' | b'"' | b'\''))
                .count();
        let authority = &text[start..end];
        if let Some(at_sign) = authority.find('@') {
            if let Some(colon) = authority[..at_sign].find(':') {
                let password = &authority[colon + 1..at_sign];
                if password.len() >= 6 {
                    spans.push(SecretSpan {
                        start: start + colon + 1,
                        end: start + at_sign,
                        class: "url_credential",
                    });
                }
            }
        }
    }
}

pub fn find_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans = Vec::new();
    private_key_spans(text, &mut spans);
    prefix_spans(text, &mut spans);
    jwt_spans(text, &mut spans);
    bearer_spans(text, &mut spans);
    assignment_spans(text, &mut spans);
    url_credential_spans(text, &mut spans);
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    spans
}

pub fn detect(text: &str) -> Option<&'static str> {
    find_spans(text).first().map(|span| span.class)
}

pub fn redact(text: &str) -> (String, usize) {
    let spans = find_spans(text);
    if spans.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut count = 0;
    for span in spans {
        if span.start < cursor {
            continue;
        }
        out.push_str(&text[cursor..span.start]);
        out.push_str(REDACTED);
        cursor = span.end;
        count += 1;
    }
    out.push_str(&text[cursor..]);
    (out, count)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SecretAction {
    #[default]
    Refuse,
    Redact,
}

pub fn parse_action(value: &str) -> SecretAction {
    if value.trim().eq_ignore_ascii_case("redact") {
        SecretAction::Redact
    } else {
        SecretAction::Refuse
    }
}
