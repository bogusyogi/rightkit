//! `rightkit-spend-cost` - the cost model over [`rightkit_spend`].
//!
//! The ledger holds allowances and reservations. This crate adds what decides whether a paid call
//! may reserve: versioned price rows and their qualification, the allowance currency, per-route
//! safety factors and ceilings, variance flags and their acknowledgement, the dispatch actuals,
//! and the order the refusals run in. Every write runs in one ledger transaction. The app keeps
//! its own tables behind [`CostStore`] and supplies the clock and the author check in [`Host`].
//! No network, no provider key, no float.
//!
//! Refusals the ledger alone does not make:
//! - a zero estimate on a route whose price is not zero;
//! - a price is judged at the host's clock, and also at the instant a caller claims: both must
//!   pass, so a claimed instant can only refuse more. The ledger clock is the host's alone;
//! - `release` takes a `reserved` reservation only: an `in_flight` one may have been sent, and
//!   `release_in_flight` takes one only with a stated [`NotCharged`] outcome;
//! - a charge that arrives after its hold was settled is still counted;
//! - a zero hold is not marked `in_flight` once its route has a price, and the allowance currency
//!   is fixed once anything has been reserved;
//! - price, allowance, safety-factor and acknowledgement writes ask [`Host::authorize`] first.

#![forbid(unsafe_code)]

mod error;
mod flow;
mod ports;
mod price;
mod report;

use std::sync::Arc;

use rightkit_spend::rusqlite::{Connection, Transaction};
use rightkit_spend::{Allowance, Ledger, Outcome, Reservation};

pub use error::{CostError, Result};
pub use flow::{AllowanceView, NotCharged, ReserveRequest, Settled, Shown};
pub use ports::{CostStore, Host, MoneyWrite, Scope, StoreError, StoreResult, VarianceAckRow};
pub use price::{
    Ceiling, NewPrice, Price, PriceView, SafetyFactor, DISPATCH_UNITS, INFRA_UNITS,
    PRICE_MAX_AGE_DAYS, PRICE_UNITS,
};
pub use report::{InfraLine, RouteLine, SpendSummary, VarianceAck};

/// The cost model over one open ledger.
pub struct CostBook<S: CostStore, H: Host> {
    ledger: Ledger,
    store: S,
    host: Arc<H>,
}

impl<S: CostStore, H: Host> CostBook<S, H> {
    /// Attach the ledger to `conn` (strict mode, overrun gate on) with the host's clock. `actor`
    /// is who the ledger's cap audit names. The app's own tables must already exist.
    pub fn open(conn: Connection, store: S, host: Arc<H>, actor: &str) -> Result<Self> {
        let clock = Arc::clone(&host);
        let ledger = Ledger::attach_with_clock(conn, move || clock.now())?
            .with_strict(true)
            .with_actor(actor);
        Ok(Self {
            ledger,
            store,
            host,
        })
    }

    fn begin(&self) -> Result<Transaction<'_>> {
        Ok(self.ledger.begin()?)
    }

    fn authorize(&self, write: &MoneyWrite<'_>) -> Result<()> {
        self.host.authorize(write).map_err(CostError::Forbidden)
    }

    fn require_channel(&self, conn: &Connection, scope: &Scope) -> Result<()> {
        if self.store.channel_known(conn, scope)? {
            Ok(())
        } else {
            Err(CostError::ForeignScope(scope.clone()))
        }
    }

    fn allowance_view(
        &self,
        conn: &Connection,
        scope: &Scope,
        allowance: Allowance,
    ) -> Result<AllowanceView> {
        let currency = self
            .store
            .currency(conn, scope, &allowance.period)?
            .ok_or_else(|| invariant("allowance has no currency row"))?;
        Ok(AllowanceView {
            allowance,
            currency,
        })
    }

    fn load_allowance(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
    ) -> Result<Option<AllowanceView>> {
        match self.ledger.allowance_on(conn, &scope.ledger_key(), month)? {
            Some(a) => self.allowance_view(conn, scope, a).map(Some),
            None => Ok(None),
        }
    }

    /// The reservation with the `over_reservation` flag and reason the app shows: the ledger's
    /// own unless the store holds others.
    fn shown(&self, conn: &Connection, reservation: &Reservation) -> Result<Shown> {
        let price_version = reservation
            .price_version
            .parse::<i64>()
            .map_err(|_| invariant("a reservation's price version is not a number"))?;
        let (over_reservation, reason) = self
            .store
            .shown_flags(conn, &reservation.reservation_id)?
            .unwrap_or_else(|| (reservation.over_reservation, reservation.reason.clone()));
        Ok(Shown {
            reservation: reservation.clone(),
            price_version,
            over_reservation,
            reason,
        })
    }

    fn outcome_view(&self, conn: &Connection, scope: &Scope, out: &Outcome) -> Result<Settled> {
        Ok(Settled {
            reservation: self.shown(conn, &out.reservation)?,
            allowance: self.allowance_view(conn, scope, out.allowance.clone())?,
            replayed: out.replayed,
        })
    }

    /// A reservation with its allowance as the ledger holds it now, for a call that changes
    /// neither.
    fn outcome_of(
        &self,
        conn: &Connection,
        scope: &Scope,
        reservation: &Reservation,
    ) -> Result<Settled> {
        let allowance = self
            .ledger
            .allowance_on(conn, &reservation.scope, &reservation.period)?
            .ok_or_else(|| invariant("reservation has no allowance row"))?;
        Ok(Settled {
            reservation: self.shown(conn, reservation)?,
            allowance: self.allowance_view(conn, scope, allowance)?,
            replayed: false,
        })
    }

    /// The reservation, if it belongs to this exact venture, channel and account.
    fn settle_context(
        &self,
        conn: &Connection,
        scope: &Scope,
        reservation_id: &str,
    ) -> Result<Reservation> {
        self.ledger
            .reservation_on(conn, reservation_id)?
            .filter(|r| {
                r.scope == scope.ledger_key() && r.account() == Some(scope.account.as_str())
            })
            .ok_or_else(|| CostError::NotFound(reservation_id.to_owned()))
    }
}

fn invariant(what: &str) -> CostError {
    CostError::Store(format!("ledger invariant broken: {what}"))
}

fn non_empty(value: &str, name: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(CostError::BadInput(format!("{name} must not be empty")))
    } else {
        Ok(())
    }
}

fn micro_non_negative(value: i64, name: &str) -> Result<()> {
    if value < 0 {
        Err(CostError::BadInput(format!(
            "{name} must not be negative, got {value}"
        )))
    } else {
        Ok(())
    }
}

/// `YYYY-MM` with a month from 01 to 12.
fn month_ok(month: &str) -> Result<()> {
    let b = month.as_bytes();
    let digits = b.len() == 7
        && b[4] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_digit());
    let in_range = digits && matches!(month[5..7].parse::<u32>(), Ok(m) if (1..=12).contains(&m));
    if in_range {
        Ok(())
    } else {
        Err(CostError::BadInput(format!(
            "month must be YYYY-MM, got {month}"
        )))
    }
}

/// A three-letter uppercase ISO code.
fn currency_ok(code: &str) -> Result<()> {
    if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(CostError::BadInput(format!(
            "currency must be a three-letter uppercase ISO code, got {code}"
        )))
    }
}

/// Trimmed text, or None when absent or blank.
fn trimmed_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
