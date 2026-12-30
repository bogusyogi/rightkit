//! RFC 6238 authenticator codes: HMAC-SHA-1, 6 digits, 30-second steps.

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

pub const STEP_S: u64 = 30;
/// Steps of clock drift accepted either side.
pub const WINDOW: u64 = 1;

/// Decode a base32 seed of 16 to 64 bytes.
pub(crate) fn decode_seed(seed: &str) -> Option<Vec<u8>> {
    let cleaned = seed.trim_end_matches('=').to_ascii_uppercase();
    let bytes = BASE32_NOPAD.decode(cleaned.as_bytes()).ok()?;
    (16..=64).contains(&bytes.len()).then_some(bytes)
}

/// The six-digit code of `key` at time step `step`.
pub fn totp_code(key: &[u8], step: u64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).ok()?;
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest.last()? & 0x0f);
    let word = digest.get(offset..offset.checked_add(4)?)?;
    let value = u32::from_be_bytes(word.try_into().ok()?) & 0x7fff_ffff;
    Some(format!("{:06}", value % 1_000_000))
}

/// The step `code` is valid for around `now_s`, if any.
pub(crate) fn matching_step(key: &[u8], code: &str, now_s: u64) -> Option<u64> {
    let current = now_s / STEP_S;
    (current.saturating_sub(WINDOW)..=current.saturating_add(WINDOW)).find(|&step| {
        totp_code(key, step).is_some_and(|expected| {
            expected.len() == code.len()
                && expected
                    .bytes()
                    .zip(code.bytes())
                    .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                    == 0
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B, SHA-1 rows, last six digits.
    #[test]
    fn matches_the_rfc_vectors() {
        let key = b"12345678901234567890";
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
        ] {
            assert_eq!(totp_code(key, time / STEP_S).as_deref(), Some(code));
            assert_eq!(matching_step(key, code, time + 30), Some(time / STEP_S));
            assert_eq!(matching_step(key, code, time + 90), None);
        }
    }
}
