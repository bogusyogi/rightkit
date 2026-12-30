//! The one table of secret shapes.
//!
//! Pure: bytes in, spans out. No marker and no policy: each caller replaces what is reported with
//! its own text and says which named values count. Values are never logged or kept here.
//!
//! It stands in this crate because every scanner in the workspace can depend on it: the engine
//! protocol (the model boundary and storage), transcripts, memory, federation, the gateway,
//! handoff and dictation. Add a shape here, with its row and its near miss in the test below,
//! and nowhere else.

/// This file, for a parser digest that has to change when a shape does.
pub const SOURCE: &[u8] = include_bytes!("secrets.rs");

/// What a span holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shape {
    /// A PEM private key block, to the end of the text when it has no END line.
    PrivateKey,
    Anthropic,
    /// An API key with a known prefix.
    ApiKey,
    GitHub,
    GitLab,
    Aws,
    Google,
    OAuth,
    Slack,
    Package,
    Jwt,
    /// The token after `Bearer`, or after `Authorization: Basic`.
    Bearer,
    Telegram,
    /// The password of `scheme://user:password@host`, of `user:password@host:port` and of
    /// `curl -u user:password`.
    UrlPassword,
    /// The value of `name=value`, `name: value` or `"name": "value"` under a secret name.
    Assigned,
}

/// One secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// Where `Bearer` or `Basic` starts for a header credential, else `start`: the name of
    /// `name=value` is never part of a span, so it stays whatever the caller does.
    pub from: usize,
    pub start: usize,
    pub end: usize,
    pub shape: Shape,
}

/// Name words whose value a person chose, so digits alone are still the secret. `pin` is one
/// too, but only as a whole word: `spin` is not.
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

/// The other name words whose value is a secret whatever it looks like.
const OTHER_NAMES: &[&str] = &["credential"];

/// Last words of a name that say its value is a count, a limit or a label (as is a last word that
/// ends in `tokens`). Such a value still meets the shape rules.
const PLAIN_LAST_WORDS: &[&str] = &["count", "limit", "expiry", "type", "id"];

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

/// Names whose value is a secret only when it also looks random (see [`looks_random`]), so that
/// plain settings such as `key: name` stay.
const WEAK_NAMES: &[&str] = &["KEY", "AUTH", "PASS", "PWD", "SIGNATURE", "COOKIE"];

/// `(prefix, fewest token bytes after it, shape)`. The first that fits wins.
const PREFIXES: &[(&str, usize, Shape)] = &[
    ("sk-ant-", 13, Shape::Anthropic),
    ("sk-live-", 8, Shape::ApiKey),
    ("sk-test-", 8, Shape::ApiKey),
    ("sk-", 16, Shape::ApiKey),
    ("sk_live_", 8, Shape::ApiKey),
    ("sk_test_", 8, Shape::ApiKey),
    ("rk_live_", 8, Shape::ApiKey),
    ("rk_test_", 8, Shape::ApiKey),
    ("gsk_", 8, Shape::ApiKey),
    ("csk_", 8, Shape::ApiKey),
    ("csk-", 8, Shape::ApiKey),
    ("nvapi-", 8, Shape::ApiKey),
    ("ghp_", 16, Shape::GitHub),
    ("gho_", 16, Shape::GitHub),
    ("ghu_", 16, Shape::GitHub),
    ("ghs_", 16, Shape::GitHub),
    ("ghr_", 16, Shape::GitHub),
    ("github_pat_", 19, Shape::GitHub),
    ("glpat-", 16, Shape::GitLab),
    ("AIza", 30, Shape::Google),
    ("ya29.", 30, Shape::OAuth),
    ("shpat_", 20, Shape::ApiKey),
    ("SG.", 30, Shape::ApiKey),
    ("dop_v1_", 30, Shape::ApiKey),
];

/// Prefixes whose next 30 bytes must be letters or digits: `npm_config_...` is a variable name.
const PLAIN_PREFIXES: &[(&str, Shape)] = &[("npm_", Shape::Package), ("hf_", Shape::ApiKey)];

/// A value that already stands for a secret.
const MARKERS: &[&str] = &[
    "[[CR_SECRET_",
    "[REDACTED",
    "[redacted",
    "[BINARY_BLOB",
    "<redacted",
];

const PEM_BEGIN: &[u8] = concat!("-----", "BEGIN ").as_bytes();
const PEM_END: &[u8] = concat!("-----", "END ").as_bytes();

/// Last words of a type name that stands where a value would, besides [`PLAIN_VALUES`].
const TYPE_WORDS: &[&str] = &["bytes", "SecretStr", "SecretString", "SecureString"];

/// Type constructors: what follows their `[` or `<` is a type.
const TYPE_BUILDERS: &[&str] = &[
    "Annotated",
    "Arc",
    "Array",
    "BTreeMap",
    "Box",
    "Cow",
    "Dict",
    "Final",
    "HashMap",
    "List",
    "Option",
    "Optional",
    "Promise",
    "Result",
    "Secret",
    "Set",
    "Union",
    "Vec",
    "Zeroizing",
    "dict",
    "list",
];

/// Secrets known by their shape alone, in order and apart from each other.
pub fn tokens(text: &[u8]) -> Vec<Found> {
    scan(text, None)
}

/// [`tokens`], and the values under secret names that `accept` takes. `accept` gets the value and
/// whether it stands in quotes: how long or how random a named value must be is the caller's
/// policy. A value that is a type or schema word is never reported, nor digits alone under a
/// token, key or secret name. Spans come in order and apart from each other, and start and end
/// between characters when `text` is UTF-8.
pub fn find(text: &[u8], accept: impl Fn(&[u8], bool) -> bool) -> Vec<Found> {
    scan(text, Some(&accept))
}

/// `text` with each of `found` (as [`find`] returns them for this text) replaced by `marker`'s
/// text. `whole` takes the `Bearer` or `Basic` of a header credential with it.
pub fn replace(
    text: &str,
    found: &[Found],
    whole: bool,
    marker: impl Fn(Shape) -> &'static str,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for secret in found {
        let start = if whole { secret.from } else { secret.start };
        out.push_str(&text[copied..start.max(copied)]);
        out.push_str(marker(secret.shape));
        copied = secret.end;
    }
    out.push_str(&text[copied..]);
    out
}

/// Whether a value under `name` is a secret whatever it looks like.
pub fn is_secret_name(name: &[u8]) -> bool {
    !is_plain_name(name)
        && (is_login_name(name) || names_any(name, KEY_NAMES) || names_any(name, OTHER_NAMES))
}

/// Whether a value under `name` is a secret when it also looks random.
pub fn is_weak_secret_name(name: &[u8]) -> bool {
    !is_plain_name(name)
        && !names_a_digest(name)
        && WEAK_NAMES
            .iter()
            .any(|word| has_word(name, word.as_bytes()))
}

/// `authority_manifest_sha256`: a last word that says the value is a digest. A digest looks random
/// and is no secret; a password or key named this way is still judged by those names.
fn names_a_digest(name: &[u8]) -> bool {
    name_words(name).last().is_some_and(|last| {
        matches!(
            last.as_slice(),
            b"sha1" | b"sha256" | b"sha512" | b"digest" | b"hash"
        )
    })
}

/// The words of a name, lower-cased: split at `_`, `-`, `.` and at a change of case.
fn name_words(name: &[u8]) -> Vec<Vec<u8>> {
    let mut words: Vec<Vec<u8>> = Vec::new();
    let mut open = false;
    for (at, &b) in name.iter().enumerate() {
        if !b.is_ascii_alphanumeric() {
            open = false;
            continue;
        }
        let hump = b.is_ascii_uppercase() && at > 0 && {
            let before = name[at - 1];
            before.is_ascii_lowercase()
                || before.is_ascii_digit()
                || (before.is_ascii_uppercase()
                    && name.get(at + 1).is_some_and(u8::is_ascii_lowercase))
        };
        if !open || hump {
            words.push(Vec::new());
            open = true;
        }
        if let Some(word) = words.last_mut() {
            word.push(b.to_ascii_lowercase());
        }
    }
    words
}

/// Whether a word of `name`, or two words that follow each other, is one of `wanted`: as it
/// stands, with digits or a plural `s` after it, or at the end of a compound (`PGPASSWORD`).
/// A word that only starts with one (`secretary`) is not it.
fn names_any(name: &[u8], wanted: &[&str]) -> bool {
    let words = name_words(name);
    let pairs = words.windows(2).map(|pair| pair.concat());
    words.iter().cloned().chain(pairs).any(|word| {
        let word = without_digits(&word);
        let single = word.strip_suffix(b"s".as_slice()).unwrap_or(word);
        wanted
            .iter()
            .any(|want| word.ends_with(want.as_bytes()) || single.ends_with(want.as_bytes()))
    })
}

fn without_digits(word: &[u8]) -> &[u8] {
    let end = word
        .iter()
        .rposition(|b| !b.is_ascii_digit())
        .map_or(0, |last| last + 1);
    &word[..end]
}

fn is_login_name(name: &[u8]) -> bool {
    names_any(name, LOGIN_NAMES)
        || name_words(name)
            .iter()
            .any(|word| without_digits(word) == b"pin")
}

fn is_plain_name(name: &[u8]) -> bool {
    name_words(name).last().is_some_and(|last| {
        last.ends_with(b"tokens")
            || PLAIN_LAST_WORDS
                .iter()
                .any(|word| last.as_slice() == word.as_bytes())
    })
}

/// Whether `value` under `name` is plainly no secret: a type or schema word, or digits alone
/// under a token, key or secret name. Code punctuation after it (`string)`, `null}`) is not part
/// of it.
fn is_plain_value(name: &[u8], value: &[u8]) -> bool {
    let end = value
        .iter()
        .rposition(|b| !b"()[]{}<>|?.;:,".contains(b))
        .map_or(0, |last| last + 1);
    let word = &value[..end];
    if word.is_empty() {
        return false;
    }
    if word.iter().all(u8::is_ascii_digit) {
        return !is_login_name(name) && names_any(name, KEY_NAMES);
    }
    PLAIN_VALUES
        .iter()
        .any(|plain| word.eq_ignore_ascii_case(plain.as_bytes()))
}

fn has_word(name: &[u8], word: &[u8]) -> bool {
    let fold = |b: u8| {
        if b == b'-' {
            b'_'
        } else {
            b.to_ascii_uppercase()
        }
    };
    name.windows(word.len())
        .any(|part| part.iter().zip(word).all(|(a, b)| fold(*a) == *b))
}

/// A long value with mixed character classes and high per-character entropy: a generated token,
/// not a word, a path, a URL or a version string.
pub fn looks_random(value: &[u8]) -> bool {
    const MIN_RANDOM_LEN: usize = 24;
    if value.len() < MIN_RANDOM_LEN
        || matches!(value.first(), Some(b'/' | b'.' | b'~'))
        || !value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(b))
    {
        return false;
    }
    let classes = [
        value.iter().any(u8::is_ascii_lowercase),
        value.iter().any(u8::is_ascii_uppercase),
        value.iter().any(u8::is_ascii_digit),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if classes < 2 {
        return false;
    }
    let mut counts = [0usize; 256];
    for b in value {
        counts[*b as usize] += 1;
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

/// A bot token, `<numeric id>:<secret>`.
pub fn is_telegram_token(word: &str) -> bool {
    word.split_once(':').is_some_and(|(id, secret)| {
        id.len() >= 6
            && id.bytes().all(|b| b.is_ascii_digit())
            && secret.len() >= 20
            && secret.bytes().all(is_key_byte)
    })
}

fn is_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// A byte of a word that may be a token or a name.
fn is_word_byte(b: u8) -> bool {
    is_key_byte(b) || b == b'.'
}

/// A byte of the credential in an `Authorization` header.
fn is_header_byte(b: u8) -> bool {
    is_word_byte(b) || matches!(b, b'~' | b'+' | b'/' | b'=')
}

fn run_end(text: &[u8], from: usize, ok: impl Fn(u8) -> bool) -> usize {
    from + text[from..].iter().take_while(|b| ok(**b)).count()
}

/// The shape that starts a word, or starts after a `.` or `-` inside it.
fn shape_in(word: &[u8]) -> Option<(usize, Shape)> {
    (0..word.len())
        .filter(|&at| at == 0 || matches!(word[at - 1], b'.' | b'-'))
        .find_map(|at| shape_at(&word[at..], at == 0).map(|shape| (at, shape)))
}

fn shape_at(rest: &[u8], starts_word: bool) -> Option<Shape> {
    for (prefix, min, shape) in PREFIXES {
        if rest.starts_with(prefix.as_bytes()) && rest.len() >= prefix.len() + min {
            return Some(*shape);
        }
    }
    for (prefix, shape) in PLAIN_PREFIXES {
        if rest
            .strip_prefix(prefix.as_bytes())
            .and_then(|tail| tail.get(..30))
            .is_some_and(|tail| tail.iter().all(u8::is_ascii_alphanumeric))
        {
            return Some(*shape);
        }
    }
    if (rest.starts_with(b"AKIA") || rest.starts_with(b"ASIA"))
        && rest.get(4..20).is_some_and(|id| {
            id.iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
    {
        return Some(Shape::Aws);
    }
    if let [b'x', b'o', b'x', kind, b'-', tail @ ..] = rest {
        let min = if matches!(kind, b'a' | b'b' | b'p' | b'r' | b's') {
            8
        } else {
            10
        };
        if kind.is_ascii_lowercase() && tail.len() >= min {
            return Some(Shape::Slack);
        }
    }
    // A short prefix: only at the start of a word, with a digit, so `either-or-...` stays.
    if starts_word
        && rest.starts_with(b"or-")
        && rest.len() >= 20
        && rest.iter().take(64).any(u8::is_ascii_digit)
    {
        return Some(Shape::ApiKey);
    }
    if rest.starts_with(b"eyJ") && is_jwt(rest) {
        return Some(Shape::Jwt);
    }
    None
}

fn is_jwt(rest: &[u8]) -> bool {
    // A header longer than this is not looked for; it keeps a long word cheap.
    let mut parts = rest[..rest.len().min(8192)].split(|b| *b == b'.');
    let (Some(head), Some(body), Some(signature)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    (head.len() >= 8 && body.len() >= 5 && signature.len() >= 5)
        || (parts.next().is_none() && rest.len() >= 30 && !body.is_empty() && !signature.is_empty())
}

/// The credential after a word that ends in `bearer`, or after `Authorization: Basic`, where
/// `word_end` is the end of that word.
fn header_credential(text: &[u8], start: usize, word_end: usize) -> Option<Found> {
    let ends_in = |end: usize, word: &[u8]| {
        end >= word.len() && text[end - word.len()..end].eq_ignore_ascii_case(word)
    };
    // The quotes of `"Authorization": "Basic x"` stand between the name and the scheme.
    let under_authorization = |from: usize| {
        without_quoting(&text[..from])
            .strip_suffix(b":".as_slice())
            .is_some_and(|name| ends_in_word(without_quoting(name), b"authorization"))
    };
    let from = if word_end - start >= 6 && ends_in(word_end, b"bearer") {
        word_end - 6
    } else if word_end - start == 5 && ends_in(word_end, b"basic") && under_authorization(start) {
        start
    } else {
        return None;
    };
    let mut at = word_end;
    if text.get(at) == Some(&b':') {
        at += 1;
    }
    let value = run_end(text, at, |b| b.is_ascii_whitespace());
    if value == at {
        return None;
    }
    let mut end = run_end(text, value, is_header_byte);
    while end > value && text[end - 1] == b'.' {
        end -= 1;
    }
    // Under `Authorization: Basic` a short `user:pass` counts.
    let min = match (
        under_authorization(from),
        from == start && word_end - start == 5,
    ) {
        (true, true) => 8,
        (true, false) => 12,
        (false, _) => 16,
    };
    (end - value >= min).then(|| Found {
        from,
        start: value,
        end,
        // A token with a shape of its own keeps that name.
        shape: shape_in(&text[value..end]).map_or(Shape::Bearer, |(_, shape)| shape),
    })
}

/// `text` without the spaces, quotes and backslashes that end it.
fn without_quoting(text: &[u8]) -> &[u8] {
    let end = text
        .iter()
        .rposition(|b| !(b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'\\')))
        .map_or(0, |last| last + 1);
    &text[..end]
}

fn ends_in_word(text: &[u8], word: &[u8]) -> bool {
    text.len() >= word.len() && text[text.len() - word.len()..].eq_ignore_ascii_case(word)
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

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// The offset after the `=` or `:` that follows the name ending at `name_end`, if one does.
fn after_separator(b: &[u8], name_end: usize) -> Option<usize> {
    let i = Quote::at(b, name_end).map_or(name_end, |quote| quote.end);
    let i = run_end(b, i, is_blank);
    matches!(b.get(i), Some(b'=' | b':')).then_some(i + 1)
}

/// Where the value starts when the separator ends its line: a quoted value below it, or one word
/// that stands alone on its line and is no `name:`, `name=value` or `call(`. Else `at` itself.
fn value_on_next_line(b: &[u8], at: usize) -> usize {
    if !matches!(b.get(at), Some(b'\n' | b'\r')) {
        return at;
    }
    let next = run_end(b, at, |c| c.is_ascii_whitespace());
    let word_end = run_end(b, next, |c| !c.is_ascii_whitespace());
    let word = &b[next..word_end];
    // `NAME=value` is the next assignment; `=` that only pads an encoded secret is not one.
    let assignment = word
        .iter()
        .position(|c| *c == b'=')
        .is_some_and(|at| word[at..].iter().any(|c| *c != b'='));
    let alone = matches!(
        b.get(run_end(b, word_end, is_blank)),
        None | Some(b'\n' | b'\r')
    ) && !assignment
        && !word.iter().any(|c| matches!(c, b':' | b'('));
    if Quote::at(b, next).is_some() || alone {
        next
    } else {
        at
    }
}

/// The value of `NAME=value`, `NAME: value`, `"name": "value"` style assignments, from the end
/// of the separator, and whether it stands in quotes. A quoted value keeps its spaces, up to its
/// closing quote or the end of the line. An unquoted one ends at whitespace, or at `,;}]` that
/// no further word follows, so a password keeps its commas.
fn assigned_value(b: &[u8], separator_end: usize) -> Option<(usize, usize, bool)> {
    let n = b.len();
    let delimiter = |c: u8| c.is_ascii_whitespace() || matches!(c, b',' | b';' | b'}' | b']');
    let mut i = value_on_next_line(b, run_end(b, separator_end, is_blank));
    let open = Quote::at(b, i);
    i = open.map_or(i, |quote| quote.end);
    let start = i;
    let spaced = open.is_some() && b.get(start).is_some_and(|c| !delimiter(*c));
    // A list or an object ends at its first delimiter: it is not one secret.
    let structured = matches!(b.get(start), Some(b'{' | b'['));
    while i < n {
        let stop = if spaced {
            matches!(b[i], b'\n' | b'\r')
        } else {
            b[i].is_ascii_whitespace()
                || (delimiter(b[i])
                    && (structured
                        || b.get(i + 1).is_none_or(|c| {
                            delimiter(*c) || matches!(c, b'{' | b'[' | b'"' | b'\'' | b'\\')
                        })))
        };
        if stop {
            break;
        }
        if let Some(quote) = Quote::at(b, i) {
            if open.is_none_or(|open| quote.closes(open)) {
                break;
            }
            i = quote.end;
        } else if b[i] == b'\\' {
            i = run_end(b, i, |c| c == b'\\');
        } else {
            i += 1;
        }
    }
    (i > start).then_some((start, i, open.is_some()))
}

fn position(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part == wanted)
}

fn private_keys(text: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = position(&text[at..], PEM_BEGIN) {
        let begin = at + next;
        let label_from = begin + PEM_BEGIN.len();
        let label = &text[label_from..text.len().min(label_from + 64)];
        let label = &label[..position(label, b"\n").unwrap_or(label.len())];
        let label = &label[..position(label, b"-----").unwrap_or(label.len())];
        if position(label, b"PRIVATE KEY").is_none() {
            at = label_from;
            continue;
        }
        // A block with no END line is taken to the end of the text.
        let end = position(&text[label_from..], PEM_END)
            .and_then(|marker| {
                let after = label_from + marker + PEM_END.len();
                position(&text[after..], b"-----").map(|close| after + close + 5)
            })
            .unwrap_or(text.len());
        found.push(Found {
            from: begin,
            start: begin,
            end,
            shape: Shape::PrivateKey,
        });
        at = end;
    }
    found
}

/// The password of each `scheme://user:password@host`, at any length.
fn url_passwords(text: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = position(&text[at..], b"://") {
        let start = at + next + 3;
        let end = run_end(text, start, |b| {
            !b.is_ascii_whitespace() && !matches!(b, b'/' | b'"' | b'\'')
        });
        at = start;
        let authority = &text[start..end];
        // The last `@`: a password may hold one.
        let Some(host) = authority.iter().rposition(|b| *b == b'@') else {
            continue;
        };
        let Some(colon) = authority[..host].iter().position(|b| *b == b':') else {
            continue;
        };
        let in_query = |b: &u8| matches!(b, b'?' | b'#');
        let password = &authority[colon + 1..host];
        // `host?a:b@c` has no user, and `host:8080?to=a@b` is a port and a query.
        let port_then_query = password
            .iter()
            .position(in_query)
            .is_some_and(|mark| mark > 0 && password[..mark].iter().all(u8::is_ascii_digit));
        if authority[..colon].iter().any(in_query) || port_then_query {
            continue;
        }
        if !password.is_empty() && !is_marker(password) {
            found.push(Found {
                from: start + colon + 1,
                start: start + colon + 1,
                end: start + host,
                shape: Shape::UrlPassword,
            });
        }
    }
    found
}

fn is_marker(value: &[u8]) -> bool {
    MARKERS
        .iter()
        .any(|marker| value.starts_with(marker.as_bytes()))
}

/// Whether `host:port` starts `rest` and the port ends there.
fn starts_with_host_and_port(rest: &[u8]) -> bool {
    let host = match rest.first() {
        Some(b'[') => rest
            .iter()
            .position(|b| *b == b']')
            .map_or(0, |close| close + 1),
        _ => rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            .count(),
    };
    if host == 0 || rest.get(host) != Some(&b':') {
        return false;
    }
    let digits = rest[host + 1..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    (1..=5).contains(&digits)
        && rest
            .get(host + 1 + digits)
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@')))
}

/// A value that stands where a secret goes and is not one: a marker, a shell or template
/// variable, `<password>`.
fn is_stand_in(value: &[u8]) -> bool {
    if is_marker(value) || is_placeholder(value) {
        return true;
    }
    match value {
        [b'$', b'{' | b'(', ..] => true,
        [b'$', name @ ..] => {
            !name.is_empty() && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        }
        [b'%', .., b'%'] | [b'{', .., b'}'] => true,
        _ => !value.is_empty() && value.iter().all(|b| *b == b'*'),
    }
}

/// `<string>`, `<your-token>`.
fn is_placeholder(value: &[u8]) -> bool {
    let end = value
        .iter()
        .rposition(|b| !b")]};,.".contains(b))
        .map_or(0, |last| last + 1);
    match &value[..end] {
        [b'<', inner @ .., b'>'] => {
            !inner.is_empty()
                && inner
                    .iter()
                    .all(|b| b.is_ascii_alphabetic() || b"_-. |".contains(b))
        }
        _ => false,
    }
}

/// The password of `user:password@host:port` written with no scheme, as a proxy setting is.
/// The port tells it from an address (`mailto:a@b.example`) and a remote (`git@host:org/repo`).
fn bare_passwords(text: &[u8]) -> Vec<Found> {
    // As far back as a user and password are looked for.
    const REACH: usize = 1024;
    let mut found = Vec::new();
    for at in 0..text.len() {
        if text[at] != b'@' || !starts_with_host_and_port(&text[at + 1..text.len().min(at + 300)]) {
            continue;
        }
        let floor = at.saturating_sub(REACH);
        let delimiter = |b: &u8| {
            b.is_ascii_whitespace() || matches!(b, b'/' | b'"' | b'\'' | b'`' | b'<' | b'>')
        };
        let Some(start) = text[floor..at]
            .iter()
            .rposition(delimiter)
            .map(|last| floor + last + 1)
            .or((floor == 0).then_some(0))
        else {
            continue;
        };
        // After `//` it is a URL's authority, which `url_passwords` reads.
        if text[..start].ends_with(b"//") {
            continue;
        }
        let part = &text[start..at];
        let Some(colon) = part.iter().position(|b| *b == b':') else {
            continue;
        };
        // What stands before the user, as in `proxy=user:pw@host:80`, is not part of it.
        let user = part[..colon]
            .iter()
            .rev()
            .take_while(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(b))
            .count();
        let password = &part[colon + 1..];
        if user == 0 || password.is_empty() || is_stand_in(password) {
            continue;
        }
        found.push(Found {
            from: start + colon + 1,
            start: start + colon + 1,
            end: at,
            shape: Shape::UrlPassword,
        });
    }
    found
}

/// The next word of the shell command that goes on at `from`: `None` at its end (a line break
/// with nothing continuing it, `|`, `;`, `&` or a comment). Quoted parts keep their spaces.
fn next_argument(text: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut start = from;
    loop {
        match *text.get(start)? {
            b' ' | b'\t' | b'\r' => start += 1,
            // A line continued by a shell, PowerShell or cmd.
            b'\\' | b'`' | b'^' if matches!(text.get(start + 1), Some(b'\n' | b'\r')) => {
                start += 1;
                if text.get(start) == Some(&b'\r') {
                    start += 1;
                }
                if text.get(start) == Some(&b'\n') {
                    start += 1;
                }
            }
            b'\n' | b'|' | b';' | b'&' | b'#' => return None,
            _ => break,
        }
    }
    let mut end = start;
    while let Some(&b) = text.get(end) {
        match b {
            b' ' | b'\t' | b'\r' | b'\n' | b'|' | b';' => break,
            b'"' | b'\'' => {
                end = text[end + 1..]
                    .iter()
                    .position(|c| *c == b)
                    .map_or(text.len(), |close| end + close + 2);
            }
            b'\\' => end += 2,
            _ => end += 1,
        }
    }
    Some((start, end.min(text.len())))
}

/// The password in the `user:password` that `text[start..end]` holds, quoted or not.
fn user_password(text: &[u8], start: usize, end: usize) -> Option<Found> {
    let word = &text[..end];
    let outer = Quote::at(word, start);
    let start = outer.map_or(start, |quote| quote.end);
    let colon = start + word.get(start..)?.iter().position(|b| *b == b':')?;
    // `user:'password'` quotes the password alone.
    let inner = Quote::at(word, colon + 1);
    let from = inner.map_or(colon + 1, |quote| quote.end);
    let open = inner.or(outer);
    let mut to = from;
    while to < end && !matches!(word[to], b'\n' | b'\r') {
        match Quote::at(word, to) {
            Some(quote) if open.is_none_or(|open| quote.closes(open)) => break,
            Some(quote) => to = quote.end,
            None => to += 1,
        }
    }
    let password = &text[from..to];
    // In single quotes a `$` is part of the password.
    let literal = open.is_some_and(|quote| quote.mark == b'\'') && password.starts_with(b"$");
    (!password.is_empty() && (literal || !is_stand_in(password))).then_some(Found {
        from,
        start: from,
        end: to,
        shape: Shape::UrlPassword,
    })
}

/// The password of `curl -u user:password` and `--user`, at any length.
fn curl_passwords(text: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = position(&text[at..], b"curl") {
        let name = at + next;
        at = name + 4;
        // `libcurl` and `my-curl` are something else.
        if name > 0 && is_key_byte(text[name - 1]) {
            continue;
        }
        let mut i = if text[at..].starts_with(b".exe") {
            at + 4
        } else {
            at
        };
        if !text.get(i).is_some_and(|b| is_blank(*b)) {
            continue;
        }
        let mut user_follows = false;
        // No command is read further than this, which keeps a long line of mentions cheap.
        let text = &text[..text.len().min(at + 4096)];
        while let Some((start, end)) = next_argument(text, i) {
            i = end;
            let argument = &text[start..end];
            // `-u`, or `u` ending a group of short flags: `-sSu`.
            let group = argument.len() > 1
                && argument[0] == b'-'
                && argument.ends_with(b"u")
                && argument[1..].iter().all(u8::is_ascii_alphabetic);
            let value = if user_follows {
                Some(start)
            } else if argument.starts_with(b"--user=") {
                Some(start + b"--user=".len())
            } else if !group && argument.len() > 2 && argument.starts_with(b"-u") {
                Some(start + 2)
            } else {
                None
            };
            user_follows = !user_follows && (group || argument == b"--user");
            found.extend(value.and_then(|value| user_password(text, value, end)));
        }
    }
    found
}

/// Whether the value of `name: value` is code and not the secret: a placeholder (`<string>`),
/// or, unquoted, a type (`&str`, `Optional[str]`) or a call (`z.string()`). `rest` is the text
/// from the value's start and `len` the value's length.
fn is_code(rest: &[u8], len: usize, quoted: bool) -> bool {
    let value = &rest[..len];
    is_placeholder(value) || (!quoted && (is_type(value) || is_call(rest, len)))
}

fn is_type(value: &[u8]) -> bool {
    // `&str`, `&'a str` (cut at its quote), `&mut String`.
    if let Some(referred) = value.strip_prefix(b"&".as_slice()) {
        return referred.is_empty() || referred == b"mut" || is_type(referred);
    }
    let end = value
        .iter()
        .rposition(|b| !b"()[]{}<>|?.;:,".contains(b))
        .map_or(0, |last| last + 1);
    let word = &value[..end];
    let is_one_of = |words: &[&str]| {
        words
            .iter()
            .any(|known| word.eq_ignore_ascii_case(known.as_bytes()))
    };
    if is_one_of(PLAIN_VALUES) || is_one_of(TYPE_WORDS) {
        return true;
    }
    let Some(open) = word.iter().position(|b| matches!(b, b'[' | b'<')) else {
        return false;
    };
    let (head, tail) = (&word[..open], &word[open + 1..]);
    TYPE_BUILDERS.iter().any(|known| head == known.as_bytes())
        && (is_type(tail)
            || tail
                .iter()
                .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'.' | b':')))
}

/// `name(`, `a.b(` or `A::b(` that its line closes. A digit after the `(` is a password's
/// (`Summer(2024)`), and so is anything that runs on after the `)`.
fn is_call(rest: &[u8], len: usize) -> bool {
    let head = rest[..len]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'?'))
        .count();
    if head == 0 || head >= len || rest[head] != b'(' || rest[0].is_ascii_digit() {
        return false;
    }
    // A long mix of letters and digits before the `(` is a secret's, not a function's name.
    if looks_random(&rest[..head]) {
        return false;
    }
    let after = &rest[head + 1..rest.len().min(head + 513)];
    let line = &after[..after
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
        .unwrap_or(after.len())];
    // A call broken over lines, named in a way a password is not.
    if line.iter().all(u8::is_ascii_whitespace) {
        return rest[..head].iter().any(|b| matches!(b, b'.' | b':'));
    }
    if line[0].is_ascii_digit() {
        return false;
    }
    let mut depth = 1usize;
    for (at, b) in line.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return line.get(at + 1).is_none_or(|next| {
                next.is_ascii_whitespace() || b".?;,)]}\"'\\<>:".contains(next)
            });
        }
    }
    false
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
    if !starts_as_name || path.len() > 64 || looks_random(path.as_bytes()) {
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
                // What runs on after the closing bracket is a password's (`P(a)ssw0rd9`).
                (inner.is_empty() || inner.bytes().any(|b| b.is_ascii_alphabetic()))
                    && after[end + 2..]
                        .chars()
                        .next()
                        .is_none_or(|next| next.is_whitespace() || ".?;,)]}\"'\\<>:".contains(next))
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
        && !looks_random(name.as_bytes())
        && after
            .trim_start()
            .starts_with([')', ',', ';', '{', '<', '>', '|', '='])
}

/// Whether an unquoted value is written as code after its name: see [`is_code_expression`] and
/// [`is_type_annotation`]. Only the value's own line is read, and only spaces, `=` and `:` may stand between the two:
/// a quote or a line break there is data, not code.
fn is_written_as_code(name: &[u8], separator: &[u8], rest: &[u8]) -> bool {
    if !separator.iter().all(|b| matches!(b, b' ' | b'=' | b':')) {
        return false;
    }
    let line = &rest[..rest
        .iter()
        .take(512)
        .position(|b| matches!(b, b'\n' | b'\r'))
        .unwrap_or(rest.len().min(512))];
    let (Ok(name), Ok(line)) = (std::str::from_utf8(name), std::str::from_utf8(line)) else {
        return false;
    };
    is_code_expression(name, line)
        || (separator.contains(&b':')
            && name.bytes().any(|b| b.is_ascii_lowercase())
            && is_type_annotation(line))
}

type Accept<'a> = dyn Fn(&[u8], bool) -> bool + 'a;

fn scan(text: &[u8], accept: Option<&Accept<'_>>) -> Vec<Found> {
    let keys = private_keys(text);
    let mut urls = url_passwords(text);
    urls.extend(bare_passwords(text));
    urls.extend(curl_passwords(text));
    let mut found = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if !is_word_byte(text[i]) {
            i += 1;
            continue;
        }
        let start = i;
        i = run_end(text, i, is_word_byte);
        let mut end = i;
        while end > start && text[end - 1] == b'.' {
            end -= 1;
        }
        if end == start || keys.iter().any(|key| start >= key.start && start < key.end) {
            continue;
        }
        let word = &text[start..end];
        if let Some((at, shape)) = shape_in(word) {
            found.push(Found {
                from: start + at,
                start: start + at,
                end,
                shape,
            });
            continue;
        }
        if let Some(secret) = header_credential(text, start, end) {
            i = secret.end;
            found.push(secret);
            continue;
        }
        if text.get(end) == Some(&b':') && word.len() >= 6 && word.iter().all(u8::is_ascii_digit) {
            let secret_end = run_end(text, end + 1, is_key_byte);
            if secret_end - end > 20 {
                found.push(Found {
                    from: start,
                    start,
                    end: secret_end,
                    shape: Shape::Telegram,
                });
                i = secret_end;
                continue;
            }
        }
        let Some(accept) = accept else { continue };
        // The separator first: it is cheap, and a long word without one is not worth a look.
        let Some(separator_end) = after_separator(text, end) else {
            continue;
        };
        // `https://token:pw@host`: the URL's password is the secret, and the host stays.
        if urls.iter().any(|url| url.start == separator_end) {
            continue;
        }
        let strong = is_secret_name(word);
        if !strong && !is_weak_secret_name(word) {
            continue;
        }
        let Some((value_start, value_end, quoted)) = assigned_value(text, separator_end) else {
            continue;
        };
        let value = &text[value_start..value_end];
        // `token: Bearer x`: the secret follows the scheme, and the next turn finds it.
        if !is_marker(value)
            && !value.eq_ignore_ascii_case(b"bearer")
            && !is_plain_value(word, value)
            && !is_code(&text[value_start..], value.len(), quoted)
            && !is_written_as_code(word, &text[end..value_start], &text[value_start..])
            && (strong || looks_random(value))
            && accept(value, quoted)
        {
            found.push(Found {
                from: value_start,
                start: value_start,
                end: value_end,
                shape: Shape::Assigned,
            });
            i = value_end;
        }
    }
    found.extend(urls);
    found.extend(keys);
    found.sort_by_key(|secret| (secret.start, std::cmp::Reverse(secret.end)));
    // `PRIVATE_KEY="-----BEGIN ..."` is both a named value and a key block. Callers slice between
    // spans, so spans that overlap become one.
    let mut apart: Vec<Found> = Vec::with_capacity(found.len());
    for secret in found {
        match apart.last_mut() {
            Some(last) if secret.start < last.end => {
                last.from = last.from.min(secret.from);
                last.end = last.end.max(secret.end);
            }
            _ => apart.push(secret),
        }
    }
    apart
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_digest_under_a_name_that_holds_auth_is_no_secret() {
        let record = br#"{"authority_manifest_sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}"#;
        assert!(super::find(record, |_, _| true).is_empty());
        assert!(!super::find(b"AUTH=Zq8vN2mXc4TbLp7RkW9sHd3J", |_, _| true).is_empty());
    }

    use super::*;

    fn found(text: &str) -> Vec<Found> {
        find(text.as_bytes(), |value, _| value.len() >= 8)
    }

    /// Every shape, built at run time so no file holds a token-shaped literal, and what must go.
    fn shapes() -> Vec<(Shape, String, String)> {
        let body = "Zq7a".repeat(12);
        let upper = "Q7".repeat(8);
        let mut rows = Vec::new();
        let mut row = |shape: Shape, text: String, secret: String| {
            rows.push((shape, text, secret));
        };
        for (prefix, shape) in [
            (concat!("sk", "-ant-"), Shape::Anthropic),
            (concat!("sk", "-"), Shape::ApiKey),
            (concat!("sk", "-proj-"), Shape::ApiKey),
            (concat!("sk", "-live-"), Shape::ApiKey),
            (concat!("sk", "-test-"), Shape::ApiKey),
            (concat!("sk", "_live_"), Shape::ApiKey),
            (concat!("sk", "_test_"), Shape::ApiKey),
            (concat!("rk", "_live_"), Shape::ApiKey),
            (concat!("rk", "_test_"), Shape::ApiKey),
            (concat!("gsk", "_"), Shape::ApiKey),
            (concat!("csk", "_"), Shape::ApiKey),
            (concat!("csk", "-"), Shape::ApiKey),
            (concat!("nv", "api-"), Shape::ApiKey),
            (concat!("gh", "p_"), Shape::GitHub),
            (concat!("gh", "o_"), Shape::GitHub),
            (concat!("gh", "u_"), Shape::GitHub),
            (concat!("gh", "s_"), Shape::GitHub),
            (concat!("gh", "r_"), Shape::GitHub),
            (concat!("github", "_pat_"), Shape::GitHub),
            (concat!("gl", "pat-"), Shape::GitLab),
            (concat!("AI", "za"), Shape::Google),
            (concat!("ya", "29."), Shape::OAuth),
            (concat!("np", "m_"), Shape::Package),
            (concat!("h", "f_"), Shape::ApiKey),
            (concat!("shp", "at_"), Shape::ApiKey),
            (concat!("S", "G."), Shape::ApiKey),
            (concat!("dop", "_v1_"), Shape::ApiKey),
            (concat!("xo", "xa-"), Shape::Slack),
            (concat!("xo", "xb-"), Shape::Slack),
            (concat!("xo", "xp-"), Shape::Slack),
            (concat!("xo", "xr-"), Shape::Slack),
            (concat!("xo", "xs-"), Shape::Slack),
        ] {
            let secret = format!("{prefix}{body}");
            row(shape, format!("see {secret} here."), secret);
        }
        for prefix in [concat!("AK", "IA"), concat!("AS", "IA")] {
            let secret = format!("{prefix}{upper}");
            row(Shape::Aws, format!("id {secret}"), secret);
        }
        let secret = format!("{}7f3a9c2e1b4d5a6f7e8d", concat!("or", "-"));
        row(Shape::ApiKey, format!("key {secret}"), secret);
        let jwt = format!("{}hbGciOi.{body}.{body}", concat!("ey", "J"));
        row(Shape::Jwt, format!("cookie {jwt}"), jwt);
        let secret = format!("opaque~{body}");
        row(Shape::Bearer, format!("Bearer {secret}"), secret.clone());
        row(
            Shape::Bearer,
            format!("Authorization: Basic {secret}"),
            secret,
        );
        let secret = format!("123456789:{body}");
        row(Shape::Telegram, format!("bot {secret}"), secret);
        for (text, password) in [
            ("postgres://app:hunter2x@db/main", "hunter2x"),
            ("redis://:pw9@cache:6379", "pw9"),
            ("https://token:x-oauth@github.com/org/repo", "x-oauth"),
            ("mysql://app:p@ss99@db", "p@ss99"),
        ] {
            row(Shape::UrlPassword, text.into(), password.into());
        }
        for (text, password) in [
            ("proxy user:hunter2x@proxy.corp:3128 set", "hunter2x"),
            ("HTTPS_PROXY=user:p@ss99@10.0.0.1:8080", "p@ss99"),
            ("to corp.user:pw9@[::1]:3128.", "pw9"),
            ("curl -u admin:hunter2x https://h.example/x", "hunter2x"),
            (
                "curl --user 'admin:correct horse' https://h.example",
                "correct horse",
            ),
            ("curl -sSu admin:pw9 h.example", "pw9"),
            ("curl -uadmin:pw9 h.example", "pw9"),
            ("curl.exe --user=admin:pw9 h.example", "pw9"),
            ("curl -s \\\n  -u \"admin:pw9\" h.example", "pw9"),
            ("curl https://h.example/?a=1&b=2 -u admin:'$pw9'", "$pw9"),
            (r#"{"cmd": "curl -u admin:pw9"}"#, "pw9"),
        ] {
            row(Shape::UrlPassword, text.into(), password.into());
        }
        row(
            Shape::Bearer,
            r#"{"Authorization": "Basic dXNlcjpw"}"#.into(),
            "dXNlcjpw".into(),
        );
        row(
            Shape::Bearer,
            format!("token: Bearer opaque~{body}"),
            format!("opaque~{body}"),
        );
        for begin in ["PRIVATE KEY", "RSA PRIVATE KEY", "OPENSSH PRIVATE KEY"] {
            // With and without an END line.
            let open = format!("-----BEGIN {begin}-----\nFAKEBODY");
            row(Shape::PrivateKey, open.clone(), "FAKEBODY".into());
            row(
                Shape::PrivateKey,
                format!("{open}\n-----END {begin}-----\nafter"),
                "FAKEBODY".into(),
            );
        }
        for (text, value) in [
            ("GITHUB_TOKEN=abcdef123456", "abcdef123456"),
            ("client_secret=abcdef123456", "abcdef123456"),
            (r#"{"password": "hunter2hunter2"}"#, "hunter2hunter2"),
            (r#"{\"password\": \"hunter2hunter2\"}"#, "hunter2hunter2"),
            ("password: 'correct horse battery'", "correct horse battery"),
            ("DB_PASSWD=abcdef123456", "abcdef123456"),
            ("password=abc,defg;hij", "abc,defg;hij"),
            ("password:\n  hunter2secret", "hunter2secret"),
            ("password:\n  cGFzc3dvcmQx==", "cGFzc3dvcmQx=="),
            ("passphrase = abcdef123456", "abcdef123456"),
            ("x-api-key: abcdef123456", "abcdef123456"),
            ("APIKEY=abcdef123456", "abcdef123456"),
            ("aws_access_key=abcdef123456", "abcdef123456"),
            ("PGPASSWORD=abcdef123456", "abcdef123456"),
            ("clientSecret: abcdef123456", "abcdef123456"),
            ("secretKey=abcdef123456", "abcdef123456"),
            ("password=12345678", "12345678"),
            ("secrets:\n  password: hunter2secret", "hunter2secret"),
            (
                "token_type=bearer&access_token=abcdef123456",
                "abcdef123456",
            ),
            ("private_key: abcdef123456", "abcdef123456"),
            ("credential=abcdef123456", "abcdef123456"),
            // Passwords that look a little like code.
            ("password=Summer(2024)xx", "Summer(2024)xx"),
            ("password=P(a)ssw0rd9", "P(a)ssw0rd9"),
            ("password=abc(defgh1", "abc(defgh1"),
            ("password=&hunter2secret", "&hunter2secret"),
            ("password=<hunter2!>", "<hunter2!>"),
            (
                "session_key=Zq7aK9mP2xL5vN8bR3tW6yHd",
                "Zq7aK9mP2xL5vN8bR3tW6yHd",
            ),
        ] {
            row(Shape::Assigned, text.into(), value.into());
        }
        rows
    }

    #[test]
    fn an_empty_value_does_not_take_the_next_assignment() {
        let text = "API_KEY=\nDATABASE_URL=postgres";
        assert_eq!(value_on_next_line(text.as_bytes(), 8), 8);
    }

    #[test]
    fn every_shape_is_found_and_replaced() {
        for (shape, text, secret) in shapes() {
            let secrets = found(&text);
            assert_eq!(secrets.len(), 1, "{text}");
            assert_eq!(secrets[0].shape, shape, "{text}");
            let out = replace(&text, &secrets, false, |_| "[redacted]");
            assert!(!out.contains(&secret), "{out}");
            assert_eq!(found(&out), Vec::new(), "{out}");
        }
    }

    #[test]
    fn near_misses_stay() {
        for text in [
            "a risk-assessment-of-the-whole-project",
            "the sk-short flag and csk-short",
            "ghp_ and github_pat_ are prefixes",
            "npm_config_registry_auth_and_more_words_here",
            "AKIASHORT and ASIAPACIFIC",
            "either-or-not-the-option-number-3",
            "xoxo-love",
            "eyJ is how a JWT starts",
            "the bearer of this letter; Bearer authentication",
            "Basic understanding-of-the-code",
            "step 12:AAFabcdefGHIJKLMNOPQRSTUV123",
            "GET https://example.com:8080/a@b",
            "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----",
            "The password policy requires twelve characters.",
            "password: short",
            "max_tokens=4096",
            "if token:\n    self.send(token)",
            "secrets:\n  description: none",
            r#"{"token":null,"path":"/a/b"}"#,
            "key: a plain setting",
            "PWD=/Users/someone/project",
            "cache_key=aaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "token=[redacted]",
            "password=[[CR_SECRET_ASSIGNED_1]]",
            "GET http://localhost:3000?email=someone@example.com",
            "write to someone@example.com or mailto:someone@example.com",
            "git@github.com:org/repo.git",
            "origin\tgit@host.example:1234/repo (fetch)",
            "scp deploy@host.example:22",
            "image: nginx:1.25@sha256:4c0fdaa8b6341bfd",
            "http://localhost:3000?to=someone@example.com:25",
            "proxy user:${PASS}@proxy.corp:3128",
            "curl -u admin https://h.example",
            r#"curl -u "$USER:$PASS" https://h.example"#,
            "curl -u <user>:<password> https://h.example",
            "curl --user-agent demo:1.0 https://h.example",
            "curl https://h.example | docker run -u 1000:1000 image",
            "docker run --user 1000:1000 image",
            "git push -u origin main:main",
        ] {
            assert_eq!(found(text), Vec::new(), "{text}");
        }
    }

    #[test]
    fn harmless_coding_lines_stay() {
        for text in [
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
            // Calls, types and placeholders.
            "token: z.string()",
            "password: z.string().min(8),",
            r#"api_key: os.getenv("API_KEY")"#,
            "secret: String::from(\n",
            "password: Optional[str]",
            "secret: String,",
            "password: &str)",
            "token: &'a str",
            "client_secret: Option<String>,",
            "secrets: HashMap<String, String>",
            "token: Promise<string>",
            "password: SecretStr",
            "token: <string>",
            r#""password": "<string>""#,
        ] {
            // The strictest caller: it takes every value it is asked about.
            assert_eq!(find(text.as_bytes(), |_, _| true), Vec::new(), "{text}");
        }
    }

    #[test]
    fn only_a_plain_separator_makes_a_value_code() {
        for text in [
            "\"apiKey\": Sunflower,",
            "token:\nSunflower;",
            "access_token':\tSunflower,",
        ] {
            assert_eq!(find(text.as_bytes(), |_, _| true).len(), 1, "{text}");
        }
        for text in [
            "    access_token: proc_macro2::TokenStream,",
            "fn parse2(self, tokens: TokenStream) -> Result<Self::Output>;",
        ] {
            assert_eq!(find(text.as_bytes(), |_, _| true), Vec::new(), "{text}");
        }
    }

    #[test]
    fn the_value_goes_and_the_name_stays() {
        for (text, want) in [
            ("GITHUB_TOKEN=abc123def456", "GITHUB_TOKEN=X"),
            (r#""password": "hunter2!""#, r#""password": "X""#),
            ("client_secret=abcdef", "client_secret=X"),
            (
                "postgres://user:pw12345@host/db",
                "postgres://user:X@host/db",
            ),
            ("password=12345678", "password=X"),
        ] {
            let secrets = find(text.as_bytes(), |value, quoted| quoted || value.len() >= 6);
            for whole in [false, true] {
                assert_eq!(replace(text, &secrets, whole, |_| "X"), want);
            }
        }
        let text = "Authorization: Basic dXNlcjpwYXNzd29yZA==";
        let secrets = found(text);
        assert_eq!(
            replace(text, &secrets, false, |_| "X"),
            "Authorization: Basic X"
        );
        assert_eq!(replace(text, &secrets, true, |_| "X"), "Authorization: X");
        assert_eq!(tokens(b"export GITHUB_TOKEN=abcdef123456"), Vec::new());
        let cut = concat!("PRIVATE_KEY=\"-----", "BEGIN PRIVATE KEY-----\nFAKEBODY");
        assert_eq!(replace(cut, &found(cut), true, |_| "X"), "PRIVATE_KEY=\"X");
    }
}
