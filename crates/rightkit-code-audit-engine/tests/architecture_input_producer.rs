//! The architecture-family providers self-source their input from the frozen
//! denominator when the host injects none, and keep host input authoritative.

#[path = "common/isolated_path.rs"]
mod isolated_path;

use rightkit_code_audit_engine::{
    execute, native_providers::availability::unavailable_reason, AuditPlan, AuditProvider,
    FilesystemInventorySource, FrozenPlan, InventoryEnvelope, InventorySource,
    NativeProviderRegistry, ProviderExecutor, ProviderKind,
};
use rightkit_evidence_contracts::{ProviderResult, ProviderSpec, ProviderStatus};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn fixture_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "legion-arch-producer-{name}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, path: &str, body: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, body).unwrap();
}

fn provider(id: &str) -> AuditProvider {
    AuditProvider {
        id: id.into(),
        version: "2.0.0".into(),
        role: "diagnose".into(),
        phase: "static".into(),
        lens_ids: Vec::new(),
        dependencies: Vec::new(),
        kind: ProviderKind::RustAlgorithm,
        configuration: BTreeMap::from([("selector".into(), json!({"op":"always"}))]),
        bounds: BTreeMap::new(),
        clean_claim: "evidence-only".into(),
        benchmark_status: "unproven".into(),
        benchmark_required_for_clean_claim: false,
        qualification_digest: None,
        required: false,
    }
}

fn inventory(root: &Path) -> InventoryEnvelope {
    FilesystemInventorySource::new(root)
        .unwrap()
        .inventory("architecture-producer-fixture")
        .unwrap()
}

fn run(root: &Path, id: &str) -> ProviderResult {
    NativeProviderRegistry::new(root)
        .execute(&provider(id), &inventory(root))
        .unwrap()
}

/// (finding id, first located path) for every finding.
fn located(result: &ProviderResult) -> Vec<(String, String)> {
    let locations = result
        .details
        .get("findingLocations")
        .cloned()
        .unwrap_or(Value::Null);
    result
        .findings
        .iter()
        .map(|finding| {
            let id = finding.id.as_str().to_owned();
            let path = locations
                .get(&id)
                .and_then(|paths| paths.get(0))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            (id, path)
        })
        .collect()
}

#[test]
fn framework_backend_observed_route_keeps_unknown_auth() {
    crate::isolated_path::set();
    let root = fixture_root("backend-observed-route-unknown-auth");
    write(
        &root,
        "package.json",
        "{\"name\":\"backend\",\"dependencies\":{\"express\":\"4.21.0\"}}\n",
    );
    write(
        &root,
        "src/server.js",
        "const express = require('express');\nconst app = express();\napp.get('/health', (req, res) => res.send('ok'));\n",
    );
    let registry: Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/data/registry/providers.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let spec: ProviderSpec = serde_json::from_value(
        registry["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == "framework.backend")
            .unwrap()
            .clone(),
    )
    .unwrap();
    let inventory = inventory(&root);
    let denominator = inventory.denominator_entries(&spec.selector).unwrap();
    let plan = AuditPlan::compile_with_root(Some(&root), &inventory, &[spec])
        .unwrap()
        .freeze(Some(b"architecture-accuracy-fixture-key"))
        .unwrap();
    let execution = execute(&plan, &inventory, &NativeProviderRegistry::new(&root)).unwrap();
    assert_eq!(execution.results.len(), 1);
    assert!(!execution.results[0].skipped);
    let result = &execution.results[0].result;
    assert!(result.applicable);
    assert!(!result.complete);
    assert!(unavailable_reason(result).is_none());
    assert!(result.findings.is_empty());
    assert_eq!(result.status, ProviderStatus::Partial);
    let route = &result.details["nativeInput"]["artifacts"]["backendFrameworks"][0]["routes"][0];
    assert_eq!(route["path"], "/health");
    assert_eq!(route["file"], "src/server.js");
    assert_eq!(route["auth"], "unknown");
    assert_eq!(
        result.coverage_gaps,
        [
            "route-evidence-gap",
            "route-auth-unknown",
            "runtime-evidence-trust-unavailable"
        ]
    );
    let coverage = result.coverage.as_ref().unwrap();
    assert_eq!(coverage.denominator_digest, denominator.digest);
    assert_eq!((coverage.expected, coverage.examined), (2, 2));
    assert_eq!(coverage.gaps, result.coverage_gaps);
    assert_eq!(
        result.details["nativeAnalysis"]["certificationClaim"],
        false
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn caller_receipt_booleans_cannot_certify_backend_or_compatibility() {
    crate::isolated_path::set();
    use rightkit_code_audit_engine::native_providers::architecture::{
        compatibility, evidence, framework,
    };
    use sha2::{Digest, Sha256};

    let root = fixture_root("caller-runtime-receipt-is-not-authority");
    write(
        &root,
        "package.json",
        "{\"dependencies\":{\"express\":\"4.21.0\"}}\n",
    );
    write(&root, "src/server.js", "app.get('/health', handler);\n");
    let bytes = "caller supplied observation\n";
    write(&root, "observation.json", bytes);
    let binding = json!({"repositoryRevision":"caller-revision","digest":format!("sha256:{}", "1".repeat(64))});
    let artifacts = json!({"evidenceIndex":{"reported-runtime":{
        "path":"observation.json",
        "digest":format!("sha256:{}", hex::encode(Sha256::digest(bytes.as_bytes()))),
        "binding":binding,
        "storageReceipt":{"immutable":true},
        "toolReceipt":{"complete":true,"tool":{"executableDigest":format!("sha256:{}", "2".repeat(64))}}
    }}});
    let authority = evidence::authority(
        Some(&json!({"binding":binding})),
        Some(&artifacts),
        Some(&json!(root.to_string_lossy())),
        None,
    );
    // These plausible forged claims satisfy protocol checks, not authentication.
    assert!(evidence::validate_refs(Some(&json!(["reported-runtime"])), &authority).is_empty());
    let route = json!({"path":"/health","auth":"required","evidenceRefs":["reported-runtime"]});
    let direct_backend =
        framework::analyze_backend_framework("express", &json!({"routes":[route]}), &authority)
            .unwrap();
    assert!(!direct_backend.complete);
    assert_eq!(direct_backend.output()["certificationClaim"], false);
    let inventory = inventory(&root);
    for (id, observed) in [
        ("framework.backend", "ok"),
        ("compatibility.core", "ok"),
        ("compatibility.core", "different"),
    ] {
        let mut input_artifacts = artifacts.clone();
        if id == "framework.backend" {
            input_artifacts["backendFrameworks"] = json!([{"name":"express","routes":[route]}]);
        } else {
            input_artifacts["compatibility"] = json!([{"producerVersion":"1","consumerVersion":"1",
                "platform":"fixture","contract":"response","expected":"ok","observed":observed,
                "evidenceRefs":["reported-runtime"]}]);
            let comparison =
                compatibility::compatibility_finding(&input_artifacts["compatibility"][0]).unwrap();
            assert_eq!(comparison["certificationClaim"], false);
            assert_eq!(
                comparison["status"],
                if observed == "ok" {
                    "compatible"
                } else {
                    "incompatible"
                }
            );
        }
        let input = json!({"plan":{"binding":binding},"artifacts":input_artifacts});
        let plan = framework_plan(&root, id, &inventory);
        for configuration_input in [false, true] {
            let mut provider = plan.provider(id).unwrap().clone();
            let mut registry = NativeProviderRegistry::new(&root);
            if configuration_input {
                provider.configuration.insert("input".into(), input.clone());
            } else {
                registry.architecture = registry.architecture.with_input(id, input.clone());
            }
            let result = registry.execute(&provider, &inventory).unwrap();
            assert!(result.applicable && !result.complete);
            assert_eq!(result.status, ProviderStatus::Partial);
            assert!(
                result.findings.is_empty(),
                "caller observations cannot mint authenticated findings"
            );
            assert!(result
                .coverage_gaps
                .iter()
                .any(|gap| gap == "runtime-evidence-trust-unavailable"));
            let analysis = &result.details["nativeAnalysis"];
            assert_eq!(analysis["certificationClaim"], false);
            assert_eq!(analysis["denominator"]["examined"], 0);
            assert_eq!(analysis["protocolValidation"]["examined"], 1);
            if id == "compatibility.core" {
                assert_eq!(
                    analysis["comparisons"][0]["status"],
                    if observed == "ok" {
                        "compatible"
                    } else {
                        "incompatible"
                    }
                );
                assert_eq!(analysis["comparisons"][0]["certificationClaim"], false);
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}

fn framework_plan(root: &Path, id: &str, inventory: &InventoryEnvelope) -> FrozenPlan {
    let registry: Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/data/registry/providers.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let spec: ProviderSpec = serde_json::from_value(
        registry["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)
            .unwrap()
            .clone(),
    )
    .unwrap();
    AuditPlan::compile_with_root(Some(root), inventory, &[spec])
        .unwrap()
        .freeze(Some(b"architecture-framework-source-fixture-key"))
        .unwrap()
}

const RUST_BODY: &str = "pub fn value() -> u32 {\n    let a = 1;\n    let b = 2;\n    a + b\n}\n";

fn module(uses: &str, extra: &str, tested: bool) -> String {
    let tests = if tested {
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_three() {\n        assert_eq!(super::value(), 3);\n    }\n}\n"
    } else {
        ""
    };
    format!("{uses}\n{RUST_BODY}{extra}\n{tests}")
}

fn dirty_fixture() -> PathBuf {
    let root = fixture_root("dirty");
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    );
    write(
        &root,
        "src/lib.rs",
        "pub mod alpha;\npub mod beta;\npub mod untested;\n",
    );
    write(
        &root,
        "src/alpha.rs",
        &module(
            "use crate::beta::value as other;",
            "// REQ-1 implemented here",
            true,
        ),
    );
    write(
        &root,
        "src/beta.rs",
        &module("use crate::alpha::value as other;", "", true),
    );
    write(&root, "src/untested.rs", &module("", "", false));
    write(
        &root,
        "web/package.json",
        "{\"name\":\"web\",\"dependencies\":{}}\n",
    );
    write(
        &root,
        "web/src/a.ts",
        "import { b } from './b';\nexport function a(): number {\n  const x = 1;\n  const y = 2;\n  return b() + x + y;\n}\n",
    );
    write(
        &root,
        "web/src/b.ts",
        "import { a } from './a';\nexport function b(): number {\n  const x = 1;\n  const y = 2;\n  return a() + x + y;\n}\n",
    );
    write(
        &root,
        "web/src/a.test.ts",
        "import { a } from './a';\ntest('a', () => {\n  expect(a()).toBe(1);\n});\n",
    );
    write(
        &root,
        "web/src/b.test.ts",
        "import { b } from './b';\ntest('b', () => {\n  expect(b()).toBe(1);\n});\n",
    );
    write(
        &root,
        "README.md",
        "# Fixture\n\nSee `src/alpha.rs` and `src/ghost/missing.rs`.\n\n- REQ-1 values add up\n- REQ-2 values are persisted\n",
    );
    root
}

fn clean_fixture() -> PathBuf {
    let root = fixture_root("clean");
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = \"clean\"\nversion = \"0.1.0\"\n",
    );
    write(&root, "src/lib.rs", "pub mod good;\n");
    write(&root, "src/good.rs", &module("", "", true));
    write(
        &root,
        "README.md",
        "# Clean\n\nSee `src/good.rs` for the code.\n",
    );
    root
}

#[test]
fn cyclic_imports_become_findings_with_member_paths() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let result = run(&root, "architecture.core");
    assert!(unavailable_reason(&result).is_none());
    // Findings do not make a provider `failed`: the analyzer ran.
    assert_eq!(result.status, ProviderStatus::Partial);
    let findings = located(&result);
    let paths: Vec<&str> = findings.iter().map(|(_, path)| path.as_str()).collect();
    assert!(paths.contains(&"src/alpha.rs"), "{paths:?}");
    assert!(paths.contains(&"web/src/a.ts"), "{paths:?}");
    assert_eq!(findings.len(), 2, "{findings:?}");
    let input = result.details.get("nativeInput").unwrap();
    assert_eq!(input["producer"]["kind"], "self-sourced");
    assert!(!input["projection"]["auditFacts"]["dependencyEdges"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn doc_citing_a_missing_path_is_located_at_the_doc() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let result = run(&root, "docs.contract");
    let findings = located(&result);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].1, "README.md");
    let evidence = &result.details["findingEvidence"][&findings[0].0];
    assert_eq!(evidence["cited"], "src/ghost/missing.rs");
}

#[test]
fn source_without_a_test_is_reported_and_tested_sources_are_not() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let result = run(&root, "test-quality.core");
    let findings = located(&result);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].1, "src/untested.rs");
}

#[test]
fn undelivered_requirement_is_reported() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let result = run(&root, "requirements.traceability");
    let ids: Vec<String> = located(&result).into_iter().map(|(id, _)| id).collect();
    assert!(
        ids.contains(&"requirements.traceability:REQ-2".to_owned()),
        "{ids:?}"
    );
}

#[test]
fn providers_without_derivable_input_stay_unavailable_with_a_specific_reason() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    // framework.frontend and framework.data have no frontend or data files in
    // this fixture, so they are not applicable (see the test below).
    for (id, prefix) in [
        (
            "compatibility.core",
            "compatibility-observations-not-derivable",
        ),
        ("framework.backend", "no-backend-framework-detected"),
    ] {
        let result = run(&root, id);
        let reason = unavailable_reason(&result).unwrap_or_else(|| panic!("{id} not unavailable"));
        assert!(reason.starts_with(prefix), "{id}: {reason}");
        assert!(!result.complete);
    }
}

/// Without frontend or data files, those frameworks have nothing to analyse:
/// not-applicable with no gap. Rust sources could host an undetected backend
/// framework, so backend keeps its unavailable gap.
#[test]
fn framework_providers_without_their_files_are_not_applicable() {
    crate::isolated_path::set();
    let root = fixture_root("not-applicable");
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    );
    write(&root, "src/lib.rs", "pub fn value() -> u32 {\n    1\n}\n");
    for (id, reason, subject) in [
        (
            "framework.frontend",
            "no-frontend-files-in-inventory",
            "frontend",
        ),
        ("framework.data", "no-data-files-in-inventory", "data"),
    ] {
        let result = run(&root, id);
        assert!(!result.applicable, "{id}");
        assert_eq!(result.status, ProviderStatus::Ok, "{id}");
        assert!(!result.complete, "{id}");
        assert!(result.coverage.is_none(), "{id}");
        assert!(
            result.coverage_gaps.is_empty(),
            "{id}: {:?}",
            result.coverage_gaps
        );
        assert!(unavailable_reason(&result).is_none(), "{id}");
        assert_eq!(result.details["applicability"], json!("not-applicable"));
        assert_eq!(result.details["notApplicableReason"], json!(reason));
        assert_eq!(
            result.details["summary"],
            json!(format!("not applicable: no {subject} files"))
        );
        result.validate().unwrap();
    }
    let backend = run(&root, "framework.backend");
    assert!(backend.applicable);
    assert_eq!(
        unavailable_reason(&backend),
        Some("no-backend-framework-detected")
    );
    fs::remove_dir_all(root).unwrap();
}

/// JavaScript backends can use packages that the producer does not recognize;
/// their backend gap must remain visible until detection can distinguish them.
#[test]
fn unlisted_javascript_backend_keeps_backend_gap() {
    crate::isolated_path::set();
    let root = fixture_root("javascript-unlisted-backend");
    write(
        &root,
        "package.json",
        "{\"name\":\"server\",\"dependencies\":{\"koa\":\"2.15.0\"}}\n",
    );
    write(&root, "src/server.js", "const Koa = require('koa');\n");
    let result = run(&root, "framework.backend");
    assert!(result.applicable);
    assert_eq!(
        unavailable_reason(&result),
        Some("no-backend-framework-detected")
    );
    assert!(!result.complete);
    assert!(result
        .coverage_gaps
        .iter()
        .any(|gap| gap == "backend-framework-denominator-zero"));
    fs::remove_dir_all(root).unwrap();
}

/// A declared frontend framework with no components is a framework that
/// exists but cannot be analysed: it keeps its gap, it is not not-applicable.
#[test]
fn a_declared_frontend_framework_keeps_its_gap() {
    crate::isolated_path::set();
    let root = fixture_root("frontend-declared");
    write(
        &root,
        "package.json",
        "{\"name\":\"web\",\"dependencies\":{\"react\":\"18.3.1\"}}\n",
    );
    write(&root, "src/index.js", "export const x = 1;\n");
    let result = run(&root, "framework.frontend");
    assert!(result.applicable);
    assert!(!result.details.contains_key("applicability"));
    assert!(!result.complete);
    assert!(!result.coverage_gaps.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn clean_fixture_produces_no_findings() {
    crate::isolated_path::set();
    let root = clean_fixture();
    for id in ["architecture.core", "docs.contract", "test-quality.core"] {
        let result = run(&root, id);
        assert!(unavailable_reason(&result).is_none(), "{id}");
        assert!(result.findings.is_empty(), "{id}: {:?}", located(&result));
        assert!(result.complete, "{id}: {:?}", result.coverage_gaps);
        let coverage = result.coverage.as_ref().unwrap();
        assert_eq!(coverage.examined, coverage.expected, "{id}");
    }
    let requirements = run(&root, "requirements.traceability");
    assert_eq!(
        unavailable_reason(&requirements),
        Some("no-requirement-ids-declared-in-docs")
    );
}

#[test]
fn drifted_denominator_file_becomes_a_coverage_gap() {
    crate::isolated_path::set();
    let root = clean_fixture();
    let inv = inventory(&root);
    // Content drift after the inventory was frozen is a gap, never a silent read.
    write(&root, "src/good.rs", "pub fn changed() {}\n");
    let result = NativeProviderRegistry::new(&root)
        .execute(&provider("docs.contract"), &inv)
        .unwrap();
    assert!(!result.complete);
    assert!(
        result
            .coverage_gaps
            .iter()
            .any(|gap| gap == "producer-skipped:src/good.rs:drift"),
        "{:?}",
        result.coverage_gaps
    );
    let coverage = result.coverage.as_ref().unwrap();
    assert!(coverage.examined < coverage.expected);
}

#[test]
fn host_injected_input_keeps_precedence() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let mut injected = provider("architecture.core");
    let input = json!({"projection":{"auditFacts":{"dependencyEdges":[{"from":"x","to":"y"}]}}});
    injected.configuration.insert("input".into(), input.clone());
    let result = NativeProviderRegistry::new(&root)
        .execute(&injected, &inventory(&root))
        .unwrap();
    assert!(unavailable_reason(&result).is_none());
    assert!(result.findings.is_empty());
    assert_eq!(result.details.get("nativeInput"), Some(&input));
}

#[test]
fn coverage_is_bound_to_the_plans_frozen_denominator() {
    crate::isolated_path::set();
    let root = dirty_fixture();
    let inv = inventory(&root);
    for id in [
        "architecture.core",
        "docs.contract",
        "test-quality.core",
        "requirements.traceability",
    ] {
        let mut planned = provider(id);
        planned
            .configuration
            .insert("denominatorCount".into(), json!(inv.entries.len()));
        planned
            .configuration
            .insert("denominatorDigest".into(), json!(inv.digest.clone()));
        let result = NativeProviderRegistry::new(&root)
            .execute(&planned, &inv)
            .unwrap();
        let coverage = result.coverage.as_ref().unwrap();
        assert_eq!(coverage.expected, inv.entries.len() as u64, "{id}");
        assert_eq!(coverage.denominator_digest, inv.digest, "{id}");
        assert!(coverage.examined <= coverage.expected, "{id}");
    }
}

#[test]
fn docs_under_frozen_history_trees_are_ignored() {
    crate::isolated_path::set();
    let root = clean_fixture();
    for dir in [
        "docs/provenance",
        "docs/audits",
        "archive",
        "node_modules/x",
    ] {
        write(
            &root,
            &format!("{dir}/old.md"),
            "See `src/ghost/gone.rs` and [x](src/ghost/also_gone.rs).\n",
        );
    }
    write(&root, "CHANGELOG.md", "Removed `src/ghost/changelog.rs`.\n");
    let result = run(&root, "docs.contract");
    assert!(result.findings.is_empty(), "{:?}", located(&result));
}

#[test]
fn existing_cited_paths_are_not_findings_and_missing_ones_dedupe() {
    crate::isolated_path::set();
    let root = clean_fixture();
    write(
        &root,
        "docs/guide.md",
        "`src/good.rs` `src/ghost/gone.rs` `src/ghost/gone.rs`\n",
    );
    let result = run(&root, "docs.contract");
    let findings = located(&result);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].1, "docs/guide.md");
}

#[test]
fn noisy_providers_cap_findings_with_an_overflow_gap() {
    crate::isolated_path::set();
    let root = clean_fixture();
    let spans: String = (0..250).map(|i| format!("`src/ghost/m{i}.rs`\n")).collect();
    write(&root, "docs/many.md", &spans);
    let result = run(&root, "docs.contract");
    assert_eq!(result.findings.len(), 200);
    assert!(!result.complete);
    assert!(
        result
            .coverage_gaps
            .contains(&"docs.contract:findings-overflow:50".to_owned()),
        "{:?}",
        result.coverage_gaps
    );
    result.validate().unwrap();
}

#[test]
fn small_reexport_shells_and_test_trees_are_not_missing_tests() {
    crate::isolated_path::set();
    let root = clean_fixture();
    write(
        &root,
        "src/shell/mod.rs",
        "pub mod a;\npub mod b;\npub mod c;\n",
    );
    write(&root, "benches/bench_it.rs", &module("", "", false));
    write(
        &root,
        "src/api.generated.ts",
        "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\nexport const e = 5;\nexport const f = 6;\n",
    );
    let result = run(&root, "test-quality.core");
    assert!(result.findings.is_empty(), "{:?}", located(&result));
}
