//! Response shaping and redaction. Allow-list only: a field survives when its dotted path is listed
//! and its value is a scalar. Strings are scrubbed of the secret in every encoding a service could
//! echo it in (raw, JSON-escaped, percent-encoded, hex, base64 and base64url), then cut to a bound.
//! A string that still carries the secret after the known forms are removed, because the secret is
//! hidden inside a larger base64 run or only partly percent-encoded, is replaced whole. A response
//! that is not JSON, or does not have the declared shape, is refused without quoting a byte of it.

use rightkit_http::percent_encode_component;
use serde_json::{Map, Value};

use crate::action::ResponseShape;
use crate::error::ConnectorError;
use crate::plan::{MIN_SECRET_LEN, REDACTED};

/// Longest string kept, in characters.
pub const MAX_STRING_CHARS: usize = 2048;

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// What the agent receives: allow-listed fields only, secret-free by construction and by check.
#[derive(Debug, Clone, PartialEq)]
pub struct RedactedResult {
    value: Value,
    truncated: bool,
    http_status: u16,
    source_bytes: usize,
}

impl RedactedResult {
    /// The shaped JSON value: allow-listed scalars only.
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// True when a list was cut at `max_items`.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The HTTP status the service answered with (2xx).
    pub fn http_status(&self) -> u16 {
        self.http_status
    }

    /// Size of the service's response body, before shaping.
    pub fn source_bytes(&self) -> usize {
        self.source_bytes
    }

    /// The shaped value as a JSON string.
    pub fn to_json(&self) -> String {
        self.value.to_string()
    }
}

/// One way a service could write the secret. `ignore_case` is set for encodings whose letters a
/// service may write in either case (hex and percent escapes); the others match exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Form {
    text: String,
    ignore_case: bool,
}

impl Form {
    fn exact(text: &str) -> Self {
        Form {
            text: text.to_string(),
            ignore_case: false,
        }
    }

    fn any_case(text: &str) -> Self {
        Form {
            text: text.to_string(),
            ignore_case: true,
        }
    }
}

fn push_form(out: &mut Vec<Form>, form: Form) {
    if !form.text.is_empty() && !out.contains(&form) {
        out.push(form);
    }
}

/// Standard base64 of `bytes`, with or without `=` padding, over `alphabet`.
fn base64(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut n: u32 = 0;
        for i in 0..3 {
            n = (n << 8) | u32::from(chunk.get(i).copied().unwrap_or(0));
        }
        for i in 0..4usize {
            if i <= chunk.len() {
                let idx = ((n >> ((18 - 6 * i) as u32)) & 0x3f) as usize;
                if let Some(&c) = alphabet.get(idx) {
                    out.push(char::from(c));
                }
            } else if pad {
                out.push('=');
            }
        }
    }
    out
}

/// Every encoding of `secret` a response may carry. A secret shorter than `MIN_SECRET_LEN` keeps
/// the raw and percent-encoded forms only, as before: a short string would erase ordinary text.
fn secret_forms(secret: &str) -> Vec<Form> {
    let mut out = Vec::new();
    if secret.is_empty() {
        return out;
    }
    push_form(&mut out, Form::exact(secret));
    if secret.len() < MIN_SECRET_LEN {
        push_form(&mut out, Form::exact(&percent_encode_component(secret)));
        return out;
    }
    push_form(&mut out, Form::any_case(&percent_encode_component(secret)));
    let every_byte: String = secret.bytes().map(|b| format!("%{b:02X}")).collect();
    push_form(&mut out, Form::any_case(&every_byte));
    let json = serde_json::to_string(secret).ok().and_then(|j| {
        j.strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map(str::to_string)
    });
    if let Some(inner) = json {
        push_form(&mut out, Form::exact(&inner));
    }
    let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
    push_form(&mut out, Form::any_case(&hex));
    for (alphabet, pad) in [
        (BASE64, true),
        (BASE64, false),
        (BASE64_URL, true),
        (BASE64_URL, false),
    ] {
        push_form(
            &mut out,
            Form::exact(&base64(secret.as_bytes(), alphabet, pad)),
        );
    }
    out
}

/// Replace every ASCII-case-insensitive occurrence of `needle` with `[redacted]`.
fn replace_any_case(text: &str, needle: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, found) in lower.match_indices(needle.as_str()) {
        out.push_str(text.get(last..start).unwrap_or(""));
        out.push_str(REDACTED);
        last = start + found.len();
    }
    out.push_str(text.get(last..).unwrap_or(""));
    out
}

fn remove_form(text: &str, form: &Form) -> String {
    if form.text.is_empty() {
        return text.to_string();
    }
    if form.ignore_case {
        replace_any_case(text, &form.text)
    } else {
        text.replace(form.text.as_str(), REDACTED)
    }
}

fn contains_form(text: &str, form: &Form) -> bool {
    if form.text.is_empty() {
        return false;
    }
    if form.ignore_case {
        text.to_ascii_lowercase()
            .contains(form.text.to_ascii_lowercase().as_str())
    } else {
        text.contains(form.text.as_str())
    }
}

fn scrub_forms(text: &str, forms: &[Form]) -> String {
    forms
        .iter()
        .fold(text.to_string(), |acc, form| remove_form(&acc, form))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn is_b64_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'-' | b'_')
}

/// The 6-bit value of a base64 or base64url character, from either alphabet.
fn b64_value(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// The bytes a base64 or base64url run decodes to, read from its first character. Decoding stops
/// at the first character outside both alphabets (padding included); a partial group is dropped.
fn decode_b64(run: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(run.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &c in run {
        let value = match b64_value(c) {
            Some(v) => v,
            None => break,
        };
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    out
}

/// True when some maximal base64 or base64url run of `text` decodes to bytes containing `secret`,
/// read from any of its first four characters. That covers the secret inside a larger blob
/// (`base64("user:" + secret)`), at whatever offset the blob starts.
fn base64_hides(text: &[u8], secret: &[u8]) -> bool {
    text.split(|c: &u8| !is_b64_byte(*c)).any(|run| {
        (0..4usize).any(|offset| match run.get(offset..) {
            Some(tail) => contains_bytes(&decode_b64(tail), secret),
            None => false,
        })
    })
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// `text` with every valid `%XX` escape decoded. Other bytes, and an escape that is not valid hex,
/// are kept as they are, so a secret written partly raw and partly escaped is found.
fn percent_decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while let Some(&b) = text.get(i) {
        if b == b'%' {
            if let (Some(&h), Some(&l)) = (text.get(i + 1), text.get(i + 2)) {
                if let (Some(hi), Some(lo)) = (hex_val(h), hex_val(l)) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b);
        i += 1;
    }
    out
}

/// The views a secret of `MIN_SECRET_LEN` characters or more is searched for in: the text as it
/// stands, the text percent-decoded, and base64 runs at any alignment, read from the text or from
/// its percent-decoded form.
fn hides(text: &[u8], secret: &[u8]) -> bool {
    let plain = percent_decode(text);
    contains_bytes(text, secret)
        || contains_bytes(&plain, secret)
        || base64_hides(text, secret)
        || base64_hides(&plain, secret)
}

/// The secret and every form of it, built once per response.
struct Scrubber {
    secret: String,
    forms: Vec<Form>,
}

impl Scrubber {
    fn new(secret: &str) -> Self {
        Scrubber {
            secret: secret.to_string(),
            forms: secret_forms(secret),
        }
    }

    /// True when `text` still carries the secret in a form the known list does not cut out. Only
    /// secrets of `MIN_SECRET_LEN` characters or more are looked for in the hidden views.
    fn hidden(&self, text: &str) -> bool {
        self.secret.len() >= MIN_SECRET_LEN && hides(text.as_bytes(), self.secret.as_bytes())
    }

    /// True when `text` still carries the secret in any form this module knows.
    fn leaks(&self, text: &str) -> bool {
        self.forms.iter().any(|form| contains_form(text, form)) || self.hidden(text)
    }

    /// `text` with every known form removed. A text that still carries the secret after that is
    /// replaced whole, so no fragment of it survives.
    fn clean(&self, text: &str) -> String {
        let cut = scrub_forms(text, &self.forms);
        if self.leaks(&cut) {
            REDACTED.to_string()
        } else {
            cut
        }
    }
}

/// Replace the secret, in every encoding a service could echo it in, with `[redacted]`. Covers the
/// raw and percent-encoded forms, JSON escaping, hex, base64 and base64url (padded or not), a
/// secret inside a larger base64 blob and a partly percent-encoded secret. A text that still
/// carries the secret after the known forms are removed is replaced whole. A secret shorter than
/// 8 characters is scrubbed raw and percent-encoded only.
pub fn scrub(text: &str, secret: &str) -> String {
    Scrubber::new(secret).clean(text)
}

fn get_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path.split('.') {
        cur = cur.as_object()?.get(seg)?;
    }
    Some(cur)
}

fn insert_path(out: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        None => {
            out.insert(path.to_string(), value);
        }
        Some((head, rest)) => {
            let entry = out
                .entry(head.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(inner) = entry {
                insert_path(inner, rest, value);
            }
        }
    }
}

/// A scalar, scrubbed first and cut to the bound second, so no secret straddles the cut.
fn clean_scalar(v: &Value, scrubber: &Scrubber) -> Option<Value> {
    match v {
        Value::String(s) => {
            let clean = scrubber.clean(s);
            let cut: String = clean.chars().take(MAX_STRING_CHARS).collect();
            Some(Value::String(cut))
        }
        Value::Number(_) | Value::Bool(_) | Value::Null => Some(v.clone()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// The allow-listed scalars of one object. When `must_match` is set, an object none of whose
/// declared fields is present is an unknown shape and is refused.
fn project(
    item: &Value,
    fields: &[String],
    scrubber: &Scrubber,
    must_match: bool,
) -> Result<Value, ConnectorError> {
    if !item.is_object() {
        return Err(ConnectorError::ResponseRejected("unexpected shape"));
    }
    let mut out = Map::new();
    for path in fields {
        if let Some(found) = get_path(item, path) {
            if let Some(clean) = clean_scalar(found, scrubber) {
                insert_path(&mut out, path, clean);
            }
        }
    }
    if must_match && out.is_empty() {
        return Err(ConnectorError::ResponseRejected("unexpected shape"));
    }
    Ok(Value::Object(out))
}

/// Shape a 2xx response body. `status` is recorded in the result for the receipt.
pub fn shape_response(
    shape: &ResponseShape,
    status: u16,
    body: &[u8],
    secret: &str,
) -> Result<RedactedResult, ConnectorError> {
    let root: Value =
        serde_json::from_slice(body).map_err(|_| ConnectorError::ResponseRejected("not JSON"))?;
    let scrubber = Scrubber::new(secret);

    let (value, truncated) = if shape.list {
        let list = match &shape.items_path {
            Some(p) => get_path(&root, p),
            None => Some(&root),
        };
        let list = list
            .and_then(Value::as_array)
            .ok_or(ConnectorError::ResponseRejected("unexpected shape"))?;
        let mut items = Vec::new();
        for item in list.iter().take(shape.max_items) {
            items.push(project(item, &shape.fields, &scrubber, true)?);
        }
        let mut out = Map::new();
        out.insert("items".to_string(), Value::Array(items));
        if !shape.top_fields.is_empty() {
            if let Value::Object(top) = project(&root, &shape.top_fields, &scrubber, false)? {
                for (k, v) in top {
                    if k != "items" {
                        out.insert(k, v);
                    }
                }
            }
        }
        (Value::Object(out), list.len() > shape.max_items)
    } else {
        (project(&root, &shape.fields, &scrubber, true)?, false)
    };

    // Last line: the serialised result must not contain the secret in any form we know, nor hidden
    // in a view of it. The scrub above removes them from every string; a survivor refuses the whole
    // response. This also covers a number or a boolean, which the scrub does not touch.
    let text = value.to_string();
    if scrubber.leaks(&text) {
        return Err(ConnectorError::ResponseRejected("credential in response"));
    }

    Ok(RedactedResult {
        value,
        truncated,
        http_status: status,
        source_bytes: body.len(),
    })
}
