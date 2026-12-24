//! Price rows, their qualification, safety factors and the ceiling.

use crate::ports::{CostStore, Host, MoneyWrite};
use crate::{currency_ok, micro_non_negative, non_empty, trimmed_opt, CostBook, CostError, Result};

/// A price qualifies only when fetched no more than this many days before now (inclusive).
pub const PRICE_MAX_AGE_DAYS: i64 = 60;

const DAY_SECS: i64 = 86_400;

/// Price units. A row's unit is set by the caller, never inferred.
pub const PRICE_UNITS: [&str; 12] = [
    "per_1M_input",
    "per_1M_output",
    "per_1M_cache_read",
    "per_1M_cache_write",
    "per_request",
    "per_read",
    "per_GB_month",
    "per_GB_egress",
    "per_server_month",
    "per_acquisition",
    "per_minute_audio",
    "per_asset",
];

/// Units a dispatch-level reservation may be priced in.
pub const DISPATCH_UNITS: [&str; 5] = [
    "per_request",
    "per_acquisition",
    "per_minute_audio",
    "per_asset",
    "per_read",
];

/// Units of an infrastructure line.
pub const INFRA_UNITS: [&str; 3] = ["per_GB_month", "per_GB_egress", "per_server_month"];

/// One stored price row version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Price {
    pub route_id: String,
    pub version: i64,
    pub provider: String,
    pub model_slug: String,
    pub unit: String,
    /// Micro-units of `currency` per one `unit`.
    pub amount_micro: i64,
    pub currency: String,
    pub source_url: Option<String>,
    pub source_path_line: Option<String>,
    /// The instant the source was read, in the host's text form.
    pub fetched_at: String,
    pub verified_by: Option<String>,
    pub created_at: String,
}

/// A price to append as the next version of its route.
#[derive(Clone, Debug)]
pub struct NewPrice {
    pub route_id: String,
    pub provider: String,
    pub model_slug: String,
    pub unit: String,
    pub amount_micro: i64,
    pub currency: String,
    pub source_url: Option<String>,
    pub source_path_line: Option<String>,
    pub fetched_at: String,
    pub verified_by: Option<String>,
}

/// A price row with its qualification. `reason` is set only when not qualified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceView {
    pub price: Price,
    pub qualified: bool,
    pub reason: Option<String>,
}

/// One stored safety factor version. 1000 is x1.0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyFactor {
    pub route_id: String,
    pub version: i64,
    pub factor_milli: i64,
    pub declared_by: String,
    pub basis: Option<String>,
    pub created_at: String,
}

/// The most one call can cost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ceiling {
    pub estimated_input_tokens: i64,
    pub ceiling_input_tokens: i64,
    pub factor_milli: i64,
    pub factor_version: i64,
    pub max_tokens: i64,
    pub input_ceiling_micro: i64,
    pub output_ceiling_micro: i64,
    pub ceiling_micro: i64,
    pub currency: String,
}

/// None when the row qualifies at `now`; otherwise the reason it does not.
fn qualification(verified_by: Option<&str>, fetched: i64, now: i64) -> Option<String> {
    let verified = verified_by.is_some_and(|v| !v.trim().is_empty());
    if !verified {
        return Some("unverified: no verified_by".to_string());
    }
    if fetched > now {
        return Some("fetched_at is after now".to_string());
    }
    let oldest = now.saturating_sub(PRICE_MAX_AGE_DAYS * DAY_SECS);
    if fetched < oldest {
        return Some(format!(
            "fetched_at is more than {PRICE_MAX_AGE_DAYS} days before now"
        ));
    }
    None
}

/// Ceiling division of a non-negative `n` by a positive `d`.
fn ceil_div(n: i128, d: i128) -> i128 {
    n / d + i128::from(n % d != 0)
}

fn product(a: i128, b: i128, what: &'static str) -> Result<i128> {
    a.checked_mul(b).ok_or(CostError::Overflow(what))
}

fn micro_of(v: i128, what: &'static str) -> Result<i64> {
    i64::try_from(v).map_err(|_| CostError::Overflow(what))
}

impl<S: CostStore, H: Host> CostBook<S, H> {
    /// Why `price` does not qualify: judged at the host's clock and, when the caller claims an
    /// instant, at that one too.
    pub(crate) fn unqualified(
        &self,
        price: &Price,
        claimed_now: Option<i64>,
    ) -> Result<Option<String>> {
        let fetched = self
            .host
            .parse_instant(&price.fetched_at, "fetched_at")
            .map_err(CostError::BadInput)?;
        let verified_by = price.verified_by.as_deref();
        Ok(qualification(verified_by, fetched, self.host.now())
            .or_else(|| claimed_now.and_then(|at| qualification(verified_by, fetched, at))))
    }

    fn price_view(&self, price: Price, claimed_now: Option<i64>) -> Result<PriceView> {
        let reason = self.unqualified(&price, claimed_now)?;
        Ok(PriceView {
            qualified: reason.is_none(),
            reason,
            price,
        })
    }

    /// Append the next version of a route's price. Always a new row, never an edit.
    pub fn put_price(&self, new: &NewPrice, claimed_now: Option<i64>) -> Result<PriceView> {
        non_empty(&new.route_id, "route_id")?;
        non_empty(&new.provider, "provider")?;
        non_empty(&new.model_slug, "model_slug")?;
        if !PRICE_UNITS.contains(&new.unit.as_str()) {
            return Err(CostError::BadInput(format!(
                "unit must be one of {}, got {}",
                PRICE_UNITS.join(", "),
                new.unit
            )));
        }
        currency_ok(&new.currency)?;
        micro_non_negative(new.amount_micro, "amount_micro")?;
        let source_url = trimmed_opt(new.source_url.as_deref());
        let source_path_line = trimmed_opt(new.source_path_line.as_deref());
        if source_url.is_none() && source_path_line.is_none() {
            return Err(CostError::BadInput(
                "a price row needs source_url or source_path_line".into(),
            ));
        }
        let fetched = self
            .host
            .parse_instant(&new.fetched_at, "fetched_at")
            .map_err(CostError::BadInput)?;
        self.authorize(&MoneyWrite::PutPrice(new))?;

        let tx = self.begin()?;
        let version = self
            .store
            .price(&tx, &new.route_id, None)?
            .map_or(Some(1), |p| p.version.checked_add(1))
            .ok_or(CostError::Overflow("price version"))?;
        let price = Price {
            route_id: new.route_id.clone(),
            version,
            provider: new.provider.clone(),
            model_slug: new.model_slug.clone(),
            unit: new.unit.clone(),
            amount_micro: new.amount_micro,
            currency: new.currency.clone(),
            source_url,
            source_path_line,
            fetched_at: self.host.format_instant(fetched),
            verified_by: trimmed_opt(new.verified_by.as_deref()),
            created_at: self.host.format_instant(self.host.now()),
        };
        self.store.insert_price(&tx, &price)?;
        tx.commit()?;
        self.price_view(price, claimed_now)
    }

    /// One version of a route's price (the latest when `version` is None).
    pub fn price(
        &self,
        route_id: &str,
        version: Option<i64>,
        claimed_now: Option<i64>,
    ) -> Result<PriceView> {
        non_empty(route_id, "route_id")?;
        let price = self
            .store
            .price(self.ledger.connection(), route_id, version)?
            .ok_or_else(|| CostError::NoPriceRow {
                route_id: route_id.to_owned(),
            })?;
        self.price_view(price, claimed_now)
    }

    /// The latest version of each route, or every version with `include_history`.
    pub fn prices(
        &self,
        include_history: bool,
        claimed_now: Option<i64>,
    ) -> Result<Vec<PriceView>> {
        self.store
            .prices(self.ledger.connection(), include_history)?
            .into_iter()
            .map(|p| self.price_view(p, claimed_now))
            .collect()
    }

    /// Declare the input safety factor of a route. Appends a version.
    pub fn set_safety_factor(
        &self,
        route_id: &str,
        factor_milli: i64,
        declared_by: &str,
        basis: Option<&str>,
    ) -> Result<SafetyFactor> {
        non_empty(route_id, "route_id")?;
        non_empty(declared_by, "declared_by")?;
        if factor_milli < 1000 {
            return Err(CostError::BadInput(format!(
                "factor_milli must be at least 1000 (x1.0), got {factor_milli}"
            )));
        }
        self.authorize(&MoneyWrite::SetSafetyFactor {
            route_id,
            factor_milli,
            declared_by,
        })?;
        let tx = self.begin()?;
        let version = self
            .store
            .safety_factor(&tx, route_id)?
            .map_or(Some(1), |f| f.version.checked_add(1))
            .ok_or(CostError::Overflow("safety factor version"))?;
        let factor = SafetyFactor {
            route_id: route_id.to_owned(),
            version,
            factor_milli,
            declared_by: declared_by.trim().to_string(),
            basis: trimmed_opt(basis),
            created_at: self.host.format_instant(self.host.now()),
        };
        self.store.insert_safety_factor(&tx, &factor)?;
        tx.commit()?;
        Ok(factor)
    }

    fn qualified_price(&self, route_id: &str, claimed_now: Option<i64>) -> Result<Price> {
        let price = self
            .store
            .price(self.ledger.connection(), route_id, None)?
            .ok_or_else(|| CostError::PriceUnknown {
                route_id: route_id.to_owned(),
            })?;
        if let Some(why) = self.unqualified(&price, claimed_now)? {
            return Err(CostError::PriceUnqualified {
                route_id: route_id.to_owned(),
                version: price.version,
                why,
            });
        }
        Ok(price)
    }

    /// `input ceiling + max_tokens x output price`. Input tokens are the byte estimate (4 bytes
    /// per token, rounded up) times the input route's declared safety factor, rounded up. Both
    /// prices must qualify. Reads only; reserve with the returned `ceiling_micro`.
    pub fn ceiling(
        &self,
        input_route_id: &str,
        output_route_id: &str,
        input_bytes: i64,
        max_tokens: i64,
        claimed_now: Option<i64>,
    ) -> Result<Ceiling> {
        non_empty(input_route_id, "input_route_id")?;
        non_empty(output_route_id, "output_route_id")?;
        micro_non_negative(input_bytes, "input_bytes")?;
        if max_tokens < 1 {
            return Err(CostError::BadInput(format!(
                "max_tokens must be at least 1, got {max_tokens}"
            )));
        }
        let p_in = self.qualified_price(input_route_id, claimed_now)?;
        let p_out = self.qualified_price(output_route_id, claimed_now)?;
        for (price, unit, name) in [
            (&p_in, "per_1M_input", "input route unit"),
            (&p_out, "per_1M_output", "output route unit"),
        ] {
            if price.unit != unit {
                return Err(CostError::BadInput(format!(
                    "{name} must be one of {unit}, got {}",
                    price.unit
                )));
            }
        }
        if p_in.currency != p_out.currency {
            return Err(CostError::CurrencyMismatch(format!(
                "input prices in {} but output in {}",
                p_in.currency, p_out.currency
            )));
        }
        let factor = self
            .store
            .safety_factor(self.ledger.connection(), input_route_id)?
            .ok_or_else(|| CostError::SafetyFactorMissing(input_route_id.to_owned()))?;
        let estimated = ceil_div(i128::from(input_bytes), 4);
        let tokens = ceil_div(
            product(estimated, i128::from(factor.factor_milli), "ceiling tokens")?,
            1000,
        );
        let input_micro = ceil_div(
            product(tokens, i128::from(p_in.amount_micro), "input ceiling")?,
            1_000_000,
        );
        let output_micro = ceil_div(
            product(
                i128::from(max_tokens),
                i128::from(p_out.amount_micro),
                "output ceiling",
            )?,
            1_000_000,
        );
        let total = input_micro
            .checked_add(output_micro)
            .ok_or(CostError::Overflow("ceiling"))?;
        Ok(Ceiling {
            estimated_input_tokens: micro_of(estimated, "estimated tokens")?,
            ceiling_input_tokens: micro_of(tokens, "ceiling tokens")?,
            factor_milli: factor.factor_milli,
            factor_version: factor.version,
            max_tokens,
            input_ceiling_micro: micro_of(input_micro, "input ceiling")?,
            output_ceiling_micro: micro_of(output_micro, "output ceiling")?,
            ceiling_micro: micro_of(total, "ceiling")?,
            currency: p_in.currency,
        })
    }
}
