//! Reads on the caller's connection and the paginated open-reservation list (#806), over two
//! SQLite connections to one database file.

use rightkit_spend::rusqlite::{Connection, TransactionBehavior};
use rightkit_spend::{Ledger, ReserveOptions};

const SCOPE: &str = "device:test";
const PERIOD: &str = "2026-01";

#[test]
fn caller_connection_reads_see_uncommitted_rows_rollback_and_page_all_open() {
    let dir = std::env::temp_dir().join(format!("rk-spend-reads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("spend.sqlite3");

    let ledger = Ledger::attach(Connection::open(&path).unwrap()).unwrap();
    let mut caller = Connection::open(&path).unwrap();

    // Uncommitted rows are visible on the caller's connection, and only there.
    let tx = caller
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    ledger
        .set_allowance_on(&tx, SCOPE, PERIOD, 1_000, None)
        .unwrap();
    let held = ledger
        .reserve_on(
            &tx,
            SCOPE,
            "req-rolled-back",
            PERIOD,
            "route",
            "v1",
            10,
            &ReserveOptions::default(),
        )
        .unwrap()
        .reservation;
    let id = held.reservation_id.as_str();
    let allowance = ledger.allowance_on(&tx, SCOPE, PERIOD).unwrap().unwrap();
    assert_eq!(allowance.reserved_micro, 10);
    assert_eq!(ledger.reservation_on(&tx, id).unwrap(), Some(held.clone()));
    assert_eq!(
        ledger
            .reservation_by_request_on(&tx, "req-rolled-back")
            .unwrap(),
        Some(held.clone())
    );
    let report = ledger.report_on(&tx, SCOPE, PERIOD).unwrap();
    assert_eq!((report.count_reserved, report.open_micro), (1, 10));
    let page = ledger
        .reservations_on(&tx, SCOPE, PERIOD, true, None, 10)
        .unwrap();
    assert_eq!(page.reservations, vec![held.clone()]);
    assert!(ledger.allowance(SCOPE, PERIOD).unwrap().is_none());
    assert!(ledger.reservation(id).unwrap().is_none());

    // Rolling back leaves nothing on either connection.
    tx.rollback().unwrap();
    assert!(ledger
        .allowance_on(&caller, SCOPE, PERIOD)
        .unwrap()
        .is_none());
    assert!(ledger.reservation(id).unwrap().is_none());
    assert!(ledger
        .reservation_by_request("req-rolled-back")
        .unwrap()
        .is_none());

    // Seven reservations; the second and fifth are settled, five stay open.
    let tx = caller
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    ledger
        .set_allowance_on(&tx, SCOPE, PERIOD, 1_000, None)
        .unwrap();
    let ids: Vec<String> = (0..7)
        .map(|n| {
            ledger
                .reserve_on(
                    &tx,
                    SCOPE,
                    &format!("req-{n}"),
                    PERIOD,
                    "route",
                    "v1",
                    10,
                    &ReserveOptions::default(),
                )
                .unwrap()
                .reservation
                .reservation_id
        })
        .collect();
    ledger.commit_on(&tx, &ids[1], 10).unwrap();
    ledger.release_on(&tx, &ids[4], None).unwrap();
    tx.commit().unwrap();
    let open: Vec<&String> = [0, 2, 3, 5, 6].iter().map(|&n| &ids[n]).collect();

    // Page sizes that divide the five open rows exactly, leave a remainder, or exceed them.
    for limit in [1, 2, 5, 6] {
        let mut seen = Vec::new();
        let mut after: Option<String> = None;
        let mut pages = 0;
        loop {
            let page = ledger
                .reservations(SCOPE, PERIOD, true, after.as_deref(), limit)
                .unwrap();
            assert_eq!(
                page,
                ledger
                    .reservations_on(&caller, SCOPE, PERIOD, true, after.as_deref(), limit)
                    .unwrap()
            );
            assert!(page.reservations.len() <= limit);
            seen.extend(page.reservations.into_iter().map(|r| r.reservation_id));
            pages += 1;
            assert!(pages <= open.len(), "cursor does not advance at {limit}");
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(seen.iter().collect::<Vec<_>>(), open, "limit {limit}");
        assert_eq!(pages, open.len().div_ceil(limit), "limit {limit}");
    }
    let every = ledger
        .reservations(SCOPE, PERIOD, false, None, 100)
        .unwrap();
    assert_eq!(every.reservations.len(), 7);

    drop(ledger);
    drop(caller);
    let _ = std::fs::remove_dir_all(&dir);
}
