use super::*;

#[test]
fn outstanding_formats_are_stable() {
    // `crate::next` parses these exact shapes from the ledger.
    assert_eq!(
        outstanding_batch("batch-0001", 3),
        "batch:batch-0001:3 cluster representative verdicts missing"
    );
    assert_eq!(outstanding_stage(STAGE_SPOT_CHECK, "c:1"), "spotCheck:c:1");
    assert_eq!(
        outstanding_stage(STAGE_CONFIRMATION, "c:1"),
        "confirmation:c:1"
    );
    assert_eq!(
        outstanding_individual("c:1", "voided-batch"),
        "individual:c:1:voided-batch"
    );
    assert_eq!(outstanding_contested("c:1"), "contested:c:1");
    assert_eq!(STAGE_SPOT_CHECK, "spotCheck");
    assert_eq!(STAGE_INDIVIDUAL, "individual");
    assert_eq!(STAGE_CONFIRMATION, "confirmation");
}

fn evidence() -> Vec<Value> {
    vec![serde_json::json!({"path": "src/x.rs", "line": 10})]
}

fn candidate(provider: &str, context: &str) -> SecurityCandidate {
    create_security_candidate(NewSecurityCandidate {
        id: "cand-1",
        provider,
        context_id: context,
        claim: "possible SQL injection",
        alleged_root_cause: None,
        alleged_trigger: None,
        alleged_impact: None,
        evidence: evidence(),
        generated_at: Some("2026-01-01T00:00:00Z".into()),
    })
    .unwrap()
}

#[test]
fn candidate_requires_evidence() {
    let error = create_security_candidate(NewSecurityCandidate {
        id: "cand-1",
        provider: "reasoning.security",
        context_id: "ctx-1",
        claim: "claim",
        alleged_root_cause: None,
        alleged_trigger: None,
        alleged_impact: None,
        evidence: Vec::new(),
        generated_at: None,
    })
    .unwrap_err();
    assert!(matches!(
        error,
        SecurityAdjudicationError::MissingEvidence(_)
    ));
}

#[test]
fn same_provider_cannot_adjudicate_its_own_candidate() {
    let c = candidate("reasoning.security", "ctx-1");
    let error = create_adjudication_packet(c, "reasoning.security", "ctx-2", None).unwrap_err();
    assert!(matches!(
        error,
        SecurityAdjudicationError::SelfAdjudication(_, _)
    ));
}

#[test]
fn same_context_is_rejected_even_for_a_different_provider() {
    let c = candidate("reasoning.security", "ctx-1");
    let error =
        create_adjudication_packet(c, "legacy.security.adjudication", "ctx-1", None).unwrap_err();
    assert!(matches!(error, SecurityAdjudicationError::SameContext(_)));
}

#[test]
fn independent_packet_round_trips_and_verifies() {
    let c = candidate("reasoning.security", "ctx-1");
    let packet = create_adjudication_packet(
        c,
        "legacy.security.adjudication",
        "ctx-2",
        Some("2026-01-01T00:00:01Z".into()),
    )
    .unwrap();
    assert!(verify_adjudication_packet(&packet));
}

#[test]
fn tampered_packet_fails_verification() {
    let c = candidate("reasoning.security", "ctx-1");
    let mut packet = create_adjudication_packet(
        c,
        "legacy.security.adjudication",
        "ctx-2",
        Some("2026-01-01T00:00:01Z".into()),
    )
    .unwrap();
    packet.candidate.claim = "tampered claim".into();
    assert!(!verify_adjudication_packet(&packet));
}

fn test_negative_control() -> NegativeControl {
    NegativeControl {
        hypothesis: "a parameterized query removes the injection".into(),
        method: "replaced the format call with a bound parameter in the same handler".into(),
        outcome: "the interpolated text no longer reaches db.execute".into(),
    }
}

fn surviving_result() -> SecurityVerdictInput {
    SecurityVerdictInput {
        verdict: SecurityVerdictKind::TruePositive,
        evidence_strength: Some(EvidenceStrength::StrongInference),
        severity: Some("high".into()),
        exploitability: None,
        threat_model: Some("remote unauthenticated attacker".into()),
        attacker_control: Some("full".into()),
        reachability: Some("reachable from public endpoint".into()),
        trust_boundaries: vec!["network".into()],
        sink: Some("sql.execute".into()),
        primary_controls: Vec::new(),
        mitigations: Vec::new(),
        proof: Some("reproduced with curl PoC".into()),
        impact: Some("data exfiltration".into()),
        rationale: None,
        devils_advocate: Some("checked for parameterization; none found".into()),
        negative_control: Some(test_negative_control()),
    }
}

#[test]
fn surviving_verdict_requires_full_evidentiary_bar() {
    let c = candidate("reasoning.security", "ctx-1");
    let packet = create_adjudication_packet(
        c,
        "legacy.security.adjudication",
        "ctx-2",
        Some("2026-01-01T00:00:01Z".into()),
    )
    .unwrap();

    let mut missing_proof = surviving_result();
    missing_proof.proof = None;
    assert!(matches!(
        finalize_security_verdict(&packet, missing_proof).unwrap_err(),
        SecurityAdjudicationError::MissingProof(_)
    ));

    let mut missing_devils_advocate = surviving_result();
    missing_devils_advocate.devils_advocate = None;
    assert!(matches!(
        finalize_security_verdict(&packet, missing_devils_advocate).unwrap_err(),
        SecurityAdjudicationError::MissingDevilsAdvocate(_)
    ));

    let mut weak_attacker_control = surviving_result();
    weak_attacker_control.attacker_control = Some("unproven".into());
    assert!(matches!(
        finalize_security_verdict(&packet, weak_attacker_control).unwrap_err(),
        SecurityAdjudicationError::WeakAttackerControl(_)
    ));

    let mut weak_strength = surviving_result();
    weak_strength.evidence_strength = Some(EvidenceStrength::Possible);
    assert!(matches!(
        finalize_security_verdict(&packet, weak_strength).unwrap_err(),
        SecurityAdjudicationError::WeakEvidenceStrength(_)
    ));

    let mut missing_severity = surviving_result();
    missing_severity.severity = None;
    assert!(matches!(
        finalize_security_verdict(&packet, missing_severity).unwrap_err(),
        SecurityAdjudicationError::MissingSeverity(_)
    ));

    let ok = finalize_security_verdict(&packet, surviving_result()).unwrap();
    assert!(ok.variant_analysis_required);
    assert_eq!(ok.candidate_provider, "reasoning.security");
    assert_eq!(ok.adjudicator_provider, "legacy.security.adjudication");
}

#[test]
fn non_surviving_verdict_rejects_severity() {
    let c = candidate("reasoning.security", "ctx-1");
    let packet = create_adjudication_packet(
        c,
        "legacy.security.adjudication",
        "ctx-2",
        Some("2026-01-01T00:00:01Z".into()),
    )
    .unwrap();
    let mut result = surviving_result();
    result.verdict = SecurityVerdictKind::FalsePositive;
    // Non-surviving path does not require proof/devilsAdvocate, but
    // severity must be absent.
    assert!(matches!(
        finalize_security_verdict(&packet, result).unwrap_err(),
        SecurityAdjudicationError::UnexpectedSeverity(_)
    ));
}

#[test]
fn tampered_packet_cannot_be_finalized() {
    let c = candidate("reasoning.security", "ctx-1");
    let mut packet = create_adjudication_packet(
        c,
        "legacy.security.adjudication",
        "ctx-2",
        Some("2026-01-01T00:00:01Z".into()),
    )
    .unwrap();
    packet.packet_digest = "sha256:deadbeef".into();
    assert!(matches!(
        finalize_security_verdict(&packet, surviving_result()).unwrap_err(),
        SecurityAdjudicationError::InvalidPacket
    ));
}

fn scanner_fixture() -> (std::path::PathBuf, ProviderResult) {
    use rightkit_evidence_contracts::{ProviderId, ProviderStatus};
    // Parallel tests share the process id; the counter keeps fixtures apart.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "legion-adjudication-candidates-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/db.rs"),
        "fn run(q: &str) {\n    db.execute(&format!(\"select {q}\"));\n}\n",
    )
    .unwrap();
    let result = ProviderResult {
        schema_version: 1,
        provider: ProviderId::new("legacy.security.sast").unwrap(),
        applicable: true,
        required: false,
        status: ProviderStatus::Ok,
        complete: false,
        coverage: None,
        findings: Vec::new(),
        coverage_gaps: Vec::new(),
        degradation: Vec::new(),
        details: BTreeMap::from([(
            "candidates".to_owned(),
            json!([
                {"id": "cand-sql", "ruleId": "sql-concat", "severityHint": "high",
                 "claim": "query built by concatenation", "file": "src/db.rs", "line": 2},
                {"id": "cand-doc", "severityHint": "high",
                 "claim": "doc note", "file": "docs/x.md", "line": 1}
            ]),
        )]),
    };
    (root, result)
}

fn tp_verdict(id: &str) -> Value {
    json!({
        "candidateId": id,
        "verdict": "TRUE_POSITIVE",
        "evidenceStrength": "observed",
        "negativeControl": {
            "hypothesis": "a bound parameter removes the injection path",
            "method": "same handler with the query parameterized",
            "outcome": "q no longer reaches the query text"
        },
        "severity": "high",
        "threatModel": "remote unauthenticated attacker supplying the query fragment",
        "attackerControl": "full",
        "reachability": "reachable from a public handler that calls run() in src/db.rs",
        "sink": "db.execute",
        "proof": "trace from the handler argument q to db.execute in src/db.rs line 2",
        "impact": "data exfiltration through the interpolated query",
        "devilsAdvocate": "no parameterization or allowlist found between q and the query text",
        "evidence": [{"file": "src/db.rs", "line": 2}]
    })
}

fn fp_verdict(id: &str) -> Value {
    json!({
        "candidateId": id,
        "verdict": "FALSE_POSITIVE",
        "threatModel": "documentation marker, not executable code",
        "reachability": "documentation only; nothing here reaches a runtime sink",
        "impact": "no security impact because the line is prose"
    })
}

#[test]
fn opengrep_producer_candidates_keep_anchors_at_adjudication_intake() {
    use crate::native_providers::security::opengrep;
    let (root, mut result) = scanner_fixture();
    let raw = json!({"check_id":"query-concat", "path":"src/db.rs",
        "start":{"line":2,"col":5}, "end":{"line":3,"col":2},
        "extra":{"severity":"WARNING","message":"query built by concatenation"}});
    // Use both production transformations rather than constructing an
    // already anchored candidate, which would miss projection losses.
    let normalized =
        opengrep::normalize_finding(&raw, Some("security.opengrep"), Some("1.31.0"), None);
    let projected =
        opengrep::to_candidate(&normalized, Some("security.opengrep"), Some("1.31.0"), None);
    assert_eq!(projected["range"], normalized["range"]);
    result.findings.clear();
    result.details = BTreeMap::from([("candidates".into(), json!([projected]))]);
    let candidates = scanner_candidates(&root, "security.opengrep", &result);
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert_eq!(candidate.rule, "query-concat");
    assert_eq!(candidate.path.as_deref(), Some("src/db.rs"));
    assert_eq!(candidate.line, Some(2));
    assert_eq!(candidate.end_line, Some(3));
    assert_eq!(candidate.location_status, "known");
    assert!(candidate
        .evidence_excerpt
        .as_deref()
        .is_some_and(|excerpt| excerpt.contains("db.execute")));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn scanner_candidates_carry_rule_location_and_excerpt() {
    let (root, result) = scanner_fixture();
    let candidates = scanner_candidates(&root, "legacy.security.sast", &result);
    assert_eq!(candidates.len(), 2);
    let sql = candidates
        .iter()
        .find(|candidate| candidate.finding_id == "cand-sql")
        .unwrap();
    assert_eq!(sql.rule, "sql-concat");
    assert_eq!(sql.path.as_deref(), Some("src/db.rs"));
    assert_eq!(sql.line, Some(2));
    assert!(sql
        .evidence_excerpt
        .as_deref()
        .is_some_and(|excerpt| excerpt.contains("db.execute")));
    let doc = candidates
        .iter()
        .find(|candidate| candidate.finding_id == "cand-doc")
        .unwrap();
    // No rule id in the evidence: falls back to the generating provider.
    assert_eq!(doc.rule, "legacy.security.sast");
    assert_eq!(doc.evidence_excerpt, None);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn candidate_to_verdict_to_variant_selection() {
    use crate::inventory::{InventoryEntry, InventoryEnvelope};
    let (root, result) = scanner_fixture();
    let candidates = scanner_candidates(&root, "legacy.security.sast", &result);

    // A candidate left without a verdict, or closed twice, is rejected.
    let missing =
        adjudicate_scanner_candidates(&candidates, &[tp_verdict("cand-sql")], "d").unwrap_err();
    assert!(missing.contains("missing: cand-doc"), "{missing}");
    let duplicate = adjudicate_scanner_candidates(
        &candidates,
        &[tp_verdict("cand-sql"), tp_verdict("cand-sql")],
        "d",
    )
    .unwrap_err();
    assert!(duplicate.contains("duplicate"), "{duplicate}");
    let unknown =
        adjudicate_scanner_candidates(&candidates, &[tp_verdict("nope")], "d").unwrap_err();
    assert!(unknown.contains("not a candidate"), "{unknown}");

    // A surviving verdict without proof does not clear the evidentiary bar.
    let mut unproven = tp_verdict("cand-sql");
    unproven.as_object_mut().unwrap().remove("proof");
    let weak = adjudicate_scanner_candidates(&candidates, &[unproven, fp_verdict("cand-doc")], "d")
        .unwrap_err();
    assert!(weak.contains("requires proof"), "{weak}");

    let verdicts = adjudicate_scanner_candidates(
        &candidates,
        &[tp_verdict("cand-sql"), fp_verdict("cand-doc")],
        "d",
    )
    .unwrap();
    assert_eq!(verdicts.len(), 2);
    let confirmed = confirmed_findings(&candidates, &verdicts);
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].candidate_id, "cand-sql");
    let paths = confirmed_paths(&confirmed);
    assert_eq!(paths, vec!["src/db.rs".to_owned()]);

    // The confirmed verdict, and only it, triggers variant analysis.
    let entry = |path: &str| InventoryEntry {
        path: path.into(),
        symbols: Vec::new(),
        dependencies: Vec::new(),
        package_scripts: Vec::new(),
        source_file: true,
        digest: None,
    };
    let inventory = InventoryEnvelope::new(
        "repo",
        "generation",
        vec![entry("src/db.rs"), entry("src/other.rs")],
    )
    .unwrap();
    let selector = json!({"op": "confirmedSecurityFinding"});
    assert!(inventory
        .denominator_entries(&selector)
        .unwrap()
        .entries
        .is_empty());
    let selected = inventory
        .denominator_entries_with_security_context(&selector, &[], &paths)
        .unwrap();
    assert_eq!(selected.entries.len(), 1);
    assert_eq!(selected.entries[0].path, "src/db.rs");
    let _ = std::fs::remove_dir_all(root);
}
