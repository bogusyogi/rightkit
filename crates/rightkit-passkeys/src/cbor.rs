//! The few CBOR shapes a passkey authenticator emits, written by hand in the shortest (canonical, CTAP2)
//! form: definite lengths, shortest integer heads, map keys in length-first bytewise order (the caller
//! writes them in that order).

#![forbid(unsafe_code)]

const MAJOR_UINT: u8 = 0;
const MAJOR_NINT: u8 = 1;
const MAJOR_BSTR: u8 = 2;
const MAJOR_TSTR: u8 = 3;
const MAJOR_MAP: u8 = 5;

fn head(out: &mut Vec<u8>, major: u8, value: u64) {
    let m = major << 5;
    if value < 24 {
        out.push(m | value as u8);
    } else if value <= 0xff {
        out.push(m | 24);
        out.push(value as u8);
    } else if value <= 0xffff {
        out.push(m | 25);
        out.extend_from_slice(&(value as u16).to_be_bytes());
    } else if value <= 0xffff_ffff {
        out.push(m | 26);
        out.extend_from_slice(&(value as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// An integer: major 0 for `v >= 0`, major 1 carrying `-1 - v` otherwise.
pub(crate) fn int(out: &mut Vec<u8>, v: i64) {
    if v >= 0 {
        head(out, MAJOR_UINT, v as u64);
    } else {
        head(out, MAJOR_NINT, (-1 - v) as u64);
    }
}

pub(crate) fn bstr(out: &mut Vec<u8>, bytes: &[u8]) {
    head(out, MAJOR_BSTR, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

pub(crate) fn tstr(out: &mut Vec<u8>, text: &str) {
    head(out, MAJOR_TSTR, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

pub(crate) fn map_header(out: &mut Vec<u8>, pairs: u64) {
    head(out, MAJOR_MAP, pairs);
}

/// COSE_Key for an EC2 P-256 ES256 public key, RFC 9052 section 7 / RFC 9053 section 2.1, in CTAP2
/// canonical order: `{1: 2, 3: -7, -1: 1, -2: x, -3: y}`.
pub(crate) fn cose_es256_public_key(x: &[u8; 32], y: &[u8; 32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(77);
    map_header(&mut out, 5);
    int(&mut out, 1); // kty
    int(&mut out, 2); // EC2
    int(&mut out, 3); // alg
    int(&mut out, -7); // ES256
    int(&mut out, -1); // crv
    int(&mut out, 1); // P-256
    int(&mut out, -2); // x
    bstr(&mut out, x);
    int(&mut out, -3); // y
    bstr(&mut out, y);
    out
}
