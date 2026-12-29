use super::*;

/// Test-only wrapper: the unbudgeted form of `lens_plan_for_part_budgeted`.
fn lens_plan_for_part(lens_plan: Option<&Value>, source_paths: &[String]) -> Option<Value> {
    lens_plan_for_part_budgeted(lens_plan, source_paths, None)
}

fn card_part(
    number: usize,
    homed_paths: &[&str],
    continued: Option<&str>,
) -> excerpts::ExcerptPart {
    excerpts::ExcerptPart {
        number,
        paths: homed_paths.iter().map(|path| (*path).into()).collect(),
        omitted: Vec::new(),
        excerpts: continued
            .into_iter()
            .map(|path| excerpts::Excerpt {
                path: path.into(),
                source_side: "selected",
                mode: lens_plan::ExcerptMode::Raw,
                language: "typescript",
                anchors: vec![format!("{path}:21-40")],
                content: "RAW source bytes preserved\n".into(),
                truncated: false,
                redacted: false,
                start_line: 21,
                end_line: 40,
                chunk: 2,
                chunks: 2,
                redacted_ranges: Vec::new(),
                redaction: excerpts::RedactionCounts::default(),
            })
            .collect(),
    }
}

#[test]
fn memoized_sizing_probes_materialize_each_distinct_budget_once() {
    let budget = excerpts::PartBudget {
        cap_bytes: 64,
        listing_copies: 1,
    };
    let mut builds = 0usize;
    let mut cache = Vec::new();
    let mut run = |builds: &mut usize| {
        refine_packet_materialization(budget, 10, |probe| {
            memoized(&mut cache, probe.cap_bytes, || {
                *builds += 1;
                Ok((probe.cap_bytes, probe.cap_bytes as u64))
            })
        })
        .unwrap()
    };
    let first = run(&mut builds);
    let after_first = builds;
    let second = run(&mut builds);
    assert_eq!(first, second);
    assert_eq!(first, (10, 10));
    assert_eq!(builds, after_first);
    assert!(after_first <= 8);
}

#[test]
fn pattern_cards_bind_to_each_selected_part_including_continued_source() {
    let base = lens_plan::lens_plan_packet_value("reasoning.correctness").unwrap();
    // A global JS/TS path cannot keep JS/TS cards in an unrelated Rust part.
    let rust = card_part(1, &["src/lib.rs"], None);
    let typescript = card_part(2, &["src/view.tsx"], None);
    // A continued JS/TS chunk must keep cards even with Rust denominator
    // ownership and no homed JS/TS path in this part.
    let continued = card_part(3, &["src/worker.rs"], Some("src/view.tsx"));
    let raw_before = serde_json::to_value(&continued.excerpts).unwrap();
    for (part, expected_count, expected_paths) in [
        (&rust, 2, json!(["src/lib.rs"])),
        (&typescript, 7, json!(["src/view.tsx"])),
        (&continued, 7, json!(["src/view.tsx", "src/worker.rs"])),
    ] {
        let bound =
            lens_plan_for_part(Some(&base), &selected_part_source_paths(Some(part))).unwrap();
        assert_eq!(
            bound["patternCards"].as_array().unwrap().len(),
            expected_count
        );
        assert_eq!(
            bound["patternCardApplicability"]["sourcePaths"],
            expected_paths
        );
    }
    assert_eq!(
        serde_json::to_value(&continued.excerpts).unwrap(),
        raw_before
    );
    assert_eq!(base["patternCards"].as_array().unwrap().len(), 10);
    let empty = lens_plan_for_part(Some(&base), &selected_part_source_paths(None)).unwrap();
    assert_eq!(empty["patternCards"].as_array().unwrap().len(), 10);
    assert!(lens_plan_for_part(None, &["src/lib.rs".into()]).is_none());
}

#[test]
fn security_card_groups_bind_per_part_from_path_evidence() {
    // Totals: 18 security cards = 9 always-on core + 9 evidence-selected.
    // A part with only Rust source drops the 3 specialist cards (no strong
    // evidence) and the 2 JS/TS-only core cards, and keeps the 6 common
    // groups as `unknown`.
    let base = lens_plan::lens_plan_packet_value("reasoning.security").unwrap();
    assert_eq!(base["patternCards"].as_array().unwrap().len(), 18);
    let plain = lens_plan_for_part(Some(&base), &["src/lib.rs".into()]).unwrap();
    assert_eq!(plain["patternCards"].as_array().unwrap().len(), 13);
    let rows = plain["patternCardApplicability"]["cards"]
        .as_array()
        .unwrap();
    let state = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == id)
            .map(|row| row["state"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(state("ssrf-egress-url-fetch"), "unknown");
    assert_eq!(state("smart-contract-reentrancy-access-oracle"), "excluded");
    // Strong specialist evidence in the part keeps the card; empty source
    // stays unknown for every group and drops nothing.
    let contract = lens_plan_for_part(
        Some(&base),
        &["contracts/Vault.sol".into(), "src/lib.rs".into()],
    )
    .unwrap();
    // `.sol` is not a recognized source extension, so the part is no longer
    // all-recognized source and nothing is excluded: the contract card is
    // retained on evidence and every other group stays unknown (fail-safe).
    assert_eq!(contract["patternCards"].as_array().unwrap().len(), 18);
    let contract_state = contract["patternCardApplicability"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "smart-contract-reentrancy-access-oracle")
        .map(|row| row["state"].as_str().unwrap().to_owned())
        .unwrap();
    assert_eq!(contract_state, "retained");
    let empty = lens_plan_for_part(Some(&base), &selected_part_source_paths(None)).unwrap();
    assert_eq!(empty["patternCards"].as_array().unwrap().len(), 18);
}

#[test]
fn language_card_binding_preserves_whole_lens_scope_and_packet_identity() {
    let base = lens_plan::lens_plan_packet_value("reasoning.correctness").unwrap();
    let mut bound = lens_plan_for_part(Some(&base), &["src/lib.rs".into()]).unwrap();
    let rust_digest = canonical_digest(&bound).unwrap();
    let other_rust = lens_plan_for_part(Some(&base), &["src/other.rs".into()]).unwrap();
    // Source identity, not only the retained-card set, enters packet seals.
    assert_ne!(rust_digest, canonical_digest(&other_rust).unwrap());
    let mut expected_scope = base;
    expected_scope
        .as_object_mut()
        .unwrap()
        .remove("patternCards");
    bound.as_object_mut().unwrap().remove("patternCards");
    bound
        .as_object_mut()
        .unwrap()
        .remove("patternCardApplicability");
    assert_eq!(bound, expected_scope);
}

#[test]
fn seat_card_budget_makes_security_lens_fit_with_deferred_rows() {
    let base = lens_plan::lens_plan_packet_value("reasoning.security").unwrap();
    let seat = ingest::physical_planning_input_bytes(10_000);
    assert_eq!(seat, 15_000);
    let budget = pattern_cards::packet_card_budget_bytes(seat);
    let paths = ["run.sh".to_string(), "README.md".to_string()];
    let bound = lens_plan_for_part_budgeted(Some(&base), &paths, Some(budget)).unwrap();
    let rows = bound["patternCardApplicability"]["cards"]
        .as_array()
        .unwrap();
    assert!(rows
        .iter()
        .any(|row| row["state"] == pattern_cards::DEFERRED_CARD_STATE));
    // The normalized shared-seat reserve is the capped budget, so it is a
    // real bound below the seat target instead of the 24 KB uncapped sum.
    let reserve = pattern_cards::max_card_bytes_bound(Some(budget));
    assert!(pattern_cards::bound_card_bytes(&bound) <= reserve);
    assert!(reserve <= seat);
    assert!(reserve < pattern_cards::max_card_bytes_bound(None));
    // Unbudgeted binding is unchanged: all 18 cards keep bodies.
    let plain = lens_plan_for_part(Some(&base), &paths).unwrap();
    assert_eq!(plain["patternCards"].as_array().unwrap().len(), 18);
}

#[test]
fn provider_inventory_is_exactly_seventeen_entries() {
    assert_eq!(REASONING_PROVIDER_IDS.len(), 17);
    let unique = REASONING_PROVIDER_IDS.iter().collect::<BTreeSet<_>>();
    assert_eq!(unique.len(), REASONING_PROVIDER_IDS.len());
}

#[test]
fn missing_host_is_a_terminal_incomplete_result() {
    let executor = ReasoningProviderExecutor::unavailable(".");
    let result = failure_result(
        &AuditProvider {
            id: "reasoning.architecture".into(),
            version: "1".into(),
            role: "adjudicator".into(),
            phase: "judgment".into(),
            lens_ids: vec!["architecture".into()],
            dependencies: Vec::new(),
            kind: ProviderKind::HostService,
            configuration: BTreeMap::new(),
            bounds: BTreeMap::new(),
            clean_claim: "evidence-only".into(),
            benchmark_status: "unproven".into(),
            benchmark_required_for_clean_claim: true,
            qualification_digest: None,
            required: true,
        },
        &InventoryDenominator {
            entries: Vec::new(),
            digest: "sha256:empty".into(),
        },
        "reasoning-host-unavailable",
        "host-unavailable",
    )
    .unwrap();
    assert!(!result.complete);
    assert_eq!(result.status, ProviderStatus::Failed);
    let _ = executor;
}
