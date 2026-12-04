//! The credential matcher: which saved item may be offered to which page, native app or relying party.
//!
//! Everything here refuses by default. A decision is [`Decision::Fill`] only when the target is exactly
//! what the owner saved:
//!
//! * **Web**: [`WebBinding`] holds the saved origin plus the owner's explicit aliases (full origins, at most
//!   [`MAX_ALIASES`], never wildcards, never "same registrable domain"). A page matches when scheme, host and
//!   port are all equal after normalisation. `http` is refused unless the policy opts in to loopback.
//! * **Hostnames** are normalised to ASCII (`xn--`) form. Mixed-script labels, whole-label look-alikes
//!   (Cyrillic, Greek or Armenian letters that read as Latin), unsupported scripts, non-canonical punycode,
//!   IP literals and ambiguous numeric hosts are refused. Non-ASCII input is not case-mapped (no UTS 46
//!   mapping table): upper-case non-ASCII, compatibility forms and other dots are refused, not folded.
//! * **Apps**: [`AppId`] is an explicit identifier the owner saved (macOS bundle id plus team id, Windows
//!   package family name or signed publisher plus exe name, Android package plus signing certificate
//!   SHA-256). The caller passes the identity the OS verified. No function here takes a window title.
//! * **Relying party**: [`validate_rp_id`] applies the WebAuthn RP ID rule against a [`PublicSuffixList`]
//!   the host supplies.
//!
//! [`corpus_check`] runs the phishing corpus ([`WEB_CORPUS`], [`RP_CORPUS`], [`APP_CORPUS`]) and the
//! punycode vectors; the registry consumer calls it.

use std::net::{Ipv4Addr, Ipv6Addr};

/// Most aliases one binding may carry.
pub const MAX_ALIASES: usize = 16;
const MAX_URL: usize = 2048;

// ----------------------------------------------------------------------------------------------
// Decisions
// ----------------------------------------------------------------------------------------------

/// Why a target was refused. Stable names via [`Refusal::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// Empty, too long, or contains whitespace, a control character or a backslash.
    Malformed,
    /// Not `http` or `https` (including scheme-relative and bare hosts).
    UnsupportedScheme,
    /// `http` for anything but an opted-in loopback host.
    InsecureScheme,
    /// `user:pass@` or `name@` in the authority.
    Userinfo,
    /// Port empty, zero, out of range, non-numeric or written with a leading zero.
    BadPort,
    /// Not a valid DNS name (empty label, bad character, bad length, reserved `--`).
    BadHost,
    /// A `*` in a host.
    Wildcard,
    /// An IP address as host (only loopback, and only when the policy allows it, is accepted).
    IpLiteral,
    /// A numeric last label that is not a canonical dotted quad (`127.1`, `0x7f.1`, `2130706433`).
    AmbiguousHost,
    /// Non-ASCII input that is not already in canonical lower-case form.
    NotNormalised,
    /// A character outside the supported script table.
    UnsupportedScript,
    /// One label mixes scripts (Latin with Cyrillic, Greek and so on).
    MixedScript,
    /// A single-script label made only of letters that look like Latin ones.
    Confusable,
    /// `xn--` label that does not decode, decodes to ASCII, or is not the canonical encoding.
    BadPunycode,
    /// Valid target, but not one the owner saved.
    NoMatch,
    /// RP ID is a public suffix, a single label, or otherwise not registrable.
    PublicSuffix,
    /// RP ID is not the origin's host or a dotted suffix of it.
    RpIdMismatch,
    /// An app identifier is malformed.
    BadAppId,
    /// More than [`MAX_ALIASES`] aliases.
    TooManyAliases,
}

impl Refusal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Refusal::Malformed => "malformed",
            Refusal::UnsupportedScheme => "unsupported_scheme",
            Refusal::InsecureScheme => "insecure_scheme",
            Refusal::Userinfo => "userinfo",
            Refusal::BadPort => "bad_port",
            Refusal::BadHost => "bad_host",
            Refusal::Wildcard => "wildcard",
            Refusal::IpLiteral => "ip_literal",
            Refusal::AmbiguousHost => "ambiguous_host",
            Refusal::NotNormalised => "not_normalised",
            Refusal::UnsupportedScript => "unsupported_script",
            Refusal::MixedScript => "mixed_script",
            Refusal::Confusable => "confusable",
            Refusal::BadPunycode => "bad_punycode",
            Refusal::NoMatch => "no_match",
            Refusal::PublicSuffix => "public_suffix",
            Refusal::RpIdMismatch => "rp_id_mismatch",
            Refusal::BadAppId => "bad_app_id",
            Refusal::TooManyAliases => "too_many_aliases",
        }
    }
}

impl core::fmt::Display for Refusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for Refusal {}

/// The answer to "may this item be offered here". Anything but `Fill` means do not fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Fill,
    Refuse(Refusal),
}

impl Decision {
    pub const fn is_fill(self) -> bool {
        matches!(self, Decision::Fill)
    }
}

/// What the matcher accepts beyond the strict default. `Default` is the strict policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MatchPolicy {
    /// Accept loopback (`localhost`, `127.0.0.0/8`, `[::1]`): `http` for them, and them as IP literals.
    /// For local development only; off by default.
    pub allow_loopback: bool,
}

// ----------------------------------------------------------------------------------------------
// Web origins
// ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scheme {
    Https,
    Http,
}

impl Scheme {
    const fn default_port(self) -> u16 {
        match self {
            Scheme::Https => 443,
            Scheme::Http => 80,
        }
    }
    const fn as_str(self) -> &'static str {
        match self {
            Scheme::Https => "https",
            Scheme::Http => "http",
        }
    }
}

/// A normalised web origin: scheme, ASCII (punycode) host, port. Equality is the match rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WebOrigin {
    scheme: Scheme,
    host: String,
    port: u16,
    is_ip: bool,
}

impl WebOrigin {
    /// Parse and normalise a URL or bare origin. Path, query and fragment are dropped. Anything the module
    /// documentation lists as refused returns its [`Refusal`]. To bring in an [`crate::Origin`], parse its
    /// `to_string()` here so it passes the same checks.
    pub fn parse(input: &str, policy: &MatchPolicy) -> Result<WebOrigin, Refusal> {
        if input.is_empty()
            || input.len() > MAX_URL
            || input
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(Refusal::Malformed);
        }
        let (scheme, rest) = if let Some(r) = strip_prefix_ci(input, "https://") {
            (Scheme::Https, r)
        } else if let Some(r) = strip_prefix_ci(input, "http://") {
            (Scheme::Http, r)
        } else {
            return Err(Refusal::UnsupportedScheme);
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() {
            return Err(Refusal::Malformed);
        }
        if authority.contains('@') {
            return Err(Refusal::Userinfo);
        }
        let (host_raw, port_raw, bracketed) = if let Some(after_open) = authority.strip_prefix('[')
        {
            let (inside, after) = after_open.split_once(']').ok_or(Refusal::Malformed)?;
            let port = if after.is_empty() {
                None
            } else {
                Some(after.strip_prefix(':').ok_or(Refusal::Malformed)?)
            };
            (inside, port, true)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h, Some(p), false),
                None => (authority, None, false),
            }
        };
        let port = parse_port(port_raw, scheme)?;
        let host = parse_host(host_raw, bracketed, policy)?;
        if scheme == Scheme::Http && !(policy.allow_loopback && host.loopback) {
            return Err(Refusal::InsecureScheme);
        }
        Ok(WebOrigin {
            scheme,
            host: host.text,
            port,
            is_ip: host.is_ip,
        })
    }

    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// ASCII host; an IPv6 literal keeps its brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn is_ip(&self) -> bool {
        self.is_ip
    }
}

impl core::fmt::Display for WebOrigin {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.port == self.scheme.default_port() {
            write!(f, "{}://{}", self.scheme.as_str(), self.host)
        } else {
            write!(f, "{}://{}:{}", self.scheme.as_str(), self.host, self.port)
        }
    }
}

/// True only when `page` is exactly one of the saved origins.
pub fn fills_on_web(saved: &[WebOrigin], page: &WebOrigin) -> bool {
    saved.iter().any(|o| o == page)
}

/// An item's web binding: the saved origin and the owner's explicit aliases. Nothing else matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebBinding {
    origins: Vec<WebOrigin>,
}

impl WebBinding {
    /// Build from the saved origin and explicit alias origins. A malformed or wildcard alias is an error,
    /// never skipped.
    pub fn new(
        origin: &str,
        aliases: &[&str],
        policy: &MatchPolicy,
    ) -> Result<WebBinding, Refusal> {
        if aliases.len() > MAX_ALIASES {
            return Err(Refusal::TooManyAliases);
        }
        let mut origins = Vec::with_capacity(aliases.len().saturating_add(1));
        origins.push(WebOrigin::parse(origin, policy)?);
        for alias in aliases {
            let parsed = WebOrigin::parse(alias, policy)?;
            if !origins.contains(&parsed) {
                origins.push(parsed);
            }
        }
        Ok(WebBinding { origins })
    }

    /// The saved origin first, then the aliases.
    pub fn origins(&self) -> &[WebOrigin] {
        &self.origins
    }

    /// May this item be filled on `page_url`.
    pub fn decide(&self, page_url: &str, policy: &MatchPolicy) -> Decision {
        match WebOrigin::parse(page_url, policy) {
            Err(r) => Decision::Refuse(r),
            Ok(page) if fills_on_web(&self.origins, &page) => Decision::Fill,
            Ok(_) => Decision::Refuse(Refusal::NoMatch),
        }
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

fn parse_port(raw: Option<&str>, scheme: Scheme) -> Result<u16, Refusal> {
    let Some(text) = raw else {
        return Ok(scheme.default_port());
    };
    if text.is_empty()
        || text.len() > 5
        || text.starts_with('0')
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Refusal::BadPort);
    }
    match text.parse::<u16>() {
        Ok(p) if p != 0 => Ok(p),
        _ => Err(Refusal::BadPort),
    }
}

struct ParsedHost {
    text: String,
    is_ip: bool,
    loopback: bool,
}

/// Normalise a host (no port). One trailing dot is dropped, as `Origin::parse` does.
fn parse_host(raw: &str, bracketed: bool, policy: &MatchPolicy) -> Result<ParsedHost, Refusal> {
    if bracketed {
        let ip: Ipv6Addr = raw.parse().map_err(|_| Refusal::BadHost)?;
        let loopback = ip.is_loopback();
        if !(loopback && policy.allow_loopback) {
            return Err(Refusal::IpLiteral);
        }
        return Ok(ParsedHost {
            text: format!("[{ip}]"),
            is_ip: true,
            loopback,
        });
    }
    let host = raw.strip_suffix('.').unwrap_or(raw);
    let last = host.rsplit('.').next().unwrap_or("");
    let numeric = !last.is_empty()
        && (last.bytes().all(|b| b.is_ascii_digit())
            || last
                .get(..2)
                .is_some_and(|p| p.eq_ignore_ascii_case("0x")));
    if numeric {
        let ip = parse_strict_ipv4(host).ok_or(Refusal::AmbiguousHost)?;
        let loopback = ip.is_loopback();
        if !(loopback && policy.allow_loopback) {
            return Err(Refusal::IpLiteral);
        }
        return Ok(ParsedHost {
            text: ip.to_string(),
            is_ip: true,
            loopback,
        });
    }
    let mut text = String::with_capacity(host.len());
    for (index, label) in host.split('.').enumerate() {
        if index > 0 {
            text.push('.');
        }
        text.push_str(&canonical_label(label)?);
    }
    if text.len() > 253 {
        return Err(Refusal::BadHost);
    }
    let loopback = text == "localhost";
    Ok(ParsedHost {
        text,
        is_ip: false,
        loopback,
    })
}

fn parse_strict_ipv4(host: &str) -> Option<Ipv4Addr> {
    let mut octets = [0u8; 4];
    let mut count = 0usize;
    for part in host.split('.') {
        if part.is_empty()
            || part.len() > 3
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        let value: u8 = part.parse().ok()?;
        *octets.get_mut(count)? = value;
        count += 1;
    }
    if count == 4 {
        Some(Ipv4Addr::from(octets))
    } else {
        None
    }
}

fn check_ldh(label: &str) -> Result<(), Refusal> {
    if label.is_empty()
        || label.len() > 63
        || label.starts_with('-')
        || label.ends_with('-')
        || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Refusal::BadHost);
    }
    Ok(())
}

/// One label to its canonical ASCII form: lower-case, LDH, `xn--` for non-ASCII, with every IDN checked.
fn canonical_label(label: &str) -> Result<String, Refusal> {
    if label.contains('*') {
        return Err(Refusal::Wildcard);
    }
    let label = label.to_ascii_lowercase();
    if label.is_ascii() {
        check_ldh(&label)?;
        if let Some(payload) = label.strip_prefix("xn--") {
            let chars = punycode_decode(payload).ok_or(Refusal::BadPunycode)?;
            if chars.iter().all(char::is_ascii) {
                return Err(Refusal::BadPunycode);
            }
            validate_idn_chars(&chars)?;
            if punycode_encode(&chars).as_deref() != Some(payload) {
                return Err(Refusal::BadPunycode);
            }
        } else if label.get(2..4) == Some("--") {
            return Err(Refusal::BadHost);
        }
        Ok(label)
    } else {
        let chars: Vec<char> = label.chars().collect();
        validate_idn_chars(&chars)?;
        let payload = punycode_encode(&chars).ok_or(Refusal::BadPunycode)?;
        let ascii = format!("xn--{payload}");
        check_ldh(&ascii)?;
        Ok(ascii)
    }
}

// ----------------------------------------------------------------------------------------------
// IDN: scripts, mixed-script and look-alike refusal
// ----------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Common,
    Latin,
    Greek,
    Cyrillic,
    Armenian,
    Hebrew,
    Arabic,
    Devanagari,
    Thai,
    Hiragana,
    Katakana,
    Han,
    Hangul,
}

/// A deliberately small allow-list of lower-case letter ranges. Anything not listed is unsupported and
/// refused. Latin leaves out IPA and the few letters that read as other ASCII letters.
fn script_of(c: char) -> Option<Script> {
    let u = u32::from(c);
    let script = match u {
        0x2D | 0x30..=0x39 => Script::Common,
        0x61..=0x7A | 0xDF..=0xF6 | 0xF8..=0xFF | 0x100..=0x17F | 0x1E00..=0x1EFF => {
            if matches!(u, 0x131 | 0x138 | 0x17F) {
                return None;
            }
            Script::Latin
        }
        0x3AC..=0x3CE => Script::Greek,
        0x430..=0x45F | 0x490..=0x4F9 | 0x500..=0x52F => Script::Cyrillic,
        0x561..=0x586 => Script::Armenian,
        0x5D0..=0x5EA => Script::Hebrew,
        0x621..=0x63A | 0x641..=0x64A | 0x66E..=0x6D3 => Script::Arabic,
        0x904..=0x939 | 0x93C..=0x94D => Script::Devanagari,
        0xE01..=0xE3A | 0xE40..=0xE4D => Script::Thai,
        0x3041..=0x3096 | 0x309D..=0x309E => Script::Hiragana,
        0x30A1..=0x30FA | 0x30FC..=0x30FE => Script::Katakana,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF => Script::Han,
        0xAC00..=0xD7A3 => Script::Hangul,
        _ => return None,
    };
    Some(script)
}

/// Non-Latin letters that render like a Latin letter in common fonts.
fn is_latin_lookalike(c: char) -> bool {
    matches!(
        u32::from(c),
        // Cyrillic: a c e o p x y i j s h(shha) l(palochka) d(komi de) q(qa) w(we)
        0x430 | 0x441 | 0x435 | 0x43E | 0x440 | 0x445 | 0x443 | 0x456 | 0x458 | 0x455 | 0x4BB
            | 0x4CF | 0x501 | 0x51B | 0x51D
            // Greek: omicron nu rho iota
            | 0x3BF | 0x3BD | 0x3C1 | 0x3B9
            // Armenian: oh seh co ho vo za
            | 0x585 | 0x57D | 0x581 | 0x570 | 0x578 | 0x566
    )
}

fn validate_idn_chars(chars: &[char]) -> Result<(), Refusal> {
    let mut scripts: Vec<Script> = Vec::new();
    let mut all_lookalike = true;
    for &c in chars {
        let mut lower = c.to_lowercase();
        if !(lower.next() == Some(c) && lower.next().is_none()) {
            return Err(Refusal::NotNormalised);
        }
        let script = script_of(c).ok_or(Refusal::UnsupportedScript)?;
        if script != Script::Common && !scripts.contains(&script) {
            scripts.push(script);
        }
        if !is_latin_lookalike(c) {
            all_lookalike = false;
        }
    }
    let japanese = scripts
        .iter()
        .all(|s| matches!(s, Script::Han | Script::Hiragana | Script::Katakana));
    let korean = scripts
        .iter()
        .all(|s| matches!(s, Script::Han | Script::Hangul));
    if scripts.len() > 1 && !japanese && !korean {
        return Err(Refusal::MixedScript);
    }
    match scripts.as_slice() {
        [Script::Cyrillic | Script::Greek | Script::Armenian] if all_lookalike => {
            Err(Refusal::Confusable)
        }
        _ => Ok(()),
    }
}

// ----------------------------------------------------------------------------------------------
// Punycode (RFC 3492)
// ----------------------------------------------------------------------------------------------

const BASE: u32 = 36;
const TMIN: u32 = 1;
const TMAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 128;

fn adapt(delta: u32, num_points: u32, first: bool) -> u32 {
    let mut delta = if first { delta / DAMP } else { delta / 2 };
    delta = delta.saturating_add(delta / num_points.max(1));
    let mut k = 0u32;
    while delta > ((BASE - TMIN) * TMAX) / 2 {
        delta /= BASE - TMIN;
        k = k.saturating_add(BASE);
    }
    k.saturating_add((BASE - TMIN + 1) * delta / (delta + SKEW))
}

fn threshold(k: u32, bias: u32) -> u32 {
    if k <= bias {
        TMIN
    } else if k >= bias.saturating_add(TMAX) {
        TMAX
    } else {
        k - bias
    }
}

fn digit_char(d: u32) -> Option<char> {
    let d = u8::try_from(d).ok()?;
    match d {
        0..=25 => Some(char::from(b'a' + d)),
        26..=35 => Some(char::from(b'0' + d - 26)),
        _ => None,
    }
}

/// Decode the payload of an `xn--` label. Lower-case input only.
fn punycode_decode(input: &str) -> Option<Vec<char>> {
    let (basic, extended) = match input.rsplit_once('-') {
        Some((b, e)) => (b, e),
        None => ("", input),
    };
    if !basic.is_ascii() {
        return None;
    }
    let mut output: Vec<char> = basic.chars().collect();
    let mut n = INITIAL_N;
    let mut i = 0u32;
    let mut bias = INITIAL_BIAS;
    let mut bytes = extended.bytes().peekable();
    while bytes.peek().is_some() {
        let old_i = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            let byte = bytes.next()?;
            let digit = match byte {
                b'a'..=b'z' => u32::from(byte - b'a'),
                b'0'..=b'9' => u32::from(byte - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(w)?)?;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k = k.checked_add(BASE)?;
        }
        let len = u32::try_from(output.len()).ok()?.checked_add(1)?;
        bias = adapt(i - old_i, len, old_i == 0);
        n = n.checked_add(i / len)?;
        i %= len;
        let c = char::from_u32(n)?;
        let index = usize::try_from(i).ok()?;
        if index > output.len() {
            return None;
        }
        output.insert(index, c);
        i += 1;
    }
    Some(output)
}

/// Encode a label's characters as a punycode payload (without the `xn--` prefix).
fn punycode_encode(chars: &[char]) -> Option<String> {
    let mut out: String = chars.iter().filter(|c| c.is_ascii()).collect();
    let basic = u32::try_from(out.len()).ok()?;
    let total = u32::try_from(chars.len()).ok()?;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let mut n = INITIAL_N;
    let mut delta = 0u32;
    let mut bias = INITIAL_BIAS;
    while handled < total {
        let m = chars
            .iter()
            .map(|&c| u32::from(c))
            .filter(|&c| c >= n)
            .min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in chars {
            let c = u32::from(c);
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit_char(t + (q - t) % (BASE - t))?);
                    q = (q - t) / (BASE - t);
                    k = k.checked_add(BASE)?;
                }
                out.push(digit_char(q)?);
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(out)
}

// ----------------------------------------------------------------------------------------------
// Native apps
// ----------------------------------------------------------------------------------------------

/// An explicit native app identifier: what an item lists, and what the OS reports for the foreground app.
/// Built only through the validating constructors, so values are already normalised. Never a title.
///
/// For the Windows signed form and the Android form the caller must pass the publisher and certificate
/// the OS verified (Authenticode subject, APK signing certificate digest), not values the app reports.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppId(AppInner);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AppInner {
    MacOs {
        bundle_id: String,
        team_id: String,
    },
    WindowsPackage {
        family_name: String,
    },
    WindowsSigned {
        publisher: String,
        exe_name: String,
    },
    Android {
        package: String,
        cert_sha256: [u8; 32],
    },
}

impl AppId {
    /// macOS: bundle id (case-insensitive, stored lower-case) and the 10-character upper-case Team ID.
    pub fn macos(bundle_id: &str, team_id: &str) -> Result<AppId, Refusal> {
        let ok_bundle = (3..=155).contains(&bundle_id.len())
            && bundle_id.split('.').count() >= 2
            && bundle_id.split('.').all(|seg| {
                !seg.is_empty()
                    && seg
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        let ok_team = team_id.len() == 10
            && team_id
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
        if !ok_bundle || !ok_team {
            return Err(Refusal::BadAppId);
        }
        Ok(AppId(AppInner::MacOs {
            bundle_id: bundle_id.to_ascii_lowercase(),
            team_id: team_id.to_string(),
        }))
    }

    /// Windows package family name, `Name_publisherid` (case-insensitive, stored lower-case).
    pub fn windows_package(family_name: &str) -> Result<AppId, Refusal> {
        const PUBLISHER_ID_ALPHABET: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
        let lower = family_name.to_ascii_lowercase();
        let (name, publisher_id) = lower.split_once('_').ok_or(Refusal::BadAppId)?;
        let ok = (3..=50).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            && publisher_id.len() == 13
            && publisher_id
                .bytes()
                .all(|b| PUBLISHER_ID_ALPHABET.contains(&b));
        if !ok {
            return Err(Refusal::BadAppId);
        }
        Ok(AppId(AppInner::WindowsPackage { family_name: lower }))
    }

    /// Windows signed publisher (the verified signer subject, compared exactly) and the executable's file
    /// name (no path, `.exe`, compared case-insensitively).
    pub fn windows_signed(publisher: &str, exe_name: &str) -> Result<AppId, Refusal> {
        let exe = exe_name.to_ascii_lowercase();
        let ok_publisher = !publisher.is_empty()
            && publisher.chars().count() <= 512
            && publisher.trim().len() == publisher.len()
            && !publisher.chars().any(char::is_control);
        let ok_exe = (5..=255).contains(&exe.len())
            && exe.ends_with(".exe")
            && !exe.contains("..")
            && !exe
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
        if !ok_publisher || !ok_exe {
            return Err(Refusal::BadAppId);
        }
        Ok(AppId(AppInner::WindowsSigned {
            publisher: publisher.to_string(),
            exe_name: exe,
        }))
    }

    /// Android package name (case-sensitive) and the signing certificate SHA-256, as 64 hex digits or the
    /// colon-separated form `AA:BB:...`.
    pub fn android(package: &str, cert_sha256: &str) -> Result<AppId, Refusal> {
        let ok_package = package.len() <= 255
            && package.split('.').count() >= 2
            && package.split('.').all(|seg| {
                let mut bytes = seg.bytes();
                bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
                    && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
        if !ok_package {
            return Err(Refusal::BadAppId);
        }
        let digits: Vec<char> = match cert_sha256.len() {
            64 => cert_sha256.chars().collect(),
            95 => {
                let mut kept = Vec::with_capacity(64);
                for (index, c) in cert_sha256.chars().enumerate() {
                    if index % 3 == 2 {
                        if c != ':' {
                            return Err(Refusal::BadAppId);
                        }
                    } else {
                        kept.push(c);
                    }
                }
                kept
            }
            _ => return Err(Refusal::BadAppId),
        };
        let nibbles: Vec<u8> = digits
            .iter()
            .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
            .collect::<Option<Vec<u8>>>()
            .ok_or(Refusal::BadAppId)?;
        let bytes: Vec<u8> = nibbles
            .chunks_exact(2)
            .filter_map(|pair| match pair {
                [high, low] => Some(high * 16 + low),
                _ => None,
            })
            .collect();
        let cert_sha256: [u8; 32] = bytes.try_into().map_err(|_| Refusal::BadAppId)?;
        Ok(AppId(AppInner::Android {
            package: package.to_string(),
            cert_sha256,
        }))
    }

    pub fn platform(&self) -> &'static str {
        match self.0 {
            AppInner::MacOs { .. } => "macos",
            AppInner::WindowsPackage { .. } | AppInner::WindowsSigned { .. } => "windows",
            AppInner::Android { .. } => "android",
        }
    }
}

/// May an item that lists `saved` fill into the app the OS reports as `observed`. Every field must be
/// equal; a macOS id never matches a Windows or Android one.
pub fn decide_app(saved: &[AppId], observed: &AppId) -> Decision {
    if saved.iter().any(|s| s == observed) {
        Decision::Fill
    } else {
        Decision::Refuse(Refusal::NoMatch)
    }
}

// ----------------------------------------------------------------------------------------------
// Relying party
// ----------------------------------------------------------------------------------------------

/// The public suffix list, supplied by the host. `domain` is a normalised ASCII domain with no trailing
/// dot. Return true when it is a public suffix under the full list (ICANN and private sections, such as
/// `co.uk` and `github.io`), including the implicit rule that a TLD the list does not know is itself a
/// suffix. When unsure, return true: a wrong "true" refuses a passkey, a wrong "false" fills a stranger.
pub trait PublicSuffixList {
    fn is_public_suffix(&self, domain: &str) -> bool;
}

/// A validated WebAuthn RP ID in canonical ASCII form.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RpId(String);

impl RpId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// WebAuthn RP ID validation for a request made from `origin`. The RP ID must be the origin's host or a
/// dotted suffix of it, must not be a public suffix or a single label, and must not be an IP address. The
/// origin must already have passed [`WebOrigin::parse`] (https, or opted-in loopback http). `localhost` is
/// an RP ID only for the `localhost` origin under [`MatchPolicy::allow_loopback`]. Compare the returned
/// [`RpId`] with the one stored on the passkey for equality before using it.
pub fn validate_rp_id(
    rp_id: &str,
    origin: &WebOrigin,
    psl: &dyn PublicSuffixList,
    policy: &MatchPolicy,
) -> Result<RpId, Refusal> {
    if origin.is_ip {
        return Err(Refusal::IpLiteral);
    }
    if rp_id.ends_with('.') {
        return Err(Refusal::BadHost);
    }
    let parsed = parse_host(rp_id, false, policy)?;
    if parsed.is_ip {
        return Err(Refusal::IpLiteral);
    }
    let rp = parsed.text;
    if !rp.contains('.') {
        if rp == "localhost" && origin.host == "localhost" && policy.allow_loopback {
            return Ok(RpId(rp));
        }
        return Err(Refusal::PublicSuffix);
    }
    let related = origin.host == rp
        || origin
            .host
            .strip_suffix(rp.as_str())
            .is_some_and(|prefix| prefix.ends_with('.'));
    if !related {
        return Err(Refusal::RpIdMismatch);
    }
    if psl.is_public_suffix(&rp) {
        return Err(Refusal::PublicSuffix);
    }
    Ok(RpId(rp))
}

// ----------------------------------------------------------------------------------------------
// The phishing corpus
// ----------------------------------------------------------------------------------------------

/// One web case: an item saved for `saved` (plus `aliases`), a page `page`, and the one right decision.
/// If the binding itself cannot be built the decision is the refusal of that construction.
#[derive(Debug, Clone, Copy)]
pub struct WebCase {
    pub name: &'static str,
    pub saved: &'static str,
    pub aliases: &'static [&'static str],
    pub loopback: bool,
    pub page: &'static str,
    pub expect: Decision,
}

const fn w(name: &'static str, page: &'static str, expect: Decision) -> WebCase {
    WebCase {
        name,
        saved: "https://example.com",
        aliases: &[],
        loopback: false,
        page,
        expect,
    }
}

const fn ws(
    name: &'static str,
    saved: &'static str,
    aliases: &'static [&'static str],
    loopback: bool,
    page: &'static str,
    expect: Decision,
) -> WebCase {
    WebCase {
        name,
        saved,
        aliases,
        loopback,
        page,
        expect,
    }
}

const FILL: Decision = Decision::Fill;
const NO_MATCH: Decision = Decision::Refuse(Refusal::NoMatch);
const fn refuse(reason: Refusal) -> Decision {
    Decision::Refuse(reason)
}

/// Web cases. Default saved origin `https://example.com`, strict policy, unless the case says otherwise.
#[rustfmt::skip]
pub const WEB_CORPUS: &[WebCase] = &[
    // What must fill.
    w("exact", "https://example.com", FILL),
    w("exact with path query fragment", "https://example.com/login?next=/a#top", FILL),
    w("upper-case host", "https://EXAMPLE.COM/", FILL),
    w("upper-case scheme and explicit default port", "HTTPS://Example.com:443/", FILL),
    w("one trailing dot is the same name", "https://example.com./", FILL),
    w("at sign after the host is path, query or fragment", "https://example.com#@evil.test", FILL),
    w("at sign in the query", "https://example.com?@evil.test", FILL),
    // Look-alike and structural tricks that must not fill.
    w("suffix trick", "https://example.com.evil.test/", NO_MATCH),
    w("subdomain of attacker", "https://example.com.attacker.test", NO_MATCH),
    w("hyphen suffix trick", "https://example.com-evil.test", NO_MATCH),
    w("prefix trick", "https://evilexample.com", NO_MATCH),
    w("login prefix", "https://login-example.com", NO_MATCH),
    w("digit one for l", "https://examp1e.com", NO_MATCH),
    w("rn for m", "https://exarnple.com", NO_MATCH),
    w("other tld", "https://example.co", NO_MATCH),
    w("subdomain of the saved host does not fill", "https://login.example.com", NO_MATCH),
    w("fragment hides the real host", "https://evil.test#.example.com", NO_MATCH),
    w("query hides the real host", "https://evil.test?.example.com", NO_MATCH),
    w("path hides the real host", "https://evil.test/.example.com", NO_MATCH),
    ws("registrable-domain sibling does not fill", "https://www.example.com", &[], false, "https://example.com", NO_MATCH),
    ws("registrable-domain child does not fill", "https://www.example.com", &[], false, "https://login.example.com", NO_MATCH),
    // Userinfo and malformed authorities.
    w("userinfo with the real host first", "https://example.com@evil.test/", refuse(Refusal::Userinfo)),
    w("userinfo with the real host last", "https://evil.test@example.com/", refuse(Refusal::Userinfo)),
    w("userinfo with a port", "https://example.com:443@evil.test", refuse(Refusal::Userinfo)),
    w("backslash as slash", "https://evil.test\\@example.com", refuse(Refusal::Malformed)),
    w("backslash in host", "https://example.com\\.evil.test", refuse(Refusal::Malformed)),
    w("space in host", "https://example.com .evil.test", refuse(Refusal::Malformed)),
    w("trailing newline", "https://example.com\n", refuse(Refusal::Malformed)),
    w("empty authority", "https://", refuse(Refusal::Malformed)),
    w("empty authority then path", "https:///example.com", refuse(Refusal::Malformed)),
    w("unterminated ipv6", "https://[::1", refuse(Refusal::Malformed)),
    w("junk after ipv6", "https://[::1]x", refuse(Refusal::Malformed)),
    w("percent-encoded host", "https://exam%70le.com", refuse(Refusal::BadHost)),
    w("two trailing dots", "https://example.com../", refuse(Refusal::BadHost)),
    w("empty label", "https://example..com", refuse(Refusal::BadHost)),
    w("leading hyphen", "https://-example.com", refuse(Refusal::BadHost)),
    w("underscore", "https://exa_mple.com", refuse(Refusal::BadHost)),
    w("reserved double hyphen", "https://ab--cd.com", refuse(Refusal::BadHost)),
    w("wildcard page", "https://*.example.com", refuse(Refusal::Wildcard)),
    // Ports.
    w("other port", "https://example.com:8443", NO_MATCH),
    w("http port on https", "https://example.com:80", NO_MATCH),
    w("port zero", "https://example.com:0", refuse(Refusal::BadPort)),
    w("port out of range", "https://example.com:99999", refuse(Refusal::BadPort)),
    w("empty port", "https://example.com:", refuse(Refusal::BadPort)),
    w("non-numeric port", "https://example.com:44a", refuse(Refusal::BadPort)),
    w("leading-zero port", "https://example.com:08443", refuse(Refusal::BadPort)),
    // Schemes.
    w("scheme downgrade", "http://example.com", refuse(Refusal::InsecureScheme)),
    w("scheme downgrade upper-case", "HTTP://EXAMPLE.COM", refuse(Refusal::InsecureScheme)),
    w("loopback http without the policy", "http://localhost:3000", refuse(Refusal::InsecureScheme)),
    w("ftp", "ftp://example.com", refuse(Refusal::UnsupportedScheme)),
    w("javascript", "javascript:alert(1)//example.com", refuse(Refusal::UnsupportedScheme)),
    w("data", "data:text/html,example.com", refuse(Refusal::UnsupportedScheme)),
    w("file", "file:///example.com", refuse(Refusal::UnsupportedScheme)),
    w("scheme-relative", "//example.com", refuse(Refusal::UnsupportedScheme)),
    w("scheme without slashes", "https:example.com", refuse(Refusal::UnsupportedScheme)),
    w("bare host", "example.com", refuse(Refusal::UnsupportedScheme)),
    // IP literals and ambiguous numeric hosts.
    w("ipv4 literal", "https://93.184.216.34", refuse(Refusal::IpLiteral)),
    w("ipv6 literal", "https://[2606:2800:220:1::]", refuse(Refusal::IpLiteral)),
    w("loopback literal without the policy", "https://127.0.0.1", refuse(Refusal::IpLiteral)),
    w("loopback http literal without the policy", "http://127.0.0.1:8080", refuse(Refusal::IpLiteral)),
    w("ipv4-mapped ipv6 loopback", "https://[::ffff:127.0.0.1]", refuse(Refusal::IpLiteral)),
    w("hex ipv4", "https://0x5d.0xb8.0xd8.0x22", refuse(Refusal::AmbiguousHost)),
    w("decimal ipv4", "https://1572395042", refuse(Refusal::AmbiguousHost)),
    w("short ipv4", "https://127.1", refuse(Refusal::AmbiguousHost)),
    w("octal ipv4", "https://017700000001", refuse(Refusal::AmbiguousHost)),
    // IDN, punycode and homographs. Escapes: U+0430 and U+0435 are Cyrillic a and e, U+03BF is Greek omicron.
    w("cyrillic a mixed with latin", "https://\u{430}pple.com", refuse(Refusal::MixedScript)),
    ws("cyrillic a mixed with latin, saved apple", "https://apple.com", &[], false, "https://\u{430}pple.com", refuse(Refusal::MixedScript)),
    ws("cyrillic a mixed with latin, as punycode", "https://apple.com", &[], false, "https://xn--pple-43d.com", refuse(Refusal::MixedScript)),
    ws("all-cyrillic apple look-alike", "https://apple.com", &[], false, "https://\u{430}\u{440}\u{440}\u{4cf}\u{435}.com", refuse(Refusal::Confusable)),
    ws("all-cyrillic apple look-alike, as punycode", "https://apple.com", &[], false, "https://xn--80ak6aa92e.com", refuse(Refusal::Confusable)),
    w("cyrillic e inside a latin label", "https://exampl\u{435}.com", refuse(Refusal::MixedScript)),
    w("greek omicron in google", "https://g\u{3bf}\u{3bf}gle.com", refuse(Refusal::MixedScript)),
    w("fullwidth latin", "https://\u{ff45}xample.com", refuse(Refusal::UnsupportedScript)),
    w("ideographic full stop", "https://example\u{3002}com", refuse(Refusal::UnsupportedScript)),
    w("zero-width space", "https://exa\u{200b}mple.com", refuse(Refusal::UnsupportedScript)),
    w("emoji label", "https://xn--ls8h.com", refuse(Refusal::UnsupportedScript)),
    w("bare xn-- prefix", "https://xn--.com", refuse(Refusal::BadHost)),
    ws("idn saved as unicode, page as punycode", "https://b\u{fc}cher.de", &[], false, "https://xn--bcher-kva.de", FILL),
    ws("idn saved as punycode, page as unicode", "https://xn--bcher-kva.de", &[], false, "https://b\u{fc}cher.de/", FILL),
    ws("idn upper-case non-ascii is refused, not folded", "https://b\u{fc}cher.de", &[], false, "https://B\u{dc}CHER.de", refuse(Refusal::NotNormalised)),
    ws("idn saved, ascii look-alike page", "https://b\u{fc}cher.de", &[], false, "https://bucher.de", NO_MATCH),
    // Explicit aliases.
    ws("alias fills", "https://example.com", &["https://accounts.example.net"], false, "https://accounts.example.net/signin", FILL),
    ws("saved origin still fills with an alias", "https://example.com", &["https://accounts.example.net"], false, "https://example.com", FILL),
    ws("alias parent does not fill", "https://example.com", &["https://accounts.example.net"], false, "https://example.net", NO_MATCH),
    ws("alias child does not fill", "https://example.com", &["https://accounts.example.net"], false, "https://evil.accounts.example.net", NO_MATCH),
    ws("alias suffix trick", "https://example.com", &["https://accounts.example.net"], false, "https://accounts.example.net.evil.test", NO_MATCH),
    ws("alias port change", "https://example.com", &["https://accounts.example.net"], false, "https://accounts.example.net:8443", NO_MATCH),
    ws("wildcard alias is refused", "https://example.com", &["https://*.example.com"], false, "https://login.example.com", refuse(Refusal::Wildcard)),
    ws("scheme-less alias is refused", "https://example.com", &["accounts.example.net"], false, "https://accounts.example.net", refuse(Refusal::UnsupportedScheme)),
    ws("http alias is refused", "https://example.com", &["http://accounts.example.net"], false, "https://accounts.example.net", refuse(Refusal::InsecureScheme)),
    ws("alias that is an ip literal is refused", "https://example.com", &["https://93.184.216.34"], false, "https://93.184.216.34", refuse(Refusal::IpLiteral)),
    // Loopback, only with the policy.
    ws("loopback http fills", "http://localhost:3000", &[], true, "http://localhost:3000/cb", FILL),
    ws("loopback other port", "http://localhost:3000", &[], true, "http://localhost:3001", NO_MATCH),
    ws("loopback ip fills", "http://127.0.0.1:3000", &[], true, "http://127.0.0.1:3000", FILL),
    ws("localhost is not 127.0.0.1", "http://localhost:3000", &[], true, "http://127.0.0.1:3000", NO_MATCH),
    ws("localhost as a prefix of an attacker host", "http://localhost:3000", &[], true, "http://localhost.evil.test:3000", refuse(Refusal::InsecureScheme)),
    ws("loopback ip as a prefix of an attacker host", "http://127.0.0.1:3000", &[], true, "http://127.0.0.1.evil.test:3000", refuse(Refusal::InsecureScheme)),
    ws("loopback does not open other ip literals", "http://localhost:3000", &[], true, "http://93.184.216.34:3000", refuse(Refusal::IpLiteral)),
    ws("loopback does not open ipv4-mapped ipv6", "http://localhost:3000", &[], true, "http://[::ffff:127.0.0.1]:3000", refuse(Refusal::IpLiteral)),
];

/// One relying-party case. `expect` is `None` when the RP ID is valid for the origin, else its refusal.
#[derive(Debug, Clone, Copy)]
pub struct RpCase {
    pub name: &'static str,
    pub origin: &'static str,
    pub rp_id: &'static str,
    pub loopback: bool,
    pub expect: Option<Refusal>,
}

const fn rp(
    name: &'static str,
    origin: &'static str,
    rp_id: &'static str,
    expect: Option<Refusal>,
) -> RpCase {
    RpCase {
        name,
        origin,
        rp_id,
        loopback: false,
        expect,
    }
}

/// Relying-party cases, checked against the suffix list in [`corpus_check`] (`com`, `de`, `org`, `test`,
/// `uk`, `co.uk`, `github.io`).
#[rustfmt::skip]
pub const RP_CORPUS: &[RpCase] = &[
    rp("host itself", "https://example.com", "example.com", None),
    rp("registrable parent of a subdomain", "https://login.example.com", "example.com", None),
    rp("subdomain host itself", "https://login.example.com", "login.example.com", None),
    rp("rp id is canonicalised", "https://example.com", "Example.COM", None),
    rp("idn rp id", "https://xn--bcher-kva.de", "b\u{fc}cher.de", None),
    rp("rp id is a child of the origin host", "https://example.com", "login.example.com", Some(Refusal::RpIdMismatch)),
    rp("rp id is a sibling", "https://a.example.com", "b.example.com", Some(Refusal::RpIdMismatch)),
    rp("rp id ends the origin host without a dot", "https://evilexample.com", "example.com", Some(Refusal::RpIdMismatch)),
    rp("origin is a suffix trick", "https://example.com.evil.test", "example.com", Some(Refusal::RpIdMismatch)),
    rp("unrelated rp id", "https://example.com", "evil.test", Some(Refusal::RpIdMismatch)),
    rp("tld as rp id", "https://example.com", "com", Some(Refusal::PublicSuffix)),
    rp("multi-label public suffix", "https://example.co.uk", "co.uk", Some(Refusal::PublicSuffix)),
    rp("private-section public suffix", "https://alice.github.io", "github.io", Some(Refusal::PublicSuffix)),
    rp("origin that is itself a public suffix", "https://co.uk", "co.uk", Some(Refusal::PublicSuffix)),
    rp("trailing dot", "https://example.com", "example.com.", Some(Refusal::BadHost)),
    rp("rp id with a scheme", "https://example.com", "https://example.com", Some(Refusal::BadHost)),
    rp("rp id with a port", "https://example.com", "example.com:443", Some(Refusal::BadHost)),
    rp("empty rp id", "https://example.com", "", Some(Refusal::BadHost)),
    rp("wildcard rp id", "https://example.com", "*.example.com", Some(Refusal::Wildcard)),
    rp("ip origin", "https://93.184.216.34", "93.184.216.34", Some(Refusal::IpLiteral)),
    rp("ip rp id", "https://example.com", "93.184.216.34", Some(Refusal::IpLiteral)),
    rp("http origin", "http://example.com", "example.com", Some(Refusal::InsecureScheme)),
    rp("mixed-script origin", "https://\u{430}pple.com", "apple.com", Some(Refusal::MixedScript)),
    rp("localhost without the policy", "https://localhost", "localhost", Some(Refusal::PublicSuffix)),
    RpCase {
        name: "localhost with the policy",
        origin: "http://localhost:3000",
        rp_id: "localhost",
        loopback: true,
        expect: None,
    },
    RpCase {
        name: "subdomain of localhost cannot use localhost",
        origin: "https://sub.localhost",
        rp_id: "localhost",
        loopback: true,
        expect: Some(Refusal::PublicSuffix),
    },
    RpCase {
        name: "loopback ip origin",
        origin: "https://127.0.0.1",
        rp_id: "127.0.0.1",
        loopback: true,
        expect: Some(Refusal::IpLiteral),
    },
];

/// Raw app identifier, built the same way an item or the OS report would be.
#[derive(Debug, Clone, Copy)]
pub enum AppSpec {
    MacOs(&'static str, &'static str),
    WindowsPackage(&'static str),
    WindowsSigned(&'static str, &'static str),
    Android(&'static str, &'static str),
}

impl AppSpec {
    pub fn build(self) -> Result<AppId, Refusal> {
        match self {
            AppSpec::MacOs(bundle, team) => AppId::macos(bundle, team),
            AppSpec::WindowsPackage(name) => AppId::windows_package(name),
            AppSpec::WindowsSigned(publisher, exe) => AppId::windows_signed(publisher, exe),
            AppSpec::Android(package, cert) => AppId::android(package, cert),
        }
    }
}

/// One app case: the item lists `saved`, the OS reports `observed`.
#[derive(Debug, Clone, Copy)]
pub struct AppCase {
    pub name: &'static str,
    pub saved: &'static [AppSpec],
    pub observed: AppSpec,
    pub expect: Decision,
}

#[rustfmt::skip]
const MAC: AppSpec = AppSpec::MacOs("com.example.Vault", "ABCDE12345");
#[rustfmt::skip]
const WIN_PKG: AppSpec = AppSpec::WindowsPackage("Contoso.App_8wekyb3d8bbwe");
#[rustfmt::skip]
const WIN_SIGNED: AppSpec = AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "app.exe");
#[rustfmt::skip]
const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
#[rustfmt::skip]
const CERT_COLONS: &str = "01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF";
#[rustfmt::skip]
const CERT_OTHER: &str = "ff23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
#[rustfmt::skip]
const CERT_SHORT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde";
const ANDROID: AppSpec = AppSpec::Android("com.example.app", CERT);

#[rustfmt::skip]
const fn app(name: &'static str, saved: &'static [AppSpec], observed: AppSpec, expect: Decision) -> AppCase {
    AppCase {
        name,
        saved,
        observed,
        expect,
    }
}

#[rustfmt::skip]
pub const APP_CORPUS: &[AppCase] = &[
    app("macos exact", &[MAC], MAC, FILL),
    app("macos bundle id case-insensitive", &[MAC], AppSpec::MacOs("COM.EXAMPLE.VAULT", "ABCDE12345"), FILL),
    app("macos other team", &[MAC], AppSpec::MacOs("com.example.Vault", "ZZZZZ99999"), NO_MATCH),
    app("macos other bundle", &[MAC], AppSpec::MacOs("com.example.Vault.evil", "ABCDE12345"), NO_MATCH),
    app("macos lower-case team id is malformed", &[MAC], AppSpec::MacOs("com.example.Vault", "abcde12345"), refuse(Refusal::BadAppId)),
    app("macos missing team id is malformed", &[MAC], AppSpec::MacOs("com.example.Vault", ""), refuse(Refusal::BadAppId)),
    app("macos one-segment bundle is malformed", &[MAC], AppSpec::MacOs("vault", "ABCDE12345"), refuse(Refusal::BadAppId)),
    app("macos second saved id matches", &[MAC, AppSpec::MacOs("com.example.Vault.Helper", "ABCDE12345")], AppSpec::MacOs("com.example.Vault.Helper", "ABCDE12345"), FILL),
    app("empty saved list never fills", &[], MAC, NO_MATCH),
    app("windows package exact", &[WIN_PKG], AppSpec::WindowsPackage("contoso.app_8WEKYB3D8BBWE"), FILL),
    app("windows package other publisher id", &[WIN_PKG], AppSpec::WindowsPackage("Contoso.App_8wekyb3d8bbwx"), NO_MATCH),
    app("windows package bad publisher id", &[WIN_PKG], AppSpec::WindowsPackage("Contoso.App_8wekyb3d8bbwo"), refuse(Refusal::BadAppId)),
    app("windows package without publisher id", &[WIN_PKG], AppSpec::WindowsPackage("Contoso.App"), refuse(Refusal::BadAppId)),
    app("windows signed exact", &[WIN_SIGNED], WIN_SIGNED, FILL),
    app("windows signed exe case-insensitive", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "APP.EXE"), FILL),
    app("windows signed other exe", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "evil.exe"), NO_MATCH),
    app("windows signed other publisher", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd", "app.exe"), NO_MATCH),
    app("windows signed publisher is case-sensitive", &[WIN_SIGNED], AppSpec::WindowsSigned("cn=contoso ltd, o=contoso ltd, c=us", "app.exe"), NO_MATCH),
    app("windows signed path in exe name", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "C:\\x\\app.exe"), refuse(Refusal::BadAppId)),
    app("windows signed traversal in exe name", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "..\\app.exe"), refuse(Refusal::BadAppId)),
    app("windows signed not an exe", &[WIN_SIGNED], AppSpec::WindowsSigned("CN=Contoso Ltd, O=Contoso Ltd, C=US", "app.bat"), refuse(Refusal::BadAppId)),
    app("windows signed empty publisher", &[WIN_SIGNED], AppSpec::WindowsSigned("", "app.exe"), refuse(Refusal::BadAppId)),
    app("android exact", &[ANDROID], ANDROID, FILL),
    app("android colon-separated certificate", &[ANDROID], AppSpec::Android("com.example.app", CERT_COLONS), FILL),
    app("android other certificate", &[ANDROID], AppSpec::Android("com.example.app", CERT_OTHER), NO_MATCH),
    app("android other package", &[ANDROID], AppSpec::Android("com.example.app2", CERT), NO_MATCH),
    app("android package is case-sensitive", &[ANDROID], AppSpec::Android("com.Example.app", CERT), NO_MATCH),
    app("android short certificate", &[ANDROID], AppSpec::Android("com.example.app", CERT_SHORT), refuse(Refusal::BadAppId)),
    app("android one-segment package", &[ANDROID], AppSpec::Android("example", CERT), refuse(Refusal::BadAppId)),
    app("android certificate rotation lists both", &[ANDROID, AppSpec::Android("com.example.app", CERT_OTHER)], AppSpec::Android("com.example.app", CERT_OTHER), FILL),
    app("platforms never cross", &[ANDROID, WIN_PKG], MAC, NO_MATCH),
];

/// The suffix list the corpus runs against. Not a real public suffix list.
struct CorpusSuffixes;

impl PublicSuffixList for CorpusSuffixes {
    fn is_public_suffix(&self, domain: &str) -> bool {
        !domain.contains('.')
            || ["com", "de", "org", "test", "uk", "co.uk", "github.io"].contains(&domain)
    }
}

/// Punycode vectors: Unicode label, payload.
const PUNYCODE_VECTORS: &[(&str, &str)] = &[
    ("\u{fc}", "tda"),
    ("b\u{fc}cher", "bcher-kva"),
    ("m\u{fc}nchen", "mnchen-3ya"),
];

/// Run the phishing corpus and the punycode vectors. `Err` names the first case that decided wrongly.
/// The registry consumer calls this; a green run means every look-alike, suffix trick, userinfo trick,
/// homograph, port change, downgrade, trailing dot, upper-case and IP-literal case got its expected
/// decision.
pub fn corpus_check() -> Result<(), String> {
    for (text, payload) in PUNYCODE_VECTORS {
        let chars: Vec<char> = text.chars().collect();
        let encoded = punycode_encode(&chars);
        if encoded.as_deref() != Some(*payload) {
            return Err(format!("punycode encode {text:?}: expected {payload}, got {encoded:?}"));
        }
        if punycode_decode(payload) != Some(chars) {
            return Err(format!("punycode decode {payload}: did not give {text:?}"));
        }
    }
    for case in WEB_CORPUS {
        let policy = MatchPolicy {
            allow_loopback: case.loopback,
        };
        let got = match WebBinding::new(case.saved, case.aliases, &policy) {
            Ok(binding) => binding.decide(case.page, &policy),
            Err(reason) => Decision::Refuse(reason),
        };
        if got != case.expect {
            return Err(format!(
                "web case `{}`: saved {} page {}: expected {:?}, got {:?}",
                case.name, case.saved, case.page, case.expect, got
            ));
        }
    }
    for case in RP_CORPUS {
        let policy = MatchPolicy {
            allow_loopback: case.loopback,
        };
        let got = match WebOrigin::parse(case.origin, &policy) {
            Err(reason) => Some(reason),
            Ok(origin) => validate_rp_id(case.rp_id, &origin, &CorpusSuffixes, &policy).err(),
        };
        if got != case.expect {
            return Err(format!(
                "rp case `{}`: origin {} rp id {:?}: expected {:?}, got {:?}",
                case.name, case.origin, case.rp_id, case.expect, got
            ));
        }
    }
    for case in APP_CORPUS {
        let saved: Result<Vec<AppId>, Refusal> =
            case.saved.iter().map(|spec| spec.build()).collect();
        let got = match (saved, case.observed.build()) {
            (Err(reason), _) | (_, Err(reason)) => Decision::Refuse(reason),
            (Ok(saved), Ok(observed)) => decide_app(&saved, &observed),
        };
        if got != case.expect {
            return Err(format!(
                "app case `{}`: expected {:?}, got {:?}",
                case.name, case.expect, got
            ));
        }
    }
    Ok(())
}
