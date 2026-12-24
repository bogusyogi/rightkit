//! Minimal standard base64 for moving binary clipboard payloads across the JSON IPC boundary.

const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHA[(n >> 18) as usize & 63] as char);
        out.push(ALPHA[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHA[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHA[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Canonical standard base64 only (RFC 4648 section 4): full groups of four, `=` padding at the end,
/// zero pad bits, no whitespace. Anything else is `None`.
pub fn decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let pad = bytes.iter().rev().take_while(|c| **c == b'=').count();
    if bytes.len() & 3 != 0 || pad > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in &bytes[..bytes.len() - pad] {
        let v = ALPHA.iter().position(|a| *a == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (acc == 0).then_some(out)
}

/// The bytes behind the base64 text in `reply[key]`, or the caller's sentence for what is wrong.
pub fn field(
    reply: &serde_json::Value,
    key: &str,
    missing: &str,
    invalid: &str,
) -> Result<Vec<u8>, String> {
    decode(reply[key].as_str().ok_or(missing)?).ok_or_else(|| invalid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_missing_or_invalid_in_the_callers_words() {
        let reply = serde_json::json!({ "good": "aGk=", "bad": "!", "number": 1 });
        assert_eq!(field(&reply, "good", "m", "i"), Ok(b"hi".to_vec()));
        assert_eq!(field(&reply, "number", "m", "i"), Err("m".to_string()));
        assert_eq!(field(&reply, "bad", "m", "i"), Err("i".to_string()));
    }

    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"\x00\xff\x10binary"] {
            assert_eq!(decode(&encode(data)).unwrap(), data);
        }
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        assert!(decode("not base64!").is_none());
    }

    #[test]
    fn rfc4648_vectors_round_trip() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(encode(plain.as_bytes()), coded);
            assert_eq!(decode(coded).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn non_canonical_input_is_refused() {
        for bad in [
            "Zg",       // padding missing
            "Zg=",      // group too short
            "Zm9v=",    // stray padding
            "Zg===",    // too much padding
            "Z===",     // one data character
            "====",     // no data
            "Zg==Zm9v", // data after padding
            "Zg=a",     // data after padding, same group
            "Zh==",     // non-zero pad bits
            "Zm9=",     // non-zero pad bits
            "Zm9v\n",   // whitespace
            "Zm 9",     // whitespace
            "Zm-_",     // URL alphabet
        ] {
            assert!(decode(bad).is_none(), "{bad:?} must be refused");
        }
    }
}
