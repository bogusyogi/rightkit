//! Opaque identifiers. An id is a lower-case token the host mints; it carries no name, handle or value, and its `Debug`
//! never prints it. A malformed id is refused without echoing what was sent.

use serde::Serialize;
use std::fmt;

/// The longest token, in bytes.
pub const MAX_TOKEN_BYTES: usize = 64;
/// The shortest id, in bytes, so a guessable short id cannot be minted.
pub const MIN_ID_BYTES: usize = 8;

/// A token was not 1..=64 bytes of `a-z 0-9 . _ -` (ids: at least 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdError;

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a valid token")
    }
}

impl std::error::Error for IdError {}

fn valid_token(raw: &str, min: usize) -> bool {
    raw.len() >= min
        && raw.len() <= MAX_TOKEN_BYTES
        && raw
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

/// `Debug` for a record: its type name and nothing else. Records hold ids, dates and switches, never values, but a
/// record's `Debug` still prints none of them.
macro_rules! redacted_debug {
    ($($ty:ident),+ $(,)?) => {
        $(
            impl ::std::fmt::Debug for $ty {
                fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                    f.debug_struct(stringify!($ty)).finish_non_exhaustive()
                }
            }
        )+
    };
}

macro_rules! token {
    ($(#[$meta:meta])* $name:ident, $min:expr) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Parses a token; the error never carries the input.
            pub fn parse(raw: &str) -> Result<Self, IdError> {
                if valid_token(raw, $min) {
                    Ok(Self(raw.to_owned()))
                } else {
                    Err(IdError)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                let raw = <String as ::serde::Deserialize>::deserialize(deserializer)?;
                $name::parse(&raw).map_err(|_| <D::Error as ::serde::de::Error>::custom("not a valid token"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
}

token!(
    /// A person. Stable and random; never derived from a name, number or address.
    PersonId,
    MIN_ID_BYTES
);
token!(
    /// An authenticated human principal.
    PrincipalId,
    MIN_ID_BYTES
);
token!(
    /// A security namespace (R4 `08` section 1): not a claim that an administrator owns the people in it.
    NamespaceId,
    MIN_ID_BYTES
);
token!(
    /// A household. Opaque: the household has no name field in this crate.
    HouseholdId,
    MIN_ID_BYTES
);
token!(
    /// A delegation record.
    DelegationId,
    MIN_ID_BYTES
);
token!(
    /// An emergency-access record.
    EmergencyId,
    MIN_ID_BYTES
);
token!(
    /// A share grant.
    ShareId,
    MIN_ID_BYTES
);
token!(
    /// A reference to evidence held elsewhere (a verified-authority record, a legal review). Never the evidence.
    EvidenceId,
    MIN_ID_BYTES
);
token!(
    /// A source in the Membrane partition a share was derived from. A recipient never receives one.
    SourceId,
    MIN_ID_BYTES
);
token!(
    /// A reference to a policy the owner supplied (age policy, jurisdiction policy).
    PolicyRef,
    MIN_ID_BYTES
);
token!(
    /// The purpose a grant or request names, a short registry word such as `scheduling`.
    Purpose,
    1
);
token!(
    /// A profile registry field selector (a predicate id, never a value). Selectors are not grants.
    FieldKey,
    1
);

pub(crate) use redacted_debug;
