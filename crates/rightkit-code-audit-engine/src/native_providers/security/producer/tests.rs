use super::*;

// Deterministic retention test only; these constructed bytes/receipt never
// count as native execution or semantic qualification evidence.
#[test]
fn scanner_diagnostic_preserves_sdk_receipt_and_binary_streams_after_scratch_drop() {
    let outer = Scratch::create(None).unwrap();
    let project = outer.path.join("project");
    let retained = outer.path.join("retained");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&retained).unwrap();
    let producer = ArtifactProducer::new(&project).with_run_dir(&retained);
    let provider = AuditProvider {
        id: "security.opengrep".into(),
        version: "1".into(),
        role: "candidate-generator".into(),
        phase: "security".into(),
        lens_ids: vec![],
        dependencies: vec![],
        kind: crate::plan::ProviderKind::TypedExternalProjectTool,
        configuration: BTreeMap::new(),
        bounds: BTreeMap::new(),
        clean_claim: "unproven".into(),
        benchmark_status: "unqualified".into(),
        benchmark_required_for_clean_claim: true,
        qualification_digest: None,
        required: true,
    };
    let inventory = InventoryEnvelope {
        schema_version: 1,
        repository_id: project.to_string_lossy().into_owned(),
        generation: "fixture-generation".into(),
        entries: vec![],
        digest: digest(b"fixture-inventory"),
    };
    let run = Run {
        producer: &producer,
        provider: &provider,
        inventory: &inventory,
        scratch: Scratch::create(Some(&retained)).unwrap(),
        denied_receipts: RefCell::new(Vec::new()),
    };
    let stdout_bytes = [0xff, 0x00, b'X'];
    let stderr_bytes = b"actual fixture failure\n";
    let writer = rightkit_evidence_effects::ArtifactWriter::new(&run.scratch.path);
    let stdout = writer.write_immutable("stdout.bin", &stdout_bytes).unwrap();
    let stderr = writer.write_immutable("stderr.bin", stderr_bytes).unwrap();
    let request = ExternalToolRequest {
        request_id: "retention-fixture".into(),
        provider_id: provider.id.clone(),
        plan_id: inventory.digest.clone(),
        cwd: project.to_string_lossy().into_owned(),
        ..ExternalToolRequest::default()
    };
    let mut receipt =
        ExecutionReceipt::failure(&request, ExecutionState::Timeout, "fixture-timeout");
    receipt.process_tree.started = true;
    receipt.stdout = Some(stdout.clone());
    receipt.stderr = Some(stderr.clone());
    let original = crate::execution_policy::receipt_json(&receipt);
    run.retain_scanner_diagnostic(&receipt).unwrap();
    // Mutated source bytes cannot be relabelled under an old SDK descriptor.
    fs::write(run.scratch.path.join("stdout.bin"), b"different").unwrap();
    assert_eq!(
        run.retain_scanner_diagnostic(&receipt).unwrap_err(),
        "scanner-diagnostic-retention-invalid"
    );
    let scratch = run.scratch.path.clone();
    drop(run);
    assert!(!scratch.exists());
    let files = fs::read_dir(retained.join("native-diagnostics"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 1);
    let raw = fs::read(&files[0]).unwrap();
    let diagnostic: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(diagnostic["receipt"], original);
    assert_eq!(diagnostic["receipt"]["complete"], false);
    assert_eq!(diagnostic["receipt"]["state"], "timeout");
    assert_eq!(diagnostic["receipt"]["processTree"]["reaped"], false);
    assert_eq!(diagnostic["stdout"]["rawBytes"], json!(stdout_bytes));
    assert!(diagnostic["stdout"]["raw"].is_null());
    assert_eq!(diagnostic["stdout"]["originalPath"], stdout.path);
    assert_eq!(diagnostic["stdout"]["digest"], stdout.digest);
    assert_eq!(diagnostic["stderr"]["rawBytes"], json!(stderr_bytes));
    assert_eq!(diagnostic["stderr"]["originalPath"], stderr.path);
    assert_eq!(diagnostic["stderr"]["digest"], stderr.digest);
    assert_eq!(
        files[0].file_name().unwrap().to_string_lossy(),
        format!(
            "{}-{}.json",
            provider.id,
            digest(&raw).trim_start_matches("sha256:")
        )
    );
}

#[test]
fn iac_dispositions_observe_frozen_bytes_and_fail_closed_on_drift_or_missing_source() {
    let scratch = Scratch::create(None).unwrap();
    let root = &scratch.path;
    let bytes = b"FROM scratch\n";
    fs::write(root.join("Dockerfile"), bytes).unwrap();
    let entry = InventoryEntry {
        path: "Dockerfile".into(),
        symbols: vec![],
        dependencies: vec![],
        package_scripts: vec![],
        source_file: false,
        digest: Some(digest(bytes)),
    };
    let observed = iac_source_dispositions(root, std::slice::from_ref(&entry));
    assert_eq!(observed[0]["state"], "validated");
    assert_eq!(observed[0]["observedDigest"], digest(bytes));
    let mut unhashed = entry.clone();
    unhashed.digest = None;
    assert_eq!(
        iac_source_dispositions(root, &[unhashed])[0]["reason"],
        "iac-source-digest-missing"
    );
    fs::write(root.join("Dockerfile"), b"FROM changed\n").unwrap();
    assert_eq!(
        iac_source_dispositions(root, std::slice::from_ref(&entry))[0]["reason"],
        "iac-source-drift"
    );
    fs::remove_file(root.join("Dockerfile")).unwrap();
    assert_eq!(
        iac_source_dispositions(root, &[entry])[0]["reason"],
        "iac-source-unreadable"
    );
}

#[test]
fn iac_dispositions_use_predicate_for_outside_scope_and_reject_path_escape() {
    let scratch = Scratch::create(None).unwrap();
    fs::write(scratch.path.join("README.md"), b"source").unwrap();
    let entry = |path: &str| InventoryEntry {
        path: path.into(),
        symbols: vec![],
        dependencies: vec![],
        package_scripts: vec![],
        source_file: false,
        digest: Some(digest(b"source")),
    };
    let rows =
        iac_source_dispositions(&scratch.path, &[entry("README.md"), entry("../Dockerfile")]);
    assert_eq!(rows[0]["disposition"], "outside-supported-iac-scope");
    assert_eq!(rows[0]["state"], "validated");
    assert_eq!(rows[1]["reason"], "iac-source-path-invalid");
}

#[test]
fn outside_iac_scope_still_requires_readable_frozen_bytes() {
    let scratch = Scratch::create(None).unwrap();
    let root = &scratch.path;
    fs::write(root.join("README.md"), b"source").unwrap();
    let entry = InventoryEntry {
        path: "README.md".into(),
        symbols: vec![],
        dependencies: vec![],
        package_scripts: vec![],
        source_file: false,
        digest: Some(digest(b"source")),
    };
    let observed = iac_source_dispositions(root, std::slice::from_ref(&entry));
    assert_eq!(observed[0]["disposition"], "outside-supported-iac-scope");
    assert_eq!(observed[0]["state"], "validated");
    let mut unhashed = entry.clone();
    unhashed.digest = None;
    assert_eq!(
        iac_source_dispositions(root, &[unhashed])[0]["reason"],
        "iac-source-digest-missing"
    );
    fs::write(root.join("README.md"), b"changed").unwrap();
    assert_eq!(
        iac_source_dispositions(root, std::slice::from_ref(&entry))[0]["reason"],
        "iac-source-drift"
    );
    fs::remove_file(root.join("README.md")).unwrap();
    assert_eq!(
        iac_source_dispositions(root, &[entry])[0]["reason"],
        "iac-source-unreadable"
    );
}

#[cfg(unix)]
#[test]
fn iac_dispositions_reject_symlink_escape_even_when_bytes_match() {
    let scratch = Scratch::create(None).unwrap();
    let root = scratch.path.join("source");
    fs::create_dir(&root).unwrap();
    fs::write(scratch.path.join("Dockerfile"), b"FROM scratch\n").unwrap();
    std::os::unix::fs::symlink(scratch.path.join("Dockerfile"), root.join("Dockerfile")).unwrap();
    let entry = InventoryEntry {
        path: "Dockerfile".into(),
        symbols: vec![],
        dependencies: vec![],
        package_scripts: vec![],
        source_file: false,
        digest: Some(digest(b"FROM scratch\n")),
    };
    assert_eq!(
        iac_source_dispositions(&root, &[entry])[0]["reason"],
        "iac-source-path-invalid"
    );
}

#[test]
fn tool_version_probe_uses_the_version_flag_in_both_routes() {
    for (tool, expected) in [
        ("squawk", "--version"),
        ("zizmor", "--version"),
        ("shellcheck", "--version"),
        ("semgrep", "--version"),
    ] {
        assert_eq!(tool_version_args(None), vec![expected.to_owned()], "{tool}");
        let wrapped = vec![
            "-f".into(),
            "profile".into(),
            "--".into(),
            format!("/tools/{tool}"),
            "scan".into(),
            "--format=json".into(),
        ];
        assert_eq!(
            tool_version_args(Some(&wrapped)),
            vec![
                "-f".to_owned(),
                "profile".into(),
                "--".into(),
                format!("/tools/{tool}"),
                expected.into()
            ],
            "{tool}"
        );
    }
}

#[test]
fn entropy_filter_rejects_placeholders() {
    assert!(!looks_like_secret("your_api_key_goes_here_1234"));
    assert!(!looks_like_secret("aaaaaaaaaaaaaaaaaaaaaaaa"));
    assert!(looks_like_secret("q8Zr3Kd91LmXw07VbN4tY2sHc6Pj"));
}

#[test]
fn purl_encodes_scope_marker() {
    assert_eq!(purl("npm", "@a/b", "1.0.0"), "pkg:npm/%40a/b@1.0.0");
}
