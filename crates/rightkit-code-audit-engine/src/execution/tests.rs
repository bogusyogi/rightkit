use super::*;
use crate::plan::ProviderKind;
use crate::{inventory::InventoryEntry, plan::AuditPlan};
use rightkit_evidence_contracts::{Coverage, FindingId, FindingRef, ProviderSpec};
use serde_json::json;
use std::sync::Mutex;

fn handoff_fixture() -> (FrozenPlan, InventoryEnvelope) {
    let inventory = InventoryEnvelope::new(
        "runtime-visual-order",
        "generation",
        vec![InventoryEntry {
            path: "src/app.ts".into(),
            symbols: Vec::new(),
            dependencies: Vec::new(),
            package_scripts: Vec::new(),
            source_file: true,
            digest: None,
        }],
    )
    .unwrap();
    let runtime: ProviderSpec = serde_json::from_value(serde_json::json!({
        "schemaVersion":2,"id":"legacy.runtime.app","providerVersion":"2.0.0",
        "family":"performance","lensIds":["runtime"],"role":"deterministic","phase":"runtime",
        "dependsOn":[],"consumes":[],"produces":["provider-result"],"selector":{"op":"always"},
        "denominatorKind":"repository-inventory","runner":{"kind":"legacy-check","check":"runtime","runtime":{"url":"https://example.test/","width":16,"height":12}},
        "hostCapabilities":[],"execution":{},"reasoning":{},"benchmark":{"status":"unproven","requiredForCleanClaim":false},
        "cleanClaim":"evidence-only","controlIds":[],"scopes":[],"selectable":true
    })).unwrap();
    let visual: ProviderSpec = serde_json::from_value(serde_json::json!({
        "schemaVersion":2,"id":"legacy.visual.core","providerVersion":"2.0.0",
        "family":"visual","lensIds":["visual"],"role":"deterministic","phase":"runtime",
        "dependsOn":[],"consumes":[],"produces":["provider-result"],"selector":{"op":"always"},
        "denominatorKind":"repository-inventory","runner":{"kind":"runtime-script","module":"legacy.visual.core","visual":{"captureSource":{"kind":"runtime-provider","providerId":"legacy.runtime.app"}}},
        "hostCapabilities":[],"execution":{},"reasoning":{},"benchmark":{"status":"unproven","requiredForCleanClaim":false},
        "cleanClaim":"evidence-only","controlIds":[],"scopes":[],"selectable":true
    })).unwrap();
    let plan = AuditPlan::compile(&inventory, &[visual, runtime])
        .unwrap()
        .freeze_source_diagnostic()
        .unwrap();
    (plan, inventory)
}

struct PanickingProvider;

impl ProviderExecutor for PanickingProvider {
    fn execute(
        &self,
        _provider: &AuditProvider,
        _inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        panic!("provider bug")
    }
}

#[test]
fn panicking_provider_is_a_recorded_failure_at_every_wave_width() {
    let (plan, inventory) = handoff_fixture();
    let report = execute_scheduled(
        &plan,
        &inventory,
        &PanickingProvider,
        &SchedulerConfig::parallel(1),
    )
    .unwrap();
    assert!(serde_json::to_string(&report)
        .unwrap()
        .contains("provider execution panicked"));
}

#[test]
fn visual_artifact_only_evidence_is_bound_and_source_anchors_are_rejected() {
    let spec_digest = format!("sha256:{}", "a".repeat(64));
    let actual_digest = format!("sha256:{}", "b".repeat(64));
    let baseline_digest = format!("sha256:{}", "c".repeat(64));
    let provider = AuditProvider {
        id: "legacy.visual.core".into(),
        version: "1".into(),
        role: "deterministic".into(),
        phase: "runtime".into(),
        lens_ids: Vec::new(),
        dependencies: Vec::new(),
        kind: ProviderKind::RustAlgorithm,
        configuration: BTreeMap::from([
            ("selector".into(), json!({"op":"always"})),
            (
                "denominatorDigest".into(),
                json!(format!("sha256:{}", "d".repeat(64))),
            ),
            ("denominatorCount".into(), json!(0)),
            (
                "runner".into(),
                json!({"visual":{
                    "specDigest":spec_digest,
                    "spec":{"captures":[{"id":"home","path":"shots/home.png","baseline":"home.png"}]},
                    "baselines":{"files":[{"path":"home.png","sha256":baseline_digest}]}
                }}),
            ),
        ]),
        bounds: BTreeMap::new(),
        clean_claim: "evidence-only".into(),
        benchmark_status: "unproven".into(),
        benchmark_required_for_clean_claim: false,
        qualification_digest: None,
        required: false,
    };
    let finding = FindingRef {
        id: FindingId::new("visual-fixture").unwrap(),
        severity: "medium".into(),
    };
    let finding_id = finding.id.to_string();
    let evidence = json!({
        "kind":"visual-artifact-difference",
        "captureId":"home",
        "specDigest":spec_digest,
        "actual":{"path":"shots/home.png","digest":actual_digest,"bytes":24},
        "baseline":{"path":"home.png","digest":baseline_digest,"bytes":24},
        "diff":{"changedPixels":1}
    });
    let mut result = ProviderResult {
        schema_version: 1,
        provider: ProviderId::new("legacy.visual.core").unwrap(),
        applicable: true,
        required: false,
        status: ProviderStatus::Partial,
        complete: false,
        coverage: None,
        findings: vec![finding.clone()],
        coverage_gaps: Vec::new(),
        degradation: Vec::new(),
        details: BTreeMap::from([
            (
                "findingEvidence".into(),
                Value::Object(serde_json::Map::from_iter([(finding_id.clone(), evidence)])),
            ),
            (
                "findingLocations".into(),
                Value::Object(serde_json::Map::from_iter([(
                    finding_id.clone(),
                    json!([]),
                )])),
            ),
        ]),
    };
    let denominator = ProviderDenominator {
        count: 0,
        digest: format!("sha256:{}", "d".repeat(64)),
        paths: BTreeSet::new(),
    };
    assert!(validate_result(&provider, &result, &denominator).is_ok());

    result.details.get_mut("findingLocations").unwrap()[finding.id.as_str()] =
        json!(["src/app.ts"]);
    assert!(validate_result(&provider, &result, &denominator)
        .unwrap_err()
        .contains("source anchor"));

    result.details.get_mut("findingLocations").unwrap()[finding.id.as_str()] = json!([]);
    result.details.get_mut("findingEvidence").unwrap()[finding.id.as_str()]["actual"]["path"] =
        json!("src/app.ts");
    assert!(validate_result(&provider, &result, &denominator)
        .unwrap_err()
        .contains("artifact evidence"));
    let mut other = provider.clone();
    other.id = "other.provider".into();
    result.provider = ProviderId::new("other.provider").unwrap();
    assert!(validate_result(&other, &result, &denominator)
        .unwrap_err()
        .contains("missing source location"));
}

#[derive(Default)]
struct ContextOrder(Mutex<Vec<(String, usize, String)>>);

impl ContextOrder {
    fn result(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        context: &ExecutionContext<'_>,
    ) -> Result<ProviderResult, AuditError> {
        self.0.lock().unwrap().push((
            provider.id.clone(),
            context.prior_results.len(),
            context.plan_digest.to_owned(),
        ));
        let denominator =
            inventory.denominator_entries(provider.configuration.get("selector").unwrap())?;
        let gap = format!("{}-partial", provider.id);
        Ok(ProviderResult {
            schema_version: 1,
            provider: ProviderId::new(&provider.id).unwrap(),
            applicable: true,
            required: provider.required,
            status: ProviderStatus::Partial,
            complete: false,
            coverage: Some(Coverage {
                denominator_digest: denominator.digest,
                expected: denominator.entries.len() as u64,
                examined: 0,
                gaps: vec![gap.clone()],
            }),
            findings: Vec::<FindingRef>::new(),
            coverage_gaps: vec![gap],
            degradation: Vec::new(),
            details: BTreeMap::new(),
        })
    }
}

#[async_trait::async_trait]
impl ProviderExecutor for ContextOrder {
    fn execute(
        &self,
        _provider: &AuditProvider,
        _inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        unreachable!("execution loop invokes context seam")
    }

    fn execute_with_context(
        &self,
        _plan: &FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        context: &ExecutionContext<'_>,
    ) -> Result<ProviderResult, AuditError> {
        self.result(provider, inventory, context)
    }

    async fn execute_async_with_context(
        &self,
        _plan: &FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        _cancellation: CancellationToken,
        context: &ExecutionContext<'_>,
    ) -> Result<ProviderResult, AuditError> {
        self.result(provider, inventory, context)
    }
}

#[test]
fn sync_context_orders_visual_after_partial_runtime_without_success_dependency() {
    let (plan, inventory) = handoff_fixture();
    assert!(plan.providers()[1].dependencies.is_empty());
    let executor = ContextOrder::default();
    execute(&plan, &inventory, &executor).unwrap();
    let seen = executor.0.lock().unwrap();
    assert_eq!(seen[0].0, "legacy.runtime.app");
    assert_eq!(seen[1].0, "legacy.visual.core");
    assert_eq!(seen[1].1, 1, "partial runtime result remains available");
    assert_eq!(seen[1].2, plan.digest());
}

#[test]
fn async_context_orders_visual_after_partial_runtime_without_success_dependency() {
    let (plan, inventory) = handoff_fixture();
    assert!(plan.providers()[1].dependencies.is_empty());
    let executor = ContextOrder::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(execute_with_cancellation(
            &plan,
            &inventory,
            &executor,
            CancellationToken::new(),
        ))
        .unwrap();
    let seen = executor.0.lock().unwrap();
    assert_eq!(seen[0].0, "legacy.runtime.app");
    assert_eq!(seen[1].0, "legacy.visual.core");
    assert_eq!(seen[1].1, 1, "partial runtime result remains available");
    assert_eq!(seen[1].2, plan.digest());
}

#[test]
fn provider_universe_purpose_is_rejected_before_sync_or_async_provider_effects() {
    use crate::plan::PROVIDER_UNIVERSE_BOUND;

    let (ordinary, inventory) = handoff_fixture();
    let mut plan = ordinary.plan().clone();
    plan.bounds.insert(
        PROVIDER_UNIVERSE_BOUND.into(),
        serde_json::json!({
            "schemaVersion": 1,
            "purpose": "audit-provider-universe",
            "selectedPlanDigest": ordinary.digest(),
        }),
    );
    let universe = plan.freeze(Some(b"execution-purpose-test-key")).unwrap();

    let executor = ContextOrder::default();
    assert!(execute(&universe, &inventory, &executor).is_err());
    assert!(executor.0.lock().unwrap().is_empty());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(runtime
        .block_on(execute_with_cancellation(
            &universe,
            &inventory,
            &executor,
            CancellationToken::new(),
        ))
        .is_err());
    assert!(executor.0.lock().unwrap().is_empty());
}

fn provider() -> AuditProvider {
    AuditProvider {
        id: "fixture-provider".into(),
        version: "1".into(),
        role: "deterministic".into(),
        phase: "source".into(),
        lens_ids: Vec::new(),
        dependencies: Vec::new(),
        kind: ProviderKind::TypedExternalProjectTool,
        configuration: BTreeMap::new(),
        bounds: BTreeMap::new(),
        clean_claim: "evidence-only".into(),
        benchmark_status: "qualified".into(),
        benchmark_required_for_clean_claim: false,
        qualification_digest: None,
        required: true,
    }
}

#[test]
fn invalid_provider_result_is_quarantined_without_promoting_its_claims() {
    let diagnostic = serde_json::json!({
        "status":"ok",
        "complete":true,
        "findings":[{"id":"untrusted-finding","severity":"critical"}],
        "details":{"raw":"preserve me"}
    });
    let execution = failed_execution_with_diagnostic(
        &provider(),
        "invalid-provider-result:fixture-provider:malformed".into(),
        "invalid-provider-result",
        false,
        Some(diagnostic.clone()),
    )
    .unwrap();

    assert_eq!(execution.result.status, ProviderStatus::Failed);
    assert!(!execution.result.complete);
    assert!(execution.result.findings.is_empty());
    assert!(execution.result.coverage_gaps[0].starts_with("invalid-provider-result:"));
    assert_eq!(
        execution.result.details["invalidProviderResult"],
        diagnostic
    );
}

fn receipt(state: &str, complete: bool, gaps: Value) -> Value {
    serde_json::json!({
        "schemaVersion": 1,
        "receiptId": "receipt:fixture",
        "requestId": "request:fixture",
        "providerId": "fixture-provider",
        "planId": "plan:fixture",
        "policyId": "policy:fixture",
        "policy": null,
        "taskId": null,
        "state": state,
        "complete": complete,
        "executable": null,
        "command": null,
        "cwd": null,
        "environmentNames": [],
        "sandbox": {"required": false, "receiptId": null, "networkEnabled": false},
        "processTree": {"started": false, "terminated": false, "hardKilled": false, "reaped": false, "detail": null},
        "timing": {"startedAtMs": 0, "completedAtMs": 0, "durationMs": 0},
        "exitCode": null,
        "signal": null,
        "stdout": null,
        "stderr": null,
        "parser": {"attempted": false, "succeeded": false, "error": null},
        "gaps": gaps,
    })
}

#[test]
fn terminal_receipt_state_matches_gap_emptiness() {
    let provider = provider();
    let inconsistent = receipt("completed", false, serde_json::json!(["incomplete"]));
    assert!(validate_external_receipt(
        &provider,
        &ProviderResult {
            schema_version: 1,
            provider: ProviderId::new(&provider.id).unwrap(),
            applicable: true,
            required: true,
            status: ProviderStatus::Partial,
            complete: false,
            coverage: None,
            findings: Vec::new(),
            coverage_gaps: vec!["incomplete".into()],
            degradation: Vec::new(),
            details: BTreeMap::from([("executionReceipt".into(), inconsistent)]),
        },
    )
    .is_err());
    let gapless_failure = receipt("failed", false, serde_json::json!([]));
    assert!(validate_external_receipt(
        &provider,
        &ProviderResult {
            schema_version: 1,
            provider: ProviderId::new(&provider.id).unwrap(),
            applicable: true,
            required: true,
            status: ProviderStatus::Partial,
            complete: false,
            coverage: None,
            findings: Vec::new(),
            coverage_gaps: vec!["incomplete".into()],
            degradation: Vec::new(),
            details: BTreeMap::from([("executionReceipt".into(), gapless_failure)]),
        },
    )
    .is_err());
}
