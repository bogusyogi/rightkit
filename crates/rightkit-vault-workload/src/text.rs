//! Small helpers: lower-case hex, SHA-256, randomness, a constant-time comparison, name checks and the canonical
//! length-prefixed encoding the signatures and key derivations are computed over.
use sha2::{Digest, Sha256};

/// Lower-case hex.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
    out
}

/// Lower-case hex only: `from_str_radix` alone would also take upper case and a leading `+`.
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let lower = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !lower || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect()
}

/// Hex of exactly `N` bytes.
pub fn hex_array<const N: usize>(text: &str) -> Option<[u8; N]> {
    hex_decode(text).and_then(|bytes| <[u8; N]>::try_from(bytes).ok())
}

/// `N` random bytes from the system source.
pub fn random_array<const N: usize>() -> Result<[u8; N], &'static str> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| "the system random source failed")?;
    Ok(out)
}

/// SHA-256.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// A comparison that does not stop at the first differing byte. Lengths are public.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// A name the agent module accepts as an identifier: `[A-Za-z0-9._:-]`, 1 to `max` characters.
pub fn is_ident(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

/// A name for people: printable ASCII letters, digits, space and `. _ : @ -`, 1 to `max` characters, no edge space.
/// Narrow on purpose: the agent module strips control and invisible characters from the names it stores, and a name
/// that changed in storage could no longer be found again.
pub fn is_display_name(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text == text.trim()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | ':' | '@' | '-'))
}

/// `id` as `prefix` then `bytes` random bytes in hex.
pub fn random_id(prefix: &str, bytes: usize) -> Result<String, &'static str> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|_| "the system random source failed")?;
    Ok(format!("{prefix}{}", hex_encode(&buffer)))
}

/// The host and path of `https://<host>/<path>`: a name with a dot, no port, login, query or fragment.
pub fn https_parts(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host_ok = host.contains('.')
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    let path_ok = path.len() <= 256
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'~'));
    (host_ok && path_ok).then_some((host, path))
}

/// A domain label, then length-prefixed fields (8-byte big-endian length), `u64` as 8 bytes big-endian.
pub struct Enc(Vec<u8>);

impl Enc {
    pub fn new(domain: &str) -> Enc {
        let mut e = Enc(Vec::new());
        e.str(domain);
        e
    }

    pub fn bytes(&mut self, field: &[u8]) {
        self.0
            .extend_from_slice(&u64::try_from(field.len()).unwrap_or(u64::MAX).to_be_bytes());
        self.0.extend_from_slice(field);
    }

    pub fn str(&mut self, field: &str) {
        self.bytes(field.as_bytes());
    }

    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_refuses_upper_case() {
        let bytes = [0u8, 1, 0xab, 0xff];
        let text = hex_encode(&bytes);
        assert_eq!(text, "0001abff");
        assert_eq!(hex_decode(&text), Some(bytes.to_vec()));
        assert_eq!(hex_decode("ABCD"), None);
        assert_eq!(hex_decode("abc"), None);
        assert_eq!(hex_array::<2>("0001"), Some([0u8, 1]));
        assert_eq!(hex_array::<3>("0001"), None);
    }

    #[test]
    fn names_are_checked() {
        assert!(is_ident("github.main", 64));
        assert!(!is_ident("a b", 64));
        assert!(!is_ident("", 64));
        assert!(is_display_name("Build agent 01", 80));
        assert!(!is_display_name(" padded", 80));
        assert!(!is_display_name("tab\there", 80));
        assert!(!is_display_name("caf\u{e9}", 80));
    }

    #[test]
    fn only_a_plain_https_address_is_taken() {
        assert_eq!(
            https_parts("https://a.example/b/c"),
            Some(("a.example", "b/c"))
        );
        assert_eq!(https_parts("https://a.example"), Some(("a.example", "")));
        for bad in [
            "http://a.example/b",
            "https://localhost/b",
            "https://a.example:8443/b",
            "https://me@a.example/b",
            "https://a.example/b?c=d",
            "https://a.example/b#c",
            "https://A.example/b",
        ] {
            assert_eq!(https_parts(bad), None, "{bad}");
        }
    }

    #[test]
    fn comparison_checks_length_and_content() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}
