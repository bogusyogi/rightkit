//! The provider API token: checked on entry, held in zeroing memory, never printed.

use std::fmt;

use zeroize::Zeroizing;

use crate::error::AliasError;

/// The shortest token accepted. A shorter value could not be redacted by value without erasing
/// ordinary text.
pub const MIN_TOKEN_LEN: usize = 8;
/// The longest token accepted.
pub const MAX_TOKEN_LEN: usize = 4096;

/// A provider API token. It is held in zeroing memory, `Debug` prints `[redacted]`, and it has no
/// `Display`, `Clone`, `Serialize` or `Default`.
pub struct Token {
    value: Zeroizing<String>,
}

impl Token {
    /// Accept a token only when it is 8 to 4096 bytes of printable ASCII with no space, so that it
    /// can travel in a header and be redacted by value. The caller hands over the zeroing buffer
    /// itself, so no unzeroed copy is made here. A refused value is dropped and zeroed.
    pub fn new(value: Zeroizing<String>) -> Result<Self, AliasError> {
        let length_ok = (MIN_TOKEN_LEN..=MAX_TOKEN_LEN).contains(&value.len());
        if length_ok && value.bytes().all(|b| b.is_ascii_graphic()) {
            Ok(Token { value })
        } else {
            Err(AliasError::TokenUnusable)
        }
    }

    /// The token text, for building one call. Crate-internal, so only this crate's request
    /// builder reads it.
    pub(crate) fn expose(&self) -> &str {
        self.value.as_str()
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token([redacted])")
    }
}
