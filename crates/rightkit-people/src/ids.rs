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

token!(
    /// An invite challenge. Opaque; the secret it stands for is never stored here.
    InviteId,
    MIN_ID_BYTES
);
token!(
    /// A reference to a data key held on a person's own device. Never key material.
    KeyId,
    MIN_ID_BYTES
);
token!(
    /// A device a person signed in on.
    DeviceId,
    MIN_ID_BYTES
);
token!(
    /// The OS account on a device that holds a key. Opaque; two people on one OS account share it.
    OsAccountRef,
    MIN_ID_BYTES
);
token!(
    /// A reference to one person's own recovery material, held elsewhere. Never a household-wide secret.
    RecoveryRef,
    MIN_ID_BYTES
);
token!(
    /// The verified recipient an invite is bound to, as the host's verifier names them. Opaque: never an address.
    RecipientBinding,
    MIN_ID_BYTES
);

/// The shortest commitment, in bytes (a hex digest of 128 bits or more).
pub const MIN_COMMITMENT_BYTES: usize = 32;

/// A one-way commitment to an invite's single-use secret, computed by the host. The secret is never held here; the
/// host presents the commitment it recomputed from what the recipient typed. Compared in constant time.
#[derive(Clone, Serialize)]
#[serde(transparent)]
pub struct Commitment(String);

impl Commitment {
    /// Parses a commitment; the error never carries the input.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        if valid_token(raw, MIN_COMMITMENT_BYTES) {
            Ok(Self(raw.to_owned()))
        } else {
            Err(IdError)
        }
    }

    /// Constant-time equality for equal lengths.
    pub fn matches(&self, other: &Commitment) -> bool {
        let (a, b) = (self.0.as_bytes(), other.0.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// Equality is the constant-time comparison, so an `Invite` holding a commitment compares in constant time too.
impl PartialEq for Commitment {
    fn eq(&self, other: &Self) -> bool {
        self.matches(other)
    }
}

impl Eq for Commitment {}

impl<'de> ::serde::Deserialize<'de> for Commitment {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: ::serde::Deserializer<'de>,
    {
        let raw = <String as ::serde::Deserialize>::deserialize(deserializer)?;
        Commitment::parse(&raw)
            .map_err(|_| <D::Error as ::serde::de::Error>::custom("not a valid token"))
    }
}

impl fmt::Debug for Commitment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Commitment(..)")
    }
}

pub(crate) use redacted_debug;
