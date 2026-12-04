//! One-time codes (RFC 6238, HMAC-SHA1) from an item's `totp_seed` secret. The vault stores the seed; it has no code
//! generator, so the boundary does the arithmetic here. The seed is a base32 string or an `otpauth://` URI (`secret`,
//! `digits`, `period`; `algorithm` must be absent or SHA1). The decoded key and every HMAC pad are zeroed after use.
#![deny(unsafe_code)]

use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

use crate::error::{CoreError, Result};

const BLOCK: usize = 64;
const DEFAULT_DIGITS: u32 = 6;
const DEFAULT_PERIOD: u64 = 30;
const MAX_PERIOD: u64 = 3600;
const MAX_SEED_BYTES: usize = 1024;

/// The secret field the vault keeps a seed under.
pub const SEED_FIELD: &str = "totp_seed";

pub struct Params {
    key: Zeroizing<Vec<u8>>,
    digits: u32,
    period: u64,
}

fn bad() -> CoreError {
    CoreError::invalid("The one-time code seed is not readable.")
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
            _ => return Err(bad()),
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
        return Err(bad());
    }
    Ok(out)
}

/// Read a seed. Bounded: a seed over 1 KiB is refused.
pub fn parse(seed: &str) -> Result<Params> {
    if seed.len() > MAX_SEED_BYTES {
        return Err(bad());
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
        });
    }
    let query = trimmed.split_once('?').map(|(_, q)| q).ok_or_else(bad)?;
    let (mut secret, mut digits, mut period) = (None, DEFAULT_DIGITS, DEFAULT_PERIOD);
    for pair in query.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "secret" => secret = Some(value),
            "digits" => digits = value.parse().map_err(|_| bad())?,
            "period" => period = value.parse().map_err(|_| bad())?,
            "algorithm" if !value.eq_ignore_ascii_case("sha1") => {
                return Err(CoreError::invalid(
                    "Only SHA1 one-time codes are supported.",
                ))
            }
            _ => {}
        }
    }
    if !(6..=8).contains(&digits) || period == 0 || period > MAX_PERIOD {
        return Err(bad());
    }
    Ok(Params {
        key: base32_decode(secret.ok_or_else(bad)?)?,
        digits,
        period,
    })
}

/// HMAC-SHA1 (RFC 2104), written out so the pads can be zeroed.
fn hmac_sha1(key: &[u8], message: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut block = Zeroizing::new([0u8; BLOCK]);
    if key.len() > BLOCK {
        let mut hasher = Sha1::new();
        hasher.update(key);
        let digest = hasher.finalize();
        let bytes: &[u8] = digest.as_ref();
        for (slot, byte) in block.iter_mut().zip(bytes) {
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
    let mut inner = Sha1::new();
    inner.update(ipad.as_slice());
    inner.update(message);
    let inner_digest = inner.finalize();
    let inner_bytes: &[u8] = inner_digest.as_ref();
    let mut outer = Sha1::new();
    outer.update(opad.as_slice());
    outer.update(inner_bytes);
    let outer_digest = outer.finalize();
    let outer_bytes: &[u8] = outer_digest.as_ref();
    Zeroizing::new(outer_bytes.to_vec())
}

/// The code for the time step holding `now_seconds`, and the seconds it stays valid.
pub fn code(params: &Params, now_seconds: u64) -> Result<(String, u64)> {
    let counter = now_seconds / params.period;
    let valid_for = params.period - (now_seconds % params.period);
    let mac = hmac_sha1(&params.key, &counter.to_be_bytes());
    let offset = usize::from(mac.last().copied().unwrap_or(0) & 0x0f);
    let window: [u8; 4] = mac
        .get(offset..offset + 4)
        .and_then(|w| w.try_into().ok())
        .ok_or_else(CoreError::internal)?;
    let truncated = u32::from_be_bytes(window) & 0x7fff_ffff;
    let modulus = 10u32.pow(params.digits);
    let digits = params.digits as usize;
    Ok((format!("{:0digits$}", truncated % modulus), valid_for))
}
