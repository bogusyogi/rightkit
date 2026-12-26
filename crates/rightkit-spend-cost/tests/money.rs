//! The refusals that keep a charge from getting easier, over a real SQLite ledger and the app
//! tables' shape.
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

use rightkit_spend::rusqlite::{params, Connection, OptionalExtension, Row};
use rightkit_spend::ReservationState;
use rightkit_spend_cost::{
    CostBook, CostStore, Host, MoneyWrite, NewPrice, NotCharged, Price, ReserveRequest,
    SafetyFactor, Scope, StoreResult, VarianceAckRow, PRICE_MAX_AGE_DAYS,
};

const DAY: i64 = 86_400;
const NOW: i64 = 1_000 * DAY;
const MONTH: &str = "2026-10";

struct TestHost {
    now: AtomicI64,
    allow: AtomicBool,
}

impl Host for TestHost {
    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    fn format_instant(&self, secs: i64) -> String {
        secs.to_string()
    }
    fn parse_instant(&self, raw: &str, what: &str) -> Result<i64, String> {
        raw.parse().map_err(|_| format!("{what} is not an instant"))
    }
    fn authorize(&self, _write: &MoneyWrite<'_>) -> Result<(), String> {
        if self.allow.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("not the owner".into())
        }
    }
}

const TABLES: &str = "
CREATE TABLE price_rows (route_id TEXT, version INTEGER, provider TEXT, model_slug TEXT, unit TEXT,
    amount_micro INTEGER, currency TEXT, source_url TEXT, source_path_line TEXT, fetched_at TEXT,
    verified_by TEXT, created_at TEXT, PRIMARY KEY (route_id, version));
CREATE TABLE allowance_currencies (venture TEXT, channel TEXT, month TEXT, currency TEXT,
    PRIMARY KEY (venture, channel, month));
CREATE TABLE reservation_overrides (reservation_id TEXT PRIMARY KEY, over_reservation INTEGER, reason TEXT);
CREATE TABLE dispatch_actual_reports (engine_request_id TEXT PRIMARY KEY, reservation_id TEXT,
    actual_micro INTEGER, recorded_at TEXT);
CREATE TABLE route_safety_factors (route_id TEXT, version INTEGER, factor_milli INTEGER,
    declared_by TEXT, basis TEXT, created_at TEXT, PRIMARY KEY (route_id, version));
CREATE TABLE variance_acks (venture TEXT, channel TEXT, month TEXT, route_id TEXT,
    measured_micro INTEGER, acknowledged_at TEXT, note TEXT, forecast_micro INTEGER,
    PRIMARY KEY (venture, channel, month, route_id));
";

const PRICE_COLUMNS: &str =
    "route_id, version, provider, model_slug, unit, amount_micro, currency, \
    source_url, source_path_line, fetched_at, verified_by, created_at";

fn read_price(r: &Row<'_>) -> rightkit_spend::rusqlite::Result<Price> {
    Ok(Price {
        route_id: r.get(0)?,
        version: r.get(1)?,
        provider: r.get(2)?,
        model_slug: r.get(3)?,
        unit: r.get(4)?,
        amount_micro: r.get(5)?,
        currency: r.get(6)?,
        source_url: r.get(7)?,
        source_path_line: r.get(8)?,
        fetched_at: r.get(9)?,
        verified_by: r.get(10)?,
        created_at: r.get(11)?,
    })
}

struct Tables;

impl CostStore for Tables {
    fn channel_known(&self, _conn: &Connection, scope: &Scope) -> StoreResult<bool> {
        Ok(scope.venture == "v")
    }
    fn price(
        &self,
        conn: &Connection,
        route_id: &str,
        version: Option<i64>,
    ) -> StoreResult<Option<Price>> {
        let sql = format!(
            "SELECT {PRICE_COLUMNS} FROM price_rows WHERE route_id = ?1 \
             AND (?2 IS NULL OR version = ?2) ORDER BY version DESC LIMIT 1"
        );
        Ok(conn
            .query_row(&sql, params![route_id, version], read_price)
            .optional()?)
    }
    fn prices(&self, conn: &Connection, _include_history: bool) -> StoreResult<Vec<Price>> {
        let sql = format!("SELECT {PRICE_COLUMNS} FROM price_rows ORDER BY route_id, version");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], read_price)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
    fn insert_price(&self, conn: &Connection, p: &Price) -> StoreResult<()> {
        conn.execute(
            "INSERT INTO price_rows VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                p.route_id,
                p.version,
                p.provider,
                p.model_slug,
                p.unit,
                p.amount_micro,
                p.currency,
                p.source_url,
                p.source_path_line,
                p.fetched_at,
                p.verified_by,
                p.created_at
            ],
        )?;
        Ok(())
    }
    fn currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
    ) -> StoreResult<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT currency FROM allowance_currencies WHERE venture = ?1 AND channel = ?2 AND month = ?3",
                params![scope.venture, scope.channel, month],
                |r| r.get(0),
            )
            .optional()?)
    }
    fn insert_currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        currency: &str,
    ) -> StoreResult<()> {
        conn.execute(
            "INSERT INTO allowance_currencies VALUES (?1, ?2, ?3, ?4)",
            params![scope.venture, scope.channel, month, currency],
        )?;
        Ok(())
    }
    fn update_currency(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        currency: &str,
    ) -> StoreResult<()> {
        conn.execute(
            "UPDATE allowance_currencies SET currency = ?4 WHERE venture = ?1 AND channel = ?2 AND month = ?3",
            params![scope.venture, scope.channel, month, currency],
        )?;
        Ok(())
    }
    fn shown_flags(
        &self,
        conn: &Connection,
        reservation_id: &str,
    ) -> StoreResult<Option<(bool, Option<String>)>> {
        Ok(conn
            .query_row(
                "SELECT over_reservation, reason FROM reservation_overrides WHERE reservation_id = ?1",
                params![reservation_id],
                |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?)),
            )
            .optional()?)
    }
    fn set_shown_flags(
        &self,
        conn: &Connection,
        reservation_id: &str,
        over_reservation: bool,
        reason: Option<&str>,
    ) -> StoreResult<()> {
        conn.execute(
            "INSERT OR REPLACE INTO reservation_overrides VALUES (?1, ?2, ?3)",
            params![reservation_id, i64::from(over_reservation), reason],
        )?;
        Ok(())
    }
    fn dispatch_report(
        &self,
        conn: &Connection,
        engine_request_id: &str,
    ) -> StoreResult<Option<(String, i64)>> {
        Ok(conn
            .query_row(
                "SELECT reservation_id, actual_micro FROM dispatch_actual_reports WHERE engine_request_id = ?1",
                params![engine_request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    fn insert_dispatch_report(
        &self,
        conn: &Connection,
        engine_request_id: &str,
        reservation_id: &str,
        actual_micro: i64,
        recorded_at: &str,
    ) -> StoreResult<()> {
        conn.execute(
            "INSERT INTO dispatch_actual_reports VALUES (?1, ?2, ?3, ?4)",
            params![engine_request_id, reservation_id, actual_micro, recorded_at],
        )?;
        Ok(())
    }
    fn dispatch_reported_micro(&self, conn: &Connection, reservation_id: &str) -> StoreResult<i64> {
        Ok(conn.query_row(
            "SELECT COALESCE(SUM(actual_micro), 0) FROM dispatch_actual_reports WHERE reservation_id = ?1",
            params![reservation_id],
            |r| r.get(0),
        )?)
    }
    fn safety_factor(
        &self,
        conn: &Connection,
        route_id: &str,
    ) -> StoreResult<Option<SafetyFactor>> {
        Ok(conn
            .query_row(
                "SELECT route_id, version, factor_milli, declared_by, basis, created_at \
                 FROM route_safety_factors WHERE route_id = ?1 ORDER BY version DESC LIMIT 1",
                params![route_id],
                |r| {
                    Ok(SafetyFactor {
                        route_id: r.get(0)?,
                        version: r.get(1)?,
                        factor_milli: r.get(2)?,
                        declared_by: r.get(3)?,
                        basis: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }
    fn insert_safety_factor(&self, conn: &Connection, f: &SafetyFactor) -> StoreResult<()> {
        conn.execute(
            "INSERT INTO route_safety_factors VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                f.route_id,
                f.version,
                f.factor_milli,
                f.declared_by,
                f.basis,
                f.created_at
            ],
        )?;
        Ok(())
    }
    fn variance_ack(
        &self,
        conn: &Connection,
        scope: &Scope,
        month: &str,
        route_id: &str,
    ) -> StoreResult<Option<(i64, Option<i64>)>> {
        Ok(conn
            .query_row(
                "SELECT measured_micro, forecast_micro FROM variance_acks WHERE venture = ?1 AND channel = ?2 AND month = ?3 AND route_id = ?4",
                params![scope.venture, scope.channel, month, route_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    fn put_variance_ack(&self, conn: &Connection, ack: &VarianceAckRow<'_>) -> StoreResult<()> {
        conn.execute(
            "INSERT OR REPLACE INTO variance_acks VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ack.scope.venture,
                ack.scope.channel,
                ack.month,
                ack.route_id,
                ack.measured_micro,
                ack.acknowledged_at,
                ack.note,
                ack.forecast_micro
            ],
        )?;
        Ok(())
    }
}

fn scope() -> Scope {
    Scope {
        venture: "v".into(),
        channel: "c".into(),
        account: "a".into(),
    }
}

fn price(route_id: &str, unit: &str, amount_micro: i64, fetched: i64) -> NewPrice {
    NewPrice {
        route_id: route_id.into(),
        provider: "p".into(),
        model_slug: "m".into(),
        unit: unit.into(),
        amount_micro,
        currency: "USD".into(),
        source_url: Some("https://example.test/price".into()),
        source_path_line: None,
        fetched_at: fetched.to_string(),
        verified_by: Some("checker".into()),
    }
}

fn request(request_id: &str, estimated_micro: i64) -> ReserveRequest {
    ReserveRequest {
        scope: scope(),
        request_id: request_id.into(),
        month: MONTH.into(),
        route_id: "r".into(),
        estimated_micro,
        currency: None,
        claimed_now: None,
        online: None,
        enforce_variance: false,
    }
}

/// A book with a 1000 allowance and route `r` priced 100 per request, fetched now.
fn book() -> (CostBook<Tables, TestHost>, Arc<TestHost>) {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(TABLES).unwrap();
    let host = Arc::new(TestHost {
        now: AtomicI64::new(NOW),
        allow: AtomicBool::new(true),
    });
    let book = CostBook::open(conn, Tables, Arc::clone(&host), "test").unwrap();
    book.put_price(&price("r", "per_request", 100, NOW), None)
        .unwrap();
    book.set_allowance(&scope(), MONTH, 1_000, "USD", None)
        .unwrap();
    (book, host)
}

fn reserved_micro(book: &CostBook<Tables, TestHost>) -> i64 {
    book.allowance(&scope(), MONTH)
        .unwrap()
        .allowance
        .reserved_micro
}

#[test]
fn a_zero_estimate_on_a_priced_route_holds_nothing_and_is_refused() {
    let (book, _) = book();
    let err = book.reserve(&request("q1", 0)).unwrap_err();
    assert_eq!(err.code(), "bad_input");
    assert_eq!(reserved_micro(&book), 0);
    // A free route costs nothing, so nothing needs holding.
    book.put_price(&price("free", "per_request", 0, NOW), None)
        .unwrap();
    let free = ReserveRequest {
        route_id: "free".into(),
        ..request("q2", 0)
    };
    book.reserve(&free).unwrap();
}

#[test]
fn a_claimed_instant_cannot_requalify_a_stale_price() {
    let (book, host) = book();
    host.now
        .store(NOW + (PRICE_MAX_AGE_DAYS + 1) * DAY, Ordering::SeqCst);
    let backdated = ReserveRequest {
        claimed_now: Some(NOW + DAY),
        ..request("q1", 100)
    };
    assert_eq!(
        book.reserve(&backdated).unwrap_err().code(),
        "price_unqualified"
    );
    assert!(!book.price("r", None, Some(NOW)).unwrap().qualified);
    assert_eq!(reserved_micro(&book), 0);
}

#[test]
fn a_claimed_future_instant_does_not_expire_a_fresh_hold() {
    let (book, _) = book();
    book.reserve(&request("q1", 100)).unwrap();
    let (expired, released) = book
        .expire_stale(&scope(), 60, Some(NOW + 10 * DAY))
        .unwrap();
    assert!(expired.is_empty());
    assert_eq!(released, 0);
    assert_eq!(reserved_micro(&book), 100);
}

#[test]
fn an_in_flight_reservation_is_not_released() {
    let (book, _) = book();
    let id = book
        .reserve(&request("q1", 100))
        .unwrap()
        .reservation
        .reservation
        .reservation_id;
    book.mark_in_flight(&scope(), &id, None).unwrap();
    let err = book.release(&scope(), &id, None).unwrap_err();
    assert_eq!(err.code(), "invalid_transition");
    assert_eq!(reserved_micro(&book), 100);
    let done = book.commit_unknown(&scope(), &id, None).unwrap();
    assert_eq!(
        done.reservation.reservation.state,
        ReservationState::Committed
    );
}

fn held(book: &CostBook<Tables, TestHost>, request_id: &str) -> String {
    book.reserve(&request(request_id, 100))
        .unwrap()
        .reservation
        .reservation
        .reservation_id
}

fn committed_micro(book: &CostBook<Tables, TestHost>) -> i64 {
    book.allowance(&scope(), MONTH)
        .unwrap()
        .allowance
        .committed_micro
}

#[test]
fn an_in_flight_reservation_is_released_only_when_it_cost_nothing() {
    let (book, _) = book();
    let id = held(&book, "q1");
    book.mark_in_flight(&scope(), &id, None).unwrap();
    for status in [200, 408, 429, 499, 500] {
        let err = book
            .release_in_flight(&scope(), &id, NotCharged::Refused { status }, None)
            .unwrap_err();
        assert_eq!(err.code(), "bad_input", "status {status}");
    }
    assert_eq!(reserved_micro(&book), 100);
    let done = book
        .release_in_flight(&scope(), &id, NotCharged::Refused { status: 401 }, None)
        .unwrap();
    assert_eq!(
        done.reservation.reservation.state,
        ReservationState::Released
    );
    let id = held(&book, "q2");
    book.mark_in_flight(&scope(), &id, None).unwrap();
    book.release_in_flight(&scope(), &id, NotCharged::NotWritten, None)
        .unwrap();
    assert_eq!(reserved_micro(&book), 0);
    assert_eq!(committed_micro(&book), 0);
}

#[test]
fn a_late_charge_is_always_counted() {
    let (book, host) = book();
    // A hold that expired before it was sent.
    let id = held(&book, "q1");
    let engine = held(&book, "q2");
    host.now.store(NOW + 100, Ordering::SeqCst);
    book.expire_stale(&scope(), 60, None).unwrap();
    book.commit(&scope(), &id, 60).unwrap();
    for _ in 0..2 {
        book.report_dispatch_actual(&scope(), &engine, "e1", 40)
            .unwrap();
    }
    assert_eq!(committed_micro(&book), 100);
    assert_eq!(reserved_micro(&book), 0);
    // A second call under the same hold is added, once.
    for _ in 0..2 {
        book.report_dispatch_actual(&scope(), &engine, "e2", 10)
            .unwrap();
    }
    assert_eq!(committed_micro(&book), 110);
    book.report_dispatch_actual(&scope(), &engine, "e3", 0)
        .unwrap_err();
    book.acknowledge_overrun(&scope(), &id, None).ok();

    // A hold that expired in flight: the ceiling is committed, then the bill is higher.
    let id = held(&book, "q3");
    book.mark_in_flight(&scope(), &id, None).unwrap();
    host.now.store(NOW + 200, Ordering::SeqCst);
    book.expire_stale(&scope(), 60, None).unwrap();
    book.acknowledge_overrun(&scope(), &id, None).unwrap();
    assert_eq!(
        book.commit(&scope(), &id, 90).unwrap_err().code(),
        "invalid_transition"
    );
    let late = book.commit(&scope(), &id, 150).unwrap();
    assert!(late.reservation.over_reservation);
    // 60 for q1, 40 + 10 for q2's two calls, 150 for q3's late bill.
    assert_eq!(committed_micro(&book), 260);
    // The allowance covers it, and it still waits for a person.
    assert_eq!(
        book.reserve(&request("q4", 100)).unwrap_err().code(),
        "overrun_unacknowledged"
    );
    book.acknowledge_overrun(&scope(), &id, None).unwrap();
    book.reserve(&request("q4", 100)).unwrap();
}

#[test]
fn reports_under_an_unknown_bill_add_up_and_never_count_less_than_the_ceiling() {
    let (book, _) = book();
    let id = held(&book, "q1");
    book.mark_in_flight(&scope(), &id, None).unwrap();
    book.commit_unknown(&scope(), &id, None).unwrap();
    let counted_after = |engine_request_id: &str, actual_micro: i64| {
        for _ in 0..2 {
            book.report_dispatch_actual(&scope(), &id, engine_request_id, actual_micro)
                .unwrap();
        }
        committed_micro(&book)
    };
    // Under the ceiling nothing moves, and the unknown bill still waits for a person.
    assert_eq!(counted_after("e1", 60), 100);
    assert_eq!(counted_after("e0", 0), 100);
    let under = book
        .report_dispatch_actual(&scope(), &id, "e1", 60)
        .unwrap();
    assert!(under.reservation.reservation.billed_unknown());
    assert!(under.reservation.reservation.over_reservation);
    assert_eq!(
        book.reserve(&request("q2", 100)).unwrap_err().code(),
        "overrun_unacknowledged"
    );
    assert_eq!(
        book.report_dispatch_actual(&scope(), &id, "e1", 61)
            .unwrap_err()
            .code(),
        "request_mismatch"
    );
    assert_eq!(counted_after("e2", 60), 120);
    assert_eq!(counted_after("e3", 60), 180);
}

#[test]
fn shown_flags_do_not_depend_on_how_the_caller_spells_the_reservation_id() {
    fn shown(spell: fn(&str) -> String) -> [(bool, Option<String>); 2] {
        let (book, _) = book();
        let id = held(&book, "q1");
        let unknown = book
            .commit_unknown(&scope(), &spell(&id), None)
            .unwrap()
            .reservation;
        book.acknowledge_overrun(&scope(), &id, None).unwrap();
        let id = held(&book, "q2");
        let over = book.commit(&scope(), &spell(&id), 150).unwrap().reservation;
        [unknown, over].map(|r| (r.over_reservation, r.reason))
    }
    assert_eq!(
        shown(|id: &str| id.replacen("res-", "res-0", 1)),
        shown(str::to_owned)
    );
}

#[test]
fn money_writes_need_an_authorized_author() {
    let (book, host) = book();
    let id = book
        .reserve(&request("q1", 100))
        .unwrap()
        .reservation
        .reservation
        .reservation_id;
    // An overrun the allowance cannot cover blocks the next reserve.
    book.commit(&scope(), &id, 2_000).unwrap();
    host.allow.store(false, Ordering::SeqCst);
    assert_eq!(
        book.acknowledge_overrun(&scope(), &id, None)
            .unwrap_err()
            .code(),
        "forbidden"
    );
    assert_eq!(
        book.set_allowance(&scope(), MONTH, 1_000_000, "USD", Some(3))
            .unwrap_err()
            .code(),
        "forbidden"
    );
    assert_eq!(
        book.put_price(&price("r", "per_request", 1, NOW), None)
            .unwrap_err()
            .code(),
        "forbidden"
    );
    assert_eq!(
        book.set_safety_factor("r", 1000, "x", None)
            .unwrap_err()
            .code(),
        "forbidden"
    );
    assert_eq!(
        book.acknowledge_variance(&scope(), MONTH, "r", "seen")
            .unwrap_err()
            .code(),
        "forbidden"
    );
    assert_eq!(
        book.reserve(&request("q2", 1)).unwrap_err().code(),
        "overrun_unacknowledged"
    );
}

#[test]
fn a_ceiling_too_large_to_compute_is_refused_and_never_wraps() {
    let (book, _) = book();
    book.put_price(&price("in", "per_1M_input", i64::MAX, NOW), None)
        .unwrap();
    book.put_price(&price("out", "per_1M_output", 1, NOW), None)
        .unwrap();
    book.set_safety_factor("in", i64::MAX, "x", None).unwrap();
    let err = book.ceiling("in", "out", i64::MAX, 1, None).unwrap_err();
    assert_eq!(err.code(), "overflow");
}
