//! What the app supplies: its own tables ([`CostStore`]), the clock, the instant text form and the
//! author check ([`Host`]).

use rightkit_spend::rusqlite::{self, Connection};

use crate::price::{NewPrice, Price, SafetyFactor};

/// Venture, channel and account. The allowance is keyed by venture and channel; the account is
/// stored on each reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub venture: String,
    pub channel: String,
    pub account: String,
}

impl Scope {
    /// The ledger scope of an allowance: `venture/channel`, each part with `%` and `/`
    /// percent-escaped so that no two pairs give one key. Stored in existing ledgers.
    pub fn ledger_key(&self) -> String {
        let part = |s: &str| s.replace('%', "%25").replace('/', "%2F");
        format!("{}/{}", part(&self.venture), part(&self.channel))
    }
}

/// A write that changes what may be charged, put to [`Host::authorize`] before anything is written.
/// Exhaustive on purpose: a new kind of write must not fall into an app's catch-all arm.
#[derive(Debug)]
pub enum MoneyWrite<'a> {
    PutPrice(&'a NewPrice),
    SetAllowance {
        scope: &'a Scope,
        month: &'a str,
        limit_micro: i64,
        currency: &'a str,
    },
    AcknowledgeOverrun {
        scope: &'a Scope,
        reservation_id: &'a str,
    },
    AcknowledgeVariance {
        scope: &'a Scope,
        month: &'a str,
        route_id: &'a str,
    },
    SetSafetyFactor {
        route_id: &'a str,
        factor_milli: i64,
        declared_by: &'a str,
    },
}

/// The app's clock, instant text and author check.
pub trait Host: Send + Sync + 'static {
    /// Unix seconds from the app's own clock. Never a value taken from a request.
    fn now(&self) -> i64;
    /// The stored text of an instant.
    fn format_instant(&self, secs: i64) -> String;
    /// The instant of a stored or entered text; `what` names the field in the error.
    fn parse_instant(&self, raw: &str, what: &str) -> Result<i64, String>;
    /// Whether the current author may make this write; the error says why not. The app knows who
    /// is calling; this crate does not, and there is no default that allows.
    fn authorize(&self, write: &MoneyWrite<'_>) -> Result<(), String>;
}

/// A failure of the app's tables.
#[derive(Debug)]
pub struct StoreError(pub String);

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self(e.to_string())
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

/// The variance acknowledgement [`CostStore::put_variance_ack`] stores for one route and month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VarianceAckRow<'a> {
    pub scope: &'a Scope,
    pub month: &'a str,
    pub route_id: &'a str,
    pub measured_micro: i64,
    pub forecast_micro: i64,
    pub acknowledged_at: &'a str,
    pub note: &'a str,
}

/// The app's own tables, beside the ledger's `spend_*` tables in one database. Every call gets the
/// connection that holds the ledger's transaction, so its rows commit or roll back with it.
pub trait CostStore {
    /// Whether exactly this venture, channel and account is a stored channel.
    fn channel_known(&self, conn: &Connection, scope: &Scope) -> StoreResult<bool>;

    /// The given version of the exact route id, or its highest version when `None`.
    fn price(
        &self,
        conn: &Connection,
        route_id: &str,
        version: Option<i64>,
    ) -> StoreResult<Option<Price>>;
    /// Every route's highest version ordered by route id, or with `include_history` every version
    /// ordered by route id then version.
    fn prices(&self, conn: &Connection, include_history: bool) -> StoreResult<Vec<Price>>;
    fn insert_price(&self, conn: &Connection, price: &Price) -> StoreResult<()>;

    fn currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
    ) -> StoreResult<Option<String>>;
    fn insert_currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        currency: &str,
    ) -> StoreResult<()>;
    fn update_currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        currency: &str,
    ) -> StoreResult<()>;

    /// The `over_reservation` flag and reason shown instead of the ledger's, if any.
    fn shown_flags(
        &self,
        conn: &Connection,
        reservation_id: &str,
    ) -> StoreResult<Option<(bool, Option<String>)>>;
    /// Insert or replace.
    fn set_shown_flags(
        &self,
        conn: &Connection,
        reservation_id: &str,
        over_reservation: bool,
        reason: Option<&str>,
    ) -> StoreResult<()>;

    /// `(reservation_id, actual_micro)` stored for an engine request id.
    fn dispatch_report(
        &self,
        conn: &Connection,
        engine_request_id: &str,
    ) -> StoreResult<Option<(String, i64)>>;
    fn insert_dispatch_report(
        &self,
        conn: &Connection,
        engine_request_id: &str,
        reservation_id: &str,
        actual_micro: i64,
        recorded_at: &str,
    ) -> StoreResult<()>;
    /// The sum of the `actual_micro` of every dispatch report stored for a reservation; 0 if none.
    fn dispatch_reported_micro(&self, conn: &Connection, reservation_id: &str) -> StoreResult<i64>;

    /// The highest version of a route's safety factor.
    fn safety_factor(&self, conn: &Connection, route_id: &str)
        -> StoreResult<Option<SafetyFactor>>;
    fn insert_safety_factor(&self, conn: &Connection, factor: &SafetyFactor) -> StoreResult<()>;

    /// The measured total and the forecast (committed estimates) the stored acknowledgement
    /// covers. The forecast is `None` on a row stored without one, which covers nothing.
    fn variance_ack(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        route_id: &str,
    ) -> StoreResult<Option<(i64, Option<i64>)>>;
    /// Insert or replace.
    fn put_variance_ack(&self, conn: &Connection, ack: &VarianceAckRow<'_>) -> StoreResult<()>;
}
