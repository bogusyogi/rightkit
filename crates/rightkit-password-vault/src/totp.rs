//! One-time codes (RFC 6238 TOTP: HMAC-SHA1, HMAC-SHA256, HMAC-SHA512) from an item's `totp_seed`
//! (or fallback `totp`) secret field. Accepts a raw RFC 4648 base32 secret or an `otpauth://totp/...`
//! URI (`secret`, `digits`, `period`, `algorithm`). All key bytes and HMAC pads are zeroed on drop.
//! `describe` reads the issuer, account and kind of an `otpauth://` URI and keeps no secret.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

pub(crate) const DEFAULT_DIGITS: u32 = 6;
const DEFAULT_PERIOD: u64 = 30;
const MAX_PERIOD: u64 = 3600;
pub(crate) const MAX_SEED_BYTES: usize = 1024;

/// Primary secret field name for a TOTP seed.
pub const SEED_FIELD: &str = "totp_seed";
/// Fallback secret field name accepted when `totp_seed` is absent.
pub const FALLBACK_SEED_FIELD: &str = "totp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

pub struct Params {
    key: Zeroizing<Vec<u8>>,
    digits: u32,
    period: u64,
    algorithm: Algorithm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TotpCode {
    pub code: String,
    pub valid_for_seconds: u64,
    pub period: u64,
}

/// Whether an `otpauth://` URI is time-based or counter-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntakeKind {
    Totp,
    /// A counter-based URI, with the counter it names.
    Hotp {
        counter: u64,
    },
}

/// The issuer, account and kind of an `otpauth://` URI. It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intake {
    pub issuer: Option<String>,
    pub account: String,
    pub kind: IntakeKind,
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "totp seed",
        reason,
    }
}

fn uri_bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "otpauth URI",
        reason,
    }
}

fn step_out_of_range() -> Error {
    Error::Invalid {
        what: "totp time step",
        reason: "is out of range",
    }
}

/// True when `text` starts with the `otpauth://` scheme, in any letter case.
pub(crate) fn is_uri(text: &str) -> bool {
    text.get(..10)
        .is_some_and(|head| head.eq_ignore_ascii_case("otpauth://"))
}

/// RFC 4648 base32, case-insensitive; spaces, hyphens and `=` padding are ignored.
pub(crate) fn base32_decode(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() * 5 / 8 + 1));
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            b' ' | b'-' | b'=' => continue,
            _ => return Err(bad("invalid base32 character")),
        };
        buffer = (buffer << 5) | u32::from(value);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    if out.is_empty() {
        return Err(bad("empty key"));
    }
    Ok(out)
}

/// The `digits` URI parameter: 6 to 8, 6 when absent.
pub(crate) fn digits_param(value: Option<&str>) -> Result<u32> {
    let digits = match value {
        Some(text) => text
            .parse::<u32>()
            .map_err(|_| bad("invalid digits parameter"))?,
        None => DEFAULT_DIGITS,
    };
    if (6..=8).contains(&digits) {
        Ok(digits)
    } else {
        Err(bad("digits out of range"))
    }
}

/// The `algorithm` URI parameter: SHA1, SHA256 or SHA512, SHA1 when absent.
pub(crate) fn algorithm_param(value: Option<&str>) -> Result<Algorithm> {
    match value {
        None => Ok(Algorithm::Sha1),
        Some(name) if name.eq_ignore_ascii_case("sha1") => Ok(Algorithm::Sha1),
        Some(name) if name.eq_ignore_ascii_case("sha256") => Ok(Algorithm::Sha256),
        Some(name) if name.eq_ignore_ascii_case("sha512") => Ok(Algorithm::Sha512),
        Some(_) => Err(bad("unsupported algorithm")),
    }
}

/// A parsed `otpauth://` URI: its kind, its raw label (still percent-encoded) and its parameters.
pub(crate) struct OtpUri<'a> {
    pub(crate) hotp: bool,
    pub(crate) label: &'a str,
    params: Vec<(String, &'a str)>,
}

impl<'a> OtpUri<'a> {
    /// The last value given for `name`. Names are compared in lowercase.
    pub(crate) fn param(&self, name: &str) -> Option<&'a str> {
        self.params
            .iter()
            .rev()
            .find(|(key, _)| key.as_str() == name)
            .map(|(_, value)| *value)
    }
}

/// Splits an `otpauth://totp/` or `otpauth://hotp/` URI. Other kinds and URIs without a query are refused.
pub(crate) fn split_uri(trimmed: &str) -> Result<OtpUri<'_>> {
    if !is_uri(trimmed) {
        return Err(uri_bad("not an otpauth URI"));
    }
    let rest = trimmed
        .get(10..)
        .ok_or_else(|| uri_bad("not an otpauth URI"))?;
    let (path, query) = rest
        .split_once('?')
        .ok_or_else(|| uri_bad("missing query parameters"))?;
    let (kind, label) = path
        .split_once('/')
        .ok_or_else(|| uri_bad("missing label"))?;
    let hotp = if kind.eq_ignore_ascii_case("totp") {
        false
    } else if kind.eq_ignore_ascii_case("hotp") {
        true
    } else {
        return Err(uri_bad(
            "only otpauth://totp/ and otpauth://hotp/ URIs are supported",
        ));
    };
    let mut params = Vec::new();
    for pair in query.split('&') {
        if let Some((name, value)) = pair.split_once('=') {
            params.push((name.to_ascii_lowercase(), value));
        }
    }
    Ok(OtpUri {
        hotp,
        label,
        params,
    })
}

/// Parse a raw base32 seed or an `otpauth://totp/...` URI. Seeds over 1 KiB are refused.
pub fn parse(seed: &str) -> Result<Params> {
    if seed.len() > MAX_SEED_BYTES {
        return Err(bad("seed exceeds maximum length"));
    }
    let trimmed = seed.trim();
    if !is_uri(trimmed) {
        return Ok(Params {
            key: base32_decode(trimmed)?,
            digits: DEFAULT_DIGITS,
            period: DEFAULT_PERIOD,
            algorithm: Algorithm::Sha1,
        });
    }
    let uri = split_uri(trimmed)?;
    if uri.hotp {
        return Err(bad("only otpauth://totp/ URIs are supported"));
    }
    let period = match uri.param("period") {
        Some(value) => value
            .parse::<u64>()
            .map_err(|_| bad("invalid period parameter"))?,
        None => DEFAULT_PERIOD,
    };
    if period == 0 || period > MAX_PERIOD {
        return Err(bad("period out of range"));
    }
    let raw_secret = uri
        .param("secret")
        .ok_or_else(|| bad("missing secret parameter"))?;
    Ok(Params {
        key: base32_decode(raw_secret)?,
        digits: digits_param(uri.param("digits"))?,
        period,
        algorithm: algorithm_param(uri.param("algorithm"))?,
    })
}

/// Reads the issuer, account and kind of an `otpauth://totp/` or `otpauth://hotp/` URI. The URI is validated the
/// way a stored seed is, so anything `describe` accepts can be stored; its secret is not kept. The `issuer`
/// parameter wins over the label's issuer.
pub fn describe(uri: &str) -> Result<Intake> {
    let trimmed = uri.trim();
    let parts = split_uri(trimmed)?;
    if parts.param("secret").is_none() {
        return Err(uri_bad("missing secret parameter"));
    }
    if parts.hotp {
        crate::hotp::parse_seed(trimmed)?;
    } else {
        parse(trimmed)?;
    }
    let label = percent_decode(parts.label)?;
    let (label_issuer, label_account) = match label.split_once(':') {
        Some((issuer, account)) => (Some(issuer), account),
        None => (None, label.as_str()),
    };
    let account = label_account.trim();
    if account.is_empty() {
        return Err(uri_bad("missing account name"));
    }
    let from_param = parts
        .param("issuer")
        .map(percent_decode)
        .transpose()?
        .filter(|name| !name.trim().is_empty());
    let issuer = from_param
        .or_else(|| label_issuer.map(str::to_string))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty());
    let kind = if parts.hotp {
        let counter = parts
            .param("counter")
            .ok_or_else(|| uri_bad("missing counter parameter"))?
            .parse::<u64>()
            .map_err(|_| uri_bad("invalid counter parameter"))?;
        IntakeKind::Hotp { counter }
    } else {
        IntakeKind::Totp
    };
    Ok(Intake {
        issuer,
        account: account.to_string(),
        kind,
    })
}

/// Decodes `%XX` escapes; `+` stays a plus sign. Refuses malformed escapes, non-UTF-8 and control characters.
fn percent_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%' {
            let high = bytes
                .get(i + 1)
                .copied()
                .and_then(hex_value)
                .ok_or_else(|| uri_bad("invalid percent escape"))?;
            let low = bytes
                .get(i + 2)
                .copied()
                .and_then(hex_value)
                .ok_or_else(|| uri_bad("invalid percent escape"))?;
            out.push((high << 4) | low);
            i += 3;
        } else {
            out.push(byte);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| uri_bad("label is not UTF-8"))?;
    if decoded.chars().any(char::is_control) {
        return Err(uri_bad("label contains a control character"));
    }
    Ok(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hmac_with<D: sha1::Digest + Default, const BLOCK: usize>(
    key: &[u8],
    message: &[u8],
) -> Zeroizing<Vec<u8>> {
    let mut block = Zeroizing::new([0u8; BLOCK]);
    if key.len() > BLOCK {
        let mut hasher = D::default();
        hasher.update(key);
        let digest = hasher.finalize();
        for (slot, byte) in block.iter_mut().zip(digest.as_slice()) {
            *slot = *byte;
        }
    } else {
        for (slot, byte) in block.iter_mut().zip(key) {
            *slot = *byte;
        }
    }
    let mut ipad = Zeroizing::new([0u8; BLOCK]);
    let mut opad = Zeroizing::new([0u8; BLOCK]);
    for ((i, o), b) in ipad.iter_mut().zip(opad.iter_mut()).zip(block.iter()) {
        *i = b ^ 0x36;
        *o = b ^ 0x5c;
    }
    let mut inner = D::default();
    inner.update(ipad.as_slice());
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = D::default();
    outer.update(opad.as_slice());
    outer.update(inner_digest.as_slice());
    let outer_digest = outer.finalize();
    Zeroizing::new(outer_digest.as_slice().to_vec())
}

/// HMAC of `message` under `key` with the hash `algorithm` names.
pub(crate) fn hmac_for(algorithm: Algorithm, key: &[u8], message: &[u8]) -> Zeroizing<Vec<u8>> {
    match algorithm {
        Algorithm::Sha1 => hmac_with::<Sha1, 64>(key, message),
        Algorithm::Sha256 => hmac_with::<Sha256, 64>(key, message),
        Algorithm::Sha512 => hmac_with::<Sha512, 128>(key, message),
    }
}

/// RFC 4226 dynamic truncation of an HMAC output to `digits` decimal digits, zero-padded.
pub(crate) fn truncate(mac: &[u8], digits: u32) -> Result<String> {
    if !(6..=8).contains(&digits) {
        return Err(bad("digits out of range"));
    }
    let offset = usize::from(mac.last().copied().unwrap_or(0) & 0x0f);
    let window: [u8; 4] = mac
        .get(offset..offset + 4)
        .and_then(|w| w.try_into().ok())
        .ok_or(Error::Format("totp mac"))?;
    let truncated = u32::from_be_bytes(window) & 0x7fff_ffff;
    let modulus = 10u32.pow(digits);
    let width = digits as usize;
    Ok(format!("{:0width$}", truncated % modulus))
}

/// Generate the TOTP code for `now_seconds`.
pub fn code(params: &Params, now_seconds: u64) -> Result<TotpCode> {
    code_at(params, now_seconds, 0)
}

/// Generate the code for the time step `step_offset` steps away from `now_seconds`; negative offsets are earlier
/// steps. `valid_for_seconds` is the time from `now_seconds` until the returned code's step ends, and 0 once that
/// step has already ended.
pub fn code_at(params: &Params, now_seconds: u64, step_offset: i64) -> Result<TotpCode> {
    let now_step = now_seconds
        .checked_div(params.period)
        .ok_or_else(step_out_of_range)?;
    let step = now_step
        .checked_add_signed(step_offset)
        .ok_or_else(step_out_of_range)?;
    let step_ends = step
        .checked_add(1)
        .and_then(|next| next.checked_mul(params.period))
        .ok_or_else(step_out_of_range)?;
    let valid_for_seconds = step_ends.saturating_sub(now_seconds);
    let mac = hmac_for(params.algorithm, &params.key, &step.to_be_bytes());
    Ok(TotpCode {
        code: truncate(&mac, params.digits)?,
        valid_for_seconds,
        period: params.period,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 Appendix B: time, then the 8-digit SHA1, SHA256 and SHA512 codes.
    const RFC6238_VECTORS: [(u64, &str, &str, &str); 6] = [
        (59, "94287082", "46119246", "90693936"),
        (1_111_111_109, "07081804", "68084774", "25091201"),
        (1_111_111_111, "14050471", "67062674", "99943326"),
        (1_234_567_890, "89005924", "91819424", "93441116"),
        (2_000_000_000, "69279037", "90698825", "38618901"),
        (20_000_000_000, "65353130", "77737706", "47863826"),
    ];

    /// The RFC 6238 Appendix B seeds (20, 32 and 64 bytes), 8 digits and a 30 second step.
    fn rfc_params() -> Result<(Params, Params, Params)> {
        Ok((
            parse("otpauth://totp/Example:alice@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=30&algorithm=SHA1")?,
            parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA====&digits=8&period=30&algorithm=SHA256")?,
            parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA=&digits=8&period=30&algorithm=SHA512")?,
        ))
    }

    #[test]
    fn rfc6238_appendix_b_vectors_for_three_hashes() -> Result<()> {
        let (sha1, sha256, sha512) = rfc_params()?;
        for (time, expected_sha1, expected_sha256, expected_sha512) in RFC6238_VECTORS {
            assert_eq!(code(&sha1, time)?.code, expected_sha1);
            assert_eq!(code(&sha256, time)?.code, expected_sha256);
            assert_eq!(code(&sha512, time)?.code, expected_sha512);
        }
        Ok(())
    }

    #[test]
    fn one_step_of_drift_is_the_neighbouring_code() -> Result<()> {
        let p = parse("jbsw-y3dp-ehpk-3pxp")?;
        assert_eq!(code_at(&p, 59, 0)?.code, code(&p, 59)?.code);
        assert_eq!(code_at(&p, 59, 1)?.code, code(&p, 89)?.code);
        assert_eq!(code_at(&p, 59, -1)?.code, code(&p, 29)?.code);
        let ahead = code_at(&p, 59, 1)?;
        assert_eq!(ahead.valid_for_seconds, 31);
        assert_eq!(ahead.period, 30);
        assert_eq!(code_at(&p, 59, -1)?.valid_for_seconds, 0);
        assert!(code_at(&p, 10, -1).is_err());
        Ok(())
    }

    #[test]
    fn time_step_boundary_and_drift_behavior() -> Result<()> {
        let p = parse("jbsw-y3dp-ehpk-3pxp")?;
        let at_29 = code(&p, 29)?;
        let at_30 = code(&p, 30)?;
        assert_eq!(at_29.valid_for_seconds, 1);
        assert_eq!(at_30.valid_for_seconds, 30);
        assert_eq!(at_29.period, 30);
        assert_ne!(at_29.code, at_30.code);
        Ok(())
    }

    #[test]
    fn describe_reads_issuer_account_and_kind_without_the_secret() -> Result<()> {
        let issued = describe(
            "otpauth://totp/Example:alice%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example%20Co",
        )?;
        assert_eq!(issued.issuer.as_deref(), Some("Example Co"));
        assert_eq!(issued.account, "alice@example.com");
        assert_eq!(issued.kind, IntakeKind::Totp);

        let labelled = describe("otpauth://totp/Acme:bob?secret=JBSWY3DPEHPK3PXP")?;
        assert_eq!(labelled.issuer.as_deref(), Some("Acme"));
        assert_eq!(labelled.account, "bob");

        let bare = describe("otpauth://totp/alice?secret=JBSWY3DPEHPK3PXP")?;
        assert_eq!(bare.issuer, None);
        assert_eq!(bare.account, "alice");

        let counted = describe("otpauth://hotp/Acme:carol?secret=JBSWY3DPEHPK3PXP&counter=7")?;
        assert_eq!(counted.kind, IntakeKind::Hotp { counter: 7 });
        Ok(())
    }

    #[test]
    fn describe_refuses_what_it_cannot_read() {
        for uri in [
            "JBSWY3DPEHPK3PXP",
            "otpauth://steam/Acme:bob?secret=JBSWY3DPEHPK3PXP",
            "otpauth://totp/Acme:bob",
            "otpauth://totp/Acme:bob?issuer=Acme",
            "otpauth://totp/?secret=JBSWY3DPEHPK3PXP",
            "otpauth://totp/Acme:bob%zz?secret=JBSWY3DPEHPK3PXP",
            "otpauth://totp/Acme:bob%0a?secret=JBSWY3DPEHPK3PXP",
            "otpauth://hotp/Acme:bob?secret=JBSWY3DPEHPK3PXP",
            "otpauth://hotp/Acme:bob?secret=JBSWY3DPEHPK3PXP&counter=x",
        ] {
            assert!(describe(uri).is_err(), "{uri}");
        }
    }

    #[test]
    fn adversarial_seeds_and_uris_are_refused() {
        assert!(parse("").is_err());
        assert!(parse("   ").is_err());
        assert!(parse("0189INVALID").is_err());
        assert!(parse("otpauth://hotp/Test?secret=JBSWY3DPEHPK3PXP&counter=1").is_err());
        assert!(parse("otpauth://totp/Test").is_err());
        assert!(parse("otpauth://totp/Test?digits=6").is_err());
        assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&digits=5").is_err());
        assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&digits=9").is_err());
        assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&period=0").is_err());
        assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&period=3601").is_err());
        assert!(parse("otpauth://totp/Test?secret=JBSWY3DPEHPK3PXP&algorithm=MD5").is_err());
        let oversized = "A".repeat(MAX_SEED_BYTES + 1);
        assert!(parse(&oversized).is_err());
    }
}
