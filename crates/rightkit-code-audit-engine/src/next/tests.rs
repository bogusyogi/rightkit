use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const LEASE: u64 = 1_000;

fn seat(number: u64, wave: u64, tier: &str) -> LensSeat {
    LensSeat {
        gather_policy: None,
        id: format!("seat-{number:03}"),
        number,
        wave,
        tier: tier.to_owned(),
        bundle: "J1".to_owned(),
        providers: vec![format!("reasoning.p{number}")],
        packets: vec![format!("reasoning.p{number}.json")],
        estimated_tokens: 100,
        output_token_limit: None,
        minimum_output_tokens: None,
    }
}

fn test_budget() -> Budget {
    Budget {
        total: 10_000_000,
        per_call: 1_000_000,
        output: 100,
        max_seats: Some(10_000),
        ..Budget::default()
    }
}

fn snapshot(seats: Vec<LensSeat>) -> Snapshot {
    Snapshot {
        plan_seats: seats.len() as u64,
        seats,
        done: BTreeSet::new(),
        adjudication: None,
        adjudication_candidates: 0,
        wave_width: 16,
        budget: Some(test_budget()),
    }
}

fn keys(decision: &Decision) -> Vec<String> {
    decision
        .issued
        .iter()
        .map(|(work, _)| work.key.clone())
        .collect()
}

fn adj_item(stage: &str, id: &str, reason: Option<&str>) -> AdjItem {
    let batch = stage == BATCH_STAGE;
    AdjItem {
        key: format!("{stage}:{id}"),
        stage: stage.to_owned(),
        candidate_id: (!batch).then(|| id.to_owned()),
        batch_id: batch.then(|| id.to_owned()),
        reason: reason.map(ToOwned::to_owned),
        tokens: 10,
    }
}

fn adjudication(required: Vec<AdjItem>, candidates: u64) -> (AdjSnapshot, u64) {
    (
        AdjSnapshot {
            required,
            blockers: Vec::new(),
            complete: false,
        },
        candidates,
    )
}

fn set_adjudication(snap: &mut Snapshot, required: Vec<AdjItem>, candidates: u64) {
    let (adj, count) = adjudication(required, candidates);
    snap.adjudication = Some(adj);
    snap.adjudication_candidates = count;
}

#[test]
fn repeated_calls_return_the_same_wave_and_issue_nothing_new() {
    let mut snap = snapshot(vec![
        seat(1, 1, "judgment"),
        seat(2, 1, "specialist"),
        seat(3, 2, "mechanical"),
    ]);
    let mut state = State::fresh("d");
    let first = decide(&snap, &mut state, 10, LEASE);
    assert_eq!(first.status, "wave");
    assert_eq!(first.wave, Some(1));
    assert_eq!(keys(&first), ["seat-001", "seat-002"]);
    assert_eq!(state.issuances, 2);
    let frozen = state.clone();
    let second = decide(&snap, &mut state, 500, LEASE);
    assert_eq!(keys(&second), keys(&first));
    assert_eq!(
        state, frozen,
        "no results, no new issuance, no state change"
    );
    assert_eq!(
        second.issued[0].1, first.issued[0].1,
        "same lease, not a new one"
    );

    // Wave 2 opens only once wave 1 has results.
    snap.done.insert("reasoning.p1.json".to_owned());
    snap.done.insert("reasoning.p2.json".to_owned());
    let third = decide(&snap, &mut state, 600, LEASE);
    assert_eq!(keys(&third), ["seat-003"]);
    assert_eq!(third.wave, Some(2));
    snap.done.insert("reasoning.p3.json".to_owned());
    assert_eq!(decide(&snap, &mut state, 700, LEASE).status, "done");
}

#[test]
fn expired_lease_reissues_the_seat_and_counts_an_attempt() {
    let snap = snapshot(vec![seat(1, 1, "judgment")]);
    let mut state = State::fresh("d");
    let first = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(first.issued[0].1.attempts, 1);
    let again = decide(&snap, &mut state, LEASE, LEASE);
    assert_eq!(again.status, "wave");
    assert_eq!(again.issued[0].1.attempts, 2);
    assert_eq!(again.issued[0].1.expires_at_ms, 2 * LEASE);
    assert_eq!(state.issuances, 2);
}

#[test]
fn a_seat_gets_two_attempts_then_the_run_is_retry_exhausted() {
    let mut snap = snapshot(vec![seat(1, 1, "judgment"), seat(2, 1, "judgment")]);
    let mut state = State::fresh("d");
    decide(&snap, &mut state, 0, LEASE);
    decide(&snap, &mut state, LEASE, LEASE);
    // Seat 2 finishes late on its second attempt; seat 1 never answers.
    snap.done.insert("reasoning.p2.json".to_owned());
    let last = decide(&snap, &mut state, 2 * LEASE, LEASE);
    assert_eq!(last.status, "incomplete:retry-exhausted");
    assert_eq!(
        last.exhausted,
        [("seat-001".to_owned(), "attempts".to_owned())]
    );
    assert!(last.issued.is_empty());
    assert_eq!(state.issuances, 4);
    // Stable: asking again changes nothing.
    let frozen = state.clone();
    assert_eq!(
        decide(&snap, &mut state, 9 * LEASE, LEASE).status,
        last.status
    );
    assert_eq!(state, frozen);
}

#[test]
fn a_late_result_beats_an_exhausted_lease() {
    let mut snap = snapshot(vec![seat(1, 1, "judgment")]);
    let mut state = State::fresh("d");
    decide(&snap, &mut state, 0, LEASE);
    decide(&snap, &mut state, LEASE, LEASE);
    assert_eq!(
        decide(&snap, &mut state, 3 * LEASE, LEASE).status,
        "incomplete:retry-exhausted"
    );
    snap.done.insert("reasoning.p1.json".to_owned());
    assert_eq!(decide(&snap, &mut state, 3 * LEASE, LEASE).status, "done");
}

#[test]
fn waves_never_exceed_the_width_and_the_rest_follow() {
    let seats: Vec<LensSeat> = (1..=20).map(|n| seat(n, 1, "mechanical")).collect();
    let mut snap = snapshot(seats);
    let mut state = State::fresh("d");
    let first = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(first.issued.len(), 16);
    assert_eq!(decide(&snap, &mut state, 1, LEASE).issued.len(), 16);
    assert_eq!(state.issuances, 16);
    for n in 1..=16 {
        snap.done.insert(format!("reasoning.p{n}.json"));
    }
    let rest = decide(&snap, &mut state, 2, LEASE);
    assert_eq!(
        keys(&rest),
        ["seat-017", "seat-018", "seat-019", "seat-020"]
    );
}

#[test]
fn adjudication_rounds_progress_through_voided_batch_fallback() {
    let mut snap = snapshot(Vec::new());
    let mut state = State::fresh("d");

    // Round 1: the two cluster batches.
    set_adjudication(
        &mut snap,
        vec![
            adj_item(BATCH_STAGE, "batch-0001", None),
            adj_item(BATCH_STAGE, "batch-0002", None),
        ],
        4,
    );
    let round1 = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(keys(&round1), ["batch:batch-0001", "batch:batch-0002"]);
    assert_eq!(state.adjudication_round, 1);
    assert!(round1
        .issued
        .iter()
        .all(|(w, _)| w.kind == Kind::Adjudication));
    // Same call again: same round, nothing new.
    let frozen = state.clone();
    assert_eq!(keys(&decide(&snap, &mut state, 5, LEASE)), keys(&round1));
    assert_eq!(state, frozen);

    // Batches ingested: confirmations, spot-checks and a high-risk
    // dismissal are all required now (round 2).
    set_adjudication(
        &mut snap,
        vec![
            adj_item(STAGE_CONFIRMATION, "c3", None),
            adj_item(STAGE_SPOT_CHECK, "c1", None),
            adj_item(STAGE_INDIVIDUAL, "c2", Some("high-risk-dismissal")),
        ],
        4,
    );
    let round2 = decide(&snap, &mut state, 10, LEASE);
    assert_eq!(state.adjudication_round, 2);
    assert_eq!(round2.issued.len(), 3);

    // The spot-check disagreed: its batch is voided and its candidates
    // need per-candidate reruns, which wait for round 2 to drain first.
    set_adjudication(
        &mut snap,
        vec![
            adj_item(STAGE_SPOT_CHECK, "c1", None),
            adj_item(STAGE_INDIVIDUAL, "c9", Some("voided-batch")),
        ],
        4,
    );
    let waiting = decide(&snap, &mut state, 20, LEASE);
    assert_eq!(state.adjudication_round, 2, "round 2 still has a live item");
    assert_eq!(keys(&waiting), ["spotCheck:c1"]);

    // Round 2 finished: the voided-batch rerun opens round 3.
    set_adjudication(
        &mut snap,
        vec![adj_item(STAGE_INDIVIDUAL, "c9", Some("voided-batch"))],
        4,
    );
    let round3 = decide(&snap, &mut state, 30, LEASE);
    assert_eq!(state.adjudication_round, 3);
    assert_eq!(keys(&round3), ["individual:c9"]);

    // The rerun survived and now needs a confirmation: the
    // confirmation-only fourth round admits it.
    set_adjudication(&mut snap, vec![adj_item(STAGE_CONFIRMATION, "c9", None)], 4);
    let round4 = decide(&snap, &mut state, 40, LEASE);
    assert_eq!(round4.status, "wave");
    assert_eq!(state.adjudication_round, CONFIRMATION_ROUND);
    assert_eq!(keys(&round4), ["confirmation:c9"]);

    // Confirmed: nothing is required and the run reaches done.
    if let Some(adj) = snap.adjudication.as_mut() {
        adj.required.clear();
        adj.complete = true;
    }
    assert_eq!(decide(&snap, &mut state, 50, LEASE).status, "done");
}

#[test]
fn round_four_admits_only_confirmations_and_nothing_beyond() {
    let mut snap = snapshot(Vec::new());
    let mut state = State::fresh("d");
    state.adjudication_round = MAX_ADJUDICATION_ROUNDS;
    // Round 3 finished; a confirmation and a non-confirmation appear.
    set_adjudication(
        &mut snap,
        vec![
            adj_item(STAGE_CONFIRMATION, "c1", None),
            adj_item(STAGE_INDIVIDUAL, "c2", Some("voided-batch")),
        ],
        4,
    );
    let round4 = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(keys(&round4), ["confirmation:c1"]);
    assert_eq!(
        round4.exhausted,
        [("individual:c2".to_owned(), "round-limit".to_owned())]
    );
    // Round 4 drains; a further confirmation would be a fifth round.
    set_adjudication(&mut snap, vec![adj_item(STAGE_CONFIRMATION, "c3", None)], 4);
    let fifth = decide(&snap, &mut state, 10, LEASE);
    assert_eq!(fifth.status, "incomplete:retry-exhausted");
    assert_eq!(
        fifth.exhausted,
        [("confirmation:c3".to_owned(), "round-limit".to_owned())]
    );
    assert_eq!(state.adjudication_round, CONFIRMATION_ROUND);
}

#[test]
fn a_completed_adjudication_and_lens_set_is_done() {
    let mut snap = snapshot(vec![seat(1, 1, "judgment")]);
    snap.done.insert("reasoning.p1.json".to_owned());
    set_adjudication(&mut snap, Vec::new(), 2);
    if let Some(adj) = snap.adjudication.as_mut() {
        adj.complete = true;
    }
    let mut state = State::fresh("d");
    let decision = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(decision.status, "done");
    assert_eq!(state, State::fresh("d"));
}

#[test]
fn contested_confirmations_end_the_run_incomplete() {
    let mut snap = snapshot(Vec::new());
    set_adjudication(&mut snap, Vec::new(), 1);
    if let Some(adj) = snap.adjudication.as_mut() {
        adj.blockers.push("contested:c1".to_owned());
    }
    let mut state = State::fresh("d");
    assert_eq!(
        decide(&snap, &mut state, 0, LEASE).status,
        "incomplete:adjudication-contested"
    );
}

#[test]
fn the_total_issuance_cap_stops_new_leases() {
    // No plan seats and one candidate: cap = 3 issuances.
    let mut snap = snapshot(Vec::new());
    snap.plan_seats = 0;
    set_adjudication(
        &mut snap,
        (1..=4)
            .map(|n| adj_item(BATCH_STAGE, &format!("b{n}"), None))
            .collect(),
        1,
    );
    let mut state = State::fresh("d");
    let first = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(first.status, "wave");
    assert_eq!(first.issued.len(), 3);
    assert_eq!(state.issuances, 3);
    assert_eq!(
        first.exhausted,
        [("batch:b4".to_owned(), "issuance-cap".to_owned())]
    );
    // Everything leased expires: reissues are refused too.
    let after = decide(&snap, &mut state, LEASE, LEASE);
    assert_eq!(after.status, "incomplete:retry-exhausted");
    assert_eq!(state.issuances, 3);
    assert_eq!(after.exhausted.len(), 4);
}

#[test]
fn an_exhausted_reasoning_budget_is_reported_as_budget_exhausted() {
    let mut snap = snapshot(vec![seat(1, 1, "judgment")]);
    snap.budget = Some(Budget {
        judgment: Some(50),
        ..test_budget()
    });
    let mut state = State::fresh("d");
    let decision = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(decision.status, "budget-exhausted");
    assert_eq!(decision.budget_blocked, ["seat-001"]);
    assert_eq!(state.issuances, 0);

    // A budget that allows one seat of two spends it and blocks the rest.
    let mut two = snapshot(vec![seat(1, 1, "specialist"), seat(2, 1, "specialist")]);
    two.budget = Some(Budget {
        specialist: Some(150),
        ..test_budget()
    });
    let mut state = State::fresh("d");
    let decision = decide(&two, &mut state, 0, LEASE);
    assert_eq!(decision.status, "wave");
    assert_eq!(keys(&decision), ["seat-001"]);
    assert_eq!(decision.budget_blocked, ["seat-002"]);
    two.done.insert("reasoning.p1.json".to_owned());
    assert_eq!(
        decide(&two, &mut state, 1, LEASE).status,
        "budget-exhausted"
    );
}

#[test]
fn parser_accepts_exactly_what_the_ledger_producer_emits() {
    use crate::native_providers::reasoning::security_adjudication::{
        outstanding_batch, outstanding_individual, outstanding_stage,
    };
    let batches = vec![json!({"batchId": "batch-0001", "estimatedTokens": 77})];
    let batch = parse_outstanding(&outstanding_batch("batch-0001", 2), &batches).unwrap();
    assert_eq!(batch.key, "batch:batch-0001");
    assert_eq!(batch.tokens, 77);
    let spot = parse_outstanding(&outstanding_stage(STAGE_SPOT_CHECK, "a:b"), &batches).unwrap();
    assert_eq!(
        (spot.key.as_str(), spot.candidate_id.as_deref()),
        ("spotCheck:a:b", Some("a:b"))
    );
    let confirm =
        parse_outstanding(&outstanding_stage(STAGE_CONFIRMATION, "a:b"), &batches).unwrap();
    assert_eq!(confirm.key, "confirmation:a:b");
    let individual =
        parse_outstanding(&outstanding_individual("a:b", "voided-batch"), &batches).unwrap();
    assert_eq!(individual.key, "individual:a:b");
    assert_eq!(individual.candidate_id.as_deref(), Some("a:b"));
    assert_eq!(individual.reason.as_deref(), Some("voided-batch"));
}

// -- filesystem layer ---------------------------------------------------

fn temp_run(name: &str) -> PathBuf {
    crate::snapshot::tests::isolate_state_root();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "legion-next-{name}-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(dir.join(LENS_PACKET_DIR)).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn completed_budget_transaction_unlocks_descriptors_inherited_before_exec() {
    let run = budget_run("inherited-lock", 10_000);
    let transaction = StateLock::acquire(&run).unwrap();
    // try_clone shares the same open file description as an fd inherited
    // by a concurrently spawned child, without a timing-dependent fork.
    let inherited = transaction._file.try_clone().unwrap();
    assert!(reserve_call(&run, &call("held")).is_err());
    drop(transaction);

    let authorized = reserve_call(&run, &call("after-release")).unwrap();
    assert_eq!(authorized["authorized"], true);
    reconcile_usage(
        &run,
        &UsageReceipt {
            reservation_id: authorized["reservationId"].as_str().unwrap().into(),
            receipt_id: "after-release-usage".into(),
            input_tokens: Some(1),
            output_tokens: Some(1),
            cached_input_tokens: Some(0),
            retry_tokens: Some(0),
            thinking_tokens: None,
            failed: false,
        },
    )
    .unwrap();
    assert!(persisted_budget_report(&run).unwrap().unwrap()["gaps"]
        .as_array()
        .unwrap()
        .is_empty());

    let successor = StateLock::acquire(&run).unwrap();
    drop(inherited);
    // Closing a stale inherited descriptor must not unlock its successor.
    assert!(StateLock::acquire(&run).is_err());
    drop(successor);
    drop(StateLock::acquire(&run).unwrap());
    let _ = fs::remove_dir_all(run);
}

fn write_value(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut value = value.clone();
    if path.file_name().is_some_and(|name| name == DISPATCH_FILE) {
        if value.get("reasoningBudget").is_none() {
            value["reasoningBudget"] = json!({"schemaVersion":2,"totalTokens":10_000_000,"perCallTokens":1_000_000,"outputTokens":100,"maxSeats":10_000});
        }
        for seat in value["seats"].as_array().into_iter().flatten() {
            for packet in seat["packets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let packet = path.parent().unwrap().join(LENS_PACKET_DIR).join(packet);
                if !packet.exists() {
                    fs::create_dir_all(packet.parent().unwrap()).unwrap();
                    fs::write(packet, b"{}").unwrap();
                }
            }
        }
    }
    if path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == LENS_RECEIPT_DIR)
    {
        if !value.get("result").is_some_and(Value::is_object) {
            value["result"] = json!({});
        }
        if value["result"].get("complete").is_none() {
            value["result"]["complete"] = json!(true);
        }
    }
    fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}

fn options(now_ms: u64) -> NextOptions {
    NextOptions {
        now_ms,
        lease_ms: LEASE,
    }
}

#[test]
fn next_is_idempotent_on_disk_and_follows_receipts() {
    let run = temp_run("idempotent");
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
            "limits": {"waveWidth": 16},
            "seats": [
                {"seat": 1, "seatId": "seat-001", "wave": 1, "tier": "judgment", "bundle": "J1",
                 "providers": ["reasoning.security"], "packets": ["reasoning.security.json"], "estimatedTokens": 10},
                {"seat": 2, "seatId": "seat-002", "wave": 2, "tier": "mechanical", "bundle": "M1",
                 "providers": ["reasoning.naming"], "packets": ["reasoning.naming.part-0001.json", "reasoning.naming.part-0002.json"], "estimatedTokens": 5},
            ],
        }),
    );
    let first = next(&run, &options(100)).unwrap();
    assert_eq!(first["status"], "wave");
    assert_eq!(first["wave"], 1);
    assert_eq!(first["seats"][0]["seatId"], "seat-001");
    assert_eq!(first["seats"][0]["tier"], "judgment");
    assert_eq!(first["seats"][0]["modelTier"], "balanced-executor");
    let state_before = fs::read(run.join(STATE_FILE)).unwrap();
    let second = next(&run, &options(200)).unwrap();
    assert_eq!(second, first, "same wave until results arrive");
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), state_before);

    write_value(
        &run.join(LENS_RECEIPT_DIR).join("reasoning.security.json"),
        &json!({"provider": "reasoning.security"}),
    );
    let wave2 = next(&run, &options(300)).unwrap();
    assert_eq!(wave2["wave"], 2);
    assert_eq!(wave2["seats"][0]["seatId"], "seat-002");
    assert_eq!(wave2["seats"][0]["modelTier"], "mechanical-cheap");
    assert_eq!(
        wave2["seats"][0]["packetPaths"].as_array().unwrap().len(),
        2
    );
    assert!(wave2["seats"][0]["resultPaths"][1]
        .as_str()
        .unwrap()
        .replace('\\', "/")
        .ends_with("lens-results/reasoning.naming.part-0002.json"));

    // One of the two parts is not enough.
    write_value(
        &run.join(LENS_RECEIPT_DIR)
            .join("reasoning.naming.part-0001.json"),
        &json!({"provider": "reasoning.naming"}),
    );
    assert_eq!(next(&run, &options(400)).unwrap()["status"], "wave");
    write_value(
        &run.join(LENS_RECEIPT_DIR)
            .join("reasoning.naming.part-0002.json"),
        &json!({"provider": "reasoning.naming"}),
    );
    let done = next(&run, &options(500)).unwrap();
    assert_eq!(done["status"], "done");
    assert!(done["seats"].as_array().unwrap().is_empty());
    let _ = fs::remove_dir_all(&run);
}

#[test]
fn a_refrozen_plan_cannot_reset_budget_state() {
    let run = temp_run("refrozen");
    let plan = |packet: &str| json!({"seats": [{"seat": 1, "wave": 1, "tier": "judgment", "providers": ["reasoning.a"], "packets": [packet]}]});
    write_value(&run.join(DISPATCH_FILE), &plan("reasoning.a.json"));
    next(&run, &options(0)).unwrap();
    next(&run, &options(LEASE)).unwrap();
    assert_eq!(
        next(&run, &options(3 * LEASE)).unwrap()["status"],
        "incomplete:retry-exhausted"
    );
    write_value(&run.join(DISPATCH_FILE), &plan("reasoning.b.json"));
    let before = fs::read(run.join(STATE_FILE)).unwrap();
    assert!(next(&run, &options(3 * LEASE))
        .unwrap_err()
        .to_string()
        .contains("budget cannot reset"));
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), before);
    let _ = fs::remove_dir_all(&run);
}

#[test]
fn next_materialises_adjudication_seats_from_the_ledger() {
    let run = temp_run("adjudication");
    let adjudicator = format!("{ADJUDICATOR_PROVIDER_ID}.json");
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
            "seats": [{"seat": 1, "seatId": "seat-001", "wave": 1, "tier": "judgment", "bundle": "A",
                       "providers": [ADJUDICATOR_PROVIDER_ID], "packets": [adjudicator]}],
        }),
    );
    write_value(
        &run.join(LENS_PACKET_DIR).join(&adjudicator),
        &json!({
            "providerId": ADJUDICATOR_PROVIDER_ID,
            "request": {"packet": {
                "scannerCandidates": [{
                    "findingId": "cand-1", "provider": "scan.secrets", "rule": "secret.token",
                    "severity": "high", "path": "src/a.rs", "line": 3,
                    "message": "hard coded token value", "evidenceExcerpt": "let token = value;"
                }],
                "candidateWorkItems": {
                    "batches": [{"batchId": "batch-0001", "itemId": "sha256:i", "contextId": "adjudicator:i",
                                 "estimatedTokens": 50, "packet": {"kind": "security-batch-adjudication-packet"}}],
                    "clusters": [{"clusterId": "k1", "memberIds": ["cand-1"]}],
                },
            }},
        }),
    );
    let round1 = next(&run, &options(0)).unwrap();
    assert_eq!(round1["status"], "wave");
    assert_eq!(round1["seats"][0]["kind"], "adjudication");
    assert_eq!(round1["seats"][0]["gatherPolicy"], "deterministic");
    assert_eq!(round1["seats"][0]["stage"], "batch");
    assert_eq!(round1["progress"]["adjudication"]["round"], 1);
    let packet_path = PathBuf::from(round1["seats"][0]["packetPaths"][0].as_str().unwrap());
    let batch_packet = read_json(&packet_path).unwrap();
    assert_eq!(batch_packet["batchId"], "batch-0001");
    assert_eq!(batch_packet["contextId"], "adjudicator:i");
    assert_eq!(
        round1["seats"][0]["estimatedTokens"],
        estimated_request_tokens(fs::read(&packet_path).unwrap().len() as u64, 100)
    );
    assert_eq!(next(&run, &options(10)).unwrap(), round1);

    // The batch was ingested and the ledger asks for a spot-check.
    write_value(
        &run.join(LENS_RECEIPT_DIR).join(&adjudicator),
        &json!({"provider": ADJUDICATOR_PROVIDER_ID, "result": {"details": {"adjudicationLedger": {"ledger": {
            "complete": false,
            "outstanding": ["spotCheck:cand-1", "contested:cand-7"],
        }}}}}),
    );
    let round2 = next(&run, &options(20)).unwrap();
    assert_eq!(round2["status"], "wave");
    assert_eq!(round2["seats"][0]["stage"], "spotCheck");
    assert_eq!(round2["seats"][0]["candidateId"], "cand-1");
    assert_eq!(round2["progress"]["adjudication"]["round"], 2);
    assert_eq!(round2["blockers"][0], "contested:cand-7");
    let stage_packet = read_json(&PathBuf::from(
        round2["seats"][0]["packetPaths"][0].as_str().unwrap(),
    ))
    .unwrap();
    assert_eq!(stage_packet["stage"], "spotCheck");
    assert_eq!(
        stage_packet["packet"]["candidate"]["id"], "cand-1",
        "the single-candidate work item carries only that candidate"
    );

    // Spot-check done; only the contested confirmation remains.
    write_value(
        &run.join(LENS_RECEIPT_DIR).join(&adjudicator),
        &json!({"provider": ADJUDICATOR_PROVIDER_ID, "result": {"details": {"adjudicationLedger": {"ledger": {
            "complete": false,
            "outstanding": ["contested:cand-7"],
        }}}}}),
    );
    let stopped = next(&run, &options(30)).unwrap();
    assert_eq!(stopped["status"], "incomplete:adjudication-contested");

    write_value(
        &run.join(LENS_RECEIPT_DIR).join(&adjudicator),
        &json!({"provider": ADJUDICATOR_PROVIDER_ID, "result": {"details": {"adjudicationLedger": {"ledger": {
            "complete": true,
            "outstanding": [],
        }}}}}),
    );
    assert_eq!(next(&run, &options(40)).unwrap()["status"], "done");
    let _ = fs::remove_dir_all(&run);
}
#[test]
fn missing_malformed_or_unbounded_budgets_fail_closed() {
    for value in [
        json!({}),
        json!({"reasoningBudget":null}),
        json!({"reasoningBudget":{}}),
        json!({"reasoningBudget":{"judgment":100}}),
        json!({"limits":{"runTokenBudget":100,"seatTokenBudget":"100","maxTotalSeats":2}}),
        json!({"reasoningBudget":{"schemaVersion":2,"totalTokens":100,"perCallTokens":50,"outputTokens":51,"maxSeats":2}}),
    ] {
        assert!(parse_budget(&value).is_err(), "must reject {value}");
    }
    let mut snap = snapshot(vec![seat(1, 1, "judgment")]);
    snap.budget = None;
    assert_eq!(
        decide(&snap, &mut State::fresh("d"), 0, LEASE).status,
        "budget-exhausted"
    );
}

#[test]
fn legacy_budget_migration_has_total_and_call_bounds() {
    let budget = parse_budget(
        &json!({"limits":{"runTokenBudget":10000,"seatTokenBudget":5000,"maxTotalSeats":2}}),
    )
    .unwrap();
    assert_eq!(
        (budget.total, budget.per_call, budget.max_seats),
        (10000, 5000, Some(2))
    );
    let legacy =
        parse_budget(&json!({"reasoningBudget":{"judgment":5000,"specialist":6000,"maxSeats":3}}))
            .unwrap();
    assert_eq!(legacy.total, 11000);
}

#[test]
fn output_reserve_retry_total_tier_and_count_are_enforced() {
    assert_eq!(estimated_request_tokens(401, 77), 278);
    let mut snap = snapshot(vec![seat(1, 1, "judgment"), seat(2, 1, "specialist")]);
    snap.budget = Some(Budget {
        total: 150,
        ..test_budget()
    });
    let mut state = State::fresh("d");
    let decision = decide(&snap, &mut state, 0, LEASE);
    assert_eq!(keys(&decision), ["seat-001"]);
    assert_eq!(state.spent["judgment"], 100);
    snap.done.insert("reasoning.p1.json".into());
    assert_eq!(
        decide(&snap, &mut state, LEASE, LEASE).status,
        "budget-exhausted"
    );
    let mut retry = snapshot(vec![seat(1, 1, "judgment")]);
    retry.budget = Some(Budget {
        total: 150,
        ..test_budget()
    });
    let mut state = State::fresh("d");
    decide(&retry, &mut state, 0, LEASE);
    assert_eq!(
        decide(&retry, &mut state, LEASE, LEASE).status,
        "budget-exhausted"
    );
    assert_eq!(state.issuances, 1);
    let tier = Budget {
        specialist: Some(99),
        ..test_budget()
    };
    assert!(!budget_allows_tokens(
        &tier,
        &State::fresh("d"),
        "specialist",
        100,
        true
    ));
    let count = Budget {
        max_seats: Some(1),
        ..test_budget()
    };
    assert!(!budget_allows_tokens(&count, &state, "judgment", 1, true));
}

fn budget_run(name: &str, total: u64) -> PathBuf {
    budget_run_with_limits(name, total, 20, 10)
}

fn budget_run_with_limits(name: &str, total: u64, per_call: u64, output: u64) -> PathBuf {
    let run = temp_run(name);
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
            "reasoningBudget":{"schemaVersion":2,"totalTokens":total,"perCallTokens":per_call,"outputTokens":output,"maxSeats":4},
            "seats":[{"seat":1,"tier":"judgment","packets":["reasoning.a.json"]},{"seat":2,"tier":"judgment","packets":["reasoning.b.json"]}]
        }),
    );
    run
}

fn call(id: &str) -> BudgetCall {
    BudgetCall {
        reservation_id: None,
        call_id: id.into(),
        tier: "judgment".into(),
        rendered_request_bytes: 40,
        model_input_bytes: 12,
        output_token_limit: 10,
        retry: false,
    }
}

#[test]
fn deterministic_gather_policy_does_not_charge_ceremonial_model_calls() {
    let mut semantic = seat(1, 1, "judgment");
    semantic.providers = vec!["reasoning.correctness".into()];
    assert_eq!(frozen_gather_calls(&[semantic.clone()]).unwrap(), 1);
    semantic.gather_policy = Some("deterministic".into());
    assert_eq!(frozen_gather_calls(&[semantic.clone()]).unwrap(), 0);
    semantic.gather_policy = Some("invented-policy".into());
    assert!(frozen_gather_calls(&[semantic]).is_err());
}

#[test]
fn native_deferred_adjudication_packet_never_opens_unselected_rounds() {
    use crate::native_providers::reasoning::{PendingLensWork, ReasoningInvocation};
    let run = temp_run("deferred-adjudication");
    let work = PendingLensWork {
        provider_id: "reasoning.correctness".into(),
        lens_ids: vec![],
        status: "pending-host".into(),
        promotion: None,
        request: ReasoningInvocation {
            schema_version: 1,
            kind: "legion-reasoning-invocation".into(),
            request_id: "selected".into(),
            provider_id: "reasoning.correctness".into(),
            contract: "estimate-fixture".into(),
            plan_digest: "plan".into(),
            plan_signature: "signature".into(),
            repository_id: "repo".into(),
            inventory_generation: "generation".into(),
            inventory_digest: "inventory".into(),
            denominator_digest: "denominator".into(),
            denominator_count: 1,
            denominator_paths: vec!["a.rs".into()],
            packet: json!({"reviewContext":{"snapshotKey":"sha256:fixture"},"excerpts":[{"path":"a.rs","content":"fn selected() {}"}]}),
        },
    };
    write_value(
        &run.join(LENS_PACKET_DIR).join("reasoning.correctness.json"),
        &serde_json::to_value(work).unwrap(),
    );
    let deferred = json!({"request":{"packet":{"scannerCandidates":[],"candidateWorkItems":{"clusters":[],"batches":[{"batchId":"unselected-batch","estimatedTokens":10,"packet":{}}]}}}});
    let deferred_path = run
        .join(LENS_PACKET_DIR)
        .join(format!("{ADJUDICATOR_PROVIDER_ID}.json"));
    write_value(&deferred_path, &deferred);
    let gap = format!("reasoning-lens-uncovered:{ADJUDICATOR_PROVIDER_ID}");
    write_value(&run.join("facts.json"), &json!({"coverageGaps":[gap]}));
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
        "requestEncoding":"runtime-initial-v1","reasoningBudget":{"schemaVersion":2,"totalTokens":50000,"perCallTokens":10000,"outputTokens":2500,"maxSeats":5},"limits":{"waveWidth":1},
        "seats":[{"seat":1,"tier":"judgment","providers":["reasoning.correctness"],"packets":["reasoning.correctness.json"],"gatherPolicy":"deterministic"}],
        "deferredPackets":[format!("{ADJUDICATOR_PROVIDER_ID}.json")],"deferredWork":[{"providerId":ADJUDICATOR_PROVIDER_ID,"reason":"fresh-verification-reserve"}]}),
    );
    let loaded = load(&run).unwrap();
    assert!(loaded.snapshot.adjudication.is_none());
    assert_eq!(loaded.snapshot.adjudication_candidates, 0);
    let wave = next(&run, &options(0)).unwrap();
    assert_eq!(wave["seats"].as_array().unwrap().len(), 1);
    assert_eq!(
        wave["seats"][0]["providers"],
        json!(["reasoning.correctness"])
    );
    let state = load_state(&run, &loaded.dispatch_digest).unwrap();
    assert_eq!(state.issuances, 1);
    assert_eq!(state.adjudication_round, 0);
    assert!(state.leases.keys().all(|key| !key.starts_with("batch:")));
    assert_eq!(
        read_json(&deferred_path).unwrap(),
        deferred,
        "full pending evidence remains intact"
    );
    assert_eq!(
        read_json(&run.join("facts.json")).unwrap()["coverageGaps"],
        json!([gap]),
        "deferred coverage gap remains incomplete evidence"
    );
    // Legacy plans still use their pre-existing implicit round protocol.
    let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
    dispatch.as_object_mut().unwrap().remove("requestEncoding");
    write_value(&run.join(DISPATCH_FILE), &dispatch);
    assert!(load(&run).unwrap().snapshot.adjudication.is_some());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn author_collection_advances_width_one_without_public_completion_credit() {
    let run = budget_run_with_limits("author-collection", 10000, 1000, 10);
    let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
    dispatch["limits"] = json!({"waveWidth":1});
    write_value(&run.join(DISPATCH_FILE), &dispatch);
    let first = next_author_phase(&run, &options(0), &BTreeSet::new()).unwrap();
    assert_eq!(first["seats"][0]["seatId"], "seat-001");
    let authored = BTreeSet::from(["reasoning.a.json".to_owned()]);
    let second = next_author_phase(&run, &options(1), &authored).unwrap();
    assert_eq!(second["seats"][0]["seatId"], "seat-002");
    let all = BTreeSet::from(["reasoning.a.json".to_owned(), "reasoning.b.json".to_owned()]);
    assert_eq!(
        next_author_phase(&run, &options(2), &all).unwrap()["status"],
        "done"
    );
    assert_ne!(next(&run, &options(3)).unwrap()["status"], "done");
    assert!(!run.join(LENS_RECEIPT_DIR).exists());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn native_authors_preserve_one_full_physical_verifier_call() {
    let run = budget_run_with_limits("fresh-verifier-reserve", 40000, 10000, 10);
    for index in 0..3 {
        assert!(native_author_has_verifier_reserve(&run, None).unwrap());
        assert_eq!(
            reserve_call(&run, &call(&format!("author-{index}"))).unwrap()["authorized"],
            true
        );
    }
    let before = fs::read(run.join(STATE_FILE)).unwrap();
    assert!(!native_author_has_verifier_reserve(&run, None).unwrap());
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), before);
    assert_eq!(
        reserve_call(&run, &call("fresh-oracle")).unwrap()["authorized"],
        true
    );
    assert_eq!(
        reserve_call(&run, &call("beyond-physical-cap")).unwrap()["authorized"],
        false
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn context_overflow_retires_only_author_seat_and_preserves_paid_evidence() {
    let run = budget_run_with_limits("context-siblings", 10000, 1000, 10);
    let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
    dispatch["limits"] = json!({"waveWidth":1});
    write_value(&run.join(DISPATCH_FILE), &dispatch);
    let first = next_author_phase(&run, &options(0), &BTreeSet::new()).unwrap();
    let mut paid = call("seat-001:author:1");
    paid.reservation_id = Some(first["seats"][0]["reservationId"].as_str().unwrap().into());
    assert_eq!(reserve_call(&run, &paid).unwrap()["authorized"], true);
    let evidence = run.join("partial-findings.json");
    write_value(&evidence, &json!({"findings":[{"id":"paid-finding"}]}));
    let retained = fs::read(&evidence).unwrap();
    let before = fs::read(run.join(STATE_FILE)).unwrap();
    let mut overflow = call("seat-001:author:2");
    overflow.rendered_request_bytes = 4000;
    overflow.model_input_bytes = 4000;
    let refused = reserve_call(&run, &overflow).unwrap();
    assert_eq!(refused["status"], "incomplete:context-call-limit");
    assert_eq!(refused["reason"], "physical-envelope-exhausted");
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), before);
    stop_context_seat(&run, "seat-001").unwrap();
    let second = next_author_phase(&run, &options(1), &BTreeSet::new()).unwrap();
    assert_eq!(second["seats"][0]["seatId"], "seat-002");
    let mut sibling = call("seat-002:author:1");
    sibling.reservation_id = Some(second["seats"][0]["reservationId"].as_str().unwrap().into());
    assert_eq!(reserve_call(&run, &sibling).unwrap()["authorized"], true);
    let authored = BTreeSet::from(["reasoning.b.json".to_owned()]);
    assert_eq!(
        next_author_phase(&run, &options(2), &authored).unwrap()["status"],
        "incomplete:context-call-limit:seat-001"
    );
    let loaded = load(&run).unwrap();
    let state = load_state(&run, &loaded.dispatch_digest).unwrap();
    assert!(state.terminal_status.is_none());
    assert!(state.budget_blocked.is_empty());
    assert!(state
        .reservations
        .values()
        .any(|entry| entry.call_id == paid.call_id && entry.transport_authorized));
    assert_eq!(fs::read(evidence).unwrap(), retained);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn stopping_context_releases_only_unused_seat_admission_idempotently() {
    let run = budget_run_with_limits("unused-context-reserve", 10000, 1000, 10);
    let first = next(&run, &options(0)).unwrap();
    let id = first["seats"][0]["reservationId"].as_str().unwrap();
    let loaded = load(&run).unwrap();
    let before = load_state(&run, &loaded.dispatch_digest).unwrap();
    let unused = before.reservations[id].reserved_tokens;
    stop_context_seat(&run, "seat-001").unwrap();
    let after = load_state(&run, &loaded.dispatch_digest).unwrap();
    assert!(!after.reservations.contains_key(id));
    assert_eq!(after.spent["judgment"], before.spent["judgment"] - unused);
    assert_eq!(after.issuances, before.issuances - 1);
    stop_context_seat(&run, "seat-001").unwrap();
    assert_eq!(load_state(&run, &loaded.dispatch_digest).unwrap(), after);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn gather_author_and_context_calls_use_physical_budget_not_lease_retries() {
    let run = temp_run("physical-stages");
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
            "reasoningBudget":{"schemaVersion":2,"totalTokens":4000,"perCallTokens":1000,"outputTokens":10,"maxSeats":3},
            "seats":[{"seat":1,"tier":"judgment","packets":["reasoning.a.json"]}]
        }),
    );
    fs::write(run.join(LENS_PACKET_DIR).join("reasoning.a.json"), b"{}").unwrap();
    let wave = next(&run, &options(0)).unwrap();
    let mut gather = call("gather");
    gather.reservation_id = Some(wave["seats"][0]["reservationId"].as_str().unwrap().into());
    for request in [gather, call("author"), call("author-context-continuation")] {
        let admitted = reserve_call(&run, &request).unwrap();
        assert_eq!(admitted["authorized"], true, "{}", request.call_id);
        assert_eq!(admitted["reservedTokens"], 1000);
    }
    let loaded = load(&run).unwrap();
    let state = load_state(&run, &loaded.dispatch_digest).unwrap();
    assert_eq!(state.issuances, 3);
    assert_eq!(state.lease_issuances(), 1);
    assert_eq!(state.reservations.len(), 3);
    assert_eq!(state.spent["judgment"], 3000);
    let resumed = next(&run, &options(1)).unwrap();
    assert_eq!(resumed["status"], "wave");
    assert_eq!(resumed["progress"]["leaseIssuances"], 1);
    assert_eq!(resumed["progress"]["issuanceCap"], 3);
    let denied = reserve_call(&run, &call("excess-context-call")).unwrap();
    assert_eq!(
        denied["authorized"], false,
        "maxSeats must still bound physical calls despite remaining tokens"
    );
    let state = load_state(&run, &loaded.dispatch_digest).unwrap();
    assert_eq!(state.issuances, 3);
    assert_eq!(state.spent["judgment"], 3000);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn reservations_resume_reject_replay_and_reconcile_idempotently() {
    let run = budget_run("usage", 100);
    let admitted = reserve_call(&run, &call("first")).unwrap();
    assert_eq!(admitted["authorized"], true);
    assert!(reserve_call(&run, &call("first")).is_err());
    let receipt = UsageReceipt {
        reservation_id: admitted["reservationId"].as_str().unwrap().into(),
        receipt_id: "receipt-1".into(),
        input_tokens: Some(5),
        output_tokens: Some(3),
        cached_input_tokens: Some(2),
        retry_tokens: Some(0),
        thinking_tokens: None,
        failed: false,
    };
    let first = reconcile_usage(&run, &receipt).unwrap();
    let bytes = fs::read(run.join(STATE_FILE)).unwrap();
    assert_eq!(first["budget"]["actual"]["inputTokens"], 5);
    assert_eq!(reconcile_usage(&run, &receipt).unwrap()["idempotent"], true);
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), bytes);
    let mut conflict = receipt.clone();
    conflict.output_tokens = Some(4);
    assert!(reconcile_usage(&run, &conflict).is_err());
    let mut retry = call("retry");
    retry.retry = true;
    reserve_call(&run, &retry).unwrap();
    let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
    assert_eq!(
        state.spent["judgment"], 40,
        "known cheaper actuals never replay capacity"
    );
    assert_eq!(budget_summary(&state)["retryCalls"], 1);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn unknown_failed_usage_is_not_zero_and_actual_overrun_stops_calls() {
    let run = budget_run("unknown", 100);
    let admitted = reserve_call(&run, &call("first")).unwrap();
    let mut receipt = UsageReceipt {
        reservation_id: admitted["reservationId"].as_str().unwrap().into(),
        receipt_id: "receipt-1".into(),
        input_tokens: None,
        output_tokens: None,
        cached_input_tokens: None,
        retry_tokens: None,
        thinking_tokens: None,
        failed: true,
    };
    let summary = reconcile_usage(&run, &receipt).unwrap();
    assert_eq!(summary["budget"]["actual"]["status"], "unknown");
    assert!(summary["budget"]["actual"]["inputTokens"].is_null());
    assert_eq!(
        summary["budget"]["terminalStatus"],
        "incomplete:usage-unknown"
    );
    assert_eq!(
        reserve_call(&run, &call("second")).unwrap()["authorized"],
        false
    );
    assert_eq!(
        next(
            &run,
            &NextOptions {
                now_ms: 100,
                lease_ms: 1
            }
        )
        .unwrap()["status"],
        "incomplete:usage-unknown"
    );
    let _ = fs::remove_dir_all(&run);
    let run = budget_run("overrun", 100);
    let second = reserve_call(&run, &call("second")).unwrap();
    receipt.reservation_id = second["reservationId"].as_str().unwrap().into();
    receipt.receipt_id = "receipt-2".into();
    receipt.input_tokens = Some(150);
    assert_eq!(
        reconcile_usage(&run, &receipt).unwrap()["budget"]["actualOverrunTokens"],
        130
    );
    assert_eq!(
        reserve_call(&run, &call("third")).unwrap()["authorized"],
        false
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn native_cost_is_exact_idempotent_and_unknown_cost_is_terminal() {
    let run = budget_run("native-cost", 100);
    let first = reserve_call(&run, &call("first")).unwrap();
    let mut receipt = UsageReceipt {
        reservation_id: first["reservationId"].as_str().unwrap().into(),
        receipt_id: "cost-1".into(),
        input_tokens: Some(5),
        output_tokens: Some(3),
        cached_input_tokens: Some(0),
        retry_tokens: Some(0),
        thinking_tokens: None,
        failed: false,
    };
    let result = reconcile_native_usage(&run, &receipt, Some("0.1")).unwrap();
    assert_eq!(
        result["budget"]["cost"]["reportedApiEquivalentCostUsd"],
        "0.1"
    );
    assert_eq!(
        reconcile_native_usage(&run, &receipt, Some("0.10")).unwrap()["idempotent"],
        true
    );
    assert!(reconcile_native_usage(&run, &receipt, Some("0.2")).is_err());
    let second = reserve_call(&run, &call("second")).unwrap();
    receipt.reservation_id = second["reservationId"].as_str().unwrap().into();
    receipt.receipt_id = "cost-2".into();
    let result = reconcile_native_usage(&run, &receipt, Some("0.2")).unwrap();
    assert_eq!(
        result["budget"]["cost"]["reportedApiEquivalentCostUsd"],
        "0.3"
    );
    assert!(result["budget"]["cost"]["invoiceChargeUsd"].is_null());
    let third = reserve_call(&run, &call("third")).unwrap();
    receipt.reservation_id = third["reservationId"].as_str().unwrap().into();
    receipt.receipt_id = "cost-3".into();
    let result = reconcile_native_usage(&run, &receipt, Some("-1")).unwrap();
    assert_eq!(result["budget"]["cost"]["status"], "unknown");
    assert!(result["budget"]["cost"]["reportedApiEquivalentCostUsd"].is_null());
    assert_eq!(
        result["budget"]["cost"]["knownReportedApiEquivalentSubtotalUsd"],
        "0.3"
    );
    assert_eq!(
        result["budget"]["terminalStatus"],
        "incomplete:cost-unknown"
    );
    assert_eq!(
        reserve_call(&run, &call("retry")).unwrap()["authorized"],
        false
    );
    enforce_native_accounting(&run).unwrap();
    assert_eq!(
        reserve_call(&run, &call("followup")).unwrap()["authorized"],
        false
    );
    let report = persisted_budget_report(&run).unwrap().unwrap();
    assert!(report["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap.as_str().unwrap().contains("cost-unknown")));
    let _ = fs::remove_dir_all(run);
}

#[test]
fn native_resume_stops_after_authorized_call_without_receipt() {
    let run = budget_run("native-interrupted", 100);
    reserve_call(&run, &call("interrupted")).unwrap();
    enforce_native_accounting(&run).unwrap();
    let denied = reserve_call(&run, &call("resumed")).unwrap();
    assert_eq!(denied["authorized"], false);
    assert_eq!(
        denied["budget"]["terminalStatus"],
        "incomplete:usage-unknown"
    );
    assert!(denied["budget"]["cost"]["reportedApiEquivalentCostUsd"].is_null());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn next_reserves_full_packet_bytes_and_host_overhead_before_send() {
    let run = budget_run_with_limits("rendered", 10000, 1000, 10);
    fs::write(
        run.join(LENS_PACKET_DIR).join("reasoning.a.json"),
        vec![b'x'; 1000],
    )
    .unwrap();
    let wave = next(&run, &options(0)).unwrap();
    assert_eq!(wave["seats"][0]["budgetReservationTokens"], 510);
    let mut request = call("transport");
    request.reservation_id = Some(wave["seats"][0]["reservationId"].as_str().unwrap().into());
    request.rendered_request_bytes = 1600;
    request.model_input_bytes = 1600;
    let authorized = reserve_call(&run, &request).unwrap();
    assert_eq!(authorized["reservedTokens"], 1000);
    let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
    let reservation = &state.reservations[request.reservation_id.as_ref().unwrap()];
    assert_eq!(reservation.planned_tokens, 510);
    assert_eq!(reservation.reserved_tokens, 1000);
    assert!(reserve_call(&run, &request).is_err());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn wire_expansion_does_not_spend_model_input_twice_or_reduce_physical_reservation() {
    let run = budget_run_with_limits("wire-expansion", 20000, 10000, 2500);
    let mut request = call("escaped-wire");
    request.rendered_request_bytes = 90000;
    request.model_input_bytes = 12000;
    request.output_token_limit = 2500;
    let admitted = reserve_call(&run, &request).unwrap();
    assert_eq!(admitted["authorized"], true);
    assert_eq!(admitted["reservedTokens"], 10000);
    assert_eq!(admitted["budget"]["plannedTokens"], 8500);
    assert_eq!(admitted["requestBytes"], 90000);
    assert_eq!(admitted["modelVisibleInputBytes"], 12000);
    assert_eq!(admitted["requestByteBasis"], "serialized-host-envelope");
    let mut missing = call("missing-model-estimate");
    missing.model_input_bytes = 0;
    assert!(reserve_call(&run, &missing).is_err());
    missing.model_input_bytes = missing.rendered_request_bytes + 1;
    assert!(reserve_call(&run, &missing).is_err());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn empirical_input_estimate_rejects_observed_native_input_before_transport() {
    // The observed 23,460-byte request used 10,938 authenticated input
    // tokens before its 289 output tokens. The old /4 estimate admitted
    // it; the empirical /2 estimate must stop it before authorization.
    // Also retain planning headroom when the estimate is below 10k.
    for (bytes, expected_tokens) in [(23_460, 14_230), (12_001, 8_501)] {
        let run = budget_run_with_limits("empirical-input", 50_000, 10_000, 2_500);
        let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
        dispatch["reasoningBudget"]["maxSeats"] = json!(5);
        write_value(&run.join(DISPATCH_FILE), &dispatch);
        let mut request = call("not-sent");
        request.rendered_request_bytes = bytes + 100;
        request.model_input_bytes = bytes;
        request.output_token_limit = 2_500;
        assert_eq!(estimated_request_tokens(bytes, 2_500), expected_tokens);
        assert_eq!(reserve_call(&run, &request).unwrap()["authorized"], false);
        let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
        assert!(state.reservations.is_empty());
        assert!(state.spent.is_empty());
        assert_eq!(state.issuances, 0);
        let _ = fs::remove_dir_all(run);
    }
}

#[test]
fn physical_allowance_covers_unpredicted_input_and_still_stops_actual_overrun() {
    let run = budget_run_with_limits("native-allowance", 20000, 10000, 2500);
    let mut request = call("native-first");
    request.rendered_request_bytes = 9000;
    request.model_input_bytes = 9000;
    request.output_token_limit = 2500;
    let admitted = reserve_call(&run, &request).unwrap();
    assert_eq!(admitted["reservedTokens"], 10000);
    assert_eq!(admitted["budget"]["plannedTokens"], 7000);
    let receipt = UsageReceipt {
        reservation_id: admitted["reservationId"].as_str().unwrap().into(),
        receipt_id: "native-first-usage".into(),
        input_tokens: Some(7202),
        output_tokens: Some(122),
        cached_input_tokens: Some(7200),
        retry_tokens: Some(0),
        thinking_tokens: None,
        failed: false,
    };
    let reconciled = reconcile_usage(&run, &receipt).unwrap();
    assert_eq!(reconciled["budget"]["actual"]["inputTokens"], 7202);
    assert_eq!(reconciled["budget"]["actual"]["outputTokens"], 122);
    assert_eq!(reconciled["budget"]["actualOverrunTokens"], 0);
    assert_eq!(reconciled["budget"]["chargedByTier"]["judgment"], 10000);
    assert!(reconciled["budget"]["terminalStatus"].is_null());

    request.call_id = "native-second".into();
    let second = reserve_call(&run, &request).unwrap();
    assert_eq!(second["authorized"], true);
    assert_eq!(second["budget"]["chargedByTier"]["judgment"], 20000);
    let overrun = UsageReceipt {
        reservation_id: second["reservationId"].as_str().unwrap().into(),
        receipt_id: "native-second-usage".into(),
        input_tokens: Some(10001),
        output_tokens: Some(1),
        cached_input_tokens: Some(0),
        ..receipt
    };
    let reconciled = reconcile_usage(&run, &overrun).unwrap();
    assert_eq!(reconciled["budget"]["actualOverrunTokens"], 2);
    assert_eq!(reconciled["budget"]["chargedByTier"]["judgment"], 20002);
    assert_eq!(
        reconciled["budget"]["terminalStatus"],
        "incomplete:budget-overrun"
    );
    request.call_id = "native-third".into();
    assert_eq!(reserve_call(&run, &request).unwrap()["authorized"], false);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn thinking_tokens_spend_budget_but_do_not_breach_the_text_output_cap() {
    let run = budget_run_with_limits("thinking-cap", 20000, 10000, 2500);
    let mut request = call("thinking");
    request.rendered_request_bytes = 9000;
    request.model_input_bytes = 9000;
    request.output_token_limit = 2500;
    let admitted = reserve_call(&run, &request).unwrap();
    let receipt = UsageReceipt {
        reservation_id: admitted["reservationId"].as_str().unwrap().into(),
        receipt_id: "thinking-usage".into(),
        input_tokens: Some(4000),
        output_tokens: Some(4100),
        cached_input_tokens: Some(0),
        retry_tokens: Some(0),
        thinking_tokens: Some(2000),
        failed: false,
    };
    let reconciled = reconcile_usage(&run, &receipt).unwrap();
    assert_eq!(reconciled["budget"]["actual"]["outputTokens"], 4100);
    assert_eq!(reconciled["budget"]["outputCapOverrunTokens"], 0);
    assert_eq!(reconciled["budget"]["actualOverrunTokens"], 0);
    assert!(reconciled["budget"]["terminalStatus"].is_null());
    let breach = UsageReceipt {
        output_tokens: Some(4600),
        thinking_tokens: Some(2000),
        ..receipt
    };
    assert!(reconcile_usage(&run, &breach).is_err());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn physical_allowance_cannot_borrow_unused_actuals_or_exceed_tier_or_estimate_cap() {
    for tier_limit in [false, true] {
        let run = budget_run_with_limits("remaining-allowance", 15000, 10000, 10);
        if tier_limit {
            let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
            dispatch["reasoningBudget"]["totalTokens"] = json!(30000);
            dispatch["reasoningBudget"]["judgment"] = json!(15000);
            write_value(&run.join(DISPATCH_FILE), &dispatch);
        }
        let first = reserve_call(&run, &call("first")).unwrap();
        reconcile_usage(
            &run,
            &UsageReceipt {
                reservation_id: first["reservationId"].as_str().unwrap().into(),
                receipt_id: "cheap-actual".into(),
                input_tokens: Some(1),
                output_tokens: Some(1),
                cached_input_tokens: Some(0),
                retry_tokens: Some(0),
                thinking_tokens: None,
                failed: false,
            },
        )
        .unwrap();
        let denied = reserve_call(&run, &call("second")).unwrap();
        assert_eq!(denied["authorized"], false);
        assert_eq!(denied["budget"]["chargedByTier"]["judgment"], 10000);
        let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
        assert_eq!(state.reservations.len(), 1);
        let _ = fs::remove_dir_all(run);
    }
    let run = budget_run_with_limits("estimate-over-cap", 20000, 10000, 2500);
    let mut request = call("oversized");
    request.rendered_request_bytes = 15001;
    request.model_input_bytes = 15001;
    request.output_token_limit = 2500;
    assert_eq!(estimated_request_tokens(15001, 2500), 10001);
    assert_eq!(reserve_call(&run, &request).unwrap()["authorized"], false);
    let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
    assert!(state.reservations.is_empty());
    assert!(state.spent.is_empty());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn adaptive_seat_cap_survives_resume_authorization_and_usage_reconciliation() {
    let run = budget_run_with_limits("adaptive-output", 50_000, 10_000, 2_500);
    let mut dispatch = read_json(&run.join(DISPATCH_FILE)).unwrap();
    dispatch["seats"] = json!([{"seat":1,"tier":"judgment",
        "packets":["reasoning.a.json"],"outputTokenLimit":1500}]);
    dispatch["reasoningBudget"]["maxSeats"] = json!(5);
    write_value(&run.join(DISPATCH_FILE), &dispatch);
    fs::write(
        run.join(LENS_PACKET_DIR).join("reasoning.a.json"),
        vec![b'x'; 14_000],
    )
    .unwrap();
    let issued = next(&run, &options(0)).unwrap();
    let seat = &issued["seats"][0];
    assert_eq!(seat["estimatedTokens"], 8_500);
    assert_eq!(seat["outputTokenLimit"], 1_500);
    assert_eq!(seat["outputTokenCeiling"], 2_500);
    assert_eq!(
        load(&run).unwrap().snapshot.seats[0].output_token_limit,
        Some(1500)
    );
    let mut request = call("adaptive-author");
    request.reservation_id = Some(seat["reservationId"].as_str().unwrap().into());
    request.rendered_request_bytes = 14_100;
    request.model_input_bytes = 14_000;
    request.output_token_limit = 2_500;
    assert!(
        reserve_call(&run, &request).is_err(),
        "native cap cannot exceed reserved seat cap"
    );
    request.output_token_limit = 1_500;
    let admitted = reserve_call(&run, &request).unwrap();
    assert_eq!(admitted["authorized"], true);
    assert_eq!(admitted["reservedTokens"], 10_000);
    assert_eq!(admitted["outputTokenLimit"], 1_500);
    let receipt = UsageReceipt {
        reservation_id: admitted["reservationId"].as_str().unwrap().into(),
        receipt_id: "adaptive-usage".into(),
        input_tokens: Some(100),
        output_tokens: Some(1501),
        cached_input_tokens: Some(0),
        retry_tokens: Some(0),
        thinking_tokens: None,
        failed: false,
    };
    let result = reconcile_usage(&run, &receipt).unwrap();
    // Text past the frozen cap is reported, not terminal: reserved tokens
    // still bound the physical spend.
    assert!(result["budget"]["terminalStatus"].is_null());
    assert_eq!(result["budget"]["outputCapOverrunTokens"], 1);
    assert_eq!(result["budget"]["actualOverrunTokens"], 0);
    let mut follow_up = request.clone();
    follow_up.call_id = "after-output-overrun".into();
    follow_up.reservation_id = None;
    assert_eq!(reserve_call(&run, &follow_up).unwrap()["authorized"], true);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn earlier_estimated_reservation_overrun_remains_terminal_and_unchanged() {
    let run = budget_run_with_limits("earlier-overrun", 20000, 10000, 2500);
    let mut historical = call("earlier-call");
    historical.output_token_limit = 1000;
    let admitted = reserve_call(&run, &historical).unwrap();
    let mut state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
    let id = admitted["reservationId"].as_str().unwrap();
    let reservation = state.reservations.get_mut(id).unwrap();
    reservation.planned_tokens = 6853;
    reservation.reserved_tokens = 6853;
    reservation.output_token_limit = 2500;
    reservation.usage = Some(UsageReceipt {
        reservation_id: id.into(),
        receipt_id: "earlier-actual".into(),
        input_tokens: Some(7202),
        output_tokens: Some(122),
        cached_input_tokens: Some(0),
        retry_tokens: Some(0),
        thinking_tokens: None,
        failed: false,
    });
    state.spent.insert("judgment".into(), 7324);
    state.terminal_status = Some("incomplete:budget-overrun".into());
    save_state(&run, &state).unwrap();
    let before = fs::read(run.join(STATE_FILE)).unwrap();
    assert_eq!(
        reserve_call(&run, &call("later-call")).unwrap()["authorized"],
        false
    );
    let report = persisted_budget_report(&run).unwrap().unwrap();
    assert_eq!(report["budget"]["actualOverrunTokens"], 471);
    assert_eq!(report["budget"]["reservedTokens"], 6853);
    assert_eq!(report["budget"]["chargedByTier"]["judgment"], 7324);
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), before);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn concurrent_calls_cannot_reserve_more_than_remaining() {
    use std::sync::{Arc, Barrier};
    let run = budget_run_with_limits("concurrent", 15000, 10000, 10);
    let barrier = Arc::new(Barrier::new(3));
    let workers: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let run = run.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                reserve_call(&run, &call(name))
            })
        })
        .collect();
    barrier.wait();
    let admitted = workers
        .into_iter()
        .filter_map(|worker| worker.join().unwrap().ok())
        .filter(|value| value["authorized"] == true)
        .count();
    assert_eq!(admitted, 1);
    let state = load_state(&run, &load(&run).unwrap().dispatch_digest).unwrap();
    assert_eq!(state.spent["judgment"], 10000);
    let _ = fs::remove_dir_all(run);
}
#[test]
fn partial_receipts_and_lost_state_cannot_claim_completion() {
    let run = budget_run("partial-receipt", 10000);
    next(&run, &options(0)).unwrap();
    write_value(
        &run.join(LENS_RECEIPT_DIR).join("reasoning.a.json"),
        &json!({"result":{"complete":false,"coverage_gaps":["delivery-unverified"]}}),
    );
    write_value(
        &run.join(LENS_RECEIPT_DIR).join("reasoning.b.json"),
        &json!({"result":{"complete":false,"coverage_gaps":["verification-unresolved"]}}),
    );
    assert_ne!(next(&run, &options(1)).unwrap()["status"], "done");
    fs::remove_file(run.join(STATE_FILE)).unwrap();
    assert!(next(&run, &options(2))
        .unwrap_err()
        .to_string()
        .contains("cannot reset spent"));
    let _ = fs::remove_dir_all(run);
}

#[test]
fn finished_numbered_parts_accept_only_provider_scope_gap() {
    let part = json!({"part":{"number":1,"total":2},"result":{"complete":false,
        "coverage_gaps":["reasoning-part-scope:reasoning.test:part 1/2"],
        "details":{"deliveryEvidence":{},"verificationEvidence":{}}}});
    assert!(packet_receipt_complete(&part));
    let mut missing = part.clone();
    missing["result"]["coverage_gaps"]
        .as_array_mut()
        .unwrap()
        .push(json!("verification-unresolved"));
    assert!(!packet_receipt_complete(&missing));
}
#[test]
fn reissued_retry_cannot_be_cleared_by_host_default_and_report_keeps_usage_gaps() {
    let run = budget_run("retry-summary", 10000);
    next(&run, &options(0)).unwrap();
    let retry = next(&run, &options(LEASE)).unwrap();
    let mut host_call = call("resumed-retry");
    host_call.reservation_id = Some(retry["seats"][0]["reservationId"].as_str().unwrap().into());
    let admitted = reserve_call(&run, &host_call).unwrap();
    assert!(admitted["budget"]["retryCalls"].as_u64().unwrap() >= 1);
    let report = persisted_budget_report(&run).unwrap().unwrap();
    assert!(report["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap.as_str().unwrap().contains("usage-missing")));
    reconcile_usage(
        &run,
        &UsageReceipt {
            reservation_id: admitted["reservationId"].as_str().unwrap().into(),
            receipt_id: "retry-failed".into(),
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            retry_tokens: None,
            thinking_tokens: None,
            failed: true,
        },
    )
    .unwrap();
    let report = persisted_budget_report(&run).unwrap().unwrap();
    assert!(report["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap.as_str().unwrap().contains("usage-unknown")));
    assert!(report["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap.as_str().unwrap().contains("call-failed")));
    let _ = fs::remove_dir_all(run);
}

#[test]
fn reported_overrun_denies_other_already_issued_seat_after_resume() {
    let run = budget_run("issued-overrun", 10000);
    let wave = next(&run, &options(0)).unwrap();
    let mut first = call("first-seat");
    first.reservation_id = Some(wave["seats"][0]["reservationId"].as_str().unwrap().into());
    reserve_call(&run, &first).unwrap();
    reconcile_usage(
        &run,
        &UsageReceipt {
            reservation_id: first.reservation_id.unwrap(),
            receipt_id: "overrun".into(),
            // Physical spend past the reservation, not a mere text-cap spill.
            input_tokens: Some(25),
            output_tokens: Some(11),
            cached_input_tokens: Some(0),
            retry_tokens: Some(0),
            thinking_tokens: None,
            failed: false,
        },
    )
    .unwrap();
    let before = fs::read(run.join(STATE_FILE)).unwrap();
    let mut second = call("second-seat");
    second.reservation_id = Some(wave["seats"][1]["reservationId"].as_str().unwrap().into());
    let denied = reserve_call(&run, &second).unwrap();
    assert_eq!(denied["authorized"], false);
    assert_eq!(denied["status"], "incomplete:budget-overrun");
    assert_eq!(fs::read(run.join(STATE_FILE)).unwrap(), before);
    assert!(persisted_budget_report(&run).unwrap().unwrap()["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap.as_str().unwrap().contains("budget-overrun")));
    let _ = fs::remove_dir_all(run);
}

// Frozen native run with real custody (epoch key + sealed plan digest) so
// the sizing cache can be authenticated.
fn sizing_cache_run(name: &str) -> (PathBuf, SizingCacheContext) {
    use crate::native_providers::reasoning::{PendingLensWork, ReasoningInvocation};
    let run = temp_run(name);
    let epoch = crate::native_providers::reasoning::ingest::create_epoch(&run).unwrap();
    write_value(
        &run.join("plan.json"),
        &json!({"epoch":{"digest":epoch},"seal":{"digest":"sha256:plan-a"}}),
    );
    let work = PendingLensWork {
        provider_id: "reasoning.correctness".into(),
        lens_ids: vec![],
        status: "pending-host".into(),
        promotion: None,
        request: ReasoningInvocation {
            schema_version: 1,
            kind: "legion-reasoning-invocation".into(),
            request_id: "sized".into(),
            provider_id: "reasoning.correctness".into(),
            contract: "estimate-fixture".into(),
            plan_digest: "plan".into(),
            plan_signature: "signature".into(),
            repository_id: "repo".into(),
            inventory_generation: "generation".into(),
            inventory_digest: "inventory".into(),
            denominator_digest: "denominator".into(),
            denominator_count: 1,
            denominator_paths: vec!["a.rs".into()],
            packet: json!({"reviewContext":{"snapshotKey":"sha256:fixture"},"excerpts":[{"path":"a.rs","content":"fn sized() {}"}]}),
        },
    };
    write_value(
        &run.join(LENS_PACKET_DIR).join("reasoning.correctness.json"),
        &serde_json::to_value(work).unwrap(),
    );
    write_value(
        &run.join(DISPATCH_FILE),
        &json!({
        "requestEncoding":"runtime-initial-v1","reasoningBudget":{"schemaVersion":2,"totalTokens":50000,"perCallTokens":10000,"outputTokens":2500,"maxSeats":5},"limits":{"waveWidth":1},
        "seats":[{"seat":1,"tier":"judgment","providers":["reasoning.correctness"],"packets":["reasoning.correctness.json"],"gatherPolicy":"deterministic"}]}),
    );
    let context = sizing_cache_context(&run).expect("custody available");
    (run, context)
}

fn cached_entry(run: &Path) -> (String, u64) {
    read_sizing_cache(
        run,
        &sizing_cache_context(run).unwrap(),
        &load(run).unwrap().dispatch_digest,
    )
    .unwrap()
    .into_values()
    .next()
    .expect("cache holds the seat")
}

#[test]
fn sizing_cache_is_published_once_and_reused_after_authentication() {
    let (run, context) = sizing_cache_run("sizing-cache-reuse");
    let first = load(&run).unwrap();
    let (digest, measured) = cached_entry(&run);
    assert!(measured > 0);
    // An authenticated entry with a distinguishable size proves load()
    // consumes the cache instead of re-sizing the packets.
    let marked_size = measured + 4_000;
    write_sizing_cache(
        &run,
        &context,
        &first.dispatch_digest,
        &BTreeMap::from([("seat-001".to_owned(), (digest, marked_size))]),
    )
    .unwrap();
    let reused = load(&run).unwrap();
    assert_eq!(
        reused.snapshot.seats[0].estimated_tokens,
        estimated_request_tokens(
            marked_size,
            reused.snapshot.seats[0].output_token_limit.unwrap()
        )
    );
    assert_ne!(
        reused.snapshot.seats[0].estimated_tokens,
        first.snapshot.seats[0].estimated_tokens
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn tampered_sizing_cache_fails_closed() {
    let (run, _) = sizing_cache_run("sizing-cache-tamper");
    load(&run).unwrap();
    let path = run.join(SIZING_CACHE_FILE);
    let mut envelope = read_json(&path).unwrap();
    let seat = envelope["seats"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    // Shrinking the recorded size would silently under-reserve budget.
    seat["modelVisibleInputBytes"] = json!(1);
    write_value(&path, &envelope);
    assert!(load(&run)
        .err()
        .expect("tampered sizing cache must fail")
        .to_string()
        .contains("failed authentication"));
    let mut forged = read_json(&path).unwrap();
    forged["authentication"]["mac"] = json!("00".repeat(32));
    write_value(&path, &forged);
    assert!(load(&run).is_err());
    fs::write(&path, b"{not json").unwrap();
    assert!(load(&run).is_err());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn stale_sizing_cache_key_is_recomputed_not_trusted() {
    let (run, context) = sizing_cache_run("sizing-cache-stale");
    let first = load(&run).unwrap();
    let (digest, measured) = cached_entry(&run);
    let marked_size = measured + 4_000;
    let plant = |dispatch: &str, context: &SizingCacheContext| {
        write_sizing_cache(
            &run,
            context,
            dispatch,
            &BTreeMap::from([("seat-001".to_owned(), (digest.clone(), marked_size))]),
        )
        .unwrap();
    };
    // Authenticated entries bound to another dispatch digest are ignored.
    plant("0".repeat(64).as_str(), &context);
    assert_eq!(
        load(&run).unwrap().snapshot.seats[0].estimated_tokens,
        first.snapshot.seats[0].estimated_tokens
    );
    // ...as are entries bound to another sealed plan digest.
    let other_plan = SizingCacheContext {
        key: context.key.clone(),
        epoch: context.epoch.clone(),
        plan_digest: "sha256:plan-b".into(),
    };
    plant(&first.dispatch_digest, &other_plan);
    assert_eq!(
        load(&run).unwrap().snapshot.seats[0].estimated_tokens,
        first.snapshot.seats[0].estimated_tokens
    );
    // The recomputed result replaced the stale file under the live key.
    assert_eq!(cached_entry(&run).1, measured);
    // A changed packet never receives its predecessor's cached size.
    plant(&first.dispatch_digest, &context);
    let packet = run.join(LENS_PACKET_DIR).join("reasoning.correctness.json");
    let mut work = read_json(&packet).unwrap();
    work["request"]["packet"]["excerpts"][0]["content"] = json!("fn sized() { /* grown */ }");
    write_value(&packet, &work);
    let regrown = load(&run).unwrap();
    assert_ne!(
        regrown.snapshot.seats[0].estimated_tokens,
        estimated_request_tokens(marked_size, 2500)
    );
    assert!(regrown.snapshot.seats[0].estimated_tokens > first.snapshot.seats[0].estimated_tokens);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn sizing_cache_is_disabled_without_custody_material() {
    let (run, _) = sizing_cache_run("sizing-cache-no-custody");
    fs::remove_file(run.join("plan.json")).unwrap();
    load(&run).unwrap();
    assert!(!run.join(SIZING_CACHE_FILE).exists());
    let _ = fs::remove_dir_all(run);
}
