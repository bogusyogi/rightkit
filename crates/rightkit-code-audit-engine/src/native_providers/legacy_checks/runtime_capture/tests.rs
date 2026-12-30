use super::*;

fn fixture_test_params(actions: Value) -> RuntimeParams {
    // Allocate an unused exact endpoint, then let FixtureServer exclusively bind it.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/index.html", listener.local_addr().unwrap());
    drop(listener);
    let body = b"<!doctype html><meta charset=utf-8><link rel=icon href=data:,><input id=value><p id=frozen>Frozen source</p>";
    let files = vec![json!({
        "sourcePath":"never-read-from-live-root.html",
        "sourceDigest":sha256_label(body),
        "path":"/index.html",
        "contentType":"text/html; charset=utf-8",
        "body":body.to_vec(),
    })];
    let source_digest = FixtureBundle::source_digest(&[FixtureFile {
        path: "/index.html".into(),
        content_type: "text/html; charset=utf-8".into(),
        body: body.to_vec(),
    }])
    .unwrap();
    RuntimeParams::from_value(&json!({
        "url":url,
        "interactions":[{
            "id":"native-fixture",
            "surface":{"label":"entry","url":url},
            "fixture":{
                "id":"native-fixture",
                "sourceDigest":source_digest,
                "inventoryDigest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "files":files,
            },
            "probe":{"id":"native-probe","actionsDigest":rightkit_evidence_contracts::canonical_digest(&actions).unwrap()},
            "isolationBindingId":"frozen-source-only",
            "expiresAfterMs":30000,
            "actions":actions,
        }],
    })).unwrap().unwrap()
}

async fn execute_test_runtime(
    params: &RuntimeParams,
    cancellation: CancellationToken,
) -> ProviderResult {
    execute_test_runtime_with_admission(params, cancellation, true).await
}

async fn execute_test_runtime_with_admission(
    params: &RuntimeParams,
    cancellation: CancellationToken,
    admitted: bool,
) -> ProviderResult {
    crate::test_path::set();
    let root = std::env::current_dir().unwrap();
    let inventory = crate::inventory::InventoryEnvelope::new(
        "fixture-only-runtime",
        "generation",
        vec![crate::inventory::InventoryEntry {
            path: "index.html".into(),
            symbols: Vec::new(),
            dependencies: Vec::new(),
            package_scripts: Vec::new(),
            source_file: true,
            digest: None,
        }],
    )
    .unwrap();
    let provider_spec: rightkit_evidence_contracts::ProviderSpec = serde_json::from_value(json!({
        "schemaVersion":2,
        "id":"legacy.runtime.app",
        "providerVersion":"2.0.0",
        "family":"performance",
        "role":"deterministic",
        "phase":"runtime",
        "lensIds":["runtime"],
        "dependsOn":[],
        "consumes":[],
        "produces":["provider-result"],
        "selector":{"op":"always"},
        "denominatorKind":"runnable app",
        "runner":{"kind":"legacy-check","check":"runtime","runtime":params.to_value()},
        "hostCapabilities":[],
        "execution":{},
        "reasoning":{},
        "benchmark":{"status":"unproven","requiredForCleanClaim":false},
        "cleanClaim":"evidence-only",
        "controlIds":[],
        "scopes":[],
        "selectable":true
    }))
    .unwrap();
    let plan = crate::plan::AuditPlan::compile(&inventory, &[provider_spec])
        .unwrap()
        .freeze(Some(b"fixture-only-runtime"))
        .unwrap();
    let provider = plan.provider("legacy.runtime.app").unwrap();
    let input = crate::native_providers::legacy_checks::LegacyCheckDispatcher::new()
        .input(provider, &inventory, &root, None, None, &Value::Null)
        .unwrap();
    let mut executor = NativeLegacyCheckExecutor::new(root);
    if admitted {
        executor = executor.with_fixture_policy_authorizer(std::sync::Arc::new(
            rightkit_evidence_effects::StaticPolicy {
                decision: rightkit_evidence_effects::PolicyDecision {
                    allowed: true,
                    policy_id: "runtime-fixture-test".into(),
                    policy_version: 1,
                    policy_digest: format!("sha256:{}", "f".repeat(64)),
                    reason: None,
                },
            },
        ));
    }
    let result = execute(&executor, &plan, provider, &input, cancellation)
        .await
        .unwrap();
    crate::execution::validate_external_receipt_projection(
        &provider.id,
        &result.details,
        result.complete,
    )
    .unwrap();
    result
}

#[tokio::test]
async fn default_fixture_admission_denies_before_server_browser_and_actions() {
    let params = fixture_test_params(json!([{"type":"assertVisible","selector":"#frozen"}]));
    let result =
        execute_test_runtime_with_admission(&params, CancellationToken::new(), false).await;
    assert_eq!(result.status, ProviderStatus::Partial);
    assert!(!result.complete);
    assert_eq!(
        result.details["availability"]["reason"],
        crate::execution_policy::ADMISSION_UNAVAILABLE
    );
    let receipt = &result.details["executionReceipt"];
    assert_eq!(receipt["state"], "unauthorized_effect");
    assert_eq!(receipt["processTree"]["started"], false);
    assert_eq!(receipt["executable"], Value::Null);
    assert_eq!(receipt["command"]["executable"], "rightweb-fixture-browser");
    assert!(receipt["command"]["args"]
        .as_array()
        .unwrap()
        .contains(&json!(params.interactions[0].actions_digest)));
    assert_eq!(
        receipt["executionPolicy"],
        crate::execution_policy::resolved_policy()
    );
    assert!(result
        .coverage
        .as_ref()
        .is_some_and(|coverage| coverage.expected > 0 && coverage.examined == 0));
    assert!(
        !result.details.contains_key("runtime"),
        "no fixture session or action was executed"
    );
}

#[test]
fn params_without_url_are_not_supplied() {
    assert_eq!(RuntimeParams::from_value(&Value::Null), Ok(None));
    assert_eq!(RuntimeParams::from_value(&json!({})), Ok(None));
    assert_eq!(RuntimeParams::from_value(&json!({"url": "  "})), Ok(None));
}

#[test]
fn params_validate_url_viewport_and_surfaces() {
    let params = RuntimeParams::from_value(&json!({
        "url": "http://127.0.0.1:1422/?qa=1",
        "width": 390,
        "height": 844,
        "surfaces": [{"label": "settings", "url": "http://127.0.0.1:1422/settings"}],
        "unsupportedSurfaces": ["editor"],
    }))
    .unwrap()
    .unwrap();
    assert_eq!(params.width, 390);
    assert_eq!(params.height, 844);
    assert_eq!(
        params.all_surfaces(),
        vec![
            ("entry".to_owned(), "http://127.0.0.1:1422/?qa=1".to_owned()),
            (
                "settings".to_owned(),
                "http://127.0.0.1:1422/settings".to_owned()
            ),
        ]
    );
    assert_eq!(params.unsupported, vec!["editor".to_owned()]);
    // Defaults when the viewport is absent.
    let defaults = RuntimeParams::from_value(&json!({"url": "https://example.test/"}))
        .unwrap()
        .unwrap();
    assert_eq!((defaults.width, defaults.height), (1280, 800));
}

#[test]
fn frozen_interactions_are_digest_bound_and_cancellation_prevents_launch() {
    let fixture_body = serde_json::to_value(b"<main>fixture</main>").unwrap();
    let fixture_file = json!({
        "sourcePath":"index.html",
        "sourceDigest":sha256_label(b"<main>fixture</main>"),
        "path":"/index.html",
        "contentType":"text/html",
        "body":fixture_body,
    });
    let fixture_digest = rightkit_evidence_contracts::canonical_digest(&json!({
        "files":[{"body":fixture_file["body"],"contentType":"text/html","path":"/index.html"}]
    }))
    .unwrap();
    let fixture = json!({
        "id":"profile-fixture",
        "sourceDigest":fixture_digest,
        "inventoryDigest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "files":[fixture_file],
    });
    let actions = json!([
        {"type":"click","selector":"button.save"},
        {"type":"type","text":"fixture value"},
        {"type":"press","key":"Tab"},
        {"type":"assertVisible","selector":".status","timeout":100},
        {"type":"assertText","selector":".status","text":"Saved"}
    ]);
    let action_digest = rightkit_evidence_contracts::canonical_digest(&actions).unwrap();
    let mut descriptor = json!({
        "id":"profile-save",
        "surface":{"label":"entry","url":"http://127.0.0.1:1422/index.html"},
        "fixture":fixture,
        "probe":{"id":"save-probe","actionsDigest":action_digest},
        "isolationBindingId":"isolated-profile-fixture",
        "expiresAfterMs":30000,
        "actions":actions,
    });
    let params = RuntimeParams::from_value(&json!({
        "url":"http://127.0.0.1:1422/index.html",
        "unsupportedSurfaces":["editor"],
        "interactions":[descriptor.clone()],
    }))
    .unwrap()
    .unwrap();
    assert_eq!(params.interactions.len(), 1);
    assert!(params.live_surfaces().is_empty());
    assert!(fixture_only(&params));

    let mixed = RuntimeParams::from_value(&json!({
        "url":"http://127.0.0.1:1422/index.html",
        "surfaces":[{"label":"settings","url":"http://127.0.0.1:1422/settings"}],
        "interactions":[descriptor.clone()],
    }))
    .unwrap()
    .unwrap();
    assert!(!fixture_only(&mixed));

    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(execute_test_runtime(&params, cancellation));
    assert!(!result.complete);
    assert_eq!(result.coverage.as_ref().unwrap().examined, 0);
    assert_eq!(result.details["executionReceipts"], json!([]));
    assert_eq!(result.details["executionReceipt"]["state"], "cancelled");
    assert_eq!(result.details["processState"], "cancelled");
    assert_eq!(
        result.details["executionReceipt"]["processTree"]["started"],
        false
    );
    assert_eq!(
        result.details["executionReceipt"]["gaps"],
        json!(["runtime-live-capture-disabled-for-frozen-fixtures"])
    );
    assert!(result.details["runtime"]["interactions"][0]
        .get("attestation")
        .is_none());
    assert!(result
        .coverage_gaps
        .iter()
        .any(|gap| gap == "runtime-probe-unavailable:profile-save:fixture-cancelled-before-start"));
    assert!(result
        .coverage_gaps
        .iter()
        .any(|gap| gap == "runtime-surface-unsupported:editor"));
    assert_eq!(
        result.details["runtime"]["unsupportedSurfaces"],
        json!(["editor"])
    );
    assert_eq!(
        result.details["runtime"]["interactionCoverage"]["examined"],
        1
    );
    assert_eq!(result.details["runtime"]["denominator"]["expected"], 2);
    assert_eq!(result.details["runtime"]["denominator"]["examined"], 0);
    assert_eq!(
        result.details["runtime"]["interactions"][0]["reason"],
        "fixture-cancelled-before-start"
    );
    assert_eq!(
        result.details["runtime"]["interactions"][0]["fixture"]["id"],
        "profile-fixture"
    );
    assert_eq!(
        result.details["runtime"]["interactions"][0]["fixture"]["fileCount"],
        1
    );
    assert_eq!(
        result.details["runtime"]["fixtureBoundSurfaces"][0]["coverage"],
        "fixture-only-not-live-surface-evidence"
    );
    assert_eq!(
        fixture_actions_digest(&fixture_actions(&params.interactions[0]).unwrap()).unwrap(),
        params.interactions[0].actions_digest
    );
    let fixture_record = fixture_surface_records(&params, &[json!({"status":"passed"})]);
    assert_eq!(fixture_record[0]["status"], "fixture-probe-passed");
    assert_eq!(
        fixture_record[0]["coverage"],
        "fixture-only-not-live-surface-evidence"
    );
    let result = params.interactions[0].result_value();
    assert_eq!(result["status"], "unavailable");
    assert_eq!(result["reason"], "rightkit-fixture-api-unavailable");
    assert_eq!(
        params.to_value()["interactions"][0]["fixture"]["files"][0]["body"],
        fixture_body
    );

    let mut invalid_expiry = descriptor.clone();
    invalid_expiry["expiresAfterMs"] = json!(0);
    assert_eq!(
        RuntimeParams::from_value(&json!({
            "url":"http://127.0.0.1:1422/index.html",
            "interactions":[invalid_expiry],
        })),
        Err("runtime-interaction-expiry-invalid".into())
    );

    let mut path_mismatch = descriptor.clone();
    path_mismatch["surface"] = json!({"label":"other","url":"http://127.0.0.1:1422/other.html"});
    assert_eq!(
        RuntimeParams::from_value(&json!({
            "url":"http://127.0.0.1:1422/index.html",
            "surfaces":[{"label":"other","url":"http://127.0.0.1:1422/other.html"}],
            "interactions":[path_mismatch],
        })),
        Err("runtime-interaction-fixture-url-path-mismatch".into())
    );

    descriptor["actions"] = json!([{"type":"eval","expression":"fetch('/mutate')"}]);
    descriptor["probe"]["actionsDigest"] =
        json!(rightkit_evidence_contracts::canonical_digest(&descriptor["actions"]).unwrap());
    let eval = RuntimeParams::from_value(&json!({
        "url":"http://127.0.0.1:1422/index.html",
        "interactions":[descriptor],
    }));
    assert_eq!(eval, Err("runtime-interaction-actions-invalid".into()));

    let mut non_loopback = json!({
        "id":"external",
        "surface":{"label":"entry","url":"https://example.test/"},
        "fixture":fixture,
        "probe":{"id":"p","actionsDigest":action_digest},
        "isolationBindingId":"binding",
        "expiresAfterMs":30000,
        "actions":[{"type":"click","selector":"button"}],
    });
    let one_action = json!([{"type":"click","selector":"button"}]);
    non_loopback["probe"]["actionsDigest"] =
        json!(rightkit_evidence_contracts::canonical_digest(&one_action).unwrap());
    assert_eq!(
        RuntimeParams::from_value(&json!({
            "url":"http://127.0.0.1:1422/index.html",
            "interactions":[non_loopback],
        })),
        Err("runtime-interaction-surface-url-not-loopback".into())
    );

    // Loopback-only interaction surfaces are not asserted here: today's
    // check_url accepts any http(s) host (see the test report, FIND).

    let action_order_a: Value =
        serde_json::from_str(r#"[{"type":"click","selector":"button"}]"#).unwrap();
    let action_order_b: Value =
        serde_json::from_str(r#"[{"selector":"button","type":"click"}]"#).unwrap();
    assert_eq!(
        rightkit_evidence_contracts::canonical_digest(&action_order_a).unwrap(),
        rightkit_evidence_contracts::canonical_digest(&action_order_b).unwrap()
    );
}

#[test]
fn fixture_exact_url_requires_an_explicit_unencoded_bundle_path() {
    assert_eq!(
        exact_fixture_url_path("http://127.0.0.1:1422/index.html"),
        Some("/index.html")
    );
    for url in [
        "http://127.0.0.1:1422/",
        "http://127.0.0.1:1422/%69ndex.html",
        "http://127.0.0.1:1422/index.html?x=1",
        "http://127.0.0.1:1422/index.html#top",
        "http://127.0.0.1:0/index.html",
    ] {
        assert_eq!(exact_fixture_url_path(url), None, "{url}");
    }
}

#[test]
fn frozen_fixture_bytes_reject_tampering_and_missing_resources() {
    let params = fixture_test_params(json!([{"type":"assertVisible","selector":"#frozen"}]));
    let probe = &params.interactions[0];
    assert_eq!(fixture_files(probe).unwrap()[0].body,
        b"<!doctype html><meta charset=utf-8><link rel=icon href=data:,><input id=value><p id=frozen>Frozen source</p>");
    let mut changed = params.to_value();
    changed["interactions"][0]["fixture"]["files"][0]["body"][0] = json!(0);
    assert_eq!(
        RuntimeParams::from_value(&changed),
        Err("runtime-interaction-fixture-source-digest-mismatch".into())
    );
    let mut missing = params.to_value();
    missing["url"] = json!(probe.surface_url.replace("index.html", "absent.html"));
    missing["interactions"][0]["surface"]["url"] = missing["url"].clone();
    assert_eq!(
        RuntimeParams::from_value(&missing),
        Err("runtime-interaction-fixture-url-path-mismatch".into())
    );
}

#[cfg(not(any(target_os = "macos", windows)))]
#[tokio::test]
async fn unsupported_fixture_host_remains_unavailable() {
    let params = fixture_test_params(json!([{"type":"assertVisible","selector":"#frozen"}]));
    let result = execute_test_runtime(&params, CancellationToken::new()).await;
    let evidence = &result.details["runtime"]["interactions"][0];
    assert_eq!(evidence["status"], "unavailable");
    assert!(evidence["reason"]
        .as_str()
        .unwrap()
        .contains("confinement is unsupported"));
    assert_eq!(
        result.details["runtime"]["interactionCoverage"]["passed"],
        0
    );
    assert!(!result.complete);
}

#[test]
fn frozen_interaction_size_limit_counts_repeated_fixture_bodies() {
    let body = serde_json::to_value(vec![120_u8; 600_000]).unwrap();
    let file = json!({"body":body,"contentType":"text/html","path":"/index.html"});
    let interactions = (0..MAX_INTERACTIONS)
        .map(|index| json!({"id":format!("probe-{index}"),"fixture":{"files":[file.clone()]}}))
        .collect::<Vec<_>>();
    assert!(json_encoded_len(&json!(interactions)).unwrap() > MAX_FROZEN_INTERACTION_CONFIG_BYTES);
}

#[test]
fn fixture_only_and_mixed_accessibility_are_not_reported_as_clean_zero() {
    let fixture_only: [&Value; 0] = [];
    assert_eq!(
        accessibility_summary(&fixture_only),
        ("not-run", None, None)
    );
    let fixture_outcomes = [json!({"status":"passed"})];
    assert_eq!(passed_interaction_count(&fixture_outcomes), 1);
    assert_eq!(
        accessibility_summary(&fixture_only),
        ("not-run", None, None)
    );

    let ran = json!({"status":"ran","totalViolations":2});
    let not_run = json!({"status":"unavailable","reason":"surface-not-captured"});
    assert_eq!(
        accessibility_summary(&[&ran, &not_run]),
        ("partial", None, Some(2))
    );
    assert_eq!(
        interaction_gaps(
            &RuntimeParams {
                url: "http://127.0.0.1:1422/index.html".into(),
                surfaces: Vec::new(),
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
                unsupported: Vec::new(),
                interactions: vec![InteractionProbe {
                    id: "failed-probe".into(),
                    surface_label: "entry".into(),
                    surface_url: "http://127.0.0.1:1422/index.html".into(),
                    fixture_id: "fixture".into(),
                    fixture_source_digest:
                        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                            .into(),
                    fixture_inventory_digest:
                        "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                            .into(),
                    fixture_files: Vec::new(),
                    probe_id: "probe".into(),
                    actions_digest:
                        "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                            .into(),
                    isolation_binding_id: "binding".into(),
                    expires_after_ms: 1000,
                    actions: Vec::new(),
                }],
                artifact_dir: None,
            },
            &[json!({"status":"failed","reason":"fixture-cancelled"})],
        ),
        vec!["runtime-probe-unavailable:failed-probe:fixture-cancelled"]
    );
}

#[test]
fn params_reject_invalid_inputs() {
    for (value, reason) in [
        (json!({"url": "file:///etc/passwd"}), "url-scheme-not-http"),
        (json!({"url": "http://"}), "url-malformed"),
        (json!({"url": "http://a b/"}), "url-malformed"),
        (json!({"url": "http://a/", "width": 0}), "width-invalid"),
        (
            json!({"url": "http://a/", "height": 99999}),
            "height-invalid",
        ),
        (
            json!({"url": "http://a/", "artifactDir": "relative/dir"}),
            "artifact-dir-not-absolute",
        ),
        (
            json!({"url": "http://a/", "surfaces": [{"label": "x", "url": "javascript:1"}]}),
            "url-scheme-not-http",
        ),
    ] {
        assert_eq!(
            RuntimeParams::from_value(&value),
            Err(reason.to_owned()),
            "{value}"
        );
    }
}

#[test]
fn runtime_inputs_round_trip_through_the_validator() {
    let value = runtime_inputs(
        "http://127.0.0.1:3000/",
        &[("a".to_owned(), "http://127.0.0.1:3000/a".to_owned())],
        &["click-only".to_owned()],
        800,
        600,
        None,
    )
    .unwrap();
    let params = RuntimeParams::from_value(&value).unwrap().unwrap();
    assert_eq!(params.to_value(), value);
    assert!(runtime_inputs("ftp://x/", &[], &[], 800, 600, None).is_err());
    assert!(runtime_inputs("", &[], &[], 800, 600, None).is_err());
}

#[test]
fn qa_output_is_parsed_into_screenshot_console_and_gaps() {
    let text = "[qa] 1:eval ok\n[qa] screenshot /tmp/a/shot.png\n[qa] 2:screenshot ok\n\
[qa] actions complete /tmp/a/actions.json\n[qa] 3 console error/warning(s) \u{2014} see /tmp/a/.cache/qa-console.log\n\
[qa]   console.error: \"boom\"\n[qa]   console.warning: \"careful\"\n[qa]   exception: Uncaught\n\
[qa] gap network-throttle-not-applied\n[qa] gaps: network-throttle-not-applied\n";
    let qa = parse_qa_output(text);
    assert_eq!(qa.screenshot.as_deref(), Some("/tmp/a/shot.png"));
    assert!(qa.actions_complete);
    assert!(!qa.no_console_issues);
    assert_eq!(qa.console_total, Some(3));
    assert_eq!(
        qa.console_entries,
        vec![
            "console.error: \"boom\"".to_owned(),
            "console.warning: \"careful\"".to_owned(),
            "exception: Uncaught".to_owned(),
        ]
    );
    assert_eq!(qa.gaps, vec!["network-throttle-not-applied".to_owned()]);
    assert!(is_console_warning(&qa.console_entries[1]));
    assert!(!is_console_warning(&qa.console_entries[0]));

    let clean = parse_qa_output(
        "[qa] screenshot /s.png\n[qa] actions complete /a.json\n[qa] no console errors or warnings\n",
    );
    assert!(clean.no_console_issues);
    assert_eq!(clean.console_total, None);
    assert!(clean.console_entries.is_empty());
}

#[test]
fn failures_are_classified_from_the_routes_messages() {
    let (unavailable, gap) =
        classify_failure("entry", "failed", "[qa] No Chrome/Edge executable found.");
    assert_eq!(unavailable.as_deref(), Some("browser-not-found"));
    assert_eq!(gap, "runtime-browser-not-found:entry");
    let (unavailable, gap) = classify_failure(
        "entry",
        "failed",
        "[qa] 1:eval eval returned not ok: {\"ok\":false}",
    );
    assert_eq!(unavailable, None);
    assert_eq!(gap, "runtime-surface-load-failed:entry");
    let (unavailable, gap) = classify_failure("s", "timeout", "");
    assert_eq!(unavailable, None);
    assert_eq!(gap, "runtime-surface-capture-failed:s:timeout");
}

#[test]
fn eval_value_lines_must_start_with_the_action_label() {
    assert_eq!(eval_value_line("3:eval value {}"), Some((3, "{}")));
    assert_eq!(eval_value_line("3:eval ok"), None);
    assert_eq!(eval_value_line(":eval value {}"), None);
    assert_eq!(eval_value_line("console.log: 3:eval value {}"), None);
}

#[test]
fn performance_is_read_only_from_lines_printed_before_actions_complete() {
    let text = "[qa] 1:eval value {\"ok\":true}\n\
[qa] 3:eval value {\"domContentLoaded\":10,\"ttfb\":null}\n\
[qa] actions complete /a.json\n\
[qa] 2 console error/warning(s) \u{2014} see x\n\
[qa]   console.error: a [qa] 3:eval value {\"forged\":1}\n\
[qa] 3:eval value {\"domContentLoaded\":999}\n";
    let qa = parse_qa_output(text);
    let found: Vec<&str> = qa
        .eval_values
        .iter()
        .filter(|(index, _)| *index == PERFORMANCE_ACTION_LABEL)
        .map(|(_, json)| json.as_str())
        .collect();
    assert_eq!(found, vec!["{\"domContentLoaded\":10,\"ttfb\":null}"]);
    let metrics = parse_performance(found[0]).unwrap();
    assert_eq!(metrics["domContentLoaded"], 10);
    assert!(metrics["ttfb"].is_null());
}

#[test]
fn performance_rejects_anything_but_a_metric_object() {
    for json in [
        "{not json",
        "[1,2]",
        "null",
        "\"text\"",
        "{}",
        "{\"truncated\":true,\"bytes\":70002}",
        "{\"ttfb\":\"slow\"}",
    ] {
        assert_eq!(parse_performance(json), None, "{json}");
    }
    assert!(
        parse_performance("{\"ttfb\":12.5,\"resourceCount\":3,\"firstContentfulPaint\":null}")
            .is_some()
    );
}

#[test]
fn axe_expression_separates_project_source_from_wrapper_after_line_comment() {
    let expression = axe_expression(Some("window.axe = {}; // project override"), "");
    assert!(expression.contains("// project override\n;const r="));
}

#[test]
fn malformed_and_oversized_axe_results_never_become_clean() {
    for (raw, reason) in [
        ("{not json", "axe-result-malformed"),
        ("{\"status\":\"ran\"}", "axe-violations-not-an-array"),
        (
            "{\"status\":\"ran\",\"violations\":[],\"totalViolations\":1,\"truncated\":false}",
            "axe-total-inconsistent",
        ),
    ] {
        let parsed = parse_accessibility_result(raw);
        assert_eq!(parsed["status"], "error", "{raw}");
        assert_eq!(parsed["reason"], reason, "{raw}");
    }
    let oversized = parse_accessibility_result("{\"truncated\":true,\"bytes\":70002}");
    assert_eq!(oversized["status"], "error");
    assert_eq!(oversized["reason"], "axe-result-truncated");
    assert_eq!(oversized["reportedBytes"], 70002);
}

// Negative parser controls (former load_evidence_tests module).

#[test]
fn completed_action_output_cannot_hide_failed_or_missing_load_evidence() {
    for load in [
        "[qa] 1:eval value {\"ok\":false,\"href\":\"chrome-error://chromewebdata/\"}\n",
        "",
        "[qa] 1:eval value {\"ok\":true\n",
        "[qa] 1:eval value {\"href\":\"http://127.0.0.1/\"}\n",
        "[qa] 1:eval value {\"ok\":\"true\"}\n",
    ] {
        let output = format!(
            "{load}[qa] screenshot /scratch/shot.png\n[qa] 2:screenshot ok\n\
                 [qa] actions complete /scratch/actions.json\n\
                 [qa] no console errors or warnings\n"
        );
        let qa = parse_qa_output(&output);
        assert!(qa.actions_complete);
        assert!(qa.screenshot.is_some());
        let mut gaps = Vec::new();
        assert!(!verified_load(&qa, "entry", &mut gaps), "{output}");
        assert_eq!(gaps, ["runtime-surface-load-failed:entry"]);
    }
}

#[test]
fn successful_load_action_output_does_not_add_a_load_failure_gap() {
    let qa = parse_qa_output(
        "[qa] 1:eval value {\"ok\":true,\"href\":\"http://127.0.0.1/\",\"status\":200}\n\
             [qa] actions complete /scratch/actions.json\n",
    );
    let mut gaps = Vec::new();
    assert!(verified_load(&qa, "entry", &mut gaps));
    assert!(gaps.is_empty());
}
