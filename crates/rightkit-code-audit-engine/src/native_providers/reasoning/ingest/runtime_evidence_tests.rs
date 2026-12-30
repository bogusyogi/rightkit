use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn setup() -> (PathBuf, ReasoningInvocation) {
    crate::snapshot::tests::isolate_state_root();
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let run = std::env::temp_dir().join(format!(
        "legion-runtime-proof-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&run).unwrap();
    create_epoch(&run).unwrap();
    let request = ReasoningInvocation {
        schema_version: 1,
        kind: super::super::REASONING_INVOCATION_KIND.into(),
        request_id: "request-one".into(),
        provider_id: "reasoning.correctness".into(),
        contract: "review".into(),
        plan_digest: "plan".into(),
        plan_signature: "signature".into(),
        repository_id: "repo".into(),
        inventory_generation: "revision".into(),
        inventory_digest: "inventory".into(),
        denominator_digest: "denominator".into(),
        denominator_count: 0,
        denominator_paths: Vec::new(),
        packet: json!({"excerpts":[]}),
    };
    (run, request)
}

fn call_fixture(run: &Path) -> Value {
    let (_, epoch) = load_epoch(run).unwrap();
    let snapshot = format!("sha256:{}", "1".repeat(64));
    let request = format!("sha256:{}", "2".repeat(64));
    fs::write(
        run.join("plan.json"),
        serde_json::to_vec(&json!({
            "epoch":{"digest":epoch},"reviewContext":{"snapshotKey":snapshot}
        }))
        .unwrap(),
    )
    .unwrap();
    json!({"schemaVersion":1,"kind":"legion-runtime-call","callId":"seat:nonce:1","seatId":"seat-001",
        "requestDigest":request,"snapshotKey":snapshot,"requestBytes":17409,
        "requestAccounting":{"basis":"serialized-host-envelope","nativeFramingIncluded":false,"providerInputTokenCountBeforeSend":null},
        "authorization":{"authorized":true,"callId":"seat:nonce:1","reservedTokens":10000},
        "observation":{"physicalRequestDigest":request,"physicalRequestBytes":17409,
            "usage":{"inputTokens":7202,"outputTokens":122}},
        "modelAction":{"kind":"toolRequest","toolRequest":{"tool":"audit.read_file","arguments":{"path":"src/lib.rs","api_key":"private-value"}}},
        "budget":{"status":"reconciled"}})
}

#[test]
fn runtime_call_receipt_authenticates_redacted_bounded_diagnostic() {
    let (run, _) = setup();
    let receipt = call_fixture(&run);
    let minted = mint_runtime_call(&run, &receipt).unwrap();
    assert!(!minted.to_string().contains("private-value"));
    assert_eq!(
        minted["modelAction"]["toolRequest"]["arguments"]["api_key"],
        "[REDACTED]"
    );
    let verified = verify_runtime_call(&run, &minted).unwrap();
    assert_eq!(verified["observation"]["usage"]["inputTokens"], 7202);
    assert_eq!(verified["requestBytes"], 17409);
    assert!(verified.get("authentication").is_none());
    for pointer in ["callId", "requestDigest", "snapshotKey"] {
        let mut tampered = minted.clone();
        tampered[pointer] = json!("changed");
        assert!(verify_runtime_call(&run, &tampered).is_err());
    }
    let mut tampered = minted.clone();
    tampered["modelAction"]["toolRequest"]["arguments"]["path"] = json!("src/other.rs");
    assert!(verify_runtime_call(&run, &tampered).is_err());
    let (other_run, _) = setup();
    call_fixture(&other_run);
    assert!(verify_runtime_call(&other_run, &minted).is_err());

    let mut oversized = receipt.clone();
    oversized["modelAction"]["toolRequest"]["arguments"]["path"] = json!("x".repeat(9000));
    let bounded = mint_runtime_call(&run, &oversized).unwrap();
    assert_eq!(bounded["modelAction"]["truncated"], true);
    assert!(bounded["modelAction"].to_string().len() < 8192);
    verify_runtime_call(&run, &bounded).unwrap();
    oversized["initialContext"] = json!("x".repeat(32769));
    assert!(mint_runtime_call(&run, &oversized).is_err());
    let mut result = receipt.clone();
    result["modelAction"] = json!({"kind":"finalResult","complete":false,"findingCount":1,"findings":[{"secret":"private-result-body"}]});
    let result = mint_runtime_call(&run, &result).unwrap();
    assert!(!result.to_string().contains("private-result-body"));
    verify_runtime_call(&run, &result).unwrap();
    let mut raw = receipt;
    raw["observation"]["reply"] = json!({"unbounded":"source"});
    assert!(mint_runtime_call(&run, &raw).is_err());
    let _ = fs::remove_dir_all(run);
    let _ = fs::remove_dir_all(other_run);
}

#[test]
fn runtime_call_cost_fields_are_bounded_authenticated_and_preserve_unknown() {
    let (run, _) = setup();
    let mut receipt = call_fixture(&run);
    receipt["observation"]["reportedApiEquivalentCostUsd"] = json!("0.1234567890123456789");
    receipt["observation"]["invoiceChargeUsd"] = Value::Null;
    let minted = mint_runtime_call(&run, &receipt).unwrap();
    let verified = verify_runtime_call(&run, &minted).unwrap();
    assert_eq!(
        verified["observation"]["reportedApiEquivalentCostUsd"],
        "0.1234567890123456789"
    );
    assert!(verified["observation"]["invoiceChargeUsd"].is_null());
    let mut changed = minted;
    changed["observation"]["reportedApiEquivalentCostUsd"] = json!("0");
    assert!(verify_runtime_call(&run, &changed).is_err());
    for invalid_cost in [
        json!(0.1),
        json!("-1"),
        json!("NaN"),
        json!("0.10"),
        json!("1".repeat(129)),
    ] {
        receipt["observation"]["reportedApiEquivalentCostUsd"] = invalid_cost;
        assert!(mint_runtime_call(&run, &receipt).is_err());
    }
    receipt["observation"]["reportedApiEquivalentCostUsd"] = Value::Null;
    let unknown = mint_runtime_call(&run, &receipt).unwrap();
    assert!(verify_runtime_call(&run, &unknown).unwrap()["observation"]
        ["reportedApiEquivalentCostUsd"]
        .is_null());
    receipt["observation"]["invoiceChargeUsd"] = json!("0");
    assert!(mint_runtime_call(&run, &receipt).is_err());
    let _ = fs::remove_dir_all(run);
}

#[test]
fn runtime_schema_rejection_and_repair_link_are_bounded_and_authenticated() {
    let (run, _) = setup();
    let original = call_fixture(&run);
    let legacy = mint_runtime_call(&run, &original).unwrap();
    assert!(verify_runtime_call(&run, &legacy)
        .unwrap()
        .get("repairOfCallId")
        .is_none());
    assert!(legacy["observation"].get("schemaRejection").is_none());
    let mut receipt = original.clone();
    receipt["repairOfCallId"] = json!("prior-failed-call");
    receipt["observation"]["schemaRejection"] =
        json!({"keyword":"additionalProperties","path":"/toolRequest"});
    let minted = mint_runtime_call(&run, &receipt).unwrap();
    let verified = verify_runtime_call(&run, &minted).unwrap();
    assert_eq!(verified["repairOfCallId"], "prior-failed-call");
    assert_eq!(
        verified["observation"]["schemaRejection"]["path"],
        "/toolRequest"
    );
    for pointer in [
        "/repairOfCallId",
        "/observation/schemaRejection/keyword",
        "/observation/schemaRejection/path",
    ] {
        let mut tampered = minted.clone();
        *tampered.pointer_mut(pointer).unwrap() = json!("changed");
        assert!(verify_runtime_call(&run, &tampered).is_err());
    }
    for diagnostic in [
        json!({"keyword":"private-error-text","path":""}),
        json!({"keyword":"type","path":"x".repeat(257)}),
        json!({"keyword":"type","path":"not-a-pointer"}),
        json!({"keyword":"type","path":"/secret\ntext"}),
        json!({"keyword":"type","path":"","raw":"private-rejected-action"}),
        json!({"keyword":"type"}),
    ] {
        let mut invalid = receipt.clone();
        invalid["observation"]["schemaRejection"] = diagnostic;
        assert!(mint_runtime_call(&run, &invalid).is_err());
    }
    for link in [
        json!(""),
        json!("x".repeat(513)),
        json!(17),
        original["callId"].clone(),
    ] {
        let mut invalid = receipt.clone();
        invalid["repairOfCallId"] = link;
        assert!(mint_runtime_call(&run, &invalid).is_err());
    }
    receipt["observation"]["schemaRejection"] = Value::Null;
    verify_runtime_call(&run, &mint_runtime_call(&run, &receipt).unwrap()).unwrap();
    let _ = fs::remove_dir_all(run);
}

fn delivery(request: &ReasoningInvocation) -> Value {
    json!({"schemaVersion":1,"kind":"legion-evidence-delivery","source":"host-transport","receiptId":"delivery-one",
        "requestId":request.request_id,"packetDigest":canonical_digest(&request.packet).unwrap(),
        "deliveredPacketBytes":canonical_json_bytes(&request.packet).unwrap().len(),"complete":true,"truncated":false,"chunks":[]})
}

#[test]
fn delivery_sidecar_authenticates_exact_binding_and_rejects_tampering() {
    let (run, request) = setup();
    let (key, epoch) = load_epoch(&run).unwrap();
    assert!(runtime_delivery(&run, &request, &key, &epoch)
        .unwrap()
        .is_none());
    let proof = delivery(&request);
    let minted = mint_runtime_delivery(&run, &request, &proof).unwrap();
    assert_eq!(
        runtime_delivery(&run, &request, &key, &epoch).unwrap(),
        Some(proof)
    );
    let path = PathBuf::from(minted["path"].as_str().unwrap());
    let mut tampered = read_json(&path).unwrap();
    tampered["message"]["evidence"]["receiptId"] = json!("forged");
    fs::write(path, serde_json::to_vec(&tampered).unwrap()).unwrap();
    assert!(runtime_delivery(&run, &request, &key, &epoch).is_err());
    let _ = fs::remove_dir_all(run);
}

fn verification(request: &ReasoningInvocation) -> Value {
    let original = json!({"id":"finding-one","title":"original","verifyStatus":"verified"});
    json!({"schemaVersion":1,"kind":"legion-runtime-verification","requestId":request.request_id,
        "packetDigest":canonical_digest(&request.packet).unwrap(),"findings":[{
            "findingId":"finding-one","findingDigest":canonical_digest(&original).unwrap(),"authorFinding":original,
            "verdict":"unresolved","author":{"contextId":"author","processId":100,"processCreated":true,"responseDigest":"author-response"},
            "reviewer":null,"reason":"budget exhausted before verifier","evidence":[],"contradictionAnchorsVerified":false}]})
}

fn negative_verification(request: &ReasoningInvocation) -> Value {
    let original = json!({"complete":true,"packetDigest":canonical_digest(&request.packet).unwrap(),"findings":[],"withdrawn":[]});
    json!({"schemaVersion":1,"kind":"legion-runtime-verification","requestId":request.request_id,
        "packetDigest":canonical_digest(&request.packet).unwrap(),"findings":[],"negativeReview":{
            "scope":"supplied-frozen-packet","contextComplete":true,"authorResultDigest":canonical_digest(&original).unwrap(),"authorResult":original,
            "author":{"contextId":"author","processId":100,"processCreated":true,"responseDigest":"author-response"},
            "reviewer":{"contextId":"fresh-reviewer","processId":101,"processCreated":true,"responseDigest":"review-response"},
            "verdict":"scoped_clean","reason":"challenged exact supplied source path","concreteCase":"bounded input trace",
            "evidence":[{"path":"source.rs","line":1,"text":"fn safe() {}"}],"anchorsVerified":true}})
}

#[test]
fn empty_findings_require_authenticated_scoped_negative_review() {
    let (run, mut request) = setup();
    request.packet["excerpts"] = json!([{"path":"source.rs","content":"fn safe() {}"}]);
    let proof = negative_verification(&request);
    mint_runtime_verification(&run, &request, &proof).unwrap();
    let (key, epoch) = load_epoch(&run).unwrap();
    assert_eq!(
        runtime_verification(&run, &request, &key, &epoch).unwrap(),
        Some(proof.clone())
    );
    assert!(
        verification_projection_gaps("reasoning.correctness", Some(&proof), &[], &[])
            .unwrap()
            .is_empty()
    );
    let mut missing = proof.clone();
    missing.as_object_mut().unwrap().remove("negativeReview");
    assert!(validate_runtime_verification(&request, &missing).is_err());
    assert!(
        verification_projection_gaps("reasoning.correctness", Some(&missing), &[], &[]).is_err()
    );
    for field in [
        "reviewer",
        "authorResultDigest",
        "anchorsVerified",
        "contextComplete",
    ] {
        let mut malformed = proof.clone();
        malformed["negativeReview"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(
            validate_runtime_verification(&request, &malformed).is_err(),
            "{field}"
        );
    }
    let mut same = proof.clone();
    same["negativeReview"]["reviewer"] = same["negativeReview"]["author"].clone();
    assert!(validate_runtime_verification(&request, &same).is_err());
    let mut outside = proof.clone();
    outside["negativeReview"]["evidence"][0]["path"] = json!("outside.rs");
    assert!(validate_runtime_verification(&request, &outside).is_err());
    let frozen = FrozenFiles {
        root: &run,
        digests: BTreeMap::new(),
        snapshot: None,
        source_sides: BTreeMap::new(),
    };
    assert!(
        verification_result_gaps("reasoning.correctness", Some(&proof), &[], &[], &frozen).is_err()
    );
    let source = b"fn safe() {}\n";
    fs::write(run.join("source.rs"), source).unwrap();
    let frozen = FrozenFiles {
        root: &run,
        digests: BTreeMap::from([(
            "source.rs".into(),
            format!("sha256:{}", hex::encode(Sha256::digest(source))),
        )]),
        snapshot: None,
        source_sides: BTreeMap::new(),
    };
    assert!(
        verification_result_gaps("reasoning.correctness", Some(&proof), &[], &[], &frozen)
            .unwrap()
            .is_empty()
    );
    fs::write(run.join("source.rs"), b"fn changed() {}\n").unwrap();
    assert!(
        verification_result_gaps("reasoning.correctness", Some(&proof), &[], &[], &frozen).is_err()
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn failed_or_challenged_negative_review_retains_evidence_and_incomplete_gap() {
    let (run, mut request) = setup();
    request.packet["excerpts"] = json!([{"path":"source.rs"}]);
    let mut proof = negative_verification(&request);
    proof["negativeReview"]["verdict"] = json!("challenged");
    validate_runtime_verification(&request, &proof).unwrap();
    let gaps =
        verification_projection_gaps("reasoning.correctness", Some(&proof), &[], &[]).unwrap();
    assert!(gaps[0].contains("verification-negative-challenged"));
    assert!(gaps[0].contains("challenged exact supplied source path"));
    proof["negativeReview"]["verdict"] = json!("unresolved");
    proof["negativeReview"]["reviewer"] = Value::Null;
    proof["negativeReview"]["anchorsVerified"] = json!(false);
    proof["negativeReview"]["contextComplete"] = json!(false);
    validate_runtime_verification(&request, &proof).unwrap();
    assert!(!proof["negativeReview"]["evidence"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(
        verification_projection_gaps("reasoning.correctness", Some(&proof), &[], &[]).unwrap()[0]
            .contains("verification-negative-unresolved")
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn unresolved_is_retained_and_id_only_or_same_context_proof_cannot_verify() {
    let (run, request) = setup();
    let proof = verification(&request);
    mint_runtime_verification(&run, &request, &proof).unwrap();
    let (key, epoch) = load_epoch(&run).unwrap();
    assert_eq!(
        runtime_verification(&run, &request, &key, &epoch).unwrap(),
        Some(proof.clone())
    );
    let frozen = FrozenFiles {
        root: &run,
        digests: BTreeMap::new(),
        snapshot: None,
        source_sides: BTreeMap::new(),
    };
    let finding = json!({"id":"finding-one","title":"original","verifyStatus":"unverified","verificationMethod":"adversarial-skeptic-pass"});
    let gaps = verification_result_gaps(
        "reasoning.correctness",
        Some(&proof),
        &[finding],
        &[],
        &frozen,
    )
    .unwrap();
    assert!(gaps[0].contains("verification-unresolved"));
    let mut forged = proof.clone();
    forged["findings"][0]["verdict"] = json!("upheld");
    assert!(mint_runtime_verification(&run, &request, &forged).is_err());
    forged["findings"][0]["reviewer"] = forged["findings"][0]["author"].clone();
    assert!(mint_runtime_verification(&run, &request, &forged).is_err());
    let mut id_only = proof;
    id_only["findings"][0]
        .as_object_mut()
        .unwrap()
        .remove("authorFinding");
    assert!(mint_runtime_verification(&run, &request, &id_only).is_err());
    let _ = fs::remove_dir_all(run);
}
fn planning_work(request: &ReasoningInvocation, provider: &str, text: &str) -> PendingLensWork {
    let mut request = request.clone();
    request.provider_id = provider.into();
    request.request_id = format!("request:{provider}");
    request.packet = json!({"lensPlan":{"bundle":{"id":"J1","tier":"judgment"}},
        "contractText":"quoted \" contract \n".repeat(1800),
        "excerpts":[{"path":"source.rs","mode":"raw","content":text}]});
    PendingLensWork {
        provider_id: provider.into(),
        lens_ids: vec![provider.into()],
        status: "pending-host".into(),
        request,
        promotion: None,
    }
}

#[test]
fn breadth_rounds_credit_shared_members_and_skip_unaffordable_or_empty_parts() {
    let (run, request) = setup();
    let mut work = vec![
        planning_work(&request, "reasoning.correctness", "source"),
        planning_work(&request, "reasoning.architecture", "source"),
        planning_work(&request, "reasoning.ai-slop", "source"),
        planning_work(&request, "reasoning.a11y", "source"),
        planning_work(&request, "reasoning.correctness", "source"),
    ];
    work[4].request.packet["excerpts"] = json!([]);
    let draft = |part, members, bytes| SeatDraft {
        bundle: "fixture".into(),
        tier: "judgment".into(),
        part,
        members,
        excerpt_bytes: 1,
        request_bytes: bytes,
        model_input_bytes: bytes,
        shared_excerpt_bytes_saved: 0,
    };
    // Original stable priority: a rejected first part, then repeated
    // architecture, then a shared first turn for two specialist lenses.
    let drafts = vec![
        draft(1, vec![0], 24001),
        draft(1, vec![4], 100),
        draft(2, vec![0], 100),
        draft(1, vec![1], 100),
        draft(2, vec![1], 100),
        draft(3, vec![1], 100),
        draft(1, vec![2, 3], 100),
        draft(2, vec![3], 100),
    ];
    let ordered = breadth_drafts(drafts, &work, 24000);
    let identity = ordered
        .iter()
        .map(|draft| (draft.part, draft.members.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        identity,
        vec![
            (2, vec![0]),
            (1, vec![1]),
            (1, vec![2, 3]),
            (2, vec![1]),
            (2, vec![3]),
            (3, vec![1]),
            (1, vec![0]),
            (1, vec![4])
        ]
    );
    // Under five-call capacity, first four authors include every useful
    // provider; slot five remains reserved for a fresh verifier.
    let represented = ordered
        .iter()
        .take(4)
        .flat_map(|draft| draft.members.iter())
        .map(|position| work[*position].provider_id.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(represented.len(), 4);
    assert_eq!(ordered.len(), 8);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn shared_output_floor_splits_three_reports_without_dropping_members() {
    let (run, request) = setup();
    let mut work = [
        "reasoning.correctness",
        "reasoning.architecture",
        "reasoning.ai-slop",
    ]
    .into_iter()
    .map(|provider| planning_work(&request, provider, "pub fn f() {}\n"))
    .collect::<Vec<_>>();
    for item in &mut work {
        item.request
            .packet
            .as_object_mut()
            .unwrap()
            .remove("contractText");
    }
    let limits = DispatchLimits {
        run_token_budget: 50_000,
        seat_token_budget: 10_000,
        max_total_seats: 5,
        wave_width: 1,
    };
    let plan = lens_dispatch_plan(&work, &limits);
    assert_eq!(plan["withinLimits"], true, "{plan}");
    assert_eq!(plan["requiredSeats"], 2, "{plan}");
    let mut packets = Vec::new();
    for seat in plan["seats"].as_array().unwrap() {
        let members = seat["packets"].as_array().unwrap();
        assert!(
            seat["outputTokenLimit"].as_u64().unwrap()
                >= minimum_output_tokens(2500, members.len())
        );
        assert!(seat["outputTokenLimit"].as_u64().unwrap() <= 2500);
        packets.extend(members.iter().cloned());
    }
    packets.sort_by_key(Value::to_string);
    let mut expected = work
        .iter()
        .map(|item| json!(item.packet_file_name()))
        .collect::<Vec<_>>();
    expected.sort_by_key(Value::to_string);
    assert_eq!(packets, expected);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn dispatch_uses_actual_shared_encoding_and_splits_over_budget_members() {
    let (run, request) = setup();
    let text = "source \"line\" \n".repeat(1000);
    let work = vec![
        planning_work(&request, "reasoning.security", &text),
        planning_work(&request, "reasoning.correctness", &text),
    ];
    assert!(crate::review_runtime::tests::shared_seat_supported(&work).unwrap());
    let shared = crate::review_runtime::tests::initial_seat_request_bytes(&work).unwrap();
    let single = work
        .iter()
        .map(|work| {
            crate::review_runtime::tests::initial_seat_request_bytes(std::slice::from_ref(work))
                .unwrap()
        })
        .max()
        .unwrap();
    assert!(
        shared > single,
        "distinct lens contracts & schemas still consume bytes"
    );
    let shared_model = crate::review_runtime::InitialRequestSizer::default()
        .model_visible_input_bytes(&work)
        .unwrap();
    let single_model = work
        .iter()
        .map(|item| {
            crate::review_runtime::InitialRequestSizer::default()
                .model_visible_input_bytes(std::slice::from_ref(item))
                .unwrap()
        })
        .max()
        .unwrap();
    assert!(shared_model > single_model);
    let roomy = DispatchLimits {
        // Shared author, output & minimum 2048-byte gathered context.
        seat_token_budget: crate::next::estimated_request_tokens(shared_model, 4096) + 1500 + 100,
        run_token_budget: 1_000_000,
        ..DispatchLimits::default()
    };
    let plan = lens_dispatch_plan(&work, &roomy);
    assert_eq!(plan["withinLimits"], true, "{}", plan["violations"]);
    assert_eq!(plan["requiredSeats"], 1);
    assert_eq!(plan["gatherCalls"], 0);
    assert_eq!(plan["requiredInitialCalls"], 1);
    assert_eq!(plan["followupReserveCalls"], 1);
    assert_eq!(plan["seats"][0]["plannedRequestBytes"], shared);
    assert_eq!(plan["seats"][0]["plannedModelInputBytes"], shared_model);
    assert_eq!(
        plan["seats"][0]["estimatedTokens"],
        crate::next::estimated_request_tokens(
            shared_model,
            plan["seats"][0]["outputTokenLimit"].as_u64().unwrap()
        )
    );
    assert_eq!(plan["seats"][0]["transportEncoding"], "shared-context-v1");
    assert_eq!(
        plan["seats"][0]["packetProjectionEncoding"],
        crate::review_runtime::projection::ENCODING
    );
    assert!(plan["physicalRequestBytesSaved"].as_u64().unwrap() > 0);
    write_lens_packets(&run.join(LENS_PACKET_DIR), &work).unwrap();
    write_lens_dispatch(&run, &work, &roomy).unwrap();
    let issued = crate::next::next(
        &run,
        &crate::next::NextOptions {
            now_ms: 0,
            lease_ms: 1000,
        },
    )
    .unwrap();
    assert_eq!(
        issued["seats"][0]["outputTokenLimit"],
        plan["seats"][0]["outputTokenLimit"]
    );
    assert_eq!(
        issued["seats"][0]["outputTokenCeiling"],
        plan["reasoningBudget"]["outputTokens"]
    );
    assert_eq!(issued["seats"][0]["budgetReservationTokens"],plan["seats"][0]["estimatedTokens"],
        "resume/admission must reconstruct the same physical shared request, not sum logical packet copies");
    let bounded = DispatchLimits {
        seat_token_budget: (crate::next::estimated_request_tokens(single_model, 1000)
            + crate::next::estimated_request_tokens(shared_model, 2000))
            / 2
            + 1500,
        ..roomy
    };
    let split = lens_dispatch_plan(&work, &bounded);
    assert_eq!(split["withinLimits"], true, "{}", split["violations"]);
    assert_eq!(split["requiredSeats"], 2);
    assert_eq!(split["sharedExcerptBytesSaved"], 0);
    assert!(split["seats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|seat| seat["estimatedTokens"].as_u64().unwrap() <= bounded.seat_token_budget));
    let mut different = work;
    different[1].request.packet["excerpts"][0]["content"] = json!("different source");
    assert!(shared_seat_payload(&different).unwrap().is_none());
    let plan = lens_dispatch_plan(&different, &roomy);
    assert_eq!(
        plan["requiredSeats"], 2,
        "equal excerpt counts do not prove equal bytes"
    );
    assert_eq!(plan["sharedExcerptBytesSaved"], 0);
    let _ = fs::remove_dir_all(run);
}

#[test]
fn unready_security_stages_preserve_author_capacity_and_exact_deferred_packets() {
    let (run, request) = setup();
    let mut source = planning_work(&request, "reasoning.correctness", "fn reviewed() {}\n");
    source
        .request
        .packet
        .as_object_mut()
        .unwrap()
        .remove("contractText");
    source.request.packet["excerptCoverage"] = json!({"coverageMode":"risk-sampled"});
    let mut adjudication = source.clone();
    adjudication.provider_id = ADJUDICATOR_PROVIDER_ID.into();
    adjudication.request.provider_id = adjudication.provider_id.clone();
    adjudication.request.request_id = "adjudication-stage".into();
    adjudication.request.packet["excerpts"] = Value::Null;
    adjudication.request.packet["lensPlan"]["bundle"]["id"] = json!("ADJ");
    let mut variant = source.clone();
    variant.provider_id = super::super::followup::VARIANT_PROVIDER_ID.into();
    variant.request.provider_id = variant.provider_id.clone();
    variant.request.request_id = "variant-stage".into();
    // Equal RAW would otherwise let an unready variant poison a useful
    // shared author draft. Retain its full packet as explicit deferred work.
    let limits = DispatchLimits {
        seat_token_budget: 10_000,
        run_token_budget: 50_000,
        max_total_seats: 5,
        wave_width: 1,
    };
    for (candidate_input, candidate_gap) in [
        (Value::Null, "scanner-candidates-unavailable"),
        (json!([]), "scanner-candidates-empty"),
    ] {
        for (seed_input, seed_gap) in [
            (Value::Null, "variant-seeds-unavailable"),
            (json!([]), "variant-seeds-empty"),
        ] {
            adjudication.request.packet["scannerCandidates"] = candidate_input.clone();
            variant.request.packet["variantSeeds"] = seed_input;
            let work = vec![adjudication.clone(), variant.clone(), source.clone()];
            let original = work.clone();
            let plan = lens_dispatch_plan(&work, &limits);
            assert_eq!(plan["withinLimits"], true, "{}", plan["violations"]);
            assert_eq!(plan["selectedPackets"], json!([source.packet_file_name()]));
            assert_eq!(plan["requiredInitialCalls"], 1);
            assert_eq!(plan["followupReserveCalls"], 1);
            assert_eq!(plan["initialCallReservationTokens"], 10_000);
            assert_eq!(plan["followupReserveTokens"], 10_000);
            let deferred = plan["deferredWork"].as_array().unwrap();
            assert_eq!(deferred.len(), 2);
            for (item, reason) in [(&adjudication, candidate_gap), (&variant, seed_gap)] {
                assert!(deferred
                    .iter()
                    .any(|row| row["packet"] == item.packet_file_name()
                        && row["providerId"] == item.provider_id
                        && row["reason"] == reason));
            }
            assert_eq!(
                serde_json::to_value(&work).unwrap(),
                serde_json::to_value(&original).unwrap()
            );
        }
    }
    // Candidate evidence is stage input, not frozen excerpt delivery.
    adjudication.request.packet["scannerCandidates"] = json!([ScannerCandidate {
        finding_id: "candidate-one".into(),
        provider: "security.source".into(),
        rule: "fixture-rule".into(),
        severity: "high".into(),
        message: "review this candidate".into(),
        evidence_excerpt: Some("fn reviewed() {}".into()),
        path: Some("source.rs".into()),
        ..ScannerCandidate::default()
    }]);
    assert_eq!(work_readiness_gap(&adjudication), None);
    let staged = lens_dispatch_plan(&[adjudication.clone(), source.clone()], &limits);
    assert_eq!(staged["requiredInitialCalls"], 2);
    assert_eq!(staged["selectedPackets"].as_array().unwrap().len(), 2);
    assert!(staged["deferredWork"].as_array().unwrap().is_empty());
    assert_eq!(
        staged["uniqueExcerptBytes"],
        serde_json::to_vec(&source.request.packet["excerpts"])
            .unwrap()
            .len() as u64,
        "stage readiness must not credit candidate context as frozen source excerpts"
    );
    adjudication.request.packet["scannerCandidates"][0]["evidenceExcerpt"] = Value::Null;
    assert_eq!(
        work_readiness_gap(&adjudication),
        None,
        "nonempty stages retain verified context-tool access; missing evidence remains unknown"
    );
    variant.request.packet["variantSeeds"] = json!([{"findingId":"confirmed-one"}]);
    assert_eq!(work_readiness_gap(&variant), None);
    let ready = lens_dispatch_plan(&[variant.clone(), source.clone()], &limits);
    assert_eq!(ready["selectedPackets"].as_array().unwrap().len(), 2);
    assert_eq!(ready["requiredSeats"], 1);
    assert!(ready["deferredWork"].as_array().unwrap().is_empty());
    variant.request.packet["excerpts"] = json!([]);
    assert_eq!(work_readiness_gap(&variant), Some("selected-source-empty"));
    let _ = fs::remove_dir_all(run);
}

#[test]
fn bounded_dispatch_packs_real_lens_contracts_across_bundles_and_retains_deferrals() {
    let (run, request) = setup();
    // Exact Ember executable entrypoint; raw bodies, not a toy schema or
    // a reconstructed summary. Contracts/schemas come from shipped lenses.
    let text = r##"#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[path = "native.rs"]
mod native;

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() {
    native::run();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("Ember native host is supported on macOS & Windows only");
}
"##;
    let ids = [
        "correctness",
        "security",
        "schema",
        "architecture",
        "doc-drift",
        "performance",
        "minimize",
        "ai-slop",
        "naming",
        "dead-file",
        "a11y",
        "data-safety",
        "resilience",
        "platform-parity",
        "release-readiness",
    ];
    let work = ids.iter().map(|lens| {
        let provider = format!("reasoning.{lens}");
        let mut item = planning_work(&request, &provider, text);
        item.request.packet = json!({
            "lensPlan":lens_plan::lens_plan_packet_value(&provider).unwrap(),
            "reportSchemaBody":lens_schemas::lens_report_schema(lens).unwrap(),
            "semanticReviewContract":lens_plan::semantic_review_contract(lens),
            "changeRiskContract":lens_plan::change_risk_contract(lens),
            "excerpts":[{"path":"apps/lightcraft-desktop/src/main.rs","mode":if *lens == "dead-file" {"skeleton"} else {"raw"},"content":text}],
            "excerptCoverage":{"coverageMode":"risk-sampled","reviewSetDigest":"sha256:ember","reviewSetCount":1}
        });
        item
    }).collect::<Vec<_>>();
    let limits = DispatchLimits {
        seat_token_budget: 10_000,
        run_token_budget: 50_000,
        max_total_seats: 5,
        wave_width: 1,
    };
    let plan = lens_dispatch_plan(&work, &limits);
    assert_eq!(plan["withinLimits"], true, "{}", plan["violations"]);
    assert!(plan["requiredInitialCalls"].as_u64().unwrap() <= 4);
    assert_eq!(plan["gatherCalls"], 0);
    assert_eq!(plan["followupReserveCalls"], 1);
    assert_eq!(plan["reasoningBudget"]["outputTokens"], 2500);
    let selected = plan["selectedPackets"].as_array().unwrap();
    let deferred = plan["deferredWork"].as_array().unwrap();
    assert_eq!(selected.len() + deferred.len(), work.len());
    assert!(
        selected.len() >= 2,
        "useful review needs multiple real contracts"
    );
    for seat in plan["seats"].as_array().unwrap() {
        assert_eq!(seat["gatherPolicy"], "deterministic");
        assert!(seat["estimatedTokens"].as_u64().unwrap() <= 8500);
        let members = seat["providers"].as_array().unwrap();
        if members
            .iter()
            .any(|provider| provider == "reasoning.dead-file")
        {
            assert_eq!(
                members.len(),
                1,
                "mechanical survey keeps its executor boundary"
            );
        }
    }
    // A smaller call ledger retains all omitted work explicitly, with no
    // fictional successful result or erased provider denominator.
    let tight = lens_dispatch_plan(
        &work,
        &DispatchLimits {
            max_total_seats: 2,
            ..limits
        },
    );
    assert_eq!(tight["requiredInitialCalls"], 1);
    assert!(!tight["deferredWork"].as_array().unwrap().is_empty());
    assert_eq!(
        tight["selectedPackets"].as_array().unwrap().len()
            + tight["deferredWork"].as_array().unwrap().len(),
        work.len()
    );
    let _ = fs::remove_dir_all(run);
}

fn part_result(number: u32, extra_gap: Option<&str>) -> ProviderResult {
    let scope_gap = format!("reasoning-part-scope:reasoning.correctness:part {number}/2");
    let mut gaps = vec![scope_gap];
    gaps.extend(extra_gap.map(str::to_owned));
    ProviderResult {
        schema_version: 1,
        provider: ProviderId::new("reasoning.correctness").unwrap(),
        applicable: true,
        required: true,
        status: ProviderStatus::Partial,
        complete: false,
        coverage: Some(Coverage {
            denominator_digest: "denominator".into(),
            expected: 2,
            examined: 1,
            gaps: gaps.clone(),
        }),
        findings: Vec::new(),
        coverage_gaps: gaps,
        degradation: Vec::new(),
        details: BTreeMap::from([(
            "packetCoverage".into(),
            json!({"part":{"number":number,"total":2},"examinedPaths":[format!("file-{number}")]}),
        )]),
    }
}

#[test]
fn merging_all_parts_preserves_unresolved_and_missing_delivery_gaps() {
    for gap in [
        "verification-unresolved:reasoning.correctness:finding-one",
        "delivery-unverified:reasoning.correctness",
    ] {
        let (merged, progress) = merge_parts(
            "reasoning.correctness",
            vec![
                (1, 2, part_result(1, Some(gap))),
                (2, 2, part_result(2, None)),
            ],
            None,
        )
        .unwrap();
        assert!(progress.pending.is_empty());
        assert!(!merged.complete);
        assert!(merged.coverage_gaps.iter().any(|value| value == gap));
        assert!(!merged
            .coverage_gaps
            .iter()
            .any(|value| value.starts_with("reasoning-part-scope:")));
        assert_eq!(merged.status, ProviderStatus::Partial);
    }
    let (merged, _) = merge_parts(
        "reasoning.correctness",
        vec![(1, 2, part_result(1, None)), (2, 2, part_result(2, None))],
        None,
    )
    .unwrap();
    assert!(merged.complete);
}

fn candidate_merge_requests() -> BTreeMap<u32, ReasoningInvocation> {
    let candidate = ScannerCandidate {
        provider: "scanner.data".into(),
        finding_id: "candidate-one".into(),
        domain: "correctness".into(),
        evidence_digest: "candidate-evidence".into(),
        path: Some("file-2".into()),
        ..Default::default()
    };
    let mut source = ReasoningInvocation {
        schema_version: 1,
        kind: super::super::REASONING_INVOCATION_KIND.into(),
        request_id: String::new(),
        provider_id: "reasoning.correctness".into(),
        contract: "fixture".into(),
        plan_digest: "plan".into(),
        plan_signature: "signature".into(),
        repository_id: "repo".into(),
        inventory_generation: "revision".into(),
        inventory_digest: "inventory".into(),
        denominator_digest: "denominator".into(),
        denominator_count: 2,
        denominator_paths: vec!["file-1".into(), "file-2".into()],
        packet: json!({"candidateContext":[],"excerpts":[{"path":"file-1","content":"source"}],
            "binding":{"planDigest":"plan","inventoryDigest":"inventory","denominatorDigest":"denominator","denominatorCount":2},
            "part":{"number":1,"total":2,"paths":["file-1","file-2"],"continuedPaths":[]},
            "excerptCoverage":{"basis":"bounded-excerpts","selectedPaths":["file-1","file-2"],"materializedPaths":["file-1","file-2"],"examinedPaths":[],"chunkedPaths":[],"omittedPaths":[],"truncatedPaths":[],"aliasedPaths":[]}}),
    };
    super::super::refresh_request_identity(&mut source, "pending-host").unwrap();
    let mut continuation = source.clone();
    continuation.packet["part"] =
        json!({"number":2,"total":2,"kind":"candidate-context","paths":[],"continuedPaths":[]});
    continuation.packet["excerpts"] = json!([]);
    continuation.packet["candidateContext"] = json!([candidate]);
    continuation.packet["excerptCoverage"]["basis"] = json!("candidate-context");
    continuation.packet["excerptCoverage"]["selectedPaths"] = json!([]);
    continuation.packet["excerptCoverage"]["materializedPaths"] = json!([]);
    super::super::refresh_request_identity(&mut continuation, "pending-host").unwrap();
    BTreeMap::from([(1, source), (2, continuation)])
}

fn candidate_merge_results(
    ownership: &BTreeMap<u32, ReasoningInvocation>,
) -> Vec<(u32, u32, ProviderResult)> {
    ownership.iter().map(|(number, request)| {
        let mut result = part_result(*number, None);
        if *number == 1 {
            result.coverage.as_mut().unwrap().examined = 2;
            result.details.insert("packetCoverage".into(), json!({"basis":"bounded-excerpts",
                "part":{"number":number,"total":2},"examinedPaths":["file-1","file-2"]}));
        } else {
            result.coverage.as_mut().unwrap().examined = 0;
            result.details.insert("packetCoverage".into(), json!({"basis":"candidate-context","examined":0,
                "part":{"number":number,"total":2},"examinedPaths":[],"chunkedPaths":[],"omittedPaths":[],"truncatedPaths":[]}));
            result.details.insert("candidateDispositions".into(), json!([{
                "candidateId":"candidate-one","provider":"scanner.data","evidenceDigest":"candidate-evidence",
                "status":"dismissed","reason":"counterevidence in candidate file","evidence":["file-2:1"]}]));
        }
        result.details.insert("ingest".into(), json!({"packetDigest":canonical_digest(&request.packet).unwrap()}));
        result.details.insert("executionReceipt".into(), json!({"requestId":request.request_id}));
        (*number,2,result)
    }).collect()
}

#[test]
fn candidate_continuation_readiness_is_narrow_and_credits_zero_source() {
    let requests = candidate_merge_requests();
    let request = requests[&2].clone();
    assert!(super::super::candidate_routing::is_candidate_part(&request));
    let work = PendingLensWork {
        provider_id: request.provider_id.clone(),
        lens_ids: vec!["correctness".into()],
        status: "pending-host".into(),
        request: request.clone(),
        promotion: None,
    };
    assert_eq!(work_readiness_gap(&work), None);
    let coverage = packet_coverage(
        &request.provider_id,
        None,
        &request.packet,
        &request.denominator_paths,
        false,
        request.part(),
    );
    assert_eq!(coverage.examined, 0);
    assert_eq!(coverage.detail["examinedPaths"], json!([]));
    for pointer in [
        "/part/kind",
        "/candidateContext",
        "/excerptCoverage/materializedPaths",
        "/binding/denominatorDigest",
    ] {
        let mut changed = work.clone();
        *changed.request.packet.pointer_mut(pointer).unwrap() = json!("invalid");
        assert_eq!(work_readiness_gap(&changed), Some("selected-source-empty"));
    }
    let mut unknown = work;
    unknown.request.packet["candidateContext"][0]["domain"] = json!("security");
    assert_eq!(work_readiness_gap(&unknown), Some("selected-source-empty"));
}

#[test]
fn merged_candidate_dispositions_survive_without_substituting_for_missing_parts() {
    let ownership = candidate_merge_requests();
    let results = candidate_merge_results(&ownership);
    let (merged, progress) =
        merge_parts("reasoning.correctness", results.clone(), Some(&ownership)).unwrap();
    assert!(merged.complete);
    assert!(progress.pending.is_empty());
    assert_eq!(
        merged.details["candidateDispositions"],
        results[1].2.details["candidateDispositions"]
    );
    assert_eq!(merged.coverage.unwrap().examined, 2);
    let (missing, progress) = merge_parts(
        "reasoning.correctness",
        vec![results[0].clone()],
        Some(&ownership),
    )
    .unwrap();
    assert!(!missing.complete);
    assert_eq!(progress.pending, vec![2]);
    let mut missing_source = results.clone();
    missing_source[0].2.coverage.as_mut().unwrap().examined = 1;
    missing_source[0]
        .2
        .details
        .get_mut("packetCoverage")
        .unwrap()["examinedPaths"] = json!(["file-1"]);
    assert!(
        !merge_parts("reasoning.correctness", missing_source, Some(&ownership))
            .unwrap()
            .0
            .complete
    );
    for unresolved in [false, true] {
        let mut results = results.clone();
        if unresolved {
            results[1]
                .2
                .details
                .get_mut("candidateDispositions")
                .unwrap()[0]["status"] = json!("unresolved");
        } else {
            results[1].2.details.remove("candidateDispositions");
        }
        let (merged, _) = merge_parts("reasoning.correctness", results, Some(&ownership)).unwrap();
        assert!(!merged.complete);
        assert!(merged
            .coverage_gaps
            .iter()
            .any(|gap| gap == "candidate-review-pending:scanner.data:candidate-one"));
    }
}

#[test]
fn candidate_merge_rejects_wrong_digest_duplicates_unknown_and_unsupported_evidence() {
    let ownership = candidate_merge_requests();
    for (field, value) in [
        ("evidenceDigest", json!("wrong")),
        ("candidateId", json!("unknown")),
        ("provider", json!("unknown")),
        ("evidence", json!(["another-file:1"])),
        ("reason", json!("")),
        ("status", json!("unsupported")),
        ("status", json!("confirmed")),
    ] {
        let mut results = candidate_merge_results(&ownership);
        results[1]
            .2
            .details
            .get_mut("candidateDispositions")
            .unwrap()[0][field] = value;
        assert!(
            merge_parts("reasoning.correctness", results, Some(&ownership)).is_err(),
            "{field}"
        );
    }
    let mut results = candidate_merge_results(&ownership);
    results[1].2.details.get_mut("ingest").unwrap()["packetDigest"] = json!("wrong");
    assert!(merge_parts("reasoning.correctness", results, Some(&ownership)).is_err());
    let mut results = candidate_merge_results(&ownership);
    let duplicate = results[1].2.details["candidateDispositions"][0].clone();
    results[1]
        .2
        .details
        .get_mut("candidateDispositions")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(merge_parts("reasoning.correctness", results, Some(&ownership)).is_err());
    let mut duplicated = ownership.clone();
    duplicated.get_mut(&1).unwrap().packet["candidateContext"] =
        ownership[&2].packet["candidateContext"].clone();
    assert!(merge_parts(
        "reasoning.correctness",
        candidate_merge_results(&duplicated),
        Some(&duplicated)
    )
    .is_err());
    let mut results = candidate_merge_results(&ownership);
    results[1].2.coverage.as_mut().unwrap().examined = 1;
    assert!(merge_parts("reasoning.correctness", results, Some(&ownership)).is_err());
    let mut results = candidate_merge_results(&ownership);
    results.push(results[1].clone());
    assert!(merge_parts("reasoning.correctness", results, Some(&ownership)).is_err());
}

#[test]
fn non_correctness_projection_uses_host_verdict_without_foreign_schema_fields() {
    let (run, request) = setup();
    let mut proof = verification(&request);
    proof["findings"][0]["authorFinding"]["lens"] = json!("data-safety");
    proof["findings"][0]["findingDigest"] =
        json!(canonical_digest(&proof["findings"][0]["authorFinding"]).unwrap());
    let mut finding = proof["findings"][0]["authorFinding"].clone();
    finding["verifyStatus"] = json!("unverified");
    let gaps = verification_projection_gaps(
        "reasoning.data-safety",
        Some(&proof),
        &[finding.clone()],
        &[],
    )
    .unwrap();
    assert!(gaps
        .iter()
        .any(|gap| gap.contains("verification-unresolved")));
    proof["findings"][0]["verdict"] = json!("upheld");
    finding["verifyStatus"] = json!("verified");
    assert!(
        verification_projection_gaps("reasoning.data-safety", Some(&proof), &[finding], &[])
            .unwrap()
            .is_empty()
    );
    let _ = fs::remove_dir_all(run);
}

#[test]
fn staged_delivery_is_authenticated_without_claiming_parent_delivery() {
    let (run, mut request) = setup();
    request.provider_id = ADJUDICATOR_PROVIDER_ID.into();
    let packet = json!({"kind":"legion-audit-adjudication-seat","itemId":"item-one","packet":{"candidate":"one"}});
    let observation = json!({"schemaVersion":1,"kind":"legion-adjudication-stage-observation","workItemId":"item-one",
        "observedContextId":"native-child-one","processId":100,"processCreated":true,"responseDigest":"response-one",
        "complete":true,"truncated":false,"workPacketDigest":canonical_digest(&packet["packet"]).unwrap(),
        "deliveredPacketBytes":canonical_json_bytes(&packet["packet"]).unwrap().len()});
    let minted = mint_runtime_adjudication(&run, &request, &packet, &observation).unwrap();
    let (key, epoch) = load_epoch(&run).unwrap();
    assert_eq!(
        runtime_adjudication(&run, &request, &key, &epoch).unwrap(),
        vec![observation]
    );
    assert!(runtime_delivery(&run, &request, &key, &epoch)
        .unwrap()
        .is_none());
    let path = PathBuf::from(minted["path"].as_str().unwrap());
    let mut envelope = read_json(&path).unwrap();
    envelope["message"]["evidence"]["stagePacket"]["packet"] = json!({"candidate":"other"});
    fs::write(path, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert!(runtime_adjudication(&run, &request, &key, &epoch).is_err());
    let _ = fs::remove_dir_all(run);
}
