//! The SSH wire primitives of RFC 4251 section 5 that the agent protocol uses: byte, uint32, string, boolean and
//! mpint. Every read is bounds-checked and answers `None` rather than panicking; every write records an overflow
//! instead of truncating a length.

/// A forward-only reader over one message body.
pub(crate) struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Reader { buf }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        let (&b, rest) = self.buf.split_first()?;
        self.buf = rest;
        Some(b)
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.buf.split_at_checked(4)?;
        let arr: [u8; 4] = head.try_into().ok()?;
        self.buf = rest;
        Some(u32::from_be_bytes(arr))
    }

    /// A length-prefixed string. The length is checked against what is left before anything is taken.
    pub(crate) fn string(&mut self) -> Option<&'a [u8]> {
        let n = usize::try_from(self.u32()?).ok()?;
        let (head, rest) = self.buf.split_at_checked(n)?;
        self.buf = rest;
        Some(head)
    }

    pub(crate) fn boolean(&mut self) -> Option<bool> {
        Some(self.u8()? != 0)
    }
}

/// A message under construction. `finish` answers `None` if any length did not fit a uint32.
pub(crate) struct Out {
    buf: Vec<u8>,
    ok: bool,
}

impl Out {
    pub(crate) fn new() -> Self {
        Out {
            buf: Vec::new(),
            ok: true,
        }
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub(crate) fn string(&mut self, s: &[u8]) {
        match u32::try_from(s.len()) {
            Ok(n) => {
                self.u32(n);
                self.buf.extend_from_slice(s);
            }
            Err(_) => self.ok = false,
        }
    }

    /// An unsigned big-endian integer as an SSH mpint: leading zeros dropped, a zero byte added when the top bit
    /// is set, zero as the empty string.
    pub(crate) fn mpint(&mut self, big_endian: &[u8]) {
        let start = big_endian
            .iter()
            .position(|b| *b != 0)
            .unwrap_or(big_endian.len());
        let trimmed = big_endian.get(start..).unwrap_or(&[]);
        match trimmed.first() {
            None => self.string(&[]),
            Some(first) if first & 0x80 != 0 => {
                let mut padded = Vec::with_capacity(trimmed.len().saturating_add(1));
                padded.push(0);
                padded.extend_from_slice(trimmed);
                self.string(&padded);
            }
            Some(_) => self.string(trimmed),
        }
    }

    pub(crate) fn finish(self) -> Option<Vec<u8>> {
        if self.ok {
            Some(self.buf)
        } else {
            None
        }
    }
}

/// An SSH mpint as a fixed 32-byte big-endian value. A negative, zero or wider-than-256-bit value is refused:
/// none is a valid ECDSA P-256 signature component.
pub(crate) fn mpint_to_32(m: &[u8]) -> Option<[u8; 32]> {
    if m.first().is_some_and(|b| b & 0x80 != 0) {
        return None;
    }
    let start = m.iter().position(|b| *b != 0)?;
    let trimmed = m.get(start..)?;
    if trimmed.len() > 32 {
        return None;
    }
    let mut out = [0u8; 32];
    let offset = 32usize.checked_sub(trimmed.len())?;
    out.get_mut(offset..)?.copy_from_slice(trimmed);
    Some(out)
}

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 without padding, the form `SHA256:` fingerprints use.
pub(crate) fn base64_nopad(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().saturating_mul(4) / 3 + 4);
    for chunk in data.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        let emitted = chunk.len().saturating_add(1);
        for i in 0..emitted {
            let shift = 18u32.saturating_sub(6 * u32::try_from(i).unwrap_or(0));
            let idx = usize::try_from((n >> shift) & 63).unwrap_or(0);
            s.push(char::from(TABLE.get(idx).copied().unwrap_or(b'=')));
        }
    }
    s
}

/// Standard base64 with `=` padding: the form an armored SSH signature uses.
pub(crate) fn base64_padded(data: &[u8]) -> String {
    let mut s = base64_nopad(data);
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    s
}

/// Standard base64, padded or not, canonical only: a character outside the alphabet, more than two `=`, a length
/// that no encoder produces and non-zero trailing bits all answer `None`.
pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let trimmed = text.trim_end_matches('=');
    if text.len().saturating_sub(trimmed.len()) > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for b in trimmed.bytes() {
        let value = TABLE.iter().position(|t| *t == b)?;
        acc = ((acc << 6) | u32::try_from(value).ok()?) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    if bits >= 6 || acc & ((1u32 << bits) - 1) != 0 {
        return None;
    }
    Some(out)
}
