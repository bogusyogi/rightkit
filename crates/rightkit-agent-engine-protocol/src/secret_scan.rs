//! Shared secret detection (A195).
//!
//! Used by the engine's reversible redactor (model boundary) and by the storage
//! layer's irreversible persistence redaction. The shapes themselves are the
//! workspace's one table, `rightkit_logs::secrets`; this module is the engine's
//! policy over it: which named values count and what stands for a secret.
//! Raw values are never logged or retained here.

use rightkit_logs::secrets::{self, Shape};
use std::borrow::Cow;

/// Prefix shared by every redaction placeholder.
pub const SECRET_PLACEHOLDER_OPEN: &str = "[[CR_SECRET_";
/// Suffix shared by every redaction placeholder.
pub const SECRET_PLACEHOLDER_CLOSE: &str = "]]";

const MIN_ASSIGNED_VALUE_LEN: usize = 8;

/// One detected secret: byte range `start..end` of the scanned text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSpan {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

/// Find every secret in `text`, as non-overlapping spans sorted by start.
pub fn find_secrets(text: &str) -> Vec<SecretSpan> {
    secrets::find(text.as_bytes(), |value, _| {
        value.len() >= MIN_ASSIGNED_VALUE_LEN
    })
    .into_iter()
    .map(|found| SecretSpan {
        start: found.start,
        end: found.end,
        kind: kind(found.shape),
    })
    .collect()
}

/// The word in the placeholder of a secret of `shape`.
fn kind(shape: Shape) -> &'static str {
    match shape {
        Shape::PrivateKey => "PRIVATEKEY",
        Shape::Anthropic => "ANTHROPIC",
        Shape::GitHub => "GITHUB",
        Shape::GitLab => "GITLAB",
        Shape::Aws => "AWS",
        Shape::Google => "GOOGLE",
        Shape::OAuth => "OAUTH",
        Shape::Slack => "SLACK",
        Shape::Package => "PACKAGE",
        Shape::Jwt => "JWT",
        Shape::Bearer => "BEARER",
        Shape::Telegram => "TELEGRAM",
        Shape::UrlPassword => "URLPASSWORD",
        Shape::Assigned => "ASSIGNED",
        _ => "APIKEY",
    }
}

/// Whether `value`, stored under `name` in structured data (a JSON member), is a secret as a
/// whole. The same names and limits as `NAME=value` in text; a value that already carries a
/// placeholder is not one, and a placeholder that stands for a name says nothing about the value.
pub fn is_secret_value(name: &str, value: &str) -> bool {
    if name.contains(SECRET_PLACEHOLDER_OPEN) || value.contains(SECRET_PLACEHOLDER_OPEN) {
        return false;
    }
    if secrets::is_secret_name(name.as_bytes()) {
        value.len() >= MIN_ASSIGNED_VALUE_LEN
    } else {
        secrets::is_weak_secret_name(name.as_bytes()) && secrets::looks_random(value.as_bytes())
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

/// Whether the value assigned to `name` is source code and not a literal: a call, an index, a
/// generic type, a member of `self`, or the name itself. `rest` is the text from the value on.
///
/// Masked code cannot be edited: a model that sees `toc_tokens = [[CR_SECRET_ASSIGNED_1]]` where
/// the file has `nest(tokens)` writes the placeholder back. Anything in doubt stays masked: a
/// quote on the line, a name in capitals (`DB_PASSWORD=`), brackets that do not close or hold no
/// letter, and a path that looks generated.
pub fn is_code_expression(name: &str, rest: &str) -> bool {
    let line = rest.lines().next().unwrap_or_default().trim_end();
    if !name.bytes().any(|b| b.is_ascii_lowercase())
        || line
            .bytes()
            .any(|b| matches!(b, b'"' | b'\'' | b'`' | b'\\'))
    {
        return false;
    }
    let path_len = line
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':'))
        .count();
    let (path, after) = line.split_at(path_len);
    let starts_as_name = path
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    if !starts_as_name || path.len() > 64 || secrets::looks_random(path.as_bytes()) {
        return false;
    }
    let last = name.rsplit(['.', ':']).next().unwrap_or(name);
    if path == last && !after.starts_with(|c: char| !matches!(c, ' ' | ',' | ';' | ')')) {
        return true;
    }
    match after.bytes().next() {
        Some(open @ (b'(' | b'[' | b'<')) => {
            let close = match open {
                b'(' => ')',
                b'[' => ']',
                _ => '>',
            };
            after[1..].find(close).is_some_and(|end| {
                let inner = &after[1..=end];
                inner.is_empty() || inner.bytes().any(|b| b.is_ascii_alphabetic())
            })
        }
        None | Some(b' ' | b',' | b';' | b')') => ["self.", "this.", "cls."]
            .iter()
            .any(|root| path.starts_with(root) && !path.bytes().any(|b| b.is_ascii_digit())),
        _ => false,
    }
}

/// Whether the text after a `name:` is the name's type and not its value: a type written as code
/// writes one (`&PrivateKey`, `proc_macro2::TokenStream`), with code going on after it. A word
/// that ends its line stays masked: `password: Sunflower` is a value in a settings file.
pub fn is_type_annotation(rest: &str) -> bool {
    let line = rest.lines().next().unwrap_or_default();
    let mut ty = line.strip_prefix('&').unwrap_or(line);
    if let Some((lifetime, after)) = ty.split_once(' ') {
        if lifetime.len() > 1
            && lifetime.starts_with('\'')
            && lifetime[1..].bytes().all(|b| b.is_ascii_alphabetic())
        {
            ty = after;
        }
    }
    for word in ["mut ", "dyn ", "impl "] {
        ty = ty.strip_prefix(word).unwrap_or(ty);
    }
    let len = ty
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':'))
        .count();
    let (path, after) = ty.split_at(len);
    let name = path.rsplit("::").next().unwrap_or_default();
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.bytes().any(|b| b.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_alphabetic())
        && !secrets::looks_random(name.as_bytes())
        && after
            .trim_start()
            .starts_with([')', ',', ';', '{', '<', '>', '|', '='])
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
    fn a_type_annotation_is_not_a_secret_and_a_value_still_is() {
        for code in [
            "fn parse2(self, tokens: TokenStream) -> Result<Self::Output>;",
            "fn sign(message: &[u8], private_key: &PrivateKey) -> Signature {",
            "    access_token: proc_macro2::TokenStream,",
            "fn read<'a>(secret: &'a SecretBytes) {",
        ] {
            assert!(find_secrets(code).is_empty(), "{code}");
        }
        for secret in [
            "password: Sunflower",
            "PASSWORD: Sunflower,",
            "password=Sunflower)",
            "api_key: Zx81kQ9vLm2PfTd7,",
        ] {
            assert!(!find_secrets(secret).is_empty(), "{secret}");
        }
    }

    #[test]
    fn code_assigned_to_a_secret_sounding_name_stays_readable() {
        for code in [
            "        toc_tokens = nest_toc_tokens(toc_tokens)",
            "        self.md.toc_tokens = toc_tokens",
            "        self.tokens: list[str] = []",
            "        etoken = re.escape(token)",
            "    let token = lexer.next_token();",
            "    pub token: Option<String>,",
            "    token: self.current_token,",
            "fn f(tokens: Vec<Token>) {",
        ] {
            assert_eq!(redact_irreversible(code), code);
        }
    }

    #[test]
    fn a_literal_secret_is_still_masked_beside_the_code_rule() {
        for (text, secret) in [
            ("password=hunter2hunter2", "hunter2hunter2"),
            ("password: correct.horse.battery", "correct.horse"),
            ("DB_PASSWORD=word(word)word", "word(word)"),
            ("password=Summer(2024)", "2024"),
            ("password=opensesame(", "opensesame"),
            ("token = \"get_token(abc)\"", "get_token"),
            ("token=aB3dE5gH7jK9mN1pQ3rS5tU7(x)", "aB3dE5gH7"),
            ("secret: my_secret_password", "my_secret_password"),
            ("auth_token=self.a1b2c3d4e5", "a1b2c3d4e5"),
        ] {
            assert!(!redact_irreversible(text).contains(secret), "{text}");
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
