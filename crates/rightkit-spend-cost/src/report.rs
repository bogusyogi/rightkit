//! Variance flags, their acknowledgement and the monthly report.

use std::collections::BTreeMap;

use rightkit_spend::rusqlite::Connection;
use rightkit_spend::ReservationState;

use crate::ports::{CostStore, Host, MoneyWrite, Scope, VarianceAckRow};
use crate::price::INFRA_UNITS;
use crate::{month_ok, non_empty, CostBook, CostError, Result};

/// Per-route figures. Forecast is committed plus open estimates; variance is measured against the
/// committed estimates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteLine {
    pub route_id: String,
    /// `reserved` and `in_flight`.
    pub count_reserved: i64,
    pub count_committed: i64,
    pub count_released: i64,
    pub count_expired: i64,
    pub open_micro: i64,
    pub forecast_micro: i64,
    pub measured_micro: i64,
    pub variance_micro: i64,
    pub over_reservations: i64,
    pub count_billed_unknown: i64,
    /// Basis points of the committed estimates; None when they total zero.
    pub variance_bp: Option<i64>,
    /// `variance_pct` (over 20%), `variance_abs` (over 10 USD), `billed_unknown`, `overrun`.
    pub variance_flags: Vec<String>,
    pub variance_acknowledged: bool,
}

/// One infrastructure line: `priced` or `unpriced`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfraLine {
    pub route_id: String,
    pub status: String,
    pub reason: Option<String>,
}

/// One venture, channel and month.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendSummary {
    pub currency: String,
    pub limit_micro: i64,
    pub reserved_micro: i64,
    pub committed_micro: i64,
    pub remaining_micro: i64,
    pub reconciles: bool,
    pub routes: Vec<RouteLine>,
    /// `complete`, or `incomplete` when a named infrastructure line is unpriced.
    pub total_status: String,
    pub infra: Vec<InfraLine>,
}

/// A recorded variance acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarianceAck {
    pub flags: Vec<String>,
    pub measured_micro: i64,
    pub acknowledged_at: String,
}

#[derive(Default)]
struct RouteAcc {
    reserved: i64,
    committed: i64,
    released: i64,
    expired: i64,
    open: i64,
    forecast: i64,
    measured: i64,
    over: i64,
    unknown: i64,
}

/// A gap over 20% of the forecast or, in USD, over 10 USD; a billed-unknown record; an overrun.
fn variance_flags(
    forecast: i64,
    measured: i64,
    billed_unknown: i64,
    over: i64,
    currency: &str,
) -> (Option<i64>, Vec<String>) {
    let diff = i128::from(measured) - i128::from(forecast);
    let gap = diff.abs();
    let bp = if forecast > 0 {
        i64::try_from(diff * 10_000 / i128::from(forecast)).ok()
    } else {
        None
    };
    let mut flags = Vec::new();
    if gap * 5 > i128::from(forecast) {
        flags.push("variance_pct".to_string());
    }
    if currency == "USD" && gap > 10_000_000 {
        flags.push("variance_abs".to_string());
    }
    if billed_unknown > 0 {
        flags.push("billed_unknown".to_string());
    }
    if over > 0 {
        flags.push("overrun".to_string());
    }
    (bp, flags)
}

fn sum(total: i64, amount: i64, what: &'static str) -> Result<i64> {
    total.checked_add(amount).ok_or(CostError::Overflow(what))
}

impl<S: CostStore, H: Host> CostBook<S, H> {
    /// The estimates and actuals of a route's committed reservations.
    fn committed_totals(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        route_id: &str,
    ) -> Result<(i64, i64)> {
        Ok(self
            .ledger
            .route_totals_by_state_on(conn, &scope.ledger_key(), month)?
            .into_iter()
            .find(|t| t.route_id == route_id && t.state == ReservationState::Committed)
            .map_or((0, 0), |t| (t.estimated_micro, t.committed_micro)))
    }

    /// Whether the stored acknowledgement covers the route's current committed estimates and
    /// measured total.
    fn variance_acked(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        route_id: &str,
        (forecast, measured): (i64, i64),
    ) -> Result<bool> {
        Ok(self.store.variance_ack(conn, scope, month, route_id)?
            == Some((measured, Some(forecast))))
    }

    /// Refuses a route paused by an unacknowledged `variance_pct` or `variance_abs` flag.
    /// Billed-unknown and overrun flags block through the overrun acknowledgement.
    pub(crate) fn variance_block(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        route_id: &str,
        currency: &str,
    ) -> Result<()> {
        let (forecast, measured) = self.committed_totals(conn, scope, month, route_id)?;
        let (_, flags) = variance_flags(forecast, measured, 0, 0, currency);
        if flags.is_empty()
            || self.variance_acked(conn, scope, month, route_id, (forecast, measured))?
        {
            return Ok(());
        }
        Err(CostError::VarianceUnacknowledged {
            route_id: route_id.to_owned(),
            flags: flags.join(", "),
            measured,
            forecast,
        })
    }

    /// A dated note that lets a flagged route route again. It covers the committed estimates and
    /// measured total at this time; a later commit on the route flags it again.
    pub fn acknowledge_variance(
        &self,
        scope: &Scope,
        month: &str,
        route_id: &str,
        note: &str,
    ) -> Result<VarianceAck> {
        month_ok(month)?;
        non_empty(route_id, "route_id")?;
        non_empty(note, "note")?;
        self.authorize(&MoneyWrite::AcknowledgeVariance {
            scope,
            month,
            route_id,
        })?;
        let tx = self.begin()?;
        self.require_channel(&tx, scope)?;
        let (forecast, measured) = self.committed_totals(&tx, scope, month, route_id)?;
        let currency = self
            .load_allowance(&tx, scope, month)?
            .ok_or_else(|| CostError::AllowanceMissing {
                venture: scope.venture.clone(),
                channel: scope.channel.clone(),
                month: month.to_owned(),
            })?
            .currency;
        let (_, flags) = variance_flags(forecast, measured, 0, 0, &currency);
        if flags.is_empty() {
            return Err(CostError::NoVarianceFlag(route_id.to_owned()));
        }
        let acknowledged_at = self.host.format_instant(self.host.now());
        self.store.put_variance_ack(
            &tx,
            &VarianceAckRow {
                scope,
                month,
                route_id,
                measured_micro: measured,
                forecast_micro: forecast,
                acknowledged_at: &acknowledged_at,
                note: note.trim(),
            },
        )?;
        tx.commit()?;
        Ok(VarianceAck {
            flags,
            measured_micro: measured,
            acknowledged_at,
        })
    }

    /// Totals from the allowance row, per-route figures from the reservations. An unpriced
    /// infrastructure line marks the total incomplete and never blocks routing.
    pub fn report(
        &self,
        scope: &Scope,
        month: &str,
        infra_route_ids: &[String],
        claimed_now: Option<i64>,
    ) -> Result<SpendSummary> {
        month_ok(month)?;
        let conn = self.ledger.connection();
        self.require_channel(conn, scope)?;
        let view = self.load_allowance(conn, scope, month)?.ok_or_else(|| {
            CostError::AllowanceMissing {
                venture: scope.venture.clone(),
                channel: scope.channel.clone(),
                month: month.to_owned(),
            }
        })?;
        let key = scope.ledger_key();
        let totals = self.ledger.report_on(conn, &key, month)?;

        let mut by_route: BTreeMap<String, RouteAcc> = BTreeMap::new();
        let mut after: Option<String> = None;
        loop {
            let page =
                self.ledger
                    .reservations_on(conn, &key, month, false, after.as_deref(), 1000)?;
            for res in &page.reservations {
                // Only the flag: a report does not need the price version to be a number.
                let over = self
                    .store
                    .shown_flags(conn, &res.reservation_id)?
                    .map_or(res.over_reservation, |(over, _)| over);
                let acc = by_route.entry(res.route_id.clone()).or_default();
                match res.state {
                    ReservationState::Reserved | ReservationState::InFlight => {
                        acc.reserved += 1;
                        acc.open = sum(acc.open, res.estimate_micro, "open total")?;
                    }
                    ReservationState::Committed => {
                        acc.committed += 1;
                        acc.forecast = sum(acc.forecast, res.estimate_micro, "forecast total")?;
                        acc.measured = sum(
                            acc.measured,
                            res.committed_micro.unwrap_or(0),
                            "measured total",
                        )?;
                        if over {
                            acc.over += 1;
                        }
                        if res.billed_unknown() {
                            acc.unknown += 1;
                        }
                    }
                    ReservationState::Released => acc.released += 1,
                    ReservationState::Expired => acc.expired += 1,
                }
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }

        let mut routes = Vec::new();
        for (route_id, acc) in by_route {
            let forecast = sum(acc.forecast, acc.open, "forecast total")?;
            let variance = acc
                .measured
                .checked_sub(acc.forecast)
                .ok_or(CostError::Overflow("variance"))?;
            let (variance_bp, flags) = variance_flags(
                acc.forecast,
                acc.measured,
                acc.unknown,
                acc.over,
                &view.currency,
            );
            let acknowledged = !flags.is_empty()
                && self.variance_acked(
                    conn,
                    scope,
                    month,
                    &route_id,
                    (acc.forecast, acc.measured),
                )?;
            routes.push(RouteLine {
                route_id,
                count_reserved: acc.reserved,
                count_committed: acc.committed,
                count_released: acc.released,
                count_expired: acc.expired,
                open_micro: acc.open,
                forecast_micro: forecast,
                measured_micro: acc.measured,
                variance_micro: variance,
                over_reservations: acc.over,
                count_billed_unknown: acc.unknown,
                variance_bp,
                variance_flags: flags,
                variance_acknowledged: acknowledged,
            });
        }

        let mut infra = Vec::new();
        for id in infra_route_ids {
            let reason = match self.store.price(conn, id, None)? {
                None => Some("no price row".to_string()),
                Some(p) => self.unqualified(&p, claimed_now)?.or_else(|| {
                    (!INFRA_UNITS.contains(&p.unit.as_str()))
                        .then(|| format!("unit {} is not an infrastructure unit", p.unit))
                }),
            };
            infra.push(InfraLine {
                route_id: id.clone(),
                status: if reason.is_none() {
                    "priced"
                } else {
                    "unpriced"
                }
                .to_string(),
                reason,
            });
        }
        let total_status = if infra.iter().any(|l| l.status != "priced") {
            "incomplete"
        } else {
            "complete"
        };
        Ok(SpendSummary {
            currency: view.currency,
            limit_micro: view.allowance.limit_micro,
            reserved_micro: view.allowance.reserved_micro,
            committed_micro: view.allowance.committed_micro,
            remaining_micro: view.allowance.remaining_micro(),
            reconciles: totals.reconciles,
            routes,
            total_status: total_status.to_string(),
            infra,
        })
    }
}
