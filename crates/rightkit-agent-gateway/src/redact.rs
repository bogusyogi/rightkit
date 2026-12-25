//! Secret-pattern redaction for what a remote tool returns to a caller that may be another
//! company's service. The first redaction for text sent out: a
//! small, hand-written pass over obvious tokens (no regex crate), run on every chat turn
//! `chat_read` returns. It is a net for the common cases, not a guarantee: a secret in a form it
//! does not know passes through, and so does the partial prefix of one that a length cut split.
//!
//! Redacted, each replaced by `[redacted]`: every shape and named value of
//! `rightkit_logs::secrets` (a named value from 8 characters), and:
//! A known key prefix whose run of key characters reaches the end of the text or the `…(truncated)`
//! marker is redacted at any length, so the per-turn cut cannot leave the start of a key.
//! * `sk-` keys (OpenAI, Anthropic: `sk-proj-`, `sk-ant-`): `sk-` and 20 or more key characters;
//! * GitHub tokens: `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` and 30 or more, `github_pat_` and 30 or
//!   more;
//! * Slack tokens: `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-` and 10 or more;
//! * AWS access key ids: `AKIA` or `ASIA` and 16 upper-case letters or digits;
//! * Google API keys: `AIza` and 35 key characters;
//! * `Bearer ` and 20 or more token characters;
//! * PEM blocks, from the five-dash BEGIN marker to the end of the matching END marker, or to the end of
//!   the text (at most `CONTEXT` bytes) when it has none; and the key lines up to an END marker whose
//!   BEGIN was cut off;
//! * the value after `password`, `passwd`, `pwd`, `secret`, `token`, `api_key`, `apikey` or
//!   `access_key` followed by `=` (or `:` for the first three words), up to a space, quote,
//!   comma, semicolon or `&`.
//!
//! A sign-in code in a mail is a secret too, but a number alone does not show it:
//! [`sign_in_codes`] names the codes of one mail and [`mask_values`] masks them in each part of it.
//! [`SecretScan`] tells whether a long text holds a secret without keeping the text.
//!
//! The leak check ([`find_secret`], [`text_has_secret`], [`assert_clean`]) is the other half:
//! it masks nothing, it reports a string in a response or an audit row that looks like a token
//! (OAuth access and refresh tokens, `Bearer `, client secrets) or equals a secret the caller
//! names, such as a pairing key. A gateway runs it as its release gate: seed fake secrets, run
//! every method, and fail if it finds one in an output or the audit log.

use rightkit_logs::secrets as shared;
use std::ops::Range;

const MASK: &str = "[redacted]";

/// How many bytes before and after a window a caller of [`redact_window`] hands over, when there
/// are that many. It is longer than any key or PEM block, so a secret that starts before the
/// window is known. A PEM block is looked for over at most this many bytes.
pub const CONTEXT: usize = 64 * 1024;

/// The text with secrets replaced, and how many were. For a part of a longer text use
/// [`redact_window`]: the start of a secret may lie outside the part.
pub fn redact(text: &str) -> (String, usize) {
    let (clean, count) = redact_window(text.as_bytes(), 0..text.len());
    (into_text(clean), count)
}

/// `bytes[window]` with secrets replaced, and how many were. Secrets are looked for in all of
/// `bytes`, so one that begins before the window or ends after it is masked in the window too.
/// The mask is the same whatever part of the secret the window covers.
pub fn redact_window(bytes: &[u8], window: Range<usize>) -> (Vec<u8>, usize) {
    mask(bytes, &secrets(bytes), window)
}

/// Bytes that were text before [`mask`] as text again.
pub fn into_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// `bytes[window]` with each of `secrets` (as [`secrets`] returns them for the same `bytes`)
/// replaced, and how many were: for several windows of one text.
pub fn mask(bytes: &[u8], secrets: &[Range<usize>], window: Range<usize>) -> (Vec<u8>, usize) {
    let end = window.end.min(bytes.len());
    let mut at = window.start.min(end);
    let mut out = Vec::with_capacity(end - at);
    let mut count = 0usize;
    let first = secrets.partition_point(|secret| secret.end <= at);
    for secret in secrets[first..]
        .iter()
        .take_while(|secret| secret.start < end)
    {
        out.extend_from_slice(&bytes[at..secret.start.max(at)]);
        out.extend_from_slice(MASK.as_bytes());
        count += 1;
        at = secret.end.min(end);
    }
    out.extend_from_slice(&bytes[at..end]);
    (out, count)
}

/// The parts of `window` that are in none of `secrets`: what a search or a comparison may look at,
/// so that it neither confirms a guess at a secret nor matches the mask's own word.
pub fn visible(secrets: &[Range<usize>], window: Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut at = window.start;
    let first = secrets.partition_point(|secret| secret.end <= at);
    for secret in secrets[first..]
        .iter()
        .take_while(|secret| secret.start < window.end)
    {
        if secret.start > at {
            parts.push(at..secret.start);
        }
        at = secret.end;
    }
    if at < window.end {
        parts.push(at..window.end);
    }
    parts
}

/// Where the secrets of `bytes` are, in order and apart from each other. The bytes need not be
/// UTF-8. When they hold NUL bytes they are looked at a second time without them, so ASCII secrets
/// in UTF-16 text are found.
pub fn secrets(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut found = plain_secrets(bytes);
    if bytes.contains(&0) {
        let (kept, at): (Vec<u8>, Vec<usize>) = bytes
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte != 0)
            .map(|(index, byte)| (*byte, index))
            .unzip();
        found.extend(
            plain_secrets(&kept)
                .into_iter()
                .map(|secret| at[secret.start]..at[secret.end - 1] + 1),
        );
    }
    apart(found)
}

/// In order, with those that overlap joined.
fn apart(mut found: Vec<Range<usize>>) -> Vec<Range<usize>> {
    found.sort_by_key(|secret| secret.start);
    let mut apart: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for secret in found {
        match apart.last_mut() {
            Some(last) if secret.start < last.end => last.end = last.end.max(secret.end),
            _ => apart.push(secret),
        }
    }
    apart
}

fn plain_secrets(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0usize;
    while let Some((start, end)) = find(bytes, from) {
        orphan_pem_ends(bytes, from..start, &mut found);
        found.push(start..end);
        from = end;
    }
    orphan_pem_ends(bytes, from..bytes.len(), &mut found);
    // The workspace's shapes and names, on top of the pass above, which keeps the cut-off and
    // terminal-colour rules. Key blocks stay this module's, which bounds them to `CONTEXT`.
    found.extend(
        shared::find(bytes, |value, _| value.len() >= 8)
            .into_iter()
            .filter(|secret| secret.shape != shared::Shape::PrivateKey)
            .map(|secret| secret.start..secret.end),
    );
    found
}

/// PEM END markers in `part` have no BEGIN: the text was cut inside the block. The key lines that
/// run up to the marker are masked with it.
fn orphan_pem_ends(bytes: &[u8], part: Range<usize>, found: &mut Vec<Range<usize>>) {
    let mut from = part.start;
    while let Some(at) = position(&bytes[from..part.end], PEM_END) {
        let marker = from + at;
        let mut start = marker;
        while start > from {
            let byte = bytes[start - 1];
            if byte.is_ascii_alphanumeric()
                || matches!(byte, b'+' | b'/' | b'=' | b'\\' | b'\n' | b'\r')
            {
                start -= 1;
                continue;
            }
            // Spaces count only as the indent of a line.
            let blank = bytes[from..start]
                .iter()
                .rev()
                .take_while(|b| matches!(**b, b' ' | b'\t'))
                .count();
            let line = start - blank;
            if blank == 0 || (line > from && bytes[line - 1] != b'\n') {
                break;
            }
            start = line;
        }
        let after = marker + PEM_END.len();
        // A marker's label is short; looking no further keeps many markers on one line cheap.
        let rest = &bytes[after..part.end.min(after + 64)];
        let line = position(rest, b"\n").unwrap_or(rest.len());
        let end = after + position(&rest[..line], b"-----").map_or(line, |close| close + 5);
        // `-----END OF REPORT-----` under a word is no key: the marker names a key, or what stands
        // above it is as long as key lines are.
        let label = &bytes[after..end];
        if position(label, b"KEY").is_some() || marker - start >= KEY_LINES_MIN {
            found.push(start..end);
        }
        from = end;
    }
}

/// Fewest characters of key lines above an END marker that does not name a key.
const KEY_LINES_MIN: usize = 32;

fn position(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|part| part == wanted)
}

/// The first secret at or after `from`: its start and end byte offsets.
fn find(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    (from..bytes.len())
        .find_map(|at| matches_at(bytes, at).map(|end| (value_start(bytes, at, end), end)))
}

/// Where the redacted part begins: a `key=value` match redacts the value only, so the key stays
/// readable; every other match is redacted whole.
fn value_start(bytes: &[u8], at: usize, end: usize) -> usize {
    match assignment(bytes, at) {
        Some(value_at) if value_at <= end => value_at,
        _ => at,
    }
}

fn matches_at(bytes: &[u8], at: usize) -> Option<usize> {
    let boundary = at == 0 || !is_word(bytes[at - 1]) || after_colour(bytes, at);
    let rest = &bytes[at..];
    if boundary {
        if let Some(end) = prefixed(rest, b"sk-", 20, is_key) {
            return Some(at + end);
        }
        for prefix in [&b"ghp_"[..], b"gho_", b"ghu_", b"ghs_", b"ghr_"] {
            if let Some(end) = prefixed(rest, prefix, 30, is_alnum) {
                return Some(at + end);
            }
        }
        if let Some(end) = prefixed(rest, b"github_pat_", 30, is_key) {
            return Some(at + end);
        }
        for prefix in [&b"xoxa-"[..], b"xoxb-", b"xoxp-", b"xoxr-", b"xoxs-"] {
            if let Some(end) =
                prefixed(rest, prefix, 10, |b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Some(at + end);
            }
        }
        for prefix in [&b"AKIA"[..], b"ASIA"] {
            if let Some(end) = exactly(rest, prefix, 16, |b| {
                b.is_ascii_uppercase() || b.is_ascii_digit()
            }) {
                return Some(at + end);
            }
        }
        if let Some(end) = exactly(rest, b"AIza", 35, is_key) {
            return Some(at + end);
        }
        if let Some(end) = prefixed(rest, b"Bearer ", 20, is_bearer) {
            return Some(at + end);
        }
    }
    if rest.starts_with(concat!("-----", "BEGIN ").as_bytes()) {
        return Some(at + pem_end(rest));
    }
    assignment(bytes, at).map(|value_at| value_at + value_len(&bytes[value_at..]))
}

/// Whether a terminal control sequence ends at `at`, such as `[32m`, `[K` (with or without the
/// escape character) or `ESC ( B`: its last letter is no part of the word that follows.
fn after_colour(bytes: &[u8], at: usize) -> bool {
    let Some((last, codes)) = bytes[..at].split_last() else {
        return false;
    };
    if codes.len() >= 2 && codes[codes.len() - 2] == 0x1b {
        return matches!(codes[codes.len() - 1], b'('..=b'/' | b'[');
    }
    if !last.is_ascii_alphabetic() {
        return false;
    }
    let digits = codes
        .iter()
        .rev()
        .take(64)
        .take_while(|b| b.is_ascii_digit() || matches!(**b, b';' | b':' | b'?'))
        .count();
    let before = &codes[..codes.len() - digits];
    // A read may begin inside the code, after its bracket.
    before.last() == Some(&b'[') || (*last == b'm' && before.is_empty() && digits > 0)
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_key(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_bearer(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~' | b'+' | b'/' | b'=')
}

/// The marker a length cut leaves at the end of a turn (`chat::said`, `chat::read`).
const CUT_MARKER: &[u8] = "…(truncated)".as_bytes();

/// Whether a run of key characters that ends at `at` in `body` was cut off by the end of the text
/// or by the cut marker, so the key may continue past what is left.
fn cut_off(body: &[u8], at: usize) -> bool {
    at == body.len() || body[at..].starts_with(CUT_MARKER)
}

/// `prefix` then at least `min` bytes satisfying `ok`; the end of the whole run. A shorter run
/// that the end of the text or the cut marker interrupts counts too: the cut must not leave the
/// start of a key behind.
fn prefixed(rest: &[u8], prefix: &[u8], min: usize, ok: impl Fn(u8) -> bool) -> Option<usize> {
    let body = rest.strip_prefix(prefix)?;
    let run = body.iter().take_while(|b| ok(**b)).count();
    (run >= min || cut_off(body, run)).then_some(prefix.len() + run)
}

/// `prefix` then exactly `len` bytes satisfying `ok`, or a shorter run cut off as for `prefixed`.
fn exactly(rest: &[u8], prefix: &[u8], len: usize, ok: impl Fn(u8) -> bool) -> Option<usize> {
    let body = rest.strip_prefix(prefix)?;
    let run = body.iter().take_while(|b| ok(**b)).count();
    if run >= len {
        Some(prefix.len() + len)
    } else {
        cut_off(body, run).then_some(prefix.len() + run)
    }
}

const PEM_END: &[u8] = concat!("-----", "END ").as_bytes();

/// The end of a PEM block that starts at `rest[0]`, at most `CONTEXT` bytes on.
fn pem_end(rest: &[u8]) -> usize {
    let rest = &rest[..rest.len().min(CONTEXT)];
    let Some(end_at) = position(rest, PEM_END) else {
        return rest.len();
    };
    // The END line closes with its own `-----`.
    let after = end_at + PEM_END.len();
    match position(&rest[after..], b"-----") {
        Some(close) => after + close + 5,
        None => rest.len(),
    }
}

/// When a key word that names a secret starts at `at` (not inside a longer word) and is followed
/// by its separator, the offset of the value.
fn assignment(bytes: &[u8], at: usize) -> Option<usize> {
    // `DB_PASSWORD=` and `my-token=` count; `swordpassword=` (a longer word) does not.
    if at > 0 && bytes[at - 1].is_ascii_alphanumeric() && !after_colour(bytes, at) {
        return None;
    }
    const WORDS: [(&[u8], bool); 8] = [
        (b"password", true),
        (b"passwd", true),
        (b"pwd", true),
        (b"secret", false),
        (b"token", false),
        (b"api_key", false),
        (b"apikey", false),
        (b"access_key", false),
    ];
    let rest = &bytes[at..];
    for (word, colon_ok) in WORDS {
        if rest.len() < word.len() || !rest[..word.len()].eq_ignore_ascii_case(word) {
            continue;
        }
        let mut k = word.len();
        // A quoted key (`"password": "x"`) and spaces around the separator are allowed.
        while rest.get(k).is_some_and(|b| *b == b'"' || *b == b'\'') {
            k += 1;
        }
        while rest.get(k) == Some(&b' ') {
            k += 1;
        }
        let sep = *rest.get(k)?;
        if !(sep == b'=' || (sep == b':' && colon_ok)) {
            continue;
        }
        k += 1;
        while rest
            .get(k)
            .is_some_and(|b| *b == b' ' || *b == b'"' || *b == b'\'')
        {
            k += 1;
        }
        // An empty value, or the next key, is nothing to hide.
        if value_len(&rest[k..]) == 0 {
            continue;
        }
        return Some(at + k);
    }
    None
}

/// The length of a value: up to a space, quote, comma, semicolon, `&`, or end of line.
fn value_len(rest: &[u8]) -> usize {
    rest.iter()
        .take_while(|b| {
            !matches!(
                **b,
                b' ' | b'"' | b'\'' | b',' | b';' | b'&' | b'\n' | b'\r'
            )
        })
        .count()
}

/// Looks for a secret in a text that comes in pieces, such as a large file that is being read.
#[derive(Default)]
pub struct SecretScan {
    kept: Vec<u8>,
    /// Secrets that end before this place in `kept` were looked for already.
    seen: usize,
    found: bool,
}

impl SecretScan {
    pub fn push(&mut self, bytes: &[u8]) {
        if self.found {
            return;
        }
        self.kept.extend_from_slice(bytes);
        if self.kept.len() < 8 * CONTEXT {
            return;
        }
        // The last `CONTEXT` bytes may hold the start of a secret whose rest is still to come.
        let sure = self.kept.len() - CONTEXT;
        self.look(sure);
        self.kept.drain(..sure - CONTEXT);
        self.seen = CONTEXT;
    }

    /// The text has ended.
    pub fn finish(&mut self) {
        self.look(self.kept.len());
    }

    /// Whether a secret was found.
    pub fn found(&self) -> bool {
        self.found
    }

    fn look(&mut self, sure: usize) {
        self.found |= secrets(&self.kept)
            .iter()
            .any(|secret| secret.end > self.seen && secret.start < sure);
    }
}

/// Words for signing in, in lower case: a number right beside one is a code.
const SIGN_IN: [&str; 12] = [
    "sign in",
    "sign-in",
    "signin",
    "signing in",
    "log in",
    "log-in",
    "login",
    "logging in",
    "verify",
    "verification",
    "authenticat",
    "one-time",
];
/// Words that name a code. "code" also ends a longer word, as in "Sicherheitscode".
const CODE: [&str; 5] = ["code", "codes", "c\u{f3}digo", "otp", "pin"];
/// What stands before "code" when it names something else: written as its own word, or as one word
/// with it.
const OTHER_CODE: [&str; 17] = [
    "zip", "postal", "promo", "discount", "coupon", "voucher", "gift", "area", "country", "dress",
    "source", "error", "sort", "product", "bar", "qr", "post",
];
const OTHER_CODE_JOINED: [&str; 3] = ["en", "de", "uni"];
/// How far a code stands from the word that names it, in bytes.
const CODE_AFTER: usize = 200;
const CODE_BEFORE: usize = 80;
const SIGN_IN_NEAR: usize = 40;
/// A year stands in many mails: it is a code only this close to the word.
const YEAR_NEAR: usize = 24;
/// The most text looked at, and the most code words in it.
const MAIL_MAX: usize = 64 * 1024;
const NAMED_MAX: usize = 256;

/// The sign-in codes of one mail: near a word such as "code", numbers of 4 to 8 digits (also in
/// two halves or spaced out) and short runs of capitals and digits; beside a word for signing in,
/// such numbers; and whatever stands after `code:` or `code=`. Give it the whole mail, subject
/// first: one part names what the other shows. The first 64 KiB are looked at. A net for the
/// common forms, like [`redact`]: a code in other words, or a link that signs in by itself, passes.
pub fn sign_in_codes(text: &str) -> Vec<String> {
    let mut end = text.len().min(MAIL_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    let bytes = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    let find = |words: &[&str]| -> Vec<Range<usize>> {
        words
            .iter()
            .flat_map(|word| {
                lower
                    .match_indices(*word)
                    .map(|(at, word)| at..at + word.len())
                    .take(NAMED_MAX)
            })
            .collect()
    };
    let mut named = find(&CODE);
    named.retain(|at| names_a_code(lower.as_bytes(), at));
    let signing_in = find(&SIGN_IN);
    let near = |place: &Range<usize>, words: &[Range<usize>], after: usize, before: usize| {
        words.iter().any(|word| {
            (word.end <= place.start && place.start - word.end <= after)
                || (place.end <= word.start && word.start - place.end <= before)
        })
    };

    let mut codes: Vec<String> = Vec::new();
    for word in &named {
        let rest = &text[word.end..];
        let Some(value) = rest.strip_prefix([':', '=']) else {
            continue;
        };
        let value = value.trim_start();
        let value = value
            .split(|c: char| c.is_whitespace() || "\"'&<>()[],;".contains(c))
            .next()
            .unwrap_or_default()
            .trim_end_matches(['.', '*']);
        if (4..=256).contains(&value.len()) {
            codes.push(value.to_string());
        }
    }

    let mut runs: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|b| is_alnum(**b)).count();
        if run > 0 {
            runs.push(at..at + run);
        }
        at += run.max(1);
    }
    for (index, run) in runs.iter().enumerate() {
        let spaced = runs[index..]
            .windows(2)
            .take_while(|pair| pair[0].len() == 1 && pair[1].len() == 1 && joined(bytes, pair))
            // Only 3..=7 counts; reading a whole chain from each of its places is quadratic.
            .take(8)
            .count();
        let begins = index == 0 || !joined(bytes, &runs[index - 1..=index]);
        let place = if begins && (3..=7).contains(&spaced) {
            run.start..runs[index + spaced].end
        } else {
            match runs.get(index + 1) {
                Some(next)
                    if matches!(run.len(), 3 | 4)
                        && run.len() == next.len()
                        && joined(bytes, &runs[index..index + 2]) =>
                {
                    run.start..next.end
                }
                _ => run.clone(),
            }
        };
        for place in [place, run.clone()] {
            let shown = &text[place.clone()];
            let plain: String = shown.chars().filter(char::is_ascii_alphanumeric).collect();
            let digits = plain.bytes().all(|b| b.is_ascii_digit());
            let year = plain.len() == 4 && (plain.starts_with("19") || plain.starts_with("20"));
            let after = if year { YEAR_NEAR } else { CODE_AFTER };
            let code = if digits {
                (4..=8).contains(&plain.len())
                    && (near(&place, &named, after, after.min(CODE_BEFORE))
                        || (!year && near(&place, &signing_in, SIGN_IN_NEAR, SIGN_IN_NEAR)))
            } else {
                (5..=10).contains(&plain.len())
                    && plain.bytes().any(|b| b.is_ascii_digit())
                    && !plain.bytes().any(|b| b.is_ascii_lowercase())
                    && near(&place, &named, CODE_AFTER, CODE_BEFORE)
            };
            if code {
                codes.push(shown.to_string());
                codes.push(plain);
            }
        }
    }
    codes.sort();
    codes.dedup();
    codes
}

/// Whether one space or hyphen stands between the two runs of `pair`.
fn joined(bytes: &[u8], pair: &[Range<usize>]) -> bool {
    pair[1].start == pair[0].end + 1 && matches!(bytes[pair[0].end], b' ' | b'-')
}

/// Whether the word at `at` of a lower-case text names a code that a person types.
fn names_a_code(lower: &[u8], at: &Range<usize>) -> bool {
    let before = &lower[..at.start];
    if stands_alone(lower, at) {
        let word_end = before.trim_ascii_end();
        return !OTHER_CODE.iter().any(|other| {
            word_end.ends_with(other.as_bytes())
                && stands_alone(word_end, &(word_end.len() - other.len()..word_end.len()))
        });
    }
    let ends_a_word =
        lower[at.clone()].starts_with(b"code") && !lower.get(at.end).is_some_and(|b| is_alnum(*b));
    ends_a_word
        && !OTHER_CODE
            .iter()
            .chain(&OTHER_CODE_JOINED)
            .any(|other| before.ends_with(other.as_bytes()))
}

/// No letter or digit touches `at`.
fn stands_alone(bytes: &[u8], at: &Range<usize>) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| is_alnum(*b));
    !word(bytes[..at.start].last()) && !word(bytes.get(at.end))
}

/// [`redact`], and each of `values` masked where it stands alone.
pub fn mask_values(text: &str, values: &[String]) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut found = secrets(bytes);
    for value in values.iter().filter(|value| !value.is_empty()) {
        found.extend(
            text.match_indices(value.as_str())
                .map(|(at, _)| at..at + value.len())
                .filter(|at| stands_alone(bytes, at)),
        );
    }
    let (clean, count) = mask(bytes, &apart(found), 0..bytes.len());
    (into_text(clean), count)
}

/// Markers the leak check treats as a token or secret in a response or audit row.
const LEAK_MARKERS: [&str; 5] = ["ya29.", "1//", "Bearer ", "refresh_token", "client_secret"];

/// First leaked string found in `v` (keys and values), if any. `extra` adds exact secrets to
/// look for, such as a pairing key or its hash.
pub fn find_secret(v: &serde_json::Value, extra: &[&str]) -> Option<String> {
    use serde_json::Value;
    let bad = |s: &str| -> bool {
        LEAK_MARKERS.iter().any(|m| s.contains(m))
            || extra.iter().any(|e| !e.is_empty() && s.contains(e))
    };
    match v {
        Value::String(s) => bad(s).then(|| s.clone()),
        Value::Array(a) => a.iter().find_map(|x| find_secret(x, extra)),
        Value::Object(o) => o.iter().find_map(|(k, x)| {
            if bad(k) {
                Some(k.clone())
            } else {
                find_secret(x, extra)
            }
        }),
        _ => None,
    }
}

/// [`find_secret`] for a plain string such as an audit column.
pub fn text_has_secret(s: &str, extra: &[&str]) -> bool {
    find_secret(&serde_json::Value::String(s.to_string()), extra).is_some()
}

/// Panics (without echoing the match) when `v` contains a secret-looking string.
pub fn assert_clean(v: &serde_json::Value, extra: &[&str]) {
    assert!(
        find_secret(v, extra).is_none(),
        "response contains a token or secret-looking string"
    );
}

#[cfg(test)]
mod sign_in_code_tests {
    use super::sign_in_codes;

    #[test]
    fn four_to_eight_spaced_digits_are_one_code_and_a_longer_chain_is_none() {
        for (digits, found) in [
            ("1 2 3 4", true),
            ("1 2 3 4 5 6 7 8", true),
            ("1 2 3 4 5 6 7 8 9", false),
        ] {
            let codes = sign_in_codes(&format!("Your verification code is {digits}."));
            assert_eq!(
                codes.contains(&digits.replace(' ', "")),
                found,
                "{digits}: {codes:?}"
            );
        }
    }
}
