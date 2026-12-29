use super::*;

const PARENT: &str = "sha256:test-parent-packet";

fn candidate(index: usize, rule: &str, path: &str, excerpt: &str) -> ScannerCandidate {
    ScannerCandidate {
        finding_id: format!("cand-{index:05}"),
        provider: "security.pack".into(),
        rule: rule.into(),
        severity: "medium".into(),
        path: Some(path.into()),
        line: Some(10 + (index % 50) as u64),
        message: format!("{rule} matched"),
        evidence_excerpt: Some(excerpt.into()),
        ..ScannerCandidate::default()
    }
}

/// 1,400 candidates: 1,300 ordinary (7 rule families x 40 sinks), 80 in
/// vendored code, 20 in lock files.
fn synthetic() -> Vec<ScannerCandidate> {
    let mut candidates = Vec::new();
    for index in 0..1300 {
        let family = index % 7;
        let mut observation = candidate(
            index,
            &format!("fam{family}.check"),
            &format!("src/family{family}/sink{}.rs", (index / 7) % 40),
            &format!("call_sink_{}(input)", (index / 7) % 40),
        );
        observation.line = Some(10);
        candidates.push(observation);
    }
    for index in 1300..1380 {
        candidates.push(candidate(
            index,
            "fam0.check",
            &format!("vendor/lib/file{index}.js"),
            "eval(input)",
        ));
    }
    for index in 1380..1400 {
        candidates.push(candidate(
            index,
            "fam1.check",
            &format!("deps/dir{index}/Cargo.lock"),
            "checksum = \"abc\"",
        ));
    }
    candidates
}

fn verdict_json(candidate: &ScannerCandidate, kind: SecurityVerdictKind, tag: &str) -> Value {
    let id = &candidate.finding_id;
    let path = candidate.path.clone().unwrap();
    let mut verdict = json!({
        "candidateId": id,
        "verdict": kind,
        "threatModel": format!("{tag} {id}: attacker model for {path}"),
        "reachability": format!("{tag} {id}: reachable only through {path} wiring"),
        "impact": format!("{tag} {id}: bounded impact assessed here"),
    });
    if kind.is_surviving() {
        let object = verdict.as_object_mut().unwrap();
        object.insert("severity".into(), json!("high"));
        object.insert("attackerControl".into(), json!("full"));
        object.insert("evidenceStrength".into(), json!("observed"));
        object.insert(
            "negativeControl".into(),
            json!({
                "hypothesis": format!("{tag} {id}: sanitizer would neutralize the path"),
                "method": format!("{tag} {id}: same flow with the sanitizer enabled"),
                "outcome": format!("{tag} {id}: path no longer reaches the sink"),
            }),
        );
        object.insert(
            "proof".into(),
            json!(format!("{tag} {id}: trace into {path}")),
        );
        object.insert(
            "devilsAdvocate".into(),
            json!(format!("{tag} {id}: no sanitizer found on the path")),
        );
        object.insert(
            "evidence".into(),
            json!([{"file": path, "line": candidate.line.unwrap()}]),
        );
    }
    verdict
}

fn bind(
    mut verdict: Value,
    stage: &str,
    item_id: &str,
    context: &str,
    packet: &impl Serialize,
) -> Value {
    let object = verdict.as_object_mut().unwrap();
    object.insert("stage".into(), json!(stage));
    object.insert("workItemId".into(), json!(item_id));
    object.insert(
        "workPacketDigest".into(),
        json!(canonical_digest(packet).unwrap()),
    );
    object.insert("contextId".into(), json!(context));
    verdict
}

fn batch_submission(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    decide: &dyn Fn(&str, &ScannerCandidate) -> SecurityVerdictKind,
) -> Vec<Value> {
    let by_id = candidates
        .iter()
        .map(|c| (c.finding_id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let mut values = Vec::new();
    for batch in &plan.batches {
        for cluster_id in &batch.cluster_ids {
            let cluster = plan
                .clusters
                .iter()
                .find(|cluster| &cluster.cluster_id == cluster_id)
                .unwrap();
            let rep = by_id[cluster.representative_id.as_str()];
            let mut verdict = verdict_json(rep, decide(STAGE_BATCH, rep), "batch");
            verdict["batchId"] = json!(batch.batch_id);
            verdict["clusterId"] = json!(cluster.cluster_id);
            values.push(bind(
                verdict,
                STAGE_BATCH,
                &batch.item_id,
                &batch.context_id,
                &batch.packet,
            ));
        }
    }
    values
}

/// Drive the staged protocol to a fixed point. `decide(stage, candidate)`
/// picks every verdict.
fn run(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    decide: &dyn Fn(&str, &ScannerCandidate) -> SecurityVerdictKind,
) -> (Vec<Value>, AdjudicationOutcome) {
    let by_id = candidates
        .iter()
        .map(|c| (c.finding_id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let mut submitted = batch_submission(plan, candidates, decide);
    for _ in 0..8 {
        let pending = required_items(plan, candidates, &submitted)
            .unwrap()
            .into_iter()
            .filter(|item| !item.satisfied)
            .collect::<Vec<_>>();
        if pending.is_empty() {
            break;
        }
        for item in pending {
            let candidate = by_id[item.item.packet.candidate.id.as_str()];
            let kind = decide(item.stage.as_str(), candidate);
            let verdict = verdict_json(candidate, kind, &item.stage);
            submitted.push(bind(
                verdict,
                &item.stage,
                &item.item.item_id,
                &item.item.context_id,
                &item.item.packet,
            ));
        }
    }
    let outcome = evaluate_adjudication(plan, candidates, &submitted).unwrap();
    (submitted, outcome)
}

fn plan_for(candidates: &[ScannerCandidate]) -> AdjudicationPlan {
    build_adjudication_plan(candidates, &TriageContext::default(), PARENT).unwrap()
}

#[test]
fn plan_bounds_batches_and_types_triage_as_deterministic() {
    let candidates = synthetic();
    assert_eq!(candidates.len(), 1400);
    let plan = plan_for(&candidates);

    assert_eq!(plan.auto_triaged.len(), 100);
    assert!(plan
        .auto_triaged
        .iter()
        .all(|entry| entry.basis == "deterministic" && entry.rule_id == TRIAGE_RULE_PATH_EXCLUDED));
    let clustered = plan
        .clusters
        .iter()
        .map(|cluster| cluster.member_ids.len())
        .sum::<usize>();
    assert_eq!(clustered, 1300);
    assert_eq!(plan.clusters.len(), 7 * 40);

    assert!(!plan.batches.is_empty());
    let families = plan
        .batches
        .iter()
        .map(|batch| batch.family.clone())
        .collect::<BTreeSet<_>>();
    assert!(
        plan.batches.len() <= plan.clusters.len().div_ceil(MAX_CLUSTERS_PER_BATCH) + families.len()
    );
    for batch in &plan.batches {
        assert!(batch.cluster_ids.len() <= MAX_CLUSTERS_PER_BATCH);
        assert!(batch.estimated_tokens <= MAX_BATCH_TOKENS);
        for cluster_id in &batch.cluster_ids {
            let cluster = plan
                .clusters
                .iter()
                .find(|c| &c.cluster_id == cluster_id)
                .unwrap();
            assert_eq!(cluster.family, batch.family);
        }
    }
    // Every cluster lands in exactly one batch.
    let batched = plan
        .batches
        .iter()
        .map(|batch| batch.cluster_ids.len())
        .sum::<usize>();
    assert_eq!(batched, plan.clusters.len());
    // Deterministic.
    assert_eq!(plan.to_value(), plan_for(&candidates).to_value());
}

#[test]
fn test_and_fixture_paths_and_redacted_placeholders_are_not_auto_closed() {
    let mut test_secret = candidate(
        1,
        "secrets.api-key",
        "tests/fixtures/vendor/a.rs",
        "k = \"example\"",
    );
    test_secret.finding_id = "cand-test".into();
    let redacted = candidate(2, "secrets.api-key", "src/a.rs", "k = \"[REDACTED]\"");
    let placeholder = candidate(3, "secrets.api-key", "src/b.rs", "k = \"example\"");
    let default_password = candidate(4, "secrets.password", "src/c.rs", "p = \"changeme\"");
    let outcome = triage_candidates(
        &[test_secret, redacted, placeholder, default_password],
        &TriageContext::default(),
    );
    assert_eq!(outcome.auto_triaged.len(), 1);
    assert_eq!(outcome.auto_triaged[0].rule_id, TRIAGE_RULE_PLACEHOLDER);
    assert_eq!(
        outcome.auto_triaged[0].verdict,
        SecurityVerdictKind::FalsePositive
    );
    assert_eq!(outcome.remaining.len(), 3);
}

#[test]
fn native_resolved_fingerprints_close_only_that_location() {
    let resolved = candidate(1, "fam0.check", "src/a.rs", "sink(input)");
    let other = candidate(2, "fam0.check", "src/b.rs", "sink(input)");
    let mut context = TriageContext::default();
    context
        .resolved_fingerprints
        .insert(location_fingerprint(&resolved));
    let outcome = triage_candidates(&[resolved, other], &context);
    assert_eq!(outcome.auto_triaged.len(), 1);
    assert_eq!(outcome.auto_triaged[0].rule_id, TRIAGE_RULE_NATIVE_RESOLVED);
    assert_eq!(outcome.remaining.len(), 1);
}

#[test]
fn cluster_expansion_keeps_every_location() {
    let candidates = synthetic();
    let plan = plan_for(&candidates);
    let dismiss = |_: &str, _: &ScannerCandidate| SecurityVerdictKind::FalsePositive;
    let (_, outcome) = run(&plan, &candidates, &dismiss);
    assert!(outcome.ledger.complete, "{:?}", outcome.ledger.outstanding);
    assert_eq!(outcome.ledger.auto_triaged, 100);
    assert_eq!(outcome.verdicts.len(), 1300);
    let ids = outcome
        .verdicts
        .iter()
        .map(|row| row.candidate_id.clone())
        .collect::<BTreeSet<_>>();
    let expected = candidates[..1300]
        .iter()
        .map(|c| c.finding_id.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(ids, expected);
    assert!(outcome.verdicts.iter().all(|row| row.cluster_id.is_some()));
    // Rows of one cluster share a cluster id but keep their own digest.
    let cluster = plan
        .clusters
        .iter()
        .find(|c| c.member_ids.len() > 1)
        .unwrap();
    let rows = outcome
        .verdicts
        .iter()
        .filter(|row| row.cluster_id.as_deref() == Some(cluster.cluster_id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), cluster.member_ids.len());
    let digests = rows
        .iter()
        .map(|row| row.verdict_digest.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(digests.len(), rows.len());
    // Spot-checks ran: at least one per non-empty batch.
    assert!(outcome.ledger.spot_checks.expected >= plan.batches.len());
    assert_eq!(
        outcome.ledger.spot_checks.expected,
        outcome.ledger.spot_checks.ingested
    );
    // Triaged candidates are never counted as adjudicated.
    assert!(outcome.verdicts.iter().all(|row| !outcome
        .auto_triaged
        .iter()
        .any(|t| t.candidate_id == row.candidate_id)));
}

#[test]
fn unconfirmed_survivor_leaves_adjudication_unproven() {
    let candidates = (0..6)
        .map(|i| {
            candidate(
                i,
                "fam0.check",
                &format!("src/m{i}.rs"),
                &format!("sink_{i}(x)"),
            )
        })
        .collect::<Vec<_>>();
    let plan = plan_for(&candidates);
    let survive = |_: &str, _: &ScannerCandidate| SecurityVerdictKind::TruePositive;
    let batch_only = batch_submission(&plan, &candidates, &survive);
    let outcome = evaluate_adjudication(&plan, &candidates, &batch_only).unwrap();
    assert!(!outcome.ledger.complete);
    assert!(
        outcome.verdicts.is_empty(),
        "an unconfirmed survivor must not count"
    );
    assert!(outcome
        .ledger
        .outstanding
        .iter()
        .any(|entry| entry.starts_with("confirmation:")));
    assert_eq!(outcome.ledger.confirmations.expected, 6);
    assert_eq!(outcome.ledger.confirmations.ingested, 0);
    assert!(confirmed_findings(&candidates, &outcome.verdicts).is_empty());

    let (_, confirmed) = run(&plan, &candidates, &survive);
    assert!(
        confirmed.ledger.complete,
        "{:?}",
        confirmed.ledger.outstanding
    );
    assert_eq!(confirmed.verdicts.len(), 6);
    assert_eq!(
        confirmed_findings(&candidates, &confirmed.verdicts).len(),
        6
    );
}

#[test]
fn confirmation_that_dismisses_a_survivor_is_contested_not_counted() {
    let candidates = vec![candidate(0, "fam0.check", "src/a.rs", "sink(x)")];
    let plan = plan_for(&candidates);
    let decide = |stage: &str, _: &ScannerCandidate| {
        if stage == STAGE_CONFIRMATION {
            SecurityVerdictKind::FalsePositive
        } else {
            SecurityVerdictKind::TruePositive
        }
    };
    let (_, outcome) = run(&plan, &candidates, &decide);
    assert!(!outcome.ledger.complete);
    assert_eq!(outcome.ledger.contested, vec!["cand-00000".to_owned()]);
    assert!(outcome.verdicts.is_empty());
}

#[test]
fn spot_check_disagreement_voids_the_batch_and_reruns_it_per_candidate() {
    // Forty observations of four actual source instances fit one batch.
    // Each equivalence group shares provider, source path, range & excerpt.
    let candidates = (0..40)
        .map(|i| {
            let mut observation = candidate(
                i,
                "fam0.check",
                &format!("src/sink{}.rs", i % 4),
                &format!("sink_{}(x)", i % 4),
            );
            observation.line = Some(10);
            observation
        })
        .collect::<Vec<_>>();
    let plan = plan_for(&candidates);
    assert_eq!(plan.clusters.len(), 4);
    assert!(plan
        .clusters
        .iter()
        .all(|cluster| cluster.member_ids.len() == 10));
    assert_eq!(plan.batches.len(), 1);
    let dismiss = |_: &str, _: &ScannerCandidate| SecurityVerdictKind::FalsePositive;
    let mut submitted = batch_submission(&plan, &candidates, &dismiss);

    // The seeded spot-check disagrees with the batch.
    let spot = spot_check_items(&plan, &candidates, &submitted).unwrap();
    assert_eq!(spot.len(), 2, "ceil(5% x 40) spot-checks");
    let by_id = candidates
        .iter()
        .map(|c| (c.finding_id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    for item in &spot {
        let candidate = by_id[item.item.packet.candidate.id.as_str()];
        let kind = if item.item.packet.candidate.id == spot[0].item.packet.candidate.id {
            SecurityVerdictKind::TruePositive
        } else {
            SecurityVerdictKind::FalsePositive
        };
        submitted.push(bind(
            verdict_json(candidate, kind, "spot"),
            STAGE_SPOT_CHECK,
            &item.item.item_id,
            &item.item.context_id,
            &item.item.packet,
        ));
    }
    let outcome = evaluate_adjudication(&plan, &candidates, &submitted).unwrap();
    assert_eq!(outcome.ledger.voided_batches, vec!["batch-0001".to_owned()]);
    assert!(!outcome.ledger.complete);
    assert!(
        outcome.verdicts.is_empty(),
        "a voided batch yields no accepted rows"
    );
    let individual = individual_review_items(&plan, &candidates, &submitted).unwrap();
    assert_eq!(individual.len(), 40, "one candidate per context");
    assert!(individual.iter().all(|item| item.reason == "voided-batch"));
    let batch_context = &plan.batches[0].context_id;
    assert!(individual
        .iter()
        .all(|item| &item.item.context_id != batch_context));

    // Rerun alone: dismissals stand on their own contexts.
    for item in individual {
        let candidate = by_id[item.item.packet.candidate.id.as_str()];
        submitted.push(bind(
            verdict_json(candidate, SecurityVerdictKind::FalsePositive, "indiv"),
            STAGE_INDIVIDUAL,
            &item.item.item_id,
            &item.item.context_id,
            &item.item.packet,
        ));
    }
    let rerun = evaluate_adjudication(&plan, &candidates, &submitted).unwrap();
    assert!(rerun.ledger.complete, "{:?}", rerun.ledger.outstanding);
    assert_eq!(rerun.verdicts.len(), 40);
    assert!(rerun
        .verdicts
        .iter()
        .all(|row| &row.adjudicator_context_id != batch_context));
}

#[test]
fn high_risk_and_uncertain_dismissals_go_straight_to_individual_review() {
    let mut high = candidate(0, "fam0.check", "src/a.rs", "sink_a(x)");
    high.severity = "high".into();
    let uncertain = candidate(1, "fam0.check", "src/b.rs", "sink_b(x)");
    let routine = candidate(2, "fam0.check", "src/c.rs", "sink_c(x)");
    let candidates = vec![high, uncertain, routine];
    let plan = plan_for(&candidates);
    let decide = |stage: &str, c: &ScannerCandidate| {
        if stage == STAGE_BATCH && c.finding_id == "cand-00001" {
            SecurityVerdictKind::LikelyFalsePositive
        } else {
            SecurityVerdictKind::FalsePositive
        }
    };
    let submitted = batch_submission(&plan, &candidates, &decide);
    let individual = individual_review_items(&plan, &candidates, &submitted).unwrap();
    let reasons = individual
        .iter()
        .map(|item| (item.item.packet.candidate.id.clone(), item.reason.clone()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(reasons["cand-00000"], "high-risk-dismissal");
    assert_eq!(reasons["cand-00001"], "uncertain-dismissal");
    assert_eq!(reasons.len(), 2);
    // The routine dismissal is the only spot-check candidate.
    let spot = spot_check_items(&plan, &candidates, &submitted).unwrap();
    assert_eq!(spot.len(), 1);
    assert_eq!(spot[0].item.packet.candidate.id, "cand-00002");
    let outcome = evaluate_adjudication(&plan, &candidates, &submitted).unwrap();
    assert!(!outcome.ledger.complete);
    assert!(
        outcome.verdicts.is_empty(),
        "a batch with a pending spot-check withholds its routine dismissals"
    );
}

#[test]
fn echoed_or_missing_context_ids_never_satisfy_isolation() {
    let candidates = vec![candidate(0, "fam0.check", "src/a.rs", "sink(x)")];
    let plan = plan_for(&candidates);
    let dismiss = |_: &str, _: &ScannerCandidate| SecurityVerdictKind::FalsePositive;
    let good = batch_submission(&plan, &candidates, &dismiss);

    let mut wrong = good.clone();
    wrong[0]["contextId"] = json!("adjudicator:sha256:forged");
    assert!(matches!(
        evaluate_adjudication(&plan, &candidates, &wrong).unwrap_err(),
        SecurityAdjudicationError::UnexpectedContext { .. }
    ));
    let mut missing = good.clone();
    missing[0].as_object_mut().unwrap().remove("contextId");
    assert!(matches!(
        evaluate_adjudication(&plan, &candidates, &missing).unwrap_err(),
        SecurityAdjudicationError::MissingContextAttestation(_)
    ));
    // The generator's context is never acceptable.
    let mut generator = good.clone();
    generator[0]["contextId"] = json!("scanner:security.pack");
    assert!(matches!(
        evaluate_adjudication(&plan, &candidates, &generator).unwrap_err(),
        SecurityAdjudicationError::GeneratorContext(_)
    ));
    // A spot-check/confirmation context may not be the batch context.
    let spot = spot_check_items(&plan, &candidates, &good).unwrap();
    assert!(spot
        .iter()
        .all(|item| item.item.context_id != plan.batches[0].context_id));
}

#[test]
fn unbound_or_unstaged_verdicts_are_rejected() {
    let candidates = vec![candidate(0, "fam0.check", "src/a.rs", "sink(x)")];
    let plan = plan_for(&candidates);
    let dismiss = |_: &str, _: &ScannerCandidate| SecurityVerdictKind::FalsePositive;
    let mut forged = batch_submission(&plan, &candidates, &dismiss);
    forged[0]["workItemId"] = json!("sha256:forged");
    assert!(evaluate_adjudication(&plan, &candidates, &forged)
        .unwrap_err()
        .to_string()
        .contains("not bound to its isolated work item"));
    let mut unstaged = batch_submission(&plan, &candidates, &dismiss);
    unstaged[0].as_object_mut().unwrap().remove("stage");
    assert!(evaluate_adjudication(&plan, &candidates, &unstaged).is_err());
}

#[test]
fn batch_scope_expands_every_member_and_validates_representatives_only() {
    let candidates = (0..3)
        .map(|i| {
            let mut observation = candidate(i, "fam0.check", "src/shared.rs", "same_sink(x)");
            observation.line = Some(10);
            observation
        })
        .collect::<Vec<_>>();
    let plan = plan_for(&candidates);
    assert_eq!(plan.clusters.len(), 1);
    // Identical scanner text in another source file is a separate instance.
    let mut other_source = candidates[0].clone();
    other_source.finding_id = "cand-other-source".into();
    other_source.path = Some("src/unrelated.rs".into());
    let mut with_other_source = candidates.clone();
    with_other_source.push(other_source);
    let distinct_plan = plan_for(&with_other_source);
    assert_eq!(distinct_plan.clusters.len(), 2);
    assert!(distinct_plan
        .clusters
        .iter()
        .any(|cluster| cluster.member_ids == ["cand-other-source"]));
    let batch = &plan.batches[0];
    let rep = candidates
        .iter()
        .find(|c| c.finding_id == plan.clusters[0].representative_id)
        .unwrap();
    let verdict = bind(
        verdict_json(rep, SecurityVerdictKind::FalsePositive, "batch"),
        STAGE_BATCH,
        &batch.item_id,
        &batch.context_id,
        &batch.packet,
    );
    let rows = adjudicate_scanner_candidates_scoped(
        &candidates,
        std::slice::from_ref(&verdict),
        PARENT,
        ContextPolicy::Attested,
        &AdjudicationScope::Batch {
            batch,
            clusters: &plan.clusters,
        },
    )
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .all(|row| row.cluster_id.as_deref() == Some(plan.clusters[0].cluster_id.as_str())));
    // A verdict for a non-representative member is not a batch verdict.
    let other = candidates
        .iter()
        .find(|c| c.finding_id != rep.finding_id)
        .unwrap();
    let mut stray = verdict;
    stray["candidateId"] = json!(other.finding_id);
    assert!(matches!(
        adjudicate_scanner_candidates_scoped(
            &candidates,
            &[stray],
            PARENT,
            ContextPolicy::Attested,
            &AdjudicationScope::Batch {
                batch,
                clusters: &plan.clusters,
            },
        )
        .unwrap_err(),
        SecurityAdjudicationError::UnknownCandidate { .. }
    ));
}
