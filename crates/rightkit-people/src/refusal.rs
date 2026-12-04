//! Refusals. A caller with no standing for the subject gets [`Refusal::NotFound`], the same value whether the
//! subject, record or grant is missing, belongs to someone else, or is denied. A typed reason reaches only a caller
//! who already has standing (the subject themself, a holder of a delegation or emergency record for the subject, a
//! named recipient of a share, a member of the household). No refusal carries a value, a name or an id.

use std::fmt;

/// Why a caller with standing was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// The context's subject is not the one the request is for.
    SubjectMismatch,
    /// No delegation or emergency record permits this domain, operation and time.
    DelegationRequired,
    /// The consent behind the grant was withdrawn, is not given, or no longer matches.
    ConsentRevoked,
    /// The grant or context passed its expiry.
    Expired,
    /// A delegation for the subject is contested: new shares and effects are frozen.
    Contested,
    /// The domain's switch is off.
    SwitchOff,
    /// The destination or purpose is not the one the grant names.
    DestinationDenied,
    /// The caller's household role does not allow this.
    RoleRequired,
    /// The caller holds an older revision of the grant.
    StaleRevision,
    /// The request is malformed, or its id is already used.
    Invalid,
}

impl Denial {
    /// The stable code.
    pub const fn code(self) -> &'static str {
        match self {
            Denial::SubjectMismatch => "SUBJECT_MISMATCH",
            Denial::DelegationRequired => "DELEGATION_REQUIRED",
            Denial::ConsentRevoked => "CONSENT_REVOKED",
            Denial::Expired => "EXPIRED",
            Denial::Contested => "DELEGATION_CONTESTED",
            Denial::SwitchOff => "SWITCH_OFF",
            Denial::DestinationDenied => "DESTINATION_DENIED",
            Denial::RoleRequired => "ROLE_REQUIRED",
            Denial::StaleRevision => "STALE_REVISION",
            Denial::Invalid => "INVALID",
        }
    }
}

/// What a caller is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Missing, not yours or denied: one answer for all three.
    NotFound,
    /// A refusal with a reason, given only to a caller with standing.
    Denied(Denial),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NotFound => f.write_str("not found"),
            Refusal::Denied(denial) => f.write_str(denial.code()),
        }
    }
}

impl std::error::Error for Refusal {}
