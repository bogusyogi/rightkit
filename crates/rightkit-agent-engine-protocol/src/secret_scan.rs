//! Shared secret detection (A195).
//!
//! Pure scanner used by the engine's reversible redactor (model boundary) and
//! by the storage layer's irreversible persistence redaction. It reports byte
//! spans of secrets; callers decide the replacement. Raw values are never
//! logged or retained here.

use std::borrow::Cow;

/// Prefix shared by every redaction placeholder.
pub const SECRET_PLACEHOLDER_OPEN: &str = "[[CR_SECRET_";
/// Suffix shared by every redaction placeholder.
pub const SECRET_PLACEHOLDER_CLOSE: &str = "]]";

const MIN_ASSIGNED_VALUE_LEN: usize = 8;
const NAME_KEYWORDS: &[&str] = &[
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "API_KEY",
    "APIKEY",
    "PRIVATE_KEY",
    "ACCESS_KEY",
    "CREDENTIAL",
];

/// One detected secret: byte range `start..end` of the scanned text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSpan {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

fn is_tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn classify(run: &str, after_bearer: bool) -> Option<&'static str> {
    let len = run.len();
    if run.starts_with("sk-ant-") && len >= 20 {
        return Some("ANTHROPIC");
    }
    if run.starts_with("sk-") && len >= 20 {
        return Some("APIKEY");
    }
    if run.starts_with("gh")
        && matches!(
            run.as_bytes().get(2),
            Some(b'p' | b'o' | b'u' | b's' | b'r')
        )
        && run.as_bytes().get(3) == Some(&b'_')
        && len >= 20
    {
        return Some("GITHUB");
    }
    if run.starts_with(concat!("github", "_pat_")) && len >= 30 {
        return Some("GITHUB");
    }
    if (run.starts_with("AKIA") || run.starts_with("ASIA"))
        && len == 20
        && run
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Some("AWS");
    }
    if run.starts_with("AIza") && len == 39 {
        return Some("GOOGLE");
    }
    if run.starts_with("xox")
        && len >= 15
        && matches!(
            run.as_bytes().get(3),
            Some(b'b' | b'a' | b'p' | b'r' | b's')
        )
        && run.as_bytes().get(4) == Some(&b'-')
    {
        return Some("SLACK");
    }
    if run.starts_with("eyJ") && len >= 30 {
        let parts: Vec<&str> = run.split('.').collect();
        if parts.len() == 3 && parts.iter().all(|p| !p.is_empty()) {
            return Some("JWT");
        }
    }
    if after_bearer && len >= 16 {
        return Some("BEARER");
    }
    None
}

fn name_is_secretish(name: &str) -> bool {
    let norm = name.to_ascii_uppercase().replace('-', "_");
    NAME_KEYWORDS.iter().any(|k| norm.contains(k))
}

/// Weaker key-like names (`KEY`, `AUTH`, `PASS`, ...). A value after one of these is a secret only
/// when it also looks random (see [`looks_random`]), so plain settings such as `key: name` stay.
const WEAK_NAME_KEYWORDS: &[&str] = &["KEY", "AUTH", "PASS", "PWD", "SIGNATURE", "COOKIE"];

fn name_is_weakly_secretish(name: &str) -> bool {
    let norm = name.to_ascii_uppercase().replace('-', "_");
    WEAK_NAME_KEYWORDS.iter().any(|k| norm.contains(k))
}

/// A long value with mixed character classes and high per-character entropy: a generated token,
/// not a word, a path, a URL or a version string.
fn looks_random(value: &str) -> bool {
    const MIN_RANDOM_LEN: usize = 24;
    if value.len() < MIN_RANDOM_LEN
        || value.starts_with(SECRET_PLACEHOLDER_OPEN)
        || value.starts_with(['/', '.', '~'])
        || value.contains("://")
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
    {
        return false;
    }
    let classes = [
        value.bytes().any(|b| b.is_ascii_lowercase()),
        value.bytes().any(|b| b.is_ascii_uppercase()),
        value.bytes().any(|b| b.is_ascii_digit()),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if classes < 2 {
        return false;
    }
    let mut counts = [0usize; 256];
    for b in value.bytes() {
        counts[b as usize] += 1;
    }
    let len = value.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / len;
            -p * p.log2()
        })
        .sum();
    entropy >= 3.5
}

fn ends_with_bearer(prefix: &str) -> bool {
    let b = prefix.as_bytes();
    b.len() >= 7 && b[b.len() - 7..].eq_ignore_ascii_case(b"bearer ")
}

/// A quote with the backslashes before it: none in plain text, one in JSON inside a string, three
/// one level further in.
#[derive(Clone, Copy)]
struct Quote {
    mark: u8,
    escapes: usize,
    end: usize,
}

impl Quote {
    fn at(b: &[u8], start: usize) -> Option<Self> {
        let mut i = start;
        while i < b.len() && b[i] == b'\\' {
            i += 1;
        }
        (i < b.len() && matches!(b[i], b'"' | b'\'')).then(|| Self {
            mark: b[i],
            escapes: i - start,
            end: i + 1,
        })
    }

    /// Whether `self` ends the value `open` began: the same mark at the same level (escaped
    /// backslashes may stand before it), or any quote of a level further out.
    fn closes(self, open: Self) -> bool {
        self.escapes < open.escapes
            || (self.mark == open.mark && self.escapes % (2 * (open.escapes + 1)) == open.escapes)
    }
}

/// Byte span of the value in `NAME=value`, `NAME: value`, `"name": "value"`
/// style assignments, where `name_end` is the end of the name token.
fn assigned_value_span(s: &str, name_end: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = Quote::at(b, name_end).map_or(name_end, |quote| quote.end);
    while i < n && b[i] == b' ' {
        i += 1;
    }
    if i >= n || (b[i] != b'=' && b[i] != b':') {
        return None;
    }
    i += 1;
    while i < n && b[i] == b' ' {
        i += 1;
    }
    let open = Quote::at(b, i);
    i = open.map_or(i, |quote| quote.end);
    let vs = i;
    while i < n && !b[i].is_ascii_whitespace() && !matches!(b[i], b',' | b';' | b'}' | b']') {
        if let Some(quote) = Quote::at(b, i) {
            if open.is_none_or(|open| quote.closes(open)) {
                break;
            }
            i = quote.end;
        } else if b[i] == b'\\' {
            while i < n && b[i] == b'\\' {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    if i > vs {
        Some((vs, i))
    } else {
        None
    }
}

fn pem_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans = Vec::new();
    let mut base = 0usize;
    while let Some(rel) = text[base..].find("-----BEGIN ") {
        let begin = base + rel;
        let after = &text[begin..];
        let header_end = match after[11..].find("-----") {
            Some(e) => e + 11 + 5,
            None => break,
        };
        if !after[..header_end].contains("PRIVATE KEY") {
            base = begin + header_end;
            continue;
        }
        // Unterminated block: redact through end of text (fail closed).
        let block_end = match after.find("-----END ") {
            Some(e) => after[e + 9..]
                .find("-----")
                .map(|x| e + 9 + x + 5)
                .unwrap_or(after.len()),
            None => after.len(),
        };
        spans.push(SecretSpan {
            start: begin,
            end: begin + block_end,
            kind: "PRIVATEKEY",
        });
        base = begin + block_end;
    }
    spans
}

/// Find every secret in `text`, as non-overlapping spans sorted by start.
pub fn find_secrets(text: &str) -> Vec<SecretSpan> {
    let pem = pem_spans(text);
    let in_pem = |i: usize| pem.iter().any(|s| i >= s.start && i < s.end);
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut found: Vec<SecretSpan> = Vec::new();
    let mut i = 0usize;
    while i < n {
        if !is_tok(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && is_tok(bytes[i]) {
            i += 1;
        }
        let mut end = i;
        while end > start && bytes[end - 1] == b'.' {
            end -= 1;
        }
        if end == start || in_pem(start) {
            continue;
        }
        let run = &text[start..end];
        if let Some(kind) = classify(run, ends_with_bearer(&text[..start])) {
            found.push(SecretSpan { start, end, kind });
            continue;
        }
        if !name_is_secretish(run) && name_is_weakly_secretish(run) {
            if let Some((vs, ve)) = assigned_value_span(text, end) {
                if looks_random(&text[vs..ve]) {
                    found.push(SecretSpan {
                        start: vs,
                        end: ve,
                        kind: "ASSIGNED",
                    });
                    i = ve;
                }
            }
        }
        if name_is_secretish(run) {
            if let Some((vs, ve)) = assigned_value_span(text, end) {
                let value = &text[vs..ve];
                if value.len() >= MIN_ASSIGNED_VALUE_LEN
                    && !value.starts_with(SECRET_PLACEHOLDER_OPEN)
                {
                    found.push(SecretSpan {
                        start: vs,
                        end: ve,
                        kind: "ASSIGNED",
                    });
                    i = ve;
                }
            }
        }
    }
    found.extend(pem);
    found.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    // `PRIVATE_KEY="-----BEGIN ..."` is both an assigned value and a PEM block. Callers slice
    // between spans, so spans that overlap become one.
    let mut spans: Vec<SecretSpan> = Vec::with_capacity(found.len());
    for span in found {
        match spans.last_mut() {
            Some(last) if span.start < last.end => last.end = last.end.max(span.end),
            _ => spans.push(span),
        }
    }
    spans
}

/// Whether `value`, stored under `name` in structured data (a JSON member), is a secret as a
/// whole. The same names and limits as `NAME=value` in text; a value that already carries a
/// placeholder is not one, and a placeholder that stands for a name says nothing about the value.
pub fn is_secret_value(name: &str, value: &str) -> bool {
    if name.contains(SECRET_PLACEHOLDER_OPEN) || value.contains(SECRET_PLACEHOLDER_OPEN) {
        return false;
    }
    if name_is_secretish(name) {
        value.len() >= MIN_ASSIGNED_VALUE_LEN
    } else {
        name_is_weakly_secretish(name) && looks_random(value)
    }
}

/// Replaces one secret, given its kind and value, with the text that stands for it.
pub type Replace<'a> = dyn FnMut(&'static str, &str) -> String + 'a;

/// Replace every secret in `text`. `None` when there is none.
pub fn replace_secrets(text: &str, replace: &mut Replace<'_>) -> Option<String> {
    let spans = find_secrets(text);
    if spans.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0usize;
    for s in spans {
        out.push_str(&text[copied..s.start]);
        out.push_str(&replace(s.kind, &text[s.start..s.end]));
        copied = s.end;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// Replace every secret in structured data: values under a secret name as a whole (see
/// [`is_secret_value`]), the rest and the member names as text. A number under a secret name is
/// replaced with the kind `NUMBER`. `name` is the member `value` sits under, or empty.
/// Returns whether anything changed.
pub fn replace_json_secrets(
    name: &str,
    value: &mut serde_json::Value,
    replace: &mut Replace<'_>,
) -> bool {
    match value {
        serde_json::Value::String(text) => {
            let replaced = if is_inline_image(text) {
                None
            } else if is_secret_value(name, text) {
                Some(replace("ASSIGNED", text))
            } else if name == "arguments" {
                replace_argument_secrets(text, replace)
            } else {
                replace_secrets(text, replace)
            };
            match replaced {
                Some(replaced) => {
                    *text = replaced;
                    true
                }
                None => false,
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            replace_json_secrets(name, item, replace) | changed
        }),
        serde_json::Value::Object(members) => {
            let changed = members.iter_mut().fold(false, |changed, (name, item)| {
                replace_json_secrets(name, item, replace) | changed
            });
            rename_members(members, &mut |name| replace_secrets(name, replace)) | changed
        }
        serde_json::Value::Number(number) if is_secret_value(name, &number.to_string()) => {
            *value = serde_json::Value::String(replace("NUMBER", &number.to_string()));
            true
        }
        _ => false,
    }
}

/// Rename the members `rename` returns a new name for, in place. Two that would get the same name
/// both stay. Returns whether any was renamed.
pub fn rename_members(
    members: &mut serde_json::Map<String, serde_json::Value>,
    rename: &mut dyn FnMut(&str) -> Option<String>,
) -> bool {
    let names: Vec<Option<String>> = members.keys().map(|name| rename(name)).collect();
    if names.iter().all(Option::is_none) {
        return false;
    }
    for ((old, value), new) in std::mem::take(members).into_iter().zip(names) {
        let mut name = new.unwrap_or(old);
        while members.contains_key(&name) {
            name.push('_');
        }
        members.insert(name, value);
    }
    true
}

/// Replace every secret in a tool call's arguments, which are JSON in a string: the result is
/// still JSON. Arguments that do not parse are treated as text. `None` when nothing changed.
///
/// A session's reversible mask and the one-way mask at the provider boundary both use this. If
/// the second found more than the first, it would leave a placeholder nobody can restore.
pub fn replace_argument_secrets(arguments: &str, replace: &mut Replace<'_>) -> Option<String> {
    match serde_json::from_str::<serde_json::Value>(arguments) {
        Ok(mut parsed) if parsed.is_object() || parsed.is_array() => {
            replace_json_secrets("", &mut parsed, replace).then(|| parsed.to_string())
        }
        _ => replace_secrets(arguments, replace),
    }
}

/// A `data:image/...;base64,` URL holding nothing but base64: no text to mask, and large.
fn is_inline_image(text: &str) -> bool {
    text.strip_prefix("data:image/")
        .and_then(|rest| rest.split_once(";base64,"))
        .is_some_and(|(kind, data)| {
            kind.len() <= 16
                && data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        })
}

/// The one-way placeholder for a secret of `kind`.
pub fn redacted_placeholder(kind: &str) -> String {
    format!("{SECRET_PLACEHOLDER_OPEN}{kind}_REDACTED{SECRET_PLACEHOLDER_CLOSE}")
}

/// Irreversibly replace every secret with `[[CR_SECRET_<KIND>_REDACTED]]`.
/// Returns the input unchanged (borrowed) when nothing matched.
pub fn redact_irreversible(text: &str) -> Cow<'_, str> {
    match replace_secrets(text, &mut |kind, _| redacted_placeholder(kind)) {
        Some(redacted) => Cow::Owned(redacted),
        None => Cow::Borrowed(text),
    }
}

fn walk(v: &mut serde_json::Value, changed: &mut bool) {
    match v {
        serde_json::Value::String(s) => {
            if let Cow::Owned(r) = redact_irreversible(s) {
                *s = r;
                *changed = true;
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, changed)),
        serde_json::Value::Object(o) => o.iter_mut().for_each(|(_, x)| walk(x, changed)),
        _ => {}
    }
}

/// Redact every string inside a serialized JSON payload (so escaped quotes
/// and newline escapes cannot hide a secret), re-serializing only when
/// something changed. Non-JSON input is redacted as plain text.
pub fn redact_json_payload(payload: &str) -> Cow<'_, str> {
    match serde_json::from_str::<serde_json::Value>(payload) {
        Ok(mut v) => {
            let mut changed = false;
            walk(&mut v, &mut changed);
            if !changed {
                return Cow::Borrowed(payload);
            }
            match serde_json::to_string(&v) {
                Ok(s) => Cow::Owned(s),
                Err(_) => redact_irreversible(payload),
            }
        }
        Err(_) => redact_irreversible(payload),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_sk() -> String {
        format!("sk-{}", "FAKE".repeat(8))
    }

    #[test]
    fn irreversible_redaction_removes_value_and_is_idempotent() {
        let t = format!("a {} b", fake_sk());
        let r = redact_irreversible(&t).into_owned();
        assert!(!r.contains("FAKE"));
        assert!(r.contains("[[CR_SECRET_APIKEY_REDACTED]]"));
        assert_eq!(redact_irreversible(&r), r);
    }

    #[test]
    fn clean_text_is_borrowed() {
        assert!(matches!(
            redact_irreversible("nothing here"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn json_payload_secrets_in_nested_escaped_strings_are_redacted() {
        let inner = "{\"api_key\": \"fake-value-12345\"}";
        let payload = serde_json::json!({"content": inner, "n": 1}).to_string();
        let out = redact_json_payload(&payload);
        assert!(!out.contains("fake-value-12345"));
        assert!(serde_json::from_str::<serde_json::Value>(&out).is_ok());
    }

    #[test]
    fn json_payload_without_secrets_is_byte_identical() {
        let p = r#"{"a":"hello","b":[1,2]}"#;
        assert!(matches!(redact_json_payload(p), Cow::Borrowed(_)));
    }

    #[test]
    fn pem_block_is_one_span() {
        let t = concat!(
            "x --",
            "---BEGIN PRIVATE KEY-----\nFAKE\n-----END PRIVATE KEY----- y"
        );
        let s = find_secrets(t);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, "PRIVATEKEY");
    }

    #[test]
    fn an_assigned_pem_block_is_one_span_and_is_replaced_whole() {
        let pem = concat!(
            "-----BEGIN ",
            "PRIVATE KEY-----\nFAKEBODY\n-----END PRIVATE KEY-----"
        );
        for text in [
            format!("PRIVATE_KEY=\"{pem}\"\nNEXT=1"),
            format!("{{\"private_key\": \"{pem}\"}}"),
            format!("private_key: x{pem} tail"),
        ] {
            let spans = find_secrets(&text);
            assert!(spans.windows(2).all(|w| w[0].end <= w[1].start), "{text}");
            let out = redact_irreversible(&text);
            assert!(!out.contains("FAKEBODY"), "{out}");
            assert!(!out.contains("PRIVATE KEY-----"), "{out}");
        }
    }

    #[test]
    fn an_escaped_quote_opens_and_closes_a_value() {
        for (text, want) in [
            (
                r#"export TOKEN=\"fakevalue1\"\nls"#,
                r#"export TOKEN=\"[[CR_SECRET_ASSIGNED_REDACTED]]\"\nls"#,
            ),
            (
                r#"{\"password\":\"hunter2hunter2\"}"#,
                r#"{\"password\":\"[[CR_SECRET_ASSIGNED_REDACTED]]\"}"#,
            ),
            (
                r#"TOKEN=\\\"fakevalue1\\\" x"#,
                r#"TOKEN=\\\"[[CR_SECRET_ASSIGNED_REDACTED]]\\\" x"#,
            ),
            (
                r#"password="abcdefg\"hij" x"#,
                r#"password="[[CR_SECRET_ASSIGNED_REDACTED]]" x"#,
            ),
            (
                r#"password="fakevalue\\" x"#,
                r#"password="[[CR_SECRET_ASSIGNED_REDACTED]]\\" x"#,
            ),
            (
                r#"{"cmd":"API_KEY=fakevalue1\" x"}"#,
                r#"{"cmd":"API_KEY=[[CR_SECRET_ASSIGNED_REDACTED]]\" x"}"#,
            ),
        ] {
            assert_eq!(redact_irreversible(text), want);
            assert_eq!(redact_irreversible(want), want);
        }
    }

    #[test]
    fn a_named_value_is_judged_by_its_name() {
        assert!(is_secret_value("password", "correct horse battery"));
        assert!(is_secret_value("api-key", "fakevalue1"));
        assert!(!is_secret_value("password", "short"));
        assert!(!is_secret_value("path", "/tmp/a/long/file/name"));
        assert!(!is_secret_value("key", "a plain setting"));
        assert!(!is_secret_value("password", "[[CR_SECRET_ASSIGNED_1]]"));
    }
}
