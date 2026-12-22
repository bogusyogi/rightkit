//! Secret references: `<scheme>://[collection/]item/field`.

use std::fmt;

/// Longest accepted reference text, in bytes.
pub const MAX_REFERENCE_BYTES: usize = 512;

/// A reference to one field of one vault item. It names a secret but holds none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub collection: Option<String>,
    pub item: String,
    pub field: String,
}

/// Why a reference text was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceError {
    TooLong,
    WrongScheme,
    ControlCharacter,
    Segments,
    EmptySegment,
    BadEscape,
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLong => "reference is longer than 512 bytes",
            Self::WrongScheme => "reference does not start with the expected scheme",
            Self::ControlCharacter => "reference contains a control character",
            Self::Segments => "reference needs two or three path segments",
            Self::EmptySegment => "reference contains an empty segment",
            Self::BadEscape => "reference contains a bad percent escape or invalid UTF-8",
        };
        f.write_str(text)
    }
}

impl std::error::Error for ReferenceError {}

impl Reference {
    /// Parses `<scheme>://[collection/]item/field`. Segments are percent-decoded.
    pub fn parse(text: &str, scheme: &str) -> Result<Self, ReferenceError> {
        if text.len() > MAX_REFERENCE_BYTES {
            return Err(ReferenceError::TooLong);
        }
        if text.chars().any(char::is_control) {
            return Err(ReferenceError::ControlCharacter);
        }
        if scheme.is_empty() {
            return Err(ReferenceError::WrongScheme);
        }
        let prefix = format!("{scheme}://");
        let rest = text
            .strip_prefix(prefix.as_str())
            .ok_or(ReferenceError::WrongScheme)?;
        let raw: Vec<&str> = rest.split('/').collect();
        if !(2..=3).contains(&raw.len()) {
            return Err(ReferenceError::Segments);
        }
        let mut decoded = Vec::with_capacity(raw.len());
        for segment in raw {
            if segment.is_empty() {
                return Err(ReferenceError::EmptySegment);
            }
            let value = percent_decode(segment)?;
            if value.chars().any(char::is_control) {
                return Err(ReferenceError::ControlCharacter);
            }
            decoded.push(value);
        }
        match decoded.as_slice() {
            [item, field] => Ok(Self {
                collection: None,
                item: item.clone(),
                field: field.clone(),
            }),
            [collection, item, field] => Ok(Self {
                collection: Some(collection.clone()),
                item: item.clone(),
                field: field.clone(),
            }),
            _ => Err(ReferenceError::Segments),
        }
    }
}

fn percent_decode(raw: &str) -> Result<String, ReferenceError> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes
                .next()
                .and_then(hex_value)
                .ok_or(ReferenceError::BadEscape)?;
            let low = bytes
                .next()
                .and_then(hex_value)
                .ok_or(ReferenceError::BadEscape)?;
            out.push((high << 4) | low);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).map_err(|_| ReferenceError::BadEscape)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parses_two_and_three_segments() -> TestResult {
        let short = Reference::parse("example://item-one/password", "example")?;
        assert_eq!(short.collection, None);
        assert_eq!(short.item, "item-one");
        assert_eq!(short.field, "password");
        let full = Reference::parse("example://vault-a/item-one/totp", "example")?;
        assert_eq!(full.collection.as_deref(), Some("vault-a"));
        assert_eq!(full.field, "totp");
        Ok(())
    }

    #[test]
    fn percent_decodes_segments() -> TestResult {
        let found = Reference::parse("example://my%20vault/a%2Fb/user%40mail", "example")?;
        assert_eq!(found.collection.as_deref(), Some("my vault"));
        assert_eq!(found.item, "a/b");
        assert_eq!(found.field, "user@mail");
        Ok(())
    }

    #[test]
    fn refuses_malformed_references() {
        let long = format!("example://{}/field", "a".repeat(600));
        let cases = [
            ("example://a//c", ReferenceError::EmptySegment),
            ("example:///field", ReferenceError::EmptySegment),
            ("example://only", ReferenceError::Segments),
            ("example://a/b/c/d", ReferenceError::Segments),
            ("example://a/b%0Ac", ReferenceError::ControlCharacter),
            ("example://a/b\nc", ReferenceError::ControlCharacter),
            ("example://a%zz/b", ReferenceError::BadEscape),
            ("example://a%2/b", ReferenceError::BadEscape),
            ("example://a%FF/b", ReferenceError::BadEscape),
            ("other://a/b", ReferenceError::WrongScheme),
            ("example:/a/b", ReferenceError::WrongScheme),
            (long.as_str(), ReferenceError::TooLong),
        ];
        for (text, expected) in cases {
            assert_eq!(
                Reference::parse(text, "example").err(),
                Some(expected),
                "{text}"
            );
        }
    }
}
