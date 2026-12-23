//! A small, bounded CBOR reader and writer for the CTAP2 requests and responses a platform plugin authenticator
//! carries.
//!
//! The reader is for hostile input. It refuses indefinite lengths, tags, nesting deeper than [`MAX_DEPTH`], more
//! than [`MAX_ITEMS`] items and any length that does not fit in the bytes left, and it never allocates from a
//! length it has not checked against the input. The writer only emits definite, shortest-form heads.

#![forbid(unsafe_code)]

/// Deepest nesting accepted. A CTAP2 request nests at most map -> array -> map -> map.
pub const MAX_DEPTH: usize = 8;
/// Most items (every key, value and element counts) in one document.
pub const MAX_ITEMS: usize = 4096;

/// One decoded CBOR data item. Only the shapes a CTAP2 request uses are kept; floats and unassigned simple values
/// are consumed and reduced to [`Value::Other`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Major type 0, or major type 1 as a negative number. Values outside `i64` are refused.
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Bool(bool),
    Null,
    /// A float or an unassigned simple value: consumed, never interpreted.
    Other,
}

/// Why a document was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CborError {
    Truncated,
    TooDeep,
    TooLarge,
    Indefinite,
    Tag,
    OutOfRange,
    BadText,
    Trailing,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    items: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], CborError> {
        let end = self.pos.checked_add(n).ok_or(CborError::Truncated)?;
        let slice = self.data.get(self.pos..end).ok_or(CborError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, CborError> {
        let slice = self.take(1)?;
        slice.first().copied().ok_or(CborError::Truncated)
    }

    fn uint(&mut self, width: usize) -> Result<u64, CborError> {
        let mut value = 0u64;
        for b in self.take(width)? {
            value = (value << 8) | u64::from(*b);
        }
        Ok(value)
    }

    /// The argument of a head whose additional-information value is `ai`.
    fn argument(&mut self, ai: u8) -> Result<u64, CborError> {
        match ai {
            0..=23 => Ok(u64::from(ai)),
            24 => self.uint(1),
            25 => self.uint(2),
            26 => self.uint(4),
            27 => self.uint(8),
            // 28..=30 are reserved, 31 is the indefinite-length marker.
            _ => Err(CborError::Indefinite),
        }
    }

    fn length(&mut self, ai: u8) -> Result<usize, CborError> {
        let n = self.argument(ai)?;
        usize::try_from(n).map_err(|_| CborError::TooLarge)
    }

    fn value(&mut self, depth: usize) -> Result<Value, CborError> {
        if depth > MAX_DEPTH {
            return Err(CborError::TooDeep);
        }
        self.items += 1;
        if self.items > MAX_ITEMS {
            return Err(CborError::TooLarge);
        }
        let head = self.byte()?;
        let (major, ai) = (head >> 5, head & 0x1f);
        match major {
            0 => {
                let n = self.argument(ai)?;
                Ok(Value::Int(
                    i64::try_from(n).map_err(|_| CborError::OutOfRange)?,
                ))
            }
            1 => {
                let n = self.argument(ai)?;
                let n = i64::try_from(n).map_err(|_| CborError::OutOfRange)?;
                // -1 - n cannot overflow for n in 0..=i64::MAX.
                Ok(Value::Int(-1 - n))
            }
            2 => {
                let len = self.length(ai)?;
                Ok(Value::Bytes(self.take(len)?.to_vec()))
            }
            3 => {
                let len = self.length(ai)?;
                let text = core::str::from_utf8(self.take(len)?).map_err(|_| CborError::BadText)?;
                Ok(Value::Text(text.to_string()))
            }
            4 => {
                let count = self.length(ai)?;
                // Every element is at least one byte: a count above the bytes left is a lie.
                if count > self.remaining() {
                    return Err(CborError::Truncated);
                }
                let mut out = Vec::new();
                for _ in 0..count {
                    out.push(self.value(depth + 1)?);
                }
                Ok(Value::Array(out))
            }
            5 => {
                let count = self.length(ai)?;
                // Every pair is at least two bytes.
                if count > self.remaining() / 2 {
                    return Err(CborError::Truncated);
                }
                let mut out = Vec::new();
                for _ in 0..count {
                    let key = self.value(depth + 1)?;
                    let val = self.value(depth + 1)?;
                    out.push((key, val));
                }
                Ok(Value::Map(out))
            }
            6 => Err(CborError::Tag),
            _ => match ai {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                24 => {
                    self.take(1)?;
                    Ok(Value::Other)
                }
                25 => {
                    self.take(2)?;
                    Ok(Value::Other)
                }
                26 => {
                    self.take(4)?;
                    Ok(Value::Other)
                }
                27 => {
                    self.take(8)?;
                    Ok(Value::Other)
                }
                31 => Err(CborError::Indefinite),
                _ => Ok(Value::Other),
            },
        }
    }
}

/// Decodes exactly one value that spans all of `data`.
pub fn decode(data: &[u8]) -> Result<Value, CborError> {
    let mut reader = Reader {
        data,
        pos: 0,
        items: 0,
    };
    let value = reader.value(0)?;
    if reader.remaining() != 0 {
        return Err(CborError::Trailing);
    }
    Ok(value)
}

impl Value {
    pub fn as_map(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Map(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The value under integer key `key` of a map. `Err` if the value is not a map or the key appears twice: a
    /// request that says two things is refused, not resolved by taking the first or the last.
    pub fn int_keyed(&self, key: i64) -> Result<Option<&Value>, CborError> {
        let entries = self.as_map().ok_or(CborError::OutOfRange)?;
        let mut found = None;
        for (k, v) in entries {
            if k.as_int() == Some(key) {
                if found.is_some() {
                    return Err(CborError::OutOfRange);
                }
                found = Some(v);
            }
        }
        Ok(found)
    }

    /// The value under text key `key` of a map, with the same duplicate rule as [`Value::int_keyed`].
    pub fn text_keyed(&self, key: &str) -> Result<Option<&Value>, CborError> {
        let entries = self.as_map().ok_or(CborError::OutOfRange)?;
        let mut found = None;
        for (k, v) in entries {
            if k.as_text() == Some(key) {
                if found.is_some() {
                    return Err(CborError::OutOfRange);
                }
                found = Some(v);
            }
        }
        Ok(found)
    }
}

// --- writer -------------------------------------------------------------------------------------------------

fn head(out: &mut Vec<u8>, major: u8, n: u64) {
    let m = major << 5;
    if n < 24 {
        out.push(m | n as u8);
    } else if n <= 0xff {
        out.push(m | 24);
        out.push(n as u8);
    } else if n <= 0xffff {
        out.push(m | 25);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else if n <= 0xffff_ffff {
        out.push(m | 26);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&n.to_be_bytes());
    }
}

/// An unsigned integer in shortest form.
pub fn uint(out: &mut Vec<u8>, n: u64) {
    head(out, 0, n);
}

/// A signed integer in shortest form: major 0 for `n >= 0`, major 1 carrying `-1 - n` otherwise.
pub fn int(out: &mut Vec<u8>, n: i64) {
    if n >= 0 {
        head(out, 0, n.unsigned_abs());
    } else {
        // -1 - n, computed without overflow for every negative i64.
        head(out, 1, n.unsigned_abs() - 1);
    }
}

/// A byte string with a definite length.
pub fn bstr(out: &mut Vec<u8>, bytes: &[u8]) {
    head(out, 2, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A text string with a definite length.
pub fn tstr(out: &mut Vec<u8>, text: &str) {
    head(out, 3, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// The head of an array of `count` elements; the caller writes the elements.
pub fn array_header(out: &mut Vec<u8>, count: usize) {
    head(out, 4, count as u64);
}

/// The head of a map of `pairs` key-value pairs; the caller writes the keys and values in canonical order.
pub fn map_header(out: &mut Vec<u8>, pairs: usize) {
    head(out, 5, pairs as u64);
}

/// A boolean simple value.
pub fn boolean(out: &mut Vec<u8>, value: bool) {
    out.push(if value { 0xf5 } else { 0xf4 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(bytes: &[u8]) -> Option<Value> {
        decode(bytes).ok()
    }

    #[test]
    fn round_trips_a_ctap_shaped_map() {
        let mut out = Vec::new();
        map_header(&mut out, 2);
        uint(&mut out, 1);
        bstr(&mut out, &[7u8; 32]);
        uint(&mut out, 2);
        tstr(&mut out, "example.com");
        let value = parsed(&out);
        assert_eq!(
            value
                .as_ref()
                .and_then(|v| v.int_keyed(2).ok().flatten())
                .and_then(Value::as_text),
            Some("example.com")
        );
    }

    #[test]
    fn refuses_hostile_shapes() {
        // Indefinite-length array.
        assert_eq!(decode(&[0x9f, 0xff]), Err(CborError::Indefinite));
        // A tag.
        assert_eq!(decode(&[0xc1, 0x00]), Err(CborError::Tag));
        // A byte string claiming 4 GiB.
        assert!(decode(&[0x5a, 0xff, 0xff, 0xff, 0xff, 0x00]).is_err());
        // An array claiming 2^32 elements in 5 bytes.
        assert!(decode(&[0x9a, 0xff, 0xff, 0xff, 0xff]).is_err());
        // Trailing bytes.
        assert_eq!(decode(&[0x00, 0x00]), Err(CborError::Trailing));
        // Deep nesting.
        assert_eq!(decode(&[0x81; 64]), Err(CborError::TooDeep));
    }

    #[test]
    fn a_repeated_key_is_refused_not_resolved() {
        let twice = [0xa2, 0x01, 0x00, 0x01, 0x01];
        let value = parsed(&twice);
        assert!(value.as_ref().is_some_and(|v| v.int_keyed(1).is_err()));
        assert!(value.as_ref().is_some_and(|v| v.int_keyed(9) == Ok(None)));
    }

    #[test]
    fn negative_integers() {
        let mut out = Vec::new();
        int(&mut out, -7);
        assert_eq!(out, [0x26]);
        assert_eq!(decode(&out), Ok(Value::Int(-7)));
        let mut min = Vec::new();
        int(&mut min, i64::MIN);
        assert_eq!(decode(&min), Ok(Value::Int(i64::MIN)));
        // 2^63 as a negative integer argument is below i64::MIN: refused.
        assert_eq!(
            decode(&[0x3b, 0x80, 0, 0, 0, 0, 0, 0, 0]),
            Err(CborError::OutOfRange)
        );
    }

    #[test]
    fn heads_are_shortest_form() {
        let mut out = Vec::new();
        uint(&mut out, 23);
        uint(&mut out, 24);
        uint(&mut out, 256);
        assert_eq!(out, [0x17, 0x18, 0x18, 0x19, 0x01, 0x00]);
        let mut flags = Vec::new();
        boolean(&mut flags, true);
        boolean(&mut flags, false);
        assert_eq!(flags, [0xf5, 0xf4]);
    }
}
