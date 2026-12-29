use super::*;
use crate::Context;

fn db() -> (Db, std::path::PathBuf) {
    let dir = crate::test_store::test_temp_dir()
        .join(format!("rightkit-ledger-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = Context::new(dir.clone());
    (crate::store::open(&ctx).unwrap(), dir)
}

/// Reserve on an explicit `day` (the public functions always use today) with an explicit run budget.
fn reserve_on_day(
    db: &Db,
    job: &str,
    attempt: i64,
    est: f64,
    day: &str,
    process: Option<(CallerBudget, String)>,
) -> GenResult<()> {
    let h = db.spend().clone();
    let a = Attempt {
        job_id: job,
        attempt,
        est_usd: est,
        route: "test",
        scope: None,
        budget: None,
        process,
        day: day.to_string(),
    };
    db.write(|c| reserve_attempt_on(&lock(&h), c, &a))
        .map_err(|e| split_refusal(e).1)
}

#[test]
fn money_is_rounded_so_it_never_admits_what_a_cap_refuses() {
    assert_eq!(micros_up(0.0).unwrap(), 0);
    assert_eq!(micros_up(1.0).unwrap(), 1_000_000);
    assert_eq!(
        micros_up(0.1 + 0.2).unwrap(),
        300_000,
        "float noise is not rounded up"
    );
    assert_eq!(
        micros_up(0.0000011).unwrap(),
        2,
        "a real sub-micro amount rounds up"
    );
    assert_eq!(micros_cap(0.0000019), 1, "a cap rounds down");
    assert_eq!(micros_cap(1.5), 1_500_000);
    for bad in [f64::NAN, f64::INFINITY, -0.5, 1e30] {
        assert_eq!(micros_up(bad).unwrap_err().code, "spend_cap", "{bad}");
    }
    assert_eq!(quantize_usd(0.1234567).unwrap(), 0.123457);
}

#[test]
fn provider_reported_is_recorded_beside_and_never_moves_what_the_caps_count() {
    let (mut db, dir) = db();
    reserve(&mut db, "j1", 1, 1.0).unwrap();
    reconcile(&mut db, "j1", 1, 1.0).unwrap();
    let before = status(&db).unwrap();
    let row = attempt_amounts(&db, "j1", 1).unwrap().unwrap();
    assert!(
        row["provider_reported_usd"].is_null() && row["invoice_reconciled_usd"].is_null(),
        "{row}"
    );
    assert_eq!(
        before["amounts"]["day"]["provider_reported_available"],
        false
    );

    record_provider_reported(&db, "j1", 1, 0.75, "fal response header").unwrap();
    let row = attempt_amounts(&db, "j1", 1).unwrap().unwrap();
    assert_eq!(row["provider_reported_usd"], 0.75);
    assert_eq!(row["provider_reported_source"], "fal response header");
    assert_eq!(
        (row["reserved_usd"].clone(), row["actual_usd"].clone()),
        (json!(1.0), json!(1.0))
    );

    let after = status(&db).unwrap();
    for k in [
        "actual_usd",
        "reserved_usd",
        "month_counted_usd",
        "month_actual_usd",
    ] {
        assert_eq!(before[k], after[k], "{k} unchanged");
    }
    assert_eq!(after["amounts"]["day"]["provider_reported_usd"], 0.75);
    assert_eq!(after["amounts"]["day"]["provider_reported_rows"], 1);

    // No such row, a negative figure and an empty source are refused.
    assert_eq!(
        record_provider_reported(&db, "nope", 1, 1.0, "x")
            .unwrap_err()
            .code,
        "not_found"
    );
    assert_eq!(
        record_provider_reported(&db, "j1", 1, -1.0, "x")
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert_eq!(
        record_provider_reported(&db, "j1", 1, 1.0, " ")
            .unwrap_err()
            .code,
        "invalid_input"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_hand_edited_non_finite_cap_refuses_instead_of_lifting_the_limit() {
    let (mut db, dir) = db();
    for bad in ["inf", "NaN", "-1", "infinity", "abc"] {
        db.write(|c| {
                c.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![CAP_KEY, bad])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(cap(&db).unwrap(), 0.0, "{bad}");
        assert_eq!(
            reserve(&mut db, "jn", 1, 0.01).unwrap_err().code,
            "spend_cap",
            "{bad}"
        );
    }
    assert_eq!(
        set_caps(&db, Some(f64::INFINITY), None).unwrap_err().code,
        "invalid_input"
    );
    assert_eq!(
        set_caps(&db, Some(f64::NAN), None).unwrap_err().code,
        "invalid_input"
    );
    assert_eq!(
        set_caps(&db, None, Some(Some(f64::INFINITY)))
            .unwrap_err()
            .code,
        "invalid_input"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn free_work_runs_with_the_cap_below_what_is_already_spent() {
    let (mut db, dir) = db();
    set_caps(&db, Some(2.0), None).unwrap();
    reserve(&mut db, "paid", 1, 1.0).unwrap();
    reconcile(&mut db, "paid", 1, 1.0).unwrap();
    set_caps(&db, Some(0.5), None).unwrap();
    check(&db, 0.0).unwrap();
    reserve(&mut db, "free", 1, 0.0).unwrap();
    reconcile(&mut db, "free", 1, 0.0).unwrap();
    assert_eq!(attempt_row(&db, "free", 1).unwrap(), Some((0.0, Some(0.0))));
    assert_eq!(
        reserve(&mut db, "more", 1, 0.01).unwrap_err().code,
        "spend_cap"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_open_reservation_from_an_earlier_day_still_counts_against_the_daily_cap() {
    let (mut db, dir) = db();
    set_caps(&db, Some(1.0), None).unwrap();
    reserve_on_day(&db, "old", 1, 0.9, "2000-01-01", None).unwrap();
    let (r, _) = day_totals(&db, &today()).unwrap();
    assert!(
        (r - 0.9).abs() < 1e-9,
        "carried open reservation counts: {r}"
    );
    assert_eq!(
        reserve(&mut db, "new", 1, 0.2).unwrap_err().code,
        "spend_cap"
    );
    assert_eq!(
        check(&db, 0.2).unwrap_err().code,
        "spend_cap",
        "the advisory check agrees"
    );
    reserve(&mut db, "new", 1, 0.1).unwrap();
    // Once settled it is that day's actual spend only, no longer carried.
    reconcile(&mut db, "old", 1, 0.9).unwrap();
    let (r, a) = day_totals(&db, &today()).unwrap();
    assert!((r - 0.1).abs() < 1e-9 && a.abs() < 1e-9, "{r} {a}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_refusal_by_a_later_limit_leaves_no_earlier_reservation_behind() {
    let (mut db, dir) = db();
    set_caps(&db, Some(5.0), Some(Some(0.5))).unwrap();
    let e = reserve(&mut db, "j1", 1, 1.0).unwrap_err();
    assert!(
        e.code == "spend_cap" && e.message.contains("monthly cap"),
        "{e}"
    );
    let st = status(&db).unwrap();
    assert_eq!(
        (st["reserved_usd"].clone(), st["month_reserved_usd"].clone()),
        (json!(0.0), json!(0.0)),
        "{st}"
    );
    assert_eq!(attempt_count(&db, "j1").unwrap(), 0);
    // Lowering a cap under what is already spent refuses; raising it admits again.
    set_caps(&db, Some(5.0), Some(None)).unwrap();
    reserve(&mut db, "j1", 1, 1.0).unwrap();
    set_caps(&db, Some(0.5), None).unwrap();
    assert!(reserve(&mut db, "j2", 1, 0.01)
        .unwrap_err()
        .message
        .contains("daily cap"));
    set_caps(&db, Some(5.0), None).unwrap();
    reserve(&mut db, "j2", 1, 0.01).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_settle_above_the_reservation_holds_reservations_until_acknowledged() {
    let (mut db, dir) = db();
    reserve(&mut db, "r1", 1, 1.0).unwrap();
    reconcile(&mut db, "r1", 1, 1.5).unwrap();
    let st = status(&db).unwrap();
    assert_eq!(
        (
            st["actual_usd"].clone(),
            st["unacknowledged_overruns"].clone()
        ),
        (json!(1.5), json!(2)),
        "{st}"
    );
    let e = reserve(&mut db, "r2", 1, 0.1).unwrap_err();
    assert!(
        e.code == "spend_cap" && e.message.contains("acknowledgement"),
        "{e}"
    );
    assert_eq!(
        acknowledge_overruns(&db, Some("seen")).unwrap()["acknowledged"],
        2
    );
    reserve(&mut db, "r2", 1, 0.1).unwrap();
    assert_eq!(status(&db).unwrap()["unacknowledged_overruns"], 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_settled_attempt_is_not_rewritten_by_a_later_settle() {
    let (mut db, dir) = db();
    reserve(&mut db, "s1", 1, 1.0).unwrap();
    reconcile(&mut db, "s1", 1, 1.0).unwrap();
    reconcile(&mut db, "s1", 1, 1.0).unwrap();
    assert_eq!(
        reconcile(&mut db, "s1", 1, 0.0).unwrap_err().code,
        "spend_already_settled"
    );
    assert_eq!(attempt_row(&db, "s1", 1).unwrap(), Some((1.0, Some(1.0))));
    assert_eq!(
        reserve(&mut db, "s1", 1, 1.0).unwrap_err().code,
        "duplicate_reservation"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unreadable_stored_request_reserves_nothing_and_a_budgetless_one_still_runs() {
    let (db, dir) = db();
    let submit = || {
        let (job, _) = crate::store::insert_or_existing(
            &db,
            &crate::store::NewJob {
                request_id: None,
                kind: "image",
                provider: "fake",
                model: "fake-img",
                request_json: r#"{"prompt":"a cat"}"#,
                est_usd: 0.01,
            },
        )
        .unwrap();
        job.job_id
    };
    let never_budgeted = submit();
    assert!(db.begin_submission(&never_budgeted, 3).is_ok());
    for stored in ["{\"caller_budget\":", "null"] {
        let id = submit();
        db.write(|c| {
            c.execute(
                "UPDATE jobs SET request_json=?2 WHERE job_id=?1",
                params![id, stored],
            )?;
            Ok(())
        })
        .unwrap();
        let refused = db.begin_submission(&id, 3).map(|_| ()).unwrap_err();
        assert_eq!(refused.code, BUDGET_INVALID, "{stored}");
        assert_eq!(attempt_row(&db, &id, 1).unwrap(), None, "{stored}");
        assert_eq!(
            CallerBudget::from_request_json(stored).unwrap_err().code,
            BUDGET_INVALID
        );
    }
    assert_eq!(CallerBudget::from_request_json("{}").unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn caller_budget_refuses_over_accepts_under_and_never_loosens_the_daily_cap() {
    let (mut db, dir) = db();
    let budget = CallerBudget::new("proj-1", 1.0).unwrap();
    // Under the budget: reserved.
    reserve_budgeted(&mut db, "j1", 1, 0.6, None, Some(&budget)).unwrap();
    // Over what is left (0.4): refused with the typed error and its details; nothing reserved.
    let e = reserve_budgeted(&mut db, "j1", 2, 0.6, None, Some(&budget)).unwrap_err();
    assert_eq!(e.code, BUDGET_EXCEEDED);
    let d = e.details.expect("typed details");
    assert_eq!(
        (d["project"].as_str(), d["needed"].as_f64()),
        (Some("proj-1"), Some(0.6))
    );
    assert!((d["remaining"].as_f64().unwrap() - 0.4).abs() < 1e-9, "{d}");
    assert_eq!(attempt_reserved(&db, "j1", 2).unwrap(), None);
    assert_eq!(
        day_totals(&db, &today()).unwrap().0,
        0.6,
        "the refused attempt left no daily reservation"
    );
    // An exact fit is allowed.
    reserve_budgeted(&mut db, "j1", 2, 0.4, None, Some(&budget)).unwrap();
    // No budget: unchanged behaviour.
    reserve(&mut db, "j2", 1, 0.5).unwrap();
    // A generous budget never lifts the daily cap: the cap refuses first, as `spend_cap`.
    set_caps(&db, Some(1.5), None).unwrap();
    let big = CallerBudget::new("proj-1", 100.0).unwrap();
    let e = reserve_budgeted(&mut db, "j3", 1, 0.5, None, Some(&big)).unwrap_err();
    assert_eq!(e.code, "spend_cap");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_non_finite_or_negative_caller_budget_is_rejected() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01, -1.0] {
        assert_eq!(
            CallerBudget::new("p", bad).unwrap_err().code,
            BUDGET_INVALID,
            "{bad}"
        );
    }
    for bad in [
        "NaN", "nan", "inf", "-inf", "infinity", "-1", "-0.0001", "abc", "",
    ] {
        assert_eq!(
            CallerBudget::parse("p", bad).unwrap_err().code,
            BUDGET_INVALID,
            "{bad:?}"
        );
    }
    assert_eq!(
        CallerBudget::new("  ", 1.0).unwrap_err().code,
        BUDGET_INVALID
    );
    assert_eq!(
        CallerBudget::new("a\nb", 1.0).unwrap_err().code,
        BUDGET_INVALID
    );
    // Zero is a valid budget: it refuses every paid reservation.
    assert_eq!(CallerBudget::parse("p", "0").unwrap().remaining_usd, 0.0);
    assert_eq!(
        check_budget(&CallerBudget::new("p", 0.0).unwrap(), 0.01)
            .unwrap_err()
            .code,
        BUDGET_EXCEEDED
    );
    // A NaN estimate refuses; it never passes a comparison.
    assert_eq!(
        check_budget(&CallerBudget::new("p", 5.0).unwrap(), f64::NAN)
            .unwrap_err()
            .code,
        BUDGET_EXCEEDED
    );
    // Half a pair is refused, not read as "no budget"; a flag wins over its environment value.
    assert_eq!(
        CallerBudget::from_parts(Some("p"), None, None, None)
            .unwrap_err()
            .code,
        BUDGET_INVALID
    );
    assert_eq!(
        CallerBudget::from_parts(None, None, None, Some("2"))
            .unwrap_err()
            .code,
        BUDGET_INVALID
    );
    assert_eq!(
        CallerBudget::from_parts(None, None, None, None).unwrap(),
        None
    );
    assert_eq!(
        CallerBudget::from_parts(Some(" "), Some(""), None, None).unwrap(),
        None
    );
    let b = CallerBudget::from_parts(Some("flag"), Some("2.5"), Some("env"), Some("9"))
        .unwrap()
        .unwrap();
    assert_eq!((b.project.as_str(), b.remaining_usd), ("flag", 2.5));
    let env_only = CallerBudget::from_parts(None, None, Some("env"), Some("9"))
        .unwrap()
        .unwrap();
    assert_eq!(
        (env_only.project.as_str(), env_only.remaining_usd),
        ("env", 9.0)
    );
    // A stored or supplied request object must be complete and valid.
    let req = |v: Value| CallerBudget::from_request(&json!({"caller_budget": v}));
    assert_eq!(
        req(json!({"project": "p", "remaining_usd": null}))
            .unwrap_err()
            .code,
        BUDGET_INVALID
    );
    assert_eq!(
        req(json!({"project": "p", "remaining_usd": -1}))
            .unwrap_err()
            .code,
        BUDGET_INVALID
    );
    assert_eq!(
        req(json!({"remaining_usd": 1})).unwrap_err().code,
        BUDGET_INVALID
    );
    assert_eq!(
        req(json!({"project": "p", "remaining_usd": 1}))
            .unwrap()
            .unwrap()
            .remaining_usd,
        1.0
    );
    assert_eq!(CallerBudget::from_request(&json!({})).unwrap(), None);
}

#[test]
fn a_process_budget_is_shared_by_every_job_of_the_run() {
    let (db, dir) = db();
    let process = || {
        Some((
            CallerBudget::new("proj-1", 1.0).unwrap(),
            "run-a".to_string(),
        ))
    };
    let today = today();
    reserve_on_day(&db, "j1", 1, 0.6, &today, process()).unwrap();
    // j1 already holds 0.6 of the 1.0: j2 may take 0.4 but not 0.6.
    let e = reserve_on_day(&db, "j2", 1, 0.6, &today, process()).unwrap_err();
    assert_eq!(e.code, BUDGET_EXCEEDED);
    assert!((e.details.unwrap()["remaining"].as_f64().unwrap() - 0.4).abs() < 1e-9);
    reserve_on_day(&db, "j2", 1, 0.4, &today, process()).unwrap();
    // Another run has its own allowance.
    let other = Some((
        CallerBudget::new("proj-1", 1.0).unwrap(),
        "run-b".to_string(),
    ));
    reserve_on_day(&db, "j3", 1, 0.9, &today, other).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_spend_report_counts_open_and_settled_attempts_and_skips_released_ones() {
    let (mut db, dir) = db();
    let budget = CallerBudget::new("proj-1", 5.0).unwrap();
    assert!(
        spend_report(&db, "j1", None).unwrap().is_none(),
        "no budget, no report"
    );
    reserve_budgeted(&mut db, "j1", 1, 1.0, None, Some(&budget)).unwrap();
    reserve_budgeted(&mut db, "j1", 2, 0.5, None, Some(&budget)).unwrap();
    reserve_budgeted(&mut db, "j1", 3, 0.2, None, Some(&budget)).unwrap();
    reconcile(&mut db, "j1", 1, 0.8).unwrap(); // charged 0.8
    reconcile(&mut db, "j1", 3, 0.0).unwrap(); // released: charged nothing
    let r = spend_report(&db, "j1", Some(&budget)).unwrap().unwrap();
    assert_eq!(r["project"], "proj-1");
    // reserved: attempt 1 (1.0) + attempt 2 (0.5, still open); attempt 3 was released.
    assert!(
        (r["reserved_usd"].as_f64().unwrap() - 1.5).abs() < 1e-9,
        "{r}"
    );
    assert!(
        (r["actual_usd"].as_f64().unwrap() - 0.8).abs() < 1e-9,
        "{r}"
    );
    // No process budget here: the run total is this job alone.
    assert_eq!(
        (r["run_reserved_usd"].clone(), r["run_actual_usd"].clone()),
        (r["reserved_usd"].clone(), r["actual_usd"].clone())
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_refusal_round_trips_its_details_through_the_job_error() {
    let g = budget_error("proj-1", 2.0, 0.5);
    let (clean, back) = split_refusal(budget_job_error(&g));
    assert_eq!(clean.code, BUDGET_EXCEEDED);
    assert!(
        !clean.message.contains(DETAIL_SEP),
        "the stored job error carries no detail marker"
    );
    assert_eq!(back, g);
    // Any other refusal passes through unchanged.
    let (same, other) = split_refusal(JobError::new("spend_cap", "daily cap"));
    assert_eq!(
        (same.code.as_str(), other.code.as_str(), other.details),
        ("spend_cap", "spend_cap", None)
    );
}

#[test]
fn cap_changes_and_other_settings_leave_audit_rows() {
    let (db, dir) = db();
    assert!(setting_audit(&db, 10).unwrap().is_empty());
    set_caps(&db, Some(2.0), Some(Some(20.0))).unwrap();
    audit_setting(&db, "media.route_prefs", &json!({"spend": "cheapest"})).unwrap();
    let rows = setting_audit(&db, 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["command"], "spend.set_cap");
    assert_eq!(rows[1]["detail"]["old"]["cap_usd"], 5.0);
    assert_eq!(rows[1]["detail"]["new"]["cap_usd"], 2.0);
    assert_eq!(rows[1]["detail"]["new"]["monthly_cap_usd"], 20.0);
    assert_eq!(rows[0]["command"], "media.route_prefs");
    let _ = std::fs::remove_dir_all(dir);
}
