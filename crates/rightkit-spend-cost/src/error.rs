//! Refusals. [`CostError::code`] is the stable code a caller reads; the display text is neutral,
//! and an app that shows its own wording matches on the variant.

use rightkit_spend::{ReservationState, SpendError};

use crate::ports::{Scope, StoreError};

pub type Result<T> = std::result::Result<T, CostError>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CostError {
    #[error("{0}")]
    BadInput(String),
    #[error("a zero estimate holds nothing against route {route_id}, which has a price")]
    ZeroEstimate { route_id: String },
    #[error("not authorized: {0}")]
    Forbidden(String),
    /// `wire_request` is true when an in-flight mark was refused, false when a reserve was.
    #[error("offline: paid calls are refused")]
    Offline { wire_request: bool },
    #[error("no stored channel for venture={} channel={} account={}", .0.venture, .0.channel, .0.account)]
    ForeignScope(Scope),
    #[error("no reservation {0} for this scope")]
    NotFound(String),
    #[error("no price row for route {route_id}")]
    NoPriceRow { route_id: String },
    #[error("no price row for route {route_id}")]
    PriceUnknown { route_id: String },
    #[error("route {route_id} price version {version} does not qualify: {why}")]
    PriceUnqualified {
        route_id: String,
        version: i64,
        why: String,
    },
    #[error("route {route_id} is priced {unit}: a dispatch reservation needs a dispatch unit")]
    NotDispatchRoute { route_id: String, unit: String },
    #[error("route {route_id} is flagged ({flags}): measured {measured} against forecast {forecast}; paid routing on it is paused until the variance is acknowledged")]
    VarianceUnacknowledged {
        route_id: String,
        flags: String,
        measured: i64,
        forecast: i64,
    },
    #[error("{0}")]
    CurrencyMismatch(String),
    #[error("no allowance for {venture} {channel} {month}")]
    NoAllowanceRow {
        venture: String,
        channel: String,
        month: String,
    },
    #[error("no allowance for {venture} {channel} {month}")]
    AllowanceMissing {
        venture: String,
        channel: String,
        month: String,
    },
    #[error("estimate {estimate_micro} exceeds remaining {remaining_micro} micro-units ({currency}); nothing reserved")]
    AllowanceExceeded {
        estimate_micro: i64,
        remaining_micro: i64,
        currency: String,
    },
    #[error("limit {limit_micro} is below reserved plus committed {held_micro}")]
    BelowSpend { limit_micro: i64, held_micro: i64 },
    #[error("{0}")]
    RevisionConflict(String),
    #[error("allowance {channel} {month} exists: expected_revision is required")]
    RevisionRequired { channel: String, month: String },
    #[error("request {request_id} already made reservation {reservation_id} with a different scope, account, month, route, estimate, currency or price version")]
    RequestMismatch {
        request_id: String,
        reservation_id: String,
    },
    #[error("engine request {engine_request_id} already reported {actual_micro} for reservation {reservation_id}")]
    DispatchMismatch {
        engine_request_id: String,
        actual_micro: i64,
        reservation_id: String,
    },
    #[error("reservation {reservation_id} overran its estimate on {venture} {channel} {month}; paid calls on this allowance are blocked until it is acknowledged")]
    OverrunUnacknowledged {
        reservation_id: String,
        venture: String,
        channel: String,
        month: String,
    },
    #[error("reservation {reservation_id} is {state}: only a {needs} reservation can be {action}")]
    InvalidTransition {
        reservation_id: String,
        state: ReservationState,
        needs: &'static str,
        action: &'static str,
    },
    #[error(
        "reservation {0} is not flagged over_reservation or billed_unknown: nothing to acknowledge"
    )]
    NothingToAcknowledge(String),
    #[error("route {0} has no variance flag: nothing to acknowledge")]
    NoVarianceFlag(String),
    #[error("route {0} has no declared safety factor")]
    SafetyFactorMissing(String),
    #[error("{0} is outside the micro-unit range")]
    Overflow(&'static str),
    #[error("{0}")]
    Store(String),
    #[error(transparent)]
    Ledger(#[from] SpendError),
}

impl CostError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadInput(_) | Self::ZeroEstimate { .. } => "bad_input",
            Self::Forbidden(_) => "forbidden",
            Self::Offline { .. } => "offline_refused",
            Self::ForeignScope(_) => "foreign_scope",
            Self::NotFound(_) | Self::NoPriceRow { .. } | Self::NoAllowanceRow { .. } => {
                "not_found"
            }
            Self::PriceUnknown { .. } => "price_unknown",
            Self::PriceUnqualified { .. } => "price_unqualified",
            Self::NotDispatchRoute { .. } => "not_dispatch_route",
            Self::VarianceUnacknowledged { .. } => "variance_unacknowledged",
            Self::CurrencyMismatch(_) => "currency_mismatch",
            Self::AllowanceMissing { .. } => "allowance_missing",
            Self::AllowanceExceeded { .. } => "allowance_exceeded",
            Self::BelowSpend { .. } => "allowance_below_spend",
            Self::RevisionConflict(_) => "revision_conflict",
            Self::RevisionRequired { .. } => "revision_required",
            Self::RequestMismatch { .. } | Self::DispatchMismatch { .. } => "request_mismatch",
            Self::OverrunUnacknowledged { .. } => "overrun_unacknowledged",
            Self::InvalidTransition { .. }
            | Self::NothingToAcknowledge(_)
            | Self::NoVarianceFlag(_) => "invalid_transition",
            Self::SafetyFactorMissing(_) => "safety_factor_missing",
            Self::Overflow(_) => "overflow",
            Self::Store(_) => "db_error",
            Self::Ledger(e) => ledger_code(e),
        }
    }
}

/// A ledger refusal that no check above saw first (a lost race, or a check made twice).
fn ledger_code(e: &SpendError) -> &'static str {
    match e {
        SpendError::BadInput(_) => "bad_input",
        SpendError::AllowanceMissing { .. } => "allowance_missing",
        SpendError::AllowanceExceeded { .. } => "allowance_exceeded",
        SpendError::AllowanceBelowSpend { .. } => "allowance_below_spend",
        SpendError::OverrunUnacknowledged { .. } => "overrun_unacknowledged",
        SpendError::RevisionConflict { .. } => "revision_conflict",
        SpendError::RevisionRequired => "revision_required",
        SpendError::RequestMismatch { .. } => "request_mismatch",
        SpendError::NotFound(_) => "not_found",
        SpendError::InvalidTransition { .. } => "invalid_transition",
        SpendError::Overflow => "overflow",
        _ => "db_error",
    }
}

impl From<StoreError> for CostError {
    fn from(e: StoreError) -> Self {
        Self::Store(e.0)
    }
}

impl From<rightkit_spend::rusqlite::Error> for CostError {
    fn from(e: rightkit_spend::rusqlite::Error) -> Self {
        Self::Store(e.to_string())
    }
}
