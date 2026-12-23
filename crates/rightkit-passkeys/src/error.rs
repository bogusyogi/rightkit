#![forbid(unsafe_code)]

use core::fmt;

use rightkit_password_vault::Refusal;

/// Why a ceremony or a record was refused. Stable names through [`PasskeyError::as_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PasskeyError {
    /// The origin or the relying-party ID failed the credential matcher (not https, not a registrable
    /// suffix of the origin's host, a public suffix, an IP address, a look-alike host and so on).
    Origin(Refusal),
    /// A native-app caller is not one of the apps the relying party's verified bindings list.
    AppNotBound,
    /// A native-app caller must name the relying party ID.
    RpIdRequired,
    /// The relying party offered algorithms and ES256 (-7) is not among them.
    UnsupportedAlgorithm,
    /// The user handle is empty or longer than 64 bytes.
    InvalidUserHandle,
    /// The challenge is shorter than 16 or longer than 1024 bytes.
    InvalidChallenge,
    /// The client data could not be built here: an app caller, or an origin that cannot be embedded.
    ClientDataUnavailable,
    /// The caller did not prove user presence.
    UserPresenceRequired,
    /// The relying party requires user verification and the caller did not prove it.
    UserVerificationRequired,
    /// A credential in the exclude list already exists for this relying party.
    CredentialExcluded,
    /// The chosen credential does not belong to this relying party or is not in the allow list.
    NoCredential,
    /// The signature counter of a device-bound credential reached its maximum.
    CounterExhausted,
    /// The system random source failed.
    Random,
    /// A signing or key operation failed.
    Crypto,
    /// A stored record is malformed or inconsistent. The text names the field, never a value.
    InvalidRecord(&'static str),
    /// A stored record has a version this build does not read.
    UnsupportedVersion(u32),
}

impl PasskeyError {
    pub const fn as_str(&self) -> &'static str {
        match self {
            PasskeyError::Origin(_) => "origin_refused",
            PasskeyError::AppNotBound => "app_not_bound",
            PasskeyError::RpIdRequired => "rp_id_required",
            PasskeyError::UnsupportedAlgorithm => "unsupported_algorithm",
            PasskeyError::InvalidUserHandle => "invalid_user_handle",
            PasskeyError::InvalidChallenge => "invalid_challenge",
            PasskeyError::ClientDataUnavailable => "client_data_unavailable",
            PasskeyError::UserPresenceRequired => "user_presence_required",
            PasskeyError::UserVerificationRequired => "user_verification_required",
            PasskeyError::CredentialExcluded => "credential_excluded",
            PasskeyError::NoCredential => "no_credential",
            PasskeyError::CounterExhausted => "counter_exhausted",
            PasskeyError::Random => "random_failed",
            PasskeyError::Crypto => "crypto_failed",
            PasskeyError::InvalidRecord(_) => "invalid_record",
            PasskeyError::UnsupportedVersion(_) => "unsupported_version",
        }
    }
}

impl fmt::Display for PasskeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PasskeyError::Origin(reason) => write!(f, "origin_refused: {reason}"),
            PasskeyError::InvalidRecord(field) => write!(f, "invalid_record: {field}"),
            PasskeyError::UnsupportedVersion(v) => write!(f, "unsupported_version: {v}"),
            other => f.write_str(other.as_str()),
        }
    }
}

impl std::error::Error for PasskeyError {}

impl From<Refusal> for PasskeyError {
    fn from(reason: Refusal) -> Self {
        PasskeyError::Origin(reason)
    }
}
