//! One-time codes (RFC 6238 TOTP: HMAC-SHA1, HMAC-SHA256, HMAC-SHA512) from an item's `totp_seed`
//! (or fallback `totp`) secret field. Accepts a raw RFC 4648 base32 secret or an `otpauth://totp/...`
//! URI (`secret`, `digits`, `period`, `algorithm`). All key bytes and HMAC pads are zeroed on drop.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use sha1::{Digest as _, Sha1};
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

const DEFAULT_DIGITS: u32 = 6;
const DEFAULT_PERIOD: u64 = 30;
const MAX_PERIOD: u64 = 3600;
const MAX_SEED_BYTES: usize = 1024;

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

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "totp seed",
        reason,
    }
}

/// RFC 4648 base32, case-insensitive; spaces, hyphens and `=` padding are ignored.
fn base32_decode(text: &str) -> Result<Zeroizing<Vec<u8>>> {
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

/// Parse a raw base32 seed or an `otpauth://totp/...` URI. Seeds over 1 KiB are refused.
pub fn parse(seed: &str) -> Result<Params> {
    if seed.len() > MAX_SEED_BYTES {
        return Err(bad("seed exceeds maximum length"));
    }
    let trimmed = seed.trim();
    let is_uri = trimmed
        .get(..10)
        .is_some_and(|head| head.eq_ignore_ascii_case("otpauth://"));
    if !is_uri {
        return Ok(Params {
            key: base32_decode(trimmed)?,
            digits: DEFAULT_DIGITS,
            period: DEFAULT_PERIOD,
            algorithm: Algorithm::Sha1,
        });
    }
    let is_totp = trimmed
        .get(..15)
        .is_some_and(|head| head.eq_ignore_ascii_case("otpauth://totp/"));
    if !is_totp {
        return Err(bad("only otpauth://totp/ URIs are supported"));
    }
    let query = trimmed
        .split_once('?')
        .map(|(_, q)| q)
        .ok_or_else(|| bad("missing query parameters"))?;
    let mut secret: Option<&str> = None;
    let mut digits = DEFAULT_DIGITS;
    let mut period = DEFAULT_PERIOD;
    let mut algorithm = Algorithm::Sha1;
    for pair in query.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "secret" => secret = Some(value),
            "digits" => {
                digits = value.parse().map_err(|_| bad("invalid digits parameter"))?;
            }
            "period" => {
                period = value.parse().map_err(|_| bad("invalid period parameter"))?;
            }
            "algorithm" => {
                algorithm = if value.eq_ignore_ascii_case("sha1") {
                    Algorithm::Sha1
                } else if value.eq_ignore_ascii_case("sha256") {
                    Algorithm::Sha256
                } else if value.eq_ignore_ascii_case("sha512") {
                    Algorithm::Sha512
                } else {
                    return Err(bad("unsupported algorithm"));
                };
            }
            _ => {}
        }
    }
    if !(6..=8).contains(&digits) || period == 0 || period > MAX_PERIOD {
        return Err(bad("digits or period out of range"));
    }
    let raw_secret = secret.ok_or_else(|| bad("missing secret parameter"))?;
    Ok(Params {
        key: base32_decode(raw_secret)?,
        digits,
        period,
        algorithm,
    })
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

/// Generate the TOTP code for `now_seconds`.
pub fn code(params: &Params, now_seconds: u64) -> Result<TotpCode> {
    let counter = now_seconds / params.period;
    let valid_for_seconds = params.period - (now_seconds % params.period);
    let msg = counter.to_be_bytes();
    let mac = match params.algorithm {
        Algorithm::Sha1 => hmac_with::<Sha1, 64>(&params.key, &msg),
        Algorithm::Sha256 => hmac_with::<Sha256, 64>(&params.key, &msg),
        Algorithm::Sha512 => hmac_with::<Sha512, 128>(&params.key, &msg),
    };
    let offset = usize::from(mac.last().copied().unwrap_or(0) & 0x0f);
    let window: [u8; 4] = mac
        .get(offset..offset + 4)
        .and_then(|w| w.try_into().ok())
        .ok_or(Error::Format("totp mac"))?;
    let truncated = u32::from_be_bytes(window) & 0x7fff_ffff;
    let modulus = 10u32.pow(params.digits);
    let width = params.digits as usize;
    Ok(TotpCode {
        code: format!("{:0width$}", truncated % modulus),
        valid_for_seconds,
        period: params.period,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B test vectors (8 digits, period 30s):
    // SHA1 seed   "12345678901234567890" (20 bytes)
    // SHA256 seed "12345678901234567890123456789012" (32 bytes)
    // SHA512 seed "1234567890123456789012345678901234567890123456789012345678901234" (64 bytes)
    #[test]
    fn rfc6238_sha1_sha256_sha512_vectors() {
        let sha1 = parse("otpauth://totp/Example:alice@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=30&algorithm=SHA1").ok();
        let sha256 = parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA====&digits=8&period=30&algorithm=SHA256").ok();
        let sha512 = parse("otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA=&digits=8&period=30&algorithm=SHA512").ok();
        assert!(sha1.is_some() && sha256.is_some() && sha512.is_some());
        if let (Some(p1), Some(p256), Some(p512)) = (sha1, sha256, sha512) {
            assert_eq!(code(&p1, 59).ok().map(|c| c.code), Some("94287082".into()));
            assert_eq!(
                code(&p1, 1_111_111_109).ok().map(|c| c.code),
                Some("07081804".into())
            );
            assert_eq!(
                code(&p256, 59).ok().map(|c| c.code),
                Some("46119246".into())
            );
            assert_eq!(
                code(&p256, 1_111_111_109).ok().map(|c| c.code),
                Some("68084774".into())
            );
            assert_eq!(
                code(&p512, 59).ok().map(|c| c.code),
                Some("90693936".into())
            );
            assert_eq!(
                code(&p512, 1_111_111_109).ok().map(|c| c.code),
                Some("25091201".into())
            );
        }
    }

    #[test]
    fn time_step_boundary_and_drift_behavior() {
        let p = parse("jbsw-y3dp-ehpk-3pxp").ok();
        assert!(p.is_some());
        if let Some(p) = p {
            let at_29 = code(&p, 29).ok();
            let at_30 = code(&p, 30).ok();
            assert!(at_29.is_some() && at_30.is_some());
            if let (Some(a), Some(b)) = (at_29, at_30) {
                assert_eq!(a.valid_for_seconds, 1);
                assert_eq!(b.valid_for_seconds, 30);
                assert_eq!(a.period, 30);
                assert_ne!(a.code, b.code);
            }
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
