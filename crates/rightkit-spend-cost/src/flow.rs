//! Allowance, reserve and settle, each in one ledger transaction.

use rightkit_spend::rusqlite::Transaction;
use rightkit_spend::{
    Allowance, Outcome, Reservation, ReservationState, ReserveOptions, SpendError,
};

use crate::ports::{CostStore, Host, MoneyWrite, Scope};
use crate::price::DISPATCH_UNITS;
use crate::{
    currency_ok, micro_non_negative, month_ok, non_empty, trimmed_opt, CostBook, CostError, Result,
};

/// The acknowledgement recorded for an overrun the allowance covered, so that the ledger's overrun
/// gate (which counts every actual above its estimate) blocks only what this model blocks.
const COVERED_NOTE: &str = "covered by the allowance; nothing to acknowledge";
/// The ledger's adjustment source for a charge above a ceiling already committed.
const LATE_SOURCE: &str = "late actual";
/// The HTTP statuses that are a validation or auth error: the request was turned away unserved.
/// A timeout (408), a rate limit (429) and every 5xx are not here.
const REFUSED_STATUSES: [u16; 7] = [400, 401, 403, 404, 413, 415, 422];

/// What a caller states to release an `in_flight` reservation
/// ([`CostBook::release_in_flight`]): the only two outcomes that release one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotCharged {
    /// The connection failed before the request was written.
    NotWritten,
    /// The provider answered with a 4xx validation or auth error and reported no usage.
    Refused { status: u16 },
}

/// The ledger's allowance and the currency the store holds for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowanceView {
    pub allowance: Allowance,
    pub currency: String,
}

/// A reservation as it is shown: `over_reservation` and `reason` may differ from the ledger's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub reservation: Reservation,
    pub price_version: i64,
    /// The actual exceeded the estimate and the allowance could not cover the difference, or a
    /// charge that arrived after the hold was settled needs a person to look at it.
    pub over_reservation: bool,
    pub reason: Option<String>,
}

/// A reservation and its allowance after a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub reservation: Shown,
    pub allowance: AllowanceView,
    /// The request id was already stored and nothing was reserved. A caller about to spend must
    /// not proceed on a replay.
    pub replayed: bool,
}

/// What a caller asks to hold before a paid call.
#[derive(Clone, Debug)]
pub struct ReserveRequest {
    pub scope: Scope,
    pub request_id: String,
    /// `YYYY-MM`.
    pub month: String,
    pub route_id: String,
    pub estimated_micro: i64,
    /// When given, must equal the price currency.
    pub currency: Option<String>,
    /// An instant the caller claims. It can only refuse more.
    pub claimed_now: Option<i64>,
    /// `Some(false)` is offline: refused.
    pub online: Option<bool>,
    /// Refuse on an unacknowledged variance flag of the route.
    pub enforce_variance: bool,
}

/// How a commit settles: at the actual cost, or at the ceiling with the billed amount unknown.
enum Settle<'a> {
    Actual(i64),
    Unknown(&'a str),
}

impl<S: CostStore, H: Host> CostBook<S, H> {
    /// Create the allowance (revision 1), or change its limit and currency under a CAS. A limit
    /// below reserved plus committed is refused, as is a currency change once anything has been
    /// reserved in the month.
    pub fn set_allowance(
        &self,
        scope: &Scope,
        month: &str,
        limit_micro: i64,
        currency: &str,
        expected_revision: Option<i64>,
    ) -> Result<AllowanceView> {
        month_ok(month)?;
        currency_ok(currency)?;
        micro_non_negative(limit_micro, "limit_micro")?;
        self.authorize(&MoneyWrite::SetAllowance {
            scope,
            month,
            limit_micro,
            currency,
        })?;
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let key = scope.ledger_key();
        match self.load_allowance(&tx, scope, month)? {
            None => {
                if let Some(n) = expected_revision.filter(|n| *n != 0) {
                    return Err(CostError::RevisionConflict(format!(
                        "allowance {} {month} has no row (revision 0); expected_revision {n} is stale",
                        scope.channel
                    )));
                }
                self.ledger
                    .set_allowance_in(&tx, &key, month, limit_micro, None)?;
                self.store.insert_currency(&tx, scope, month, currency)?;
            }
            Some(current) => {
                let expected = expected_revision.ok_or_else(|| CostError::RevisionRequired {
                    channel: scope.channel.clone(),
                    month: month.to_owned(),
                })?;
                if current.allowance.revision != expected {
                    return Err(CostError::RevisionConflict(format!(
                        "allowance {} {month} is at revision {}; expected_revision {expected} is stale",
                        scope.channel, current.allowance.revision
                    )));
                }
                let held = current
                    .allowance
                    .reserved_micro
                    .checked_add(current.allowance.committed_micro)
                    .ok_or(CostError::Overflow("reserved plus committed"))?;
                // A reservation can still be charged in its own currency, even one that holds
                // nothing, has expired or was released.
                if currency != current.currency
                    && (held > 0
                        || !self
                            .ledger
                            .reservations_on(&tx, &key, month, false, None, 1)?
                            .reservations
                            .is_empty())
                {
                    return Err(CostError::CurrencyMismatch(format!(
                        "allowance is {} with {held} micro-units held and reservations made in it; it cannot change to {currency}",
                        current.currency
                    )));
                }
                if limit_micro < held {
                    return Err(CostError::BelowSpend {
                        limit_micro,
                        held_micro: held,
                    });
                }
                self.ledger
                    .set_allowance_in(&tx, &key, month, limit_micro, Some(expected))?;
                if currency != current.currency {
                    self.store.update_currency(&tx, scope, month, currency)?;
                }
            }
        }
        let saved = self
            .load_allowance(&tx, scope, month)?
            .ok_or_else(|| crate::invariant("allowance row vanished after write"))?;
        tx.commit()?;
        Ok(saved)
    }

    /// One allowance with its currency.
    pub fn allowance(&self, scope: &Scope, month: &str) -> Result<AllowanceView> {
        month_ok(month)?;
        let conn = self.ledger.connection();
        self.require_channel(conn, scope)?;
        self.load_allowance(conn, scope, month)?
            .ok_or_else(|| CostError::NoAllowanceRow {
                venture: scope.venture.clone(),
                channel: scope.channel.clone(),
                month: month.to_owned(),
            })
    }

    /// Hold an estimate before a paid call, idempotent on the request id.
    pub fn reserve(&self, request: &ReserveRequest) -> Result<Settled> {
        self.reserve_checked(request, false)
    }

    /// As [`CostBook::reserve`] for a dispatch-level ceiling: the route's unit must be one of
    /// [`DISPATCH_UNITS`].
    pub fn reserve_dispatch(&self, request: &ReserveRequest) -> Result<Settled> {
        self.reserve_checked(request, true)
    }

    /// The first failure writes nothing: offline, replay, overrun block, price known, price
    /// qualified, dispatch unit, variance, currency, allowance, zero estimate, estimate fits.
    fn reserve_checked(&self, req: &ReserveRequest, dispatch: bool) -> Result<Settled> {
        non_empty(&req.request_id, "request_id")?;
        non_empty(&req.route_id, "route_id")?;
        month_ok(&req.month)?;
        micro_non_negative(req.estimated_micro, "estimated_micro")?;
        if let Some(c) = req.currency.as_deref() {
            currency_ok(c)?;
        }
        let scope = &req.scope;
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        if req.online == Some(false) {
            return Err(CostError::Offline {
                wire_request: false,
            });
        }
        let key = scope.ledger_key();

        if let Some(existing) = self
            .ledger
            .reservation_by_request_on(&tx, &req.request_id)?
        {
            // The first call's identity includes the price it was reserved at: the route's latest
            // price must still be that version and currency, or this is another request.
            let price_same = self
                .store
                .price(&tx, &req.route_id, None)?
                .is_some_and(|p| {
                    p.version.to_string() == existing.price_version
                        && Some(p.currency.as_str()) == existing.currency()
                });
            let same = existing.scope == key
                && existing.account() == Some(scope.account.as_str())
                && existing.period == req.month
                && existing.route_id == req.route_id
                && existing.estimate_micro == req.estimated_micro
                && req
                    .currency
                    .as_deref()
                    .is_none_or(|c| Some(c) == existing.currency())
                && price_same;
            if !same {
                return Err(CostError::RequestMismatch {
                    request_id: req.request_id.clone(),
                    reservation_id: existing.reservation_id,
                });
            }
            let mut out = self.outcome_of(&tx, scope, &existing)?;
            out.replayed = true;
            return Ok(out);
        }

        if let Some(reservation_id) = self
            .ledger
            .oldest_unacknowledged_overrun_on(&tx, &key, &req.month)?
        {
            return Err(CostError::OverrunUnacknowledged {
                reservation_id,
                venture: scope.venture.clone(),
                channel: scope.channel.clone(),
                month: req.month.clone(),
            });
        }
        let price =
            self.store
                .price(&tx, &req.route_id, None)?
                .ok_or_else(|| CostError::PriceUnknown {
                    route_id: req.route_id.clone(),
                })?;
        if let Some(why) = self.unqualified(&price, req.claimed_now)? {
            return Err(CostError::PriceUnqualified {
                route_id: req.route_id.clone(),
                version: price.version,
                why,
            });
        }
        if dispatch && !DISPATCH_UNITS.contains(&price.unit.as_str()) {
            return Err(CostError::NotDispatchRoute {
                route_id: req.route_id.clone(),
                unit: price.unit,
            });
        }
        if req.enforce_variance {
            self.variance_block(&tx, scope, &req.month, &req.route_id, &price.currency)?;
        }
        if let Some(c) = req.currency.as_deref() {
            if c != price.currency {
                return Err(CostError::CurrencyMismatch(format!(
                    "request currency {c} differs from the price currency {}",
                    price.currency
                )));
            }
        }
        let allowance = self
            .load_allowance(&tx, scope, &req.month)?
            .ok_or_else(|| CostError::AllowanceMissing {
                venture: scope.venture.clone(),
                channel: scope.channel.clone(),
                month: req.month.clone(),
            })?;
        if allowance.currency != price.currency {
            return Err(CostError::CurrencyMismatch(format!(
                "the allowance is {} but route {} prices in {}",
                allowance.currency, req.route_id, price.currency
            )));
        }
        // Nothing held means two paid calls can both pass `remaining`.
        if req.estimated_micro == 0 && price.amount_micro > 0 {
            return Err(CostError::ZeroEstimate {
                route_id: req.route_id.clone(),
            });
        }
        let options =
            ReserveOptions::with_account(scope.account.clone()).currency(price.currency.clone());
        let held = self
            .ledger
            .reserve_in(
                &tx,
                &key,
                &req.request_id,
                &req.month,
                &req.route_id,
                &price.version.to_string(),
                req.estimated_micro,
                &options,
            )
            .map_err(|e| match e {
                SpendError::AllowanceExceeded {
                    estimate_micro,
                    remaining_micro,
                } => CostError::AllowanceExceeded {
                    estimate_micro,
                    remaining_micro,
                    currency: allowance.currency.clone(),
                },
                other => CostError::Ledger(other),
            })?;
        let out = self.outcome_view(&tx, scope, &held)?;
        tx.commit()?;
        Ok(out)
    }

    /// `reserved` -> `in_flight`, just before the wire request is written.
    pub fn mark_in_flight(
        &self,
        scope: &Scope,
        reservation_id: &str,
        online: Option<bool>,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        if online == Some(false) {
            return Err(CostError::Offline { wire_request: true });
        }
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let res = self.settle_context(&tx, scope, reservation_id)?;
        if res.state != ReservationState::Reserved {
            return Err(CostError::InvalidTransition {
                reservation_id: res.reservation_id,
                state: res.state,
                needs: "reserved",
                action: "marked in_flight",
            });
        }
        // A route priced since a zero hold was taken would be sent with nothing held.
        if res.estimate_micro == 0
            && self
                .store
                .price(&tx, &res.route_id, None)?
                .is_none_or(|p| p.amount_micro > 0)
        {
            return Err(CostError::ZeroEstimate {
                route_id: res.route_id,
            });
        }
        let marked = self.ledger.mark_in_flight_in(&tx, &res.reservation_id)?;
        let out = self.outcome_view(&tx, scope, &marked)?;
        tx.commit()?;
        Ok(out)
    }

    fn commit_in_tx(
        &self,
        tx: &Transaction<'_>,
        scope: &Scope,
        reservation_id: &str,
        how: Settle<'_>,
    ) -> Result<Outcome> {
        let res = self.settle_context(tx, scope, reservation_id)?;
        if is_late_charge(&res, &how) {
            return self.count_late_charge(tx, &res, how);
        }
        if !res.state.is_open() {
            return Err(CostError::InvalidTransition {
                reservation_id: res.reservation_id,
                state: res.state,
                needs: "reserved or in_flight",
                action: "committed",
            });
        }
        match how {
            Settle::Unknown(why) => {
                let reason = format!(
                    "billed_unknown: committed at the ceiling {}; {why}",
                    res.estimate_micro
                );
                let out =
                    self.ledger
                        .commit_unknown_in(tx, reservation_id, Some(reason.as_str()))?;
                // The ledger flags a ceiling commit as an overrun so that it blocks; it is shown
                // as billed unknown, not over.
                self.store.set_shown_flags(
                    tx,
                    &res.reservation_id,
                    false,
                    Some(reason.as_str()),
                )?;
                Ok(out)
            }
            Settle::Actual(actual) => {
                let out = self.ledger.commit_in(tx, reservation_id, actual)?;
                if actual > res.estimate_micro {
                    // Only an overrun the allowance could not cover blocks.
                    let difference = actual - res.estimate_micro;
                    let remaining_after = out.allowance.remaining_micro();
                    let over = remaining_after < 0;
                    let reason = if over {
                        format!(
                            "over_reservation: actual {actual} exceeds estimate {} by {difference}; the allowance cannot cover the difference, remaining after commit is {remaining_after} micro-units",
                            res.estimate_micro
                        )
                    } else {
                        self.ledger.acknowledge_overrun_in(
                            tx,
                            reservation_id,
                            Some(COVERED_NOTE),
                        )?;
                        format!("actual exceeds estimate by {difference}; taken from the allowance")
                    };
                    self.store.set_shown_flags(
                        tx,
                        &res.reservation_id,
                        over,
                        Some(reason.as_str()),
                    )?;
                }
                Ok(out)
            }
        }
    }

    /// Count a charge [`is_late_charge`] found. It is never acknowledged here: an overrun it
    /// raises waits for a person, even where the allowance covers it.
    fn count_late_charge(
        &self,
        tx: &Transaction<'_>,
        res: &Reservation,
        how: Settle<'_>,
    ) -> Result<Outcome> {
        let id = res.reservation_id.as_str();
        let (out, over, reason) = match how {
            Settle::Actual(actual) => {
                let out = if res.state == ReservationState::Committed {
                    self.ledger
                        .adjust_actual_in(tx, id, actual, LATE_SOURCE, None)?
                } else {
                    self.ledger.commit_late_in(tx, id, Some(actual))?
                };
                let over = out.reservation.over_reservation;
                let reason = format!(
                    "late_actual: actual {actual} arrived after the {} hold was settled; remaining after commit is {} micro-units",
                    res.estimate_micro,
                    out.allowance.remaining_micro()
                );
                (out, over, reason)
            }
            Settle::Unknown(why) => {
                let out = self.ledger.commit_late_in(tx, id, None)?;
                let reason = format!(
                    "billed_unknown: committed at the ceiling {}; {why}",
                    res.estimate_micro
                );
                (out, false, reason)
            }
        };
        self.store
            .set_shown_flags(tx, id, over, Some(reason.as_str()))?;
        Ok(out)
    }

    fn settle(&self, scope: &Scope, reservation_id: &str, how: Settle<'_>) -> Result<Settled> {
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let settled = self.commit_in_tx(&tx, scope, reservation_id, how)?;
        let out = self.outcome_view(&tx, scope, &settled)?;
        tx.commit()?;
        Ok(out)
    }

    /// Record the actual cost of a `reserved` or `in_flight` reservation. The actual is the
    /// caller's declaration; nothing here reconciles it with a bill. A charge that arrives late is
    /// counted too: on an `expired` or `released` reservation, or above the ceiling of one
    /// committed with the billed amount unknown.
    pub fn commit(
        &self,
        scope: &Scope,
        reservation_id: &str,
        actual_micro: i64,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        micro_non_negative(actual_micro, "actual_micro")?;
        self.settle(scope, reservation_id, Settle::Actual(actual_micro))
    }

    /// A 5xx, timeout, dropped connection or unparsed response: commit at the ceiling with the
    /// billed amount unknown. Never released.
    pub fn commit_unknown(
        &self,
        scope: &Scope,
        reservation_id: &str,
        reason: Option<&str>,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        let why = trimmed_opt(reason).unwrap_or_else(|| "billed amount unknown".to_string());
        self.settle(scope, reservation_id, Settle::Unknown(why.as_str()))
    }

    /// A sibling engine reports a dispatch's actual with its own request id. The same id and
    /// reservation and actual again changes nothing; anything else under the id is refused.
    /// While the bill is unknown the reports add up, and the count moves only once their sum
    /// passes what is already counted.
    pub fn report_dispatch_actual(
        &self,
        scope: &Scope,
        reservation_id: &str,
        engine_request_id: &str,
        actual_micro: i64,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        non_empty(engine_request_id, "engine_request_id")?;
        micro_non_negative(actual_micro, "actual_micro")?;
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let res = self.settle_context(&tx, scope, reservation_id)?;
        // Reports are stored and summed under the ledger's spelling of the id, not the caller's.
        let reservation_id = res.reservation_id.as_str();
        if let Some((stored_id, actual)) = self.store.dispatch_report(&tx, engine_request_id)? {
            if stored_id != reservation_id || actual != actual_micro {
                return Err(CostError::DispatchMismatch {
                    engine_request_id: engine_request_id.to_owned(),
                    actual_micro: actual,
                    reservation_id: stored_id,
                });
            }
            return self.outcome_of(&tx, scope, &res);
        }
        let committed = res.state == ReservationState::Committed;
        let counted = res.committed_micro.unwrap_or(0);
        // `None`: the ledger is left as it is.
        let settled = if committed && res.billed_unknown() {
            let total = self
                .store
                .dispatch_reported_micro(&tx, reservation_id)?
                .saturating_add(actual_micro);
            if total > counted {
                Some(self.count_late_charge(&tx, &res, Settle::Actual(total))?)
            } else {
                None
            }
        } else if committed && actual_micro > 0 {
            // Each engine request id is its own call: its cost is added to what is already counted.
            let total = counted.saturating_add(actual_micro);
            Some(self.count_late_charge(&tx, &res, Settle::Actual(total))?)
        } else {
            Some(self.commit_in_tx(&tx, scope, reservation_id, Settle::Actual(actual_micro))?)
        };
        let recorded_at = self.host.format_instant(self.host.now());
        self.store.insert_dispatch_report(
            &tx,
            engine_request_id,
            reservation_id,
            actual_micro,
            &recorded_at,
        )?;
        let out = match settled {
            Some(settled) => self.outcome_view(&tx, scope, &settled)?,
            None => self.outcome_of(&tx, scope, &res)?,
        };
        tx.commit()?;
        Ok(out)
    }

    /// Return a `reserved` estimate to the allowance. An `in_flight` reservation is refused: its
    /// request may have been sent, so it is committed ([`CostBook::commit`] with the known cost,
    /// or [`CostBook::commit_unknown`]) unless [`CostBook::release_in_flight`] applies.
    pub fn release(
        &self,
        scope: &Scope,
        reservation_id: &str,
        reason: Option<&str>,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        let reason = trimmed_opt(reason);
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let res = self.settle_context(&tx, scope, reservation_id)?;
        if res.state != ReservationState::Reserved {
            return Err(CostError::InvalidTransition {
                reservation_id: res.reservation_id,
                state: res.state,
                needs: "reserved",
                action: "released",
            });
        }
        let closed = self
            .ledger
            .release_in(&tx, &res.reservation_id, reason.as_deref())?;
        let out = self.outcome_view(&tx, scope, &closed)?;
        tx.commit()?;
        Ok(out)
    }

    /// Return the estimate of an `in_flight` reservation whose request cost nothing, as the
    /// caller states in `outcome`. A status that is not a validation or auth error is refused, as
    /// is any other state.
    pub fn release_in_flight(
        &self,
        scope: &Scope,
        reservation_id: &str,
        outcome: NotCharged,
        reason: Option<&str>,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        let stated = match outcome {
            NotCharged::NotWritten => {
                "connection failed before the request was written".to_string()
            }
            NotCharged::Refused { status } if REFUSED_STATUSES.contains(&status) => {
                format!("refused with status {status} and no usage")
            }
            NotCharged::Refused { status } => {
                return Err(CostError::BadInput(format!(
                    "status {status} is not a validation or auth error: commit the reservation"
                )));
            }
        };
        let reason = match trimmed_opt(reason) {
            Some(why) => format!("{stated}; {why}"),
            None => stated,
        };
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let res = self.settle_context(&tx, scope, reservation_id)?;
        if res.state != ReservationState::InFlight {
            return Err(CostError::InvalidTransition {
                reservation_id: res.reservation_id,
                state: res.state,
                needs: "in_flight",
                action: "released as not charged",
            });
        }
        let closed = self
            .ledger
            .release_in(&tx, &res.reservation_id, Some(reason.as_str()))?;
        let out = self.outcome_view(&tx, scope, &closed)?;
        tx.commit()?;
        Ok(out)
    }

    /// Settle this account's stale leases: `reserved` ones return their estimates, `in_flight`
    /// ones are committed at their ceiling. Returns both lists (reserved first, oldest first) and
    /// the sum released. A claimed instant earlier than the host's clock expires less; a later
    /// one changes nothing.
    pub fn expire_stale(
        &self,
        scope: &Scope,
        older_than_secs: i64,
        claimed_now: Option<i64>,
    ) -> Result<(Vec<Shown>, i64)> {
        if older_than_secs < 0 {
            return Err(CostError::BadInput(
                "older_than_secs must not be negative".into(),
            ));
        }
        let lag = claimed_now.map_or(0, |at| self.host.now().saturating_sub(at).max(0));
        let horizon = older_than_secs
            .checked_add(lag)
            .ok_or(CostError::Overflow("older_than_secs"))?;
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let settled = self.ledger.expire_stale_account_in(
            &tx,
            &scope.ledger_key(),
            &scope.account,
            horizon,
        )?;
        let released = settled.released_micro;
        let mut reserved = settled.expired;
        let mut in_flight = settled.committed_at_ceiling;
        reserved.sort_by(|a, b| {
            (a.created_at, &a.reservation_id).cmp(&(b.created_at, &b.reservation_id))
        });
        in_flight.sort_by(|a, b| {
            (a.created_at, &a.reservation_id).cmp(&(b.created_at, &b.reservation_id))
        });

        let mut expired = Vec::new();
        for res in &reserved {
            let reason = format!(
                "expired: reserved at {} and older than {older_than_secs} seconds; the estimate is released",
                self.host.format_instant(res.created_at)
            );
            self.store
                .set_shown_flags(&tx, &res.reservation_id, false, Some(reason.as_str()))?;
            expired.push(self.shown(&tx, res)?);
        }
        for res in &in_flight {
            let started_at = self
                .host
                .format_instant(res.in_flight_at.unwrap_or(res.created_at));
            let reason = format!(
                "lease_expired_in_flight: in flight since {started_at} and older than {older_than_secs} seconds; committed at the ceiling {} with billed unknown, not released",
                res.estimate_micro
            );
            self.store
                .set_shown_flags(&tx, &res.reservation_id, true, Some(reason.as_str()))?;
            expired.push(self.shown(&tx, res)?);
        }
        tx.commit()?;
        Ok((expired, released))
    }

    /// Record that a person saw a flagged reservation. Once every flagged one on the allowance is
    /// acknowledged, paid calls on it are allowed again.
    pub fn acknowledge_overrun(
        &self,
        scope: &Scope,
        reservation_id: &str,
        note: Option<&str>,
    ) -> Result<Settled> {
        non_empty(reservation_id, "reservation_id")?;
        self.authorize(&MoneyWrite::AcknowledgeOverrun {
            scope,
            reservation_id,
        })?;
        let note = trimmed_opt(note);
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let res = self.settle_context(&tx, scope, reservation_id)?;
        if !self.shown(&tx, &res)?.over_reservation && !res.billed_unknown() {
            return Err(CostError::NothingToAcknowledge(res.reservation_id));
        }
        self.ledger
            .acknowledge_overrun_in(&tx, &res.reservation_id, note.as_deref())?;
        let out = self.outcome_of(&tx, scope, &res)?;
        tx.commit()?;
        Ok(out)
    }
}

/// Whether this settles a charge the reservation no longer holds: its hold was given back, or it
/// was committed at its ceiling with the billed amount unknown and the real cost is above that.
fn is_late_charge(res: &Reservation, how: &Settle<'_>) -> bool {
    match res.state {
        ReservationState::Expired | ReservationState::Released => !matches!(how, Settle::Actual(0)),
        ReservationState::Committed => {
            res.billed_unknown()
                && matches!(how, Settle::Actual(a) if res.committed_micro.is_some_and(|c| *a > c))
        }
        ReservationState::Reserved | ReservationState::InFlight => false,
    }
}
