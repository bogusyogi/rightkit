// Behavioural parity tests for `structural.ast-grep` and `container.iac`
// against src/providers/ast-grep/index.mjs and src/providers/container-iac/index.mjs,
// exercised on the production dispatch path (SecurityProviderExecutor::analyze).
use std::collections::BTreeMap;

use rightkit_code_audit_engine::native_providers::security::adapter::SecurityProviderExecutor;
use rightkit_code_audit_engine::native_providers::security::ast_grep::{
    normalize_match, normalize_stream,
};
use rightkit_code_audit_engine::AuditProvider;
use serde_json::json;

fn provider(id: &str) -> AuditProvider {
    serde_json::from_value(json!({
        "id": id,
        "version": "1.0.0",
        "role": "security",
        "phase": "analysis",
        "lensIds": [],
        "dependencies": [],
        "kind": "typed-external-project-tool",
        "configuration": {},
        "bounds": {},
        "cleanClaim": "candidates-only",
        "benchmarkStatus": "not-required",
        "benchmarkRequiredForCleanClaim": false,
        "qualificationDigest": null,
        "required": false
    }))
    .expect("AuditProvider must deserialize from test fixture")
}

// JS `normalizeMatch` returns an object with exactly these keys: ruleId, severity,
// message, file, range, metavariables, fingerprint, rawArtifactRef. It never includes
// a `provider` field. A prior Rust port added a stray "provider" key not present in
// the JS shape.
#[test]
fn ast_grep_normalize_match_has_no_stray_provider_field() {
    let line = json!({"file": "src/a.rs", "ruleId": "r1", "line": 3, "column": 1});
    let normalized = normalize_match(&line, "r1", Some("ast-grep.structural"), None);
    let obj = normalized.as_object().unwrap();
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "file",
            "fingerprint",
            "message",
            "metavariables",
            "range",
            "rawArtifactRef",
            "ruleId",
            "severity",
        ]
    );
    assert!(obj.get("provider").is_none());
    assert_eq!(normalized["file"], "src/a.rs");
}

#[test]
fn ast_grep_native_file_matches_reach_production_candidates() {
    // Same one-based file/range shape passed by production producer after its
    // raw scanner coordinate conversion; path remains a supported fallback.
    let native = json!({
        "file": "src/probe.ts",
        "ruleId": "no-inner-html", "severity": "error",
        "range": {"start": {"line": 4, "column": 2}, "end": {"line": 4, "column": 29}}
    });
    let fallback = json!({"path": "src/fallback.ts", "ruleId": "fallback", "line": 2});
    let missing = json!({"ruleId": "missing-location"});
    let normalized = normalize_stream(&[native.clone(), fallback, missing], "ast-grep.rule");
    assert_eq!(
        normalized.len(),
        2,
        "only missing-location rows may be dropped"
    );
    assert_eq!(normalized[0]["file"], "src/probe.ts");
    assert_eq!(normalized[0]["ruleId"], native["ruleId"]);
    assert_eq!(normalized[0]["range"], native["range"]);
    assert_eq!(normalized[1]["file"], "src/fallback.ts");

    let executor = SecurityProviderExecutor::new(BTreeMap::from([(
        "structural.ast-grep".to_owned(),
        json!({
            "projection": {"files": ["src/probe.ts", "src/fallback.ts"]},
            "artifacts": {
                "astGrepTool": {"name": "ast-grep", "version": "0.51.0"},
                "examinedPaths": ["src/probe.ts", "src/fallback.ts"],
                "unsupportedGrammars": [],
                "structuralMatches": normalized
            }
        }),
    )]));
    let result = executor.analyze(&provider("structural.ast-grep")).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["coverageGaps"], json!([]));
    assert_eq!(result["candidates"], json!(normalized));
}
