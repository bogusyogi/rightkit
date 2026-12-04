//! Optional spend gate for fan-out and unattended runs (feature `spend`, off by default).
//!
//! A host that has set a spend limit hands this module a [`rightkit_spend::Ledger`] that already
//! holds the allowance for one `(scope, period)`. Before a worker is admitted the gate reserves
//! an estimate; when the worker reports usage it settles the reservation at the actual; when
//! the allowance cannot cover the next estimate it refuses, so work stops being admitted at the
//! cap. The ledger is SQLite, so an open reservation survives a restart: [`SpendGate::snapshot`]
//! shows reserved against spent, and [`SpendGate::expire_stale`] settles leases whose worker
//! never reported.
//!
//! With no gate (the host set no limit) every call site passes `None` and [`admit`] returns
//! [`Admission::Ungated`], so nothing is reserved and nothing is refused. No number is chosen
//! here: the estimate and the stale-lease age come from the caller.

use rightkit_spend::{Ledger, ReserveOptions, SpendError};
use std::sync::Mutex;

/// A reservation held for one admitted worker. Settle or release it exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendLease {
    pub reservation_id: String,
    pub request_id: String,
    pub estimate_micro: i64,
}

/// The result of asking to admit one worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// No limit is set: the worker runs and nothing is reserved.
    Ungated,
    /// The estimate was reserved; settle the lease when the worker reports usage.
    Admitted(SpendLease),
    /// The cap would be passed: do not start the worker. `remaining_micro` is what was left.
    Refused {
        remaining_micro: i64,
        reason: String,
    },
}

/// Reserved against spent for the gate's allowance, in micro-units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpendSnapshot {
    pub limit_micro: i64,
    /// Estimates of open reservations (admitted, not yet settled).
    pub reserved_micro: i64,
    /// Actuals of settled reservations.
    pub spent_micro: i64,
    pub remaining_micro: i64,
}

/// A ledger-backed gate for one `(scope, period)`.
pub struct SpendGate {
    ledger: Mutex<Ledger>,
    scope: String,
    period: String,
    route_id: String,
    price_version: String,
}

impl SpendGate {
    /// `ledger` must already hold the allowance for `(scope, period)` (the owner's limit).
    pub fn new(
        ledger: Ledger,
        scope: impl Into<String>,
        period: impl Into<String>,
        route_id: impl Into<String>,
        price_version: impl Into<String>,
    ) -> Self {
        Self {
            ledger: Mutex::new(ledger),
            scope: scope.into(),
            period: period.into(),
            route_id: route_id.into(),
            price_version: price_version.into(),
        }
    }

    fn ledger(&self) -> std::sync::MutexGuard<'_, Ledger> {
        self.ledger
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reserve `estimate_micro` under `request_id`. Idempotent on `request_id` (the ledger
    /// returns the stored reservation), so a retry after a restart does not reserve twice.
    /// An allowance, budget or overrun refusal is [`Admission::Refused`]; any other ledger
    /// failure is an error and admits nothing.
    pub fn reserve(&self, request_id: &str, estimate_micro: i64) -> Result<Admission, SpendError> {
        let outcome = self.ledger().reserve_with(
            &self.scope,
            request_id,
            &self.period,
            &self.route_id,
            &self.price_version,
            estimate_micro,
            &ReserveOptions::default(),
        );
        match outcome {
            Ok(outcome) => Ok(Admission::Admitted(SpendLease {
                reservation_id: outcome.reservation.reservation_id,
                request_id: outcome.reservation.request_id,
                estimate_micro: outcome.reservation.estimate_micro,
            })),
            Err(SpendError::AllowanceExceeded {
                remaining_micro, ..
            }) => Ok(Admission::Refused {
                remaining_micro,
                reason: "spend cap reached".to_string(),
            }),
            Err(error @ SpendError::OverrunUnacknowledged { .. }) => Ok(Admission::Refused {
                remaining_micro: 0,
                reason: error.to_string(),
            }),
            Err(error @ SpendError::BudgetExceeded { .. }) => Ok(Admission::Refused {
                remaining_micro: 0,
                reason: error.to_string(),
            }),
            Err(error) => Err(error),
        }
    }

    /// Settle a lease at the cost the worker reported.
    pub fn settle(&self, lease: &SpendLease, actual_micro: i64) -> Result<(), SpendError> {
        self.ledger()
            .commit(&lease.reservation_id, actual_micro)
            .map(|_| ())
    }

    /// Settle a lease at its ceiling because the worker may have been billed and its cost is
    /// unknown (a crash, a lost result). The ledger then holds further admissions until the
    /// overrun is acknowledged.
    pub fn settle_unknown(&self, lease: &SpendLease, reason: &str) -> Result<(), SpendError> {
        self.ledger()
            .commit_unknown(&lease.reservation_id, Some(reason))
            .map(|_| ())
    }

    /// Give a lease back: the worker never started or provably cost nothing.
    pub fn release(&self, lease: &SpendLease, reason: &str) -> Result<(), SpendError> {
        self.ledger()
            .release(&lease.reservation_id, Some(reason))
            .map(|_| ())
    }

    /// Settle leases older than `older_than_secs` (the caller names the age): a lease whose
    /// worker never started is returned; one that was in flight commits at its ceiling.
    /// Call it after a restart so a lost worker neither holds the cap forever nor goes free.
    pub fn expire_stale(&self, older_than_secs: i64) -> Result<(), SpendError> {
        self.ledger()
            .expire_stale(&self.scope, older_than_secs)
            .map(|_| ())
    }

    /// Reserved against spent for this allowance, or `None` when the allowance is missing.
    pub fn snapshot(&self) -> Result<Option<SpendSnapshot>, SpendError> {
        let ledger = self.ledger();
        Ok(ledger
            .allowance(&self.scope, &self.period)?
            .map(|allowance| SpendSnapshot {
                limit_micro: allowance.limit_micro,
                reserved_micro: allowance.reserved_micro,
                spent_micro: allowance.committed_micro,
                remaining_micro: allowance.remaining_micro(),
            }))
    }
}

/// Admit one worker through `gate`, or pass it through when the host set no limit.
pub fn admit(
    gate: Option<&SpendGate>,
    request_id: &str,
    estimate_micro: i64,
) -> Result<Admission, SpendError> {
    match gate {
        Some(gate) => gate.reserve(request_id, estimate_micro),
        None => Ok(Admission::Ungated),
    }
}
