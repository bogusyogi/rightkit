use super::*;

pub(crate) fn audit_environment(
    scratch: &AuditScratch,
) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let names = [
        "PATH",
        "PATHEXT",
        "SystemRoot",
        "COMSPEC",
        "HOME",
        "USERPROFILE",
    ];
    let mut environment: BTreeMap<String, String> = names
        .iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| ((*name).to_owned(), value))
        })
        .collect();
    // Temp files and tool caches belong to the run, never to the audited
    // tree or the operator's home: point every conventional location into
    // scratch.
    let tmp = scratch.tmp_dir().to_string_lossy().into_owned();
    let cache = scratch.cache_dir();
    let cache_path = |name: &str| cache.join(name).to_string_lossy().into_owned();
    let overrides: [(&str, String); 13] = [
        ("TMPDIR", tmp.clone()),
        ("TEMP", tmp.clone()),
        ("TMP", tmp),
        ("XDG_CACHE_HOME", cache_path("xdg")),
        ("CARGO_TARGET_DIR", cache_path("cargo-target")),
        ("npm_config_cache", cache_path("npm")),
        ("RUFF_CACHE_DIR", cache_path("ruff")),
        ("MYPY_CACHE_DIR", cache_path("mypy")),
        ("PYTHONPYCACHEPREFIX", cache_path("pycache")),
        ("PYTHONDONTWRITEBYTECODE", "1".into()),
        ("PYTHONNOUSERSITE", "1".into()),
        ("GOCACHE", cache_path("go-build")),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ];
    let mut allowlist: BTreeSet<String> = names.into_iter().map(str::to_owned).collect();
    for (name, value) in overrides {
        allowlist.insert(name.to_owned());
        environment.insert(name.to_owned(), value);
    }
    (environment, allowlist)
}

#[async_trait::async_trait]
impl ProviderExecutor for NativeLegacyCheckExecutor {
    fn execute(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        Self::execute(self, provider, inventory)
    }

    async fn execute_async(
        &self,
        plan: &crate::FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        cancellation: CancellationToken,
    ) -> Result<ProviderResult, AuditError> {
        self.execute_async(plan, provider, inventory, cancellation)
            .await
    }
}

// license-checker 25.0.1's published CLI exits 1 for --version, but its
// successful --help prints license-checker@<package version>. Keep SDK probe
// success & real executable/script identity requirements unchanged (#71).
pub(super) fn legacy_version_probe_flag(check: &str) -> &'static str {
    if check == "js_licenses" {
        "--help"
    } else {
        "--version"
    }
}

// The official CLI logs this exact line for read errors, yet can emit JSON &
// exit 0. Neither JSON syntax nor successful process exit proves a scan (#73).
pub(super) fn license_checker_reported_error(check: &str, stderr: &[u8]) -> bool {
    check == "js_licenses"
        && stderr
            .split(|byte| *byte == b'\n')
            .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == b"Found error")
}

pub(super) fn execution_from_receipt(
    input: &LegacyCheckInput,
    command: CommandShape,
    roots: &[&Path],
    receipt: rightkit_code_audit_provider_sdk::ExecutionReceipt,
    report_source: ReportSource,
    report_artifact: Option<ReportArtifact>,
    test_command_source: Option<Value>,
) -> LegacyCheckExecution {
    let state = match receipt.state {
        rightkit_code_audit_provider_sdk::ExecutionState::Completed => {
            LegacyCheckProcessState::Completed
        }
        rightkit_code_audit_provider_sdk::ExecutionState::MissingExecutable => {
            LegacyCheckProcessState::MissingExecutable
        }
        rightkit_code_audit_provider_sdk::ExecutionState::UnauthorizedEffect
        | rightkit_code_audit_provider_sdk::ExecutionState::Blocked
        | rightkit_code_audit_provider_sdk::ExecutionState::SandboxMissing
        | rightkit_code_audit_provider_sdk::ExecutionState::UnsealedExecutable => {
            LegacyCheckProcessState::Unauthorized
        }
        rightkit_code_audit_provider_sdk::ExecutionState::Timeout => {
            LegacyCheckProcessState::Timeout
        }
        rightkit_code_audit_provider_sdk::ExecutionState::Cancelled => {
            LegacyCheckProcessState::Cancelled
        }
        rightkit_code_audit_provider_sdk::ExecutionState::OutputLimited => {
            LegacyCheckProcessState::OutputLimited
        }
        rightkit_code_audit_provider_sdk::ExecutionState::KillFailed
        | rightkit_code_audit_provider_sdk::ExecutionState::ArtifactFailed => {
            LegacyCheckProcessState::CleanupUnconfirmed
        }
        _ => LegacyCheckProcessState::Failed,
    };
    let mut output = empty_output(receipt.gaps.clone());
    if input.check == "py_deps_cve" {
        output.details.insert(
            python_requirements::KEY.into(),
            input.artifacts[python_requirements::KEY].clone(),
        );
    }
    if input.check == "sast" && !semgrep::receipt_rules_valid(&receipt) {
        output
            .coverage_gaps
            .push("semgrep-rules-or-exit-unproven".into());
    }
    let stdout = receipt
        .stdout
        .as_ref()
        .and_then(|a| readable_artifact(roots, a));
    let stderr = receipt
        .stderr
        .as_ref()
        .and_then(|a| readable_artifact(roots, a));
    let mut parsed =
        input.check == "test" && receipt.complete && state == LegacyCheckProcessState::Completed;
    // Build diagnostics commonly land on stderr (notably rustc). Preserve both
    // original artifacts in the receipt while parsing their combined bytes.
    // A missing/unreadable stream cannot become a clean empty build report.
    let build_report = if input.check == "build" {
        stdout.as_deref().zip(stderr.as_deref()).map(|(out, err)| {
            let mut bytes = out.to_vec();
            bytes.push(b'\n');
            bytes.extend_from_slice(err);
            bytes
        })
    } else {
        None
    };
    let parse_bytes: Option<&[u8]> = if input.check == "build" {
        build_report.as_deref()
    } else {
        match report_source {
            ReportSource::Stdout => stdout.as_deref(),
            ReportSource::Stderr => stderr.as_deref(),
            ReportSource::File(_) => report_artifact
                .as_ref()
                .map(|report| report.bytes.as_slice()),
        }
    };
    let cargo_deny_completion_unproven = input.check == "cargo_deny"
        && !parse_bytes
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(parsers::cargo_deny_completion)
            .is_some_and(|(_, exit)| receipt.exit_code == Some(exit));
    let clippy_exit_unproven = input.check == "lint"
        && receipt.exit_code == Some(101)
        && !receipt.command.as_ref().is_some_and(|command| {
            let args = &command.args;
            let clippy_args = if args.len() == 10 && args[0] == "-f" && args[2] == "--" {
                &args[4..]
            } else {
                args.as_slice()
            };
            cargo_clippy_args(clippy_args)
                && stdout
                    .as_deref()
                    .zip(stderr.as_deref())
                    .is_some_and(|(out, err)| parsers::clippy_diagnostic_exit(out, err))
        });
    let exact_test_version_unproven = if input.check == "test"
        && (receipt.executable.is_some() || state == LegacyCheckProcessState::Completed)
    {
        test_command_source
            .as_ref()
            .and_then(|source| source.get("versionRequirement"))
            .and_then(Value::as_str)
            .filter(|required| {
                !receipt
                    .executable
                    .as_ref()
                    .and_then(|identity| identity.version.output.as_deref())
                    .is_some_and(|output| exact_version_token_matches(output, required))
            })
    } else {
        None
    };
    // cargo-machete may print a clean summary & exit zero after a per-manifest
    // metadata failure. Only a complete known report, not exit status alone,
    // proves analysis. Preserve actual receipt/streams when rejecting it.
    let cargo_machete_unproven = input.check == "cargo_unused_deps"
        && !stdout
            .as_deref()
            .zip(stderr.as_deref())
            .is_some_and(|(out, err)| {
                parsers::cargo_machete_report_complete(out, err, receipt.exit_code)
            });
    if cargo_deny_completion_unproven {
        output
            .coverage_gaps
            .push("cargo-deny-completion-unproven".into());
        output.status = ProviderStatus::Partial;
        output.details.insert("findingsCount".into(), Value::Null);
        parsed = true; // Don't treat operational failures or truncated reports as findings.
    } else if stderr
        .as_deref()
        .is_some_and(|bytes| license_checker_reported_error(&input.check, bytes))
    {
        output
            .coverage_gaps
            .push("legacy-tool-reported-error:js_licenses".into());
        output.status = ProviderStatus::Partial;
        output.details.insert("findingsCount".into(), Value::Null);
        parsed = true; // Classified incomplete; do not convert partial JSON into findings/clean.
    } else if cargo_machete_unproven {
        output
            .coverage_gaps
            .push("cargo-machete-analysis-unproven".into());
        output.status = ProviderStatus::Partial;
        output.complete = false;
        output.details.insert("findingsCount".into(), Value::Null);
        parsed = true;
    } else if clippy_exit_unproven {
        output
            .coverage_gaps
            .push("cargo-clippy-diagnostic-exit-unproven".into());
        output.status = ProviderStatus::Partial;
        output.details.insert("findingsCount".into(), Value::Null);
        parsed = true; // Classified incomplete; do not parse failure text as findings.
    } else if let Some(required) = exact_test_version_unproven {
        let reason = "test-runner-version-mismatch:test";
        let gap = super::super::availability::unavailable_gap(reason);
        output.coverage_gaps.push(gap.clone());
        output.status = ProviderStatus::Partial;
        output.details.insert(
            super::super::availability::AVAILABILITY_DETAIL.into(),
            super::super::availability::unavailable_detail(reason),
        );
        output.details.insert(
            "testOutcome".into(),
            json!({"status":"unavailable","requiredVersion":required}),
        );
    } else if input.check == "test" {
        // Test runners produce human-readable logs, not a required JSON
        // envelope. A completed receipt is the proof; stdout/stderr digests
        // remain bound in the receipt below.
    } else if let Some(bytes) = parse_bytes {
        // A clean cargo-deny JSONL stream can be a single summary object.
        if input.check == "cargo_deny" {
            parsed = parse_text_output(input, bytes, &mut output);
        } else if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
            parsed = parse_external_value(input, &value, &mut output);
        }
        if !parsed && json_document_required(input.check.as_str()) {
            // The tool always prints a JSON document and this was not
            // one (empty or free text): not proven, never a clean pass.
            output
                .coverage_gaps
                .push(format!("legacy-tool-output-unparseable:{}", input.check));
            output.details.insert("findingsCount".into(), Value::Null);
            parsed = true;
        }
        if !parsed {
            parsed = parse_text_output(input, bytes, &mut output);
        }
    } else if matches!(report_source, ReportSource::File(_)) && receipt.complete {
        output
            .coverage_gaps
            .push("report-artifact-unreadable".into());
    }
    if receipt.complete && parsed && output.coverage.is_none() {
        output.coverage = Some(Coverage {
            denominator_digest: input.denominator.digest.clone(),
            expected: input.denominator.entries.len() as u64,
            examined: if input.check == "py_deps_cve" && !output.coverage_gaps.is_empty() {
                0
            } else {
                input.denominator.entries.len() as u64
            },
            gaps: output.coverage_gaps.clone(),
        });
    }
    let (_, args) = command_parts(command);
    let mut receipt_value = json!({
        "schemaVersion": receipt.schema_version, "receiptId": receipt.receipt_id,
        "requestId": receipt.request_id, "providerId": receipt.provider_id,
        "planId": receipt.plan_id, "policyId": receipt.policy_id,
        "policy": receipt.policy.as_ref().map(|p| json!({"id":p.id,"version":p.version,"digest":p.digest,"allowed":p.allowed,"reason":p.reason})),
        "taskId": receipt.task_id, "state": receipt.state.as_str(), "complete": receipt.complete,
        "executable": receipt.executable.as_ref().map(|e| json!({"requestedPath":e.requested_path,"canonicalPath":e.canonical_path,"digest":e.digest,"digestState":format!("{:?}", e.digest_state).to_ascii_lowercase(),"signature":format!("{:?}", e.signature).to_ascii_lowercase(),"version":{"args":e.version.args,"output":e.version.output,"exitCode":e.version.exit_code,"qualified":e.version.qualified}})),
        "command": receipt.command.as_ref().map(|c| json!({"executable":c.executable,"args":c.args,"environmentNames":c.environment_names,"redactedArgumentIndexes":c.redacted_argument_indexes,"redactedEnvironmentNames":c.redacted_environment_names})),
        "cwd": receipt.cwd, "environmentNames": receipt.environment_names,
        "sandbox": {"required":receipt.sandbox.required,"receiptId":receipt.sandbox.receipt_id,"networkEnabled":receipt.sandbox.network_enabled},
        "processTree": {"started":receipt.process_tree.started,"terminated":receipt.process_tree.terminated,"hardKilled":receipt.process_tree.hard_killed,"reaped":receipt.process_tree.reaped,"detail":receipt.process_tree.detail},
        "timing": {"startedAtMs":receipt.timing.started_at_ms,"completedAtMs":receipt.timing.completed_at_ms,"durationMs":receipt.timing.duration_ms},
        "exitCode": receipt.exit_code, "signal": receipt.signal,
        "stdout": receipt.stdout.as_ref().map(|a| json!({"path":a.path,"digest":a.digest,"bytes":a.bytes,"immutable":a.immutable})),
        "stderr": receipt.stderr.as_ref().map(|a| json!({"path":a.path,"digest":a.digest,"bytes":a.bytes,"immutable":a.immutable})),
        "parser": {"attempted":receipt.parser.attempted,"succeeded":receipt.parser.succeeded,"error":receipt.parser.error}, "gaps": receipt.gaps,
        "requestArgs": args,
        "testCommandSource": test_command_source,
        "reportSource": match report_source { ReportSource::Stdout => "stdout", ReportSource::Stderr => "stderr", ReportSource::File(_) => "file" },
        "report": report_artifact.as_ref().map(|r| json!({"path":r.name,"digest":r.digest,"bytes":r.bytes.len(),"immutable":true})),
    });
    crate::execution_policy::project_binding(&mut receipt_value);
    if input.check == "test" {
        if let Some(source) = test_command_source.as_ref() {
            output
                .details
                .insert("testCommandSource".into(), source.clone());
        }
        if exact_test_version_unproven.is_none()
            && state == LegacyCheckProcessState::Completed
            && receipt.exit_code.is_some_and(|exit_code| exit_code != 0)
        {
            let exit_code = receipt.exit_code.unwrap_or_default();
            let material = format!(
                "{}\0{}\0{}\0{}",
                input.provider_id, input.inventory_digest, "test-run-failed", exit_code
            );
            let id = format!(
                "sha256:{}",
                hex::encode(Sha256::digest(material.as_bytes()))
            );
            let finding = FindingRef {
                id: FindingId::new(id.clone()).expect("derived finding id is valid"),
                severity: "medium".into(),
            };
            output.findings.push(finding);
            output.details.insert(
                "findingEvidence".into(),
                json!({(id.clone()): {
                    "kind":"project-test-failure",
                    "exitCode":exit_code,
                    "inventoryDigest":input.inventory_digest,
                    "testCommandSource":test_command_source,
                    "executionReceipt":receipt_value,
                }}),
            );
            output
                .details
                .insert("findingLocations".into(), json!({(id.clone()): []}));
            output.details.insert(
                "findingTitles".into(),
                json!({(id.clone()): "Test command exited nonzero"}),
            );
            output.details.insert(
                "findingMessages".into(),
                json!({(id.clone()): format!("Declared test command exited with code {exit_code}; failure cause is unclassified")}),
            );
            if let Some(location) = test_declaration_location(test_command_source.as_ref(), input) {
                output
                    .details
                    .insert("findingLocations".into(), json!({(id.clone()): [location]}));
                output.status = ProviderStatus::Complete;
            } else {
                output.findings.clear();
                output.details.remove("findingEvidence");
                output.details.remove("findingTitles");
                output.details.remove("findingMessages");
                output
                    .coverage_gaps
                    .push("test-command-declaration-outside-denominator".into());
                output.status = ProviderStatus::Partial;
                output.complete = false;
            }
            output.details.insert(
                "testOutcome".into(),
                json!({"passed":false,"exitCode":exit_code,"complete":receipt.complete}),
            );
        } else if exact_test_version_unproven.is_none()
            && state == LegacyCheckProcessState::Completed
            && receipt.exit_code == Some(0)
        {
            output.status = ProviderStatus::Ok;
            output.details.insert(
                "testOutcome".into(),
                json!({"passed":true,"exitCode":0,"complete":receipt.complete}),
            );
        }
    }
    output
        .details
        .insert("executionReceipt".into(), receipt_value);
    if !parsed && receipt.complete {
        output
            .coverage_gaps
            .push("artifact-bytes-unreadable".into());
    }
    if let Some(coverage) = output.coverage.as_mut() {
        coverage.gaps = output.coverage_gaps.clone();
    }
    output.complete = receipt.complete && parsed && output.coverage_gaps.is_empty();
    LegacyCheckExecution {
        state,
        exit_code: receipt.exit_code,
        stdout: stdout.unwrap_or_default(),
        stderr: stderr.unwrap_or_default(),
        receipt_id: Some(receipt.receipt_id),
        output: Some(output),
        error: None,
    }
}

pub(super) fn exact_version_token_matches(output: &str, required: &str) -> bool {
    output
        .split(|character: char| {
            !(character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_'))
        })
        .any(|token| token == required || token.strip_prefix('v') == Some(required))
}

pub(super) fn test_declaration_location(
    source: Option<&Value>,
    input: &LegacyCheckInput,
) -> Option<String> {
    if let Some(path) = source
        .and_then(|value| value.get("testDeclarationPath"))
        .and_then(Value::as_str)
        .filter(|path| {
            input
                .denominator
                .entries
                .iter()
                .any(|entry| entry.path == *path)
        })
    {
        return Some(path.to_owned());
    }
    let sources = source?.get("sources")?.as_array()?;
    sources
        .iter()
        .filter_map(|source| source.get("path")?.as_str())
        .find(|path| {
            (*path == "package.json" || path.ends_with("Cargo.toml"))
                && input
                    .denominator
                    .entries
                    .iter()
                    .any(|entry| entry.path == *path)
        })
        .map(ToOwned::to_owned)
}

/// Checks whose tool always prints one JSON document on a healthy run. Empty
/// or non-JSON output from these is an unparseable result.
pub(super) fn json_document_required(check: &str) -> bool {
    matches!(
        check,
        "dead_code"
            | "duplication"
            | "sast"
            | "ci_lint"
            | "docker"
            | "swift_lint"
            | "js_licenses"
            | "deps_cve"
            | "py_deps_cve"
            | "cargo_audit"
            | "cargo_unsafe"
            | "cargo_outdated"
    )
}

pub(super) fn readable_artifact(
    roots: &[&Path],
    artifact: &rightkit_evidence_effects::artifact::ArtifactRecord,
) -> Option<Vec<u8>> {
    if !artifact.immutable {
        return None;
    }
    // Relative artifact paths are relative to the artifact sink root: the
    // scratch artifacts dir in production; hosts that wire their own sink
    // (tests) may root it at the project instead.
    let path = Path::new(&artifact.path);
    // One byte past the declared size is enough to reject a longer file.
    let limit = artifact.bytes.saturating_add(1);
    let bytes = if path.is_absolute() {
        read_prefix(path, limit)?
    } else {
        roots
            .iter()
            .find_map(|root| read_prefix(&root.join(path), limit))?
    };
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    (bytes.len() == artifact.bytes && digest == artifact.digest).then_some(bytes)
}

pub(super) fn execute_input(
    input: &LegacyCheckInput,
    contract: &LegacyCheckSpec,
) -> LegacyCheckExecution {
    let started = now_ms();
    if input.denominator.entries.is_empty() {
        let message = "frozen selector denominator is empty";
        let gaps = vec!["denominator-empty".to_owned()];
        return terminal_execution(
            input,
            contract.command,
            TerminalOutcome {
                state: LegacyCheckProcessState::Failed,
                exit_code: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                parser_ok: false,
                error: Some(message),
            },
            empty_output(gaps.clone()),
            gaps,
            started,
        );
    }
    match contract.command {
        CommandShape::Native { operation } => {
            let output = native_operation(input, operation);
            let gaps = output.coverage_gaps.clone();
            // The analysis itself ran. A file that is too large or not text is
            // a bounded coverage limit (partial, gap named), not a broken
            // analyzer; only integrity or unimplemented-operation gaps fail.
            let hard_gap = gaps.iter().any(|gap| {
                !(gap.starts_with("source-file-byte-limit:")
                    || gap.starts_with("source-total-byte-limit:")
                    || gap.starts_with("source-invalid-utf8:"))
            });
            let state = if !hard_gap {
                LegacyCheckProcessState::Completed
            } else {
                LegacyCheckProcessState::Failed
            };
            let error = hard_gap.then_some("native source analysis was incomplete");
            terminal_execution(
                input,
                contract.command,
                TerminalOutcome {
                    state,
                    exit_code: Some(0),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                    parser_ok: true,
                    error,
                },
                output,
                gaps,
                started,
            )
        }
        command => execute_external(input, command, started),
    }
}

pub(super) fn native_operation(input: &LegacyCheckInput, operation: &str) -> LegacyCheckOutput {
    let (files, mut gaps) = read_denominator(input);
    let mut output = empty_output(Vec::new());
    output
        .details
        .insert("implementation".into(), Value::String("native-rust".into()));
    output
        .details
        .insert("operation".into(), Value::String(operation.into()));
    if files.is_empty() {
        gaps.push("denominator-unreadable".into());
    }
    match input.check.as_str() {
        "apple_platform" => native_apple(&files, &mut output),
        "decomposition" => native_decomposition(input, &files, &mut output),
        "negative_space" => native_negative_space(&files, &mut output),
        "tool_coverage" => native_tool_coverage(input, &files, &mut output),
        "react_hooks" => native_react_hooks(&files, &mut output),
        "binary_pins" => native_binary_pins(&files, &mut output),
        "dep_pinning" => native_dependency_pinning(input, &files, &mut output),
        "vendored_deps" => native_vendored(&files, &mut output),
        "tauri_capabilities" => native_tauri_capabilities(&files, &mut output),
        "contract_mirror" => native_contract_mirror(&files, &mut output),
        _ => gaps.push(format!("native-operation-unimplemented:{}", input.check)),
    }
    output.coverage_gaps.extend(gaps);
    output.coverage_gaps.sort();
    output.coverage_gaps.dedup();
    output.complete = output.coverage_gaps.is_empty();
    if !output.coverage_gaps.is_empty() {
        output.status = ProviderStatus::Partial;
    }
    output.coverage = Some(Coverage {
        denominator_digest: input.denominator.digest.clone(),
        expected: input.denominator.entries.len() as u64,
        examined: files.len() as u64,
        gaps: output.coverage_gaps.clone(),
    });
    output
}

pub(super) fn execute_external(
    input: &LegacyCheckInput,
    command: CommandShape,
    started: u64,
) -> LegacyCheckExecution {
    // Raw Command::output would bypass provider authorization, timeout/output
    // bounds and process-tree cleanup. Do not revive it as an implicit fallback.
    let (program, args) = command_parts(command);
    let gap = "external-project-tool-capability-unavailable".to_owned();
    let message = "legacy external check requires the application-owned authorized ExternalProjectTool capability";
    let mut output = empty_output(vec![gap.clone()]);
    output.degradation.push(message.into());
    output.details.insert(
        "implementation".into(),
        json!("native-external-capability-unavailable"),
    );
    output.details.insert("executable".into(), json!(program));
    output.details.insert("arguments".into(), json!(args));
    output.coverage = Some(Coverage {
        denominator_digest: input.denominator.digest.clone(),
        expected: input.denominator.entries.len() as u64,
        examined: 0,
        gaps: vec![gap.clone()],
    });
    let mut execution = terminal_execution(
        input,
        command,
        TerminalOutcome {
            state: LegacyCheckProcessState::Unauthorized,
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            parser_ok: false,
            error: Some(message),
        },
        output,
        vec![gap],
        started,
    );
    // This is refusal evidence, not a policy grant or a process receipt from a
    // tool we did not run. Preserve explicit not-started/not-attempted facts.
    if let Some(output) = execution.output.as_mut() {
        let receipt = output
            .details
            .get_mut("executionReceipt")
            .expect("terminal receipt");
        receipt["policy"] = Value::Null;
        receipt["policyId"] = json!("unresolved-external-capability");
        receipt["executable"]["digestState"] = json!("not-checked");
        receipt["executable"]["version"]["qualified"] = json!(false);
        receipt["processTree"] = json!({"started":false,"terminated":false,"hardKilled":false,"reaped":false,"detail":"process not started: external capability unavailable"});
        // stdout/stderr are already null for non-native receipts: indexing a
        // null receipt field would resurrect an artifact object with a null
        // path, which the frozen external-receipt validator rejects.
        receipt["parser"]["attempted"] = json!(false);
    }
    execution
}

/// A managed test runner that cannot be safely enrolled is a pre-start
/// capability gap, not a failed or unclean process. Keep one receipt shape for
/// refusals at both the registry boundary and disposable-copy boundary.
pub(in super::super) fn unavailable_test_refusal(
    input: &LegacyCheckInput,
    reason: &str,
    details: Value,
) -> LegacyCheckExecution {
    let gap = super::super::availability::unavailable_gap(reason);
    let mut output = empty_output(vec![gap.clone()]);
    output.coverage = Some(Coverage {
        denominator_digest: input.denominator.digest.clone(),
        expected: input.denominator.entries.len() as u64,
        examined: 0,
        gaps: vec![gap.clone()],
    });
    output.details.insert(
        super::super::availability::AVAILABILITY_DETAIL.into(),
        super::super::availability::unavailable_detail(reason),
    );
    output.details.insert(
        "testCommandResolution".into(),
        json!({"status":"unavailable","reason":reason}),
    );
    output.details.insert("disposableCopy".into(), details);
    let command = spec(&input.provider_id)
        .expect("managed test refusal uses a frozen provider contract")
        .command;
    let mut execution = terminal_execution(
        input,
        command,
        TerminalOutcome {
            state: LegacyCheckProcessState::MissingExecutable,
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            parser_ok: false,
            error: None,
        },
        output,
        vec![gap],
        now_ms(),
    );
    if let Some(receipt) = execution
        .output
        .as_mut()
        .and_then(|output| output.details.get_mut("executionReceipt"))
    {
        receipt["policy"] = Value::Null;
        receipt["executable"]["digestState"] = json!("not-checked");
        receipt["executable"]["version"]["qualified"] = json!(false);
        receipt["processTree"] = json!({
            "started":false,
            "terminated":false,
            "hardKilled":false,
            "reaped":false,
            "detail":"managed test capability unavailable; no process or copy started"
        });
        receipt["parser"]["attempted"] = json!(false);
        receipt["parser"]["succeeded"] = json!(false);
        receipt["parser"]["error"] = Value::Null;
    }
    execution
}

pub(in super::super) fn invalid_test_enrollment(
    input: &LegacyCheckInput,
    command: CommandShape,
    validation_error: &str,
) -> LegacyCheckExecution {
    let message = format!("test-enrollment-invalid:{validation_error}");
    let gap = message.clone();
    let mut output = empty_output(vec![gap.clone()]);
    output.coverage = Some(Coverage {
        denominator_digest: input.denominator.digest.clone(),
        expected: input.denominator.entries.len() as u64,
        examined: 0,
        gaps: vec![gap.clone()],
    });
    output.details.insert(
        "testCommandResolution".into(),
        json!({"status":"invalid","reason":message}),
    );
    let mut execution = terminal_execution(
        input,
        command,
        TerminalOutcome {
            state: LegacyCheckProcessState::Failed,
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            parser_ok: false,
            error: Some(&message),
        },
        output,
        vec![gap],
        now_ms(),
    );
    if let Some(receipt) = execution
        .output
        .as_mut()
        .and_then(|output| output.details.get_mut("executionReceipt"))
    {
        receipt["parser"]["attempted"] = json!(false);
        receipt["parser"]["succeeded"] = json!(false);
        receipt["processTree"] = json!({
            "started":false,
            "terminated":false,
            "hardKilled":false,
            "reaped":false,
            "detail":"invalid managed-test enrollment; no process started"
        });
    }
    execution
}

pub(super) fn managed_test_refusal(
    provider_id: &str,
    execution: &LegacyCheckExecution,
    output: &LegacyCheckOutput,
) -> bool {
    if execution.state != LegacyCheckProcessState::MissingExecutable || execution.error.is_some() {
        return false;
    }
    let Some(reason) = output
        .details
        .get("testCommandResolution")
        .filter(|resolution| {
            resolution.get("status").and_then(Value::as_str) == Some("unavailable")
        })
        .and_then(|resolution| resolution.get("reason"))
        .and_then(Value::as_str)
        .filter(|reason| reason.starts_with("managed-test-"))
    else {
        return false;
    };
    if crate::execution::validate_external_receipt_projection(
        provider_id,
        &output.details,
        output.complete,
    )
    .is_err()
    {
        return false;
    }
    let receipt = output.details.get("executionReceipt");
    let availability = output
        .details
        .get(super::super::availability::AVAILABILITY_DETAIL);
    availability
        .and_then(|detail| detail.get("state"))
        .and_then(Value::as_str)
        == Some("unavailable")
        && availability
            .and_then(|detail| detail.get("reason"))
            .and_then(Value::as_str)
            == Some(reason)
        && receipt
            .and_then(|value| value.get("kind"))
            .and_then(Value::as_str)
            == Some("external-tool-refusal-receipt")
        && receipt
            .and_then(|value| value.get("state"))
            .and_then(Value::as_str)
            == Some("missing_executable")
        && receipt
            .and_then(|value| value.get("complete"))
            .and_then(Value::as_bool)
            == Some(false)
        && receipt
            .and_then(|value| value.pointer("/processTree/started"))
            .and_then(Value::as_bool)
            == Some(false)
        && receipt
            .and_then(|value| value.pointer("/parser/attempted"))
            .and_then(Value::as_bool)
            == Some(false)
        && receipt
            .and_then(|value| value.pointer("/parser/succeeded"))
            .and_then(Value::as_bool)
            == Some(false)
        && receipt
            .and_then(|value| value.get("policy"))
            .is_some_and(Value::is_null)
        && receipt
            .and_then(|value| value.pointer("/executable/digestState"))
            .and_then(Value::as_str)
            == Some("not-checked")
        && receipt
            .and_then(|value| value.pointer("/executable/version/qualified"))
            .and_then(Value::as_bool)
            == Some(false)
        && receipt
            .and_then(|value| value.get("stdout"))
            .is_some_and(Value::is_null)
        && receipt
            .and_then(|value| value.get("stderr"))
            .is_some_and(Value::is_null)
}

/// The process facts of one terminal legacy-check execution.
pub(super) struct TerminalOutcome<'a> {
    pub(super) state: LegacyCheckProcessState,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) parser_ok: bool,
    pub(super) error: Option<&'a str>,
}

pub(super) fn terminal_execution(
    input: &LegacyCheckInput,
    command: CommandShape,
    outcome: TerminalOutcome<'_>,
    mut output: LegacyCheckOutput,
    gaps: Vec<String>,
    started: u64,
) -> LegacyCheckExecution {
    let completed = now_ms().max(started);
    let receipt_id = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            format!(
                "{}:{}:{}",
                input.provider_id, input.inventory_digest, started
            )
            .as_bytes()
        ))
    );
    let receipt = execution_receipt(input, command, &outcome, started, completed, &gaps);
    let TerminalOutcome {
        state,
        exit_code,
        stdout,
        stderr,
        error,
        ..
    } = outcome;
    output.details.insert("executionReceipt".into(), receipt);
    LegacyCheckExecution {
        state,
        exit_code,
        stdout,
        stderr,
        receipt_id: Some(receipt_id),
        output: Some(output),
        error: error.map(|message| LegacyCheckError {
            provider_id: input.provider_id.clone(),
            check: input.check.clone(),
            state,
            message: message.to_owned(),
        }),
    }
}

pub(super) fn execution_receipt(
    input: &LegacyCheckInput,
    command: CommandShape,
    outcome: &TerminalOutcome<'_>,
    started: u64,
    completed: u64,
    gaps: &[String],
) -> Value {
    let state = outcome.state;
    let exit_code = outcome.exit_code;
    let stdout = outcome.stdout.as_slice();
    let stderr = outcome.stderr.as_slice();
    let error = outcome.error;
    let parser_ok = outcome.parser_ok && error.is_none();
    let (executable, args) = command_parts(command);
    let executable_path = format!("native://legion-audit/{}", input.check);
    let requested = if executable == "native" {
        executable_path
    } else {
        executable.to_owned()
    };
    let native = matches!(command, CommandShape::Native { .. });
    json!({
        "schemaVersion": 1,
        "kind": if native { "native-legacy-check-receipt" } else { "external-tool-refusal-receipt" },
        "receiptId": format!("native-receipt:{}:{}", input.provider_id, started),
        "requestId": format!("native-request:{}:{}", input.provider_id, input.inventory_generation),
        "providerId": input.provider_id,
        "planId": input.inventory_digest,
        "policyId": "native-legacy-check-v1",
        "policy": null,
        "taskId": input.check,
        "state": state.as_str(),
        "complete": state == LegacyCheckProcessState::Completed && gaps.is_empty(),
        // The frozen external-receipt validator reads a non-null executable
        // object as a real executable identity, so an unverified external tool
        // must carry an explicit unverified signature rather than null.
        "executable": {"requestedPath":requested,"canonicalPath":Value::Null,"digest":Value::Null,"digestState":"not-applicable","signature":if native { Value::Null } else { json!("unverified") },"version":{"args":args,"output":Value::Null,"exitCode":exit_code,"qualified":false}},
        "command": {"executable":executable,"args":args,"environmentNames":[],"redactedArgumentIndexes":[],"redactedEnvironmentNames":[]},
        "cwd": input.root.to_string_lossy(),
        "environmentNames": [],
        "sandbox": {"required":false,"networkEnabled":false,"receiptId":Value::Null},
        "processTree": {"started":false,"terminated":false,"hardKilled":false,"reaped":false,"detail":if native { "in-process Rust analysis; no external process" } else { "external capability unavailable; no process started" }},
        "timing": {"startedAtMs":started,"completedAtMs":completed,"durationMs":completed-started},
        "exitCode": exit_code,
        "signal": Value::Null,
        // No process started means no captured streams: the receipt must not
        // present an artifact object whose path is null, because the frozen
        // external-receipt validator reads a non-null object as a real capture.
        "stdout": if native { json!({"path":null,"digest":format!("sha256:{}",hex::encode(Sha256::digest(stdout))),"bytes":stdout.len(),"immutable":false}) } else { Value::Null },
        "stderr": if native { json!({"path":null,"digest":format!("sha256:{}",hex::encode(Sha256::digest(stderr))),"bytes":stderr.len(),"immutable":false}) } else { Value::Null },
        "parser": {"attempted":true,"succeeded":parser_ok,"error":error},
        "gaps":gaps,
    })
}

pub(super) fn command_parts(command: CommandShape) -> (&'static str, Vec<String>) {
    match command {
        CommandShape::Native { .. } => ("native", Vec::new()),
        CommandShape::Fixed { executable, args }
        | CommandShape::Named {
            tool: executable,
            args,
        } => (
            executable,
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        ),
    }
}

pub(super) fn attach_test_command_source(
    execution: &mut LegacyCheckExecution,
    source: Option<&Value>,
) {
    let Some(source) = source else {
        return;
    };
    let Some(output) = execution.output.as_mut() else {
        return;
    };
    output
        .details
        .insert("testCommandSource".into(), source.clone());
    if let Some(receipt) = output
        .details
        .get_mut("executionReceipt")
        .and_then(Value::as_object_mut)
    {
        receipt.insert("testCommandSource".into(), source.clone());
    }
}

pub(super) fn empty_output(gaps: Vec<String>) -> LegacyCheckOutput {
    LegacyCheckOutput {
        status: if gaps.is_empty() {
            ProviderStatus::Ok
        } else {
            ProviderStatus::Partial
        },
        complete: false,
        coverage: None,
        findings: Vec::new(),
        candidates: Vec::new(),
        coverage_gaps: gaps,
        degradation: Vec::new(),
        details: BTreeMap::new(),
    }
}

pub(super) fn read_denominator(
    input: &LegacyCheckInput,
) -> (Vec<(InventoryEntry, String)>, Vec<String>) {
    let mut files = Vec::new();
    let mut gaps = Vec::new();
    const MAX_FILE_BYTES: u64 = 1_048_576;
    const MAX_TOTAL_BYTES: u64 = 33_554_432;
    let root = match std::fs::canonicalize(&input.root) {
        Ok(root) => root,
        Err(error) => return (files, vec![format!("source-root-unavailable:{error}")]),
    };
    let mut total = 0_u64;
    for entry in &input.denominator.entries {
        let read = (|| -> Result<String, String> {
            let relative = entry.path.replace('\\', "/");
            if relative.contains(':')
                || relative
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".."))
            {
                return Err("unsafe-source-path".into());
            }
            let mut path = root.clone();
            for part in relative.split('/') {
                path.push(part);
                let metadata = std::fs::symlink_metadata(&path)
                    .map_err(|error| format!("source-unavailable:{error}"))?;
                if metadata.file_type().is_symlink() {
                    return Err("source-link-not-followed".into());
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err("source-reparse-point-not-followed".into());
                    }
                }
            }
            let resolved = std::fs::canonicalize(&path)
                .map_err(|error| format!("source-unavailable:{error}"))?;
            if !resolved.starts_with(&root) {
                return Err("source-escaped-root".into());
            }
            let file = std::fs::File::open(&path)
                .map_err(|error| format!("source-unavailable:{error}"))?;
            let metadata = file
                .metadata()
                .map_err(|error| format!("source-unavailable:{error}"))?;
            if !metadata.is_file() {
                return Err("source-not-regular-file".into());
            }
            if metadata.len() > MAX_FILE_BYTES {
                return Err("source-file-byte-limit".into());
            }
            let mut bytes = Vec::new();
            file.take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("source-unavailable:{error}"))?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                return Err("source-file-byte-limit".into());
            }
            if let Some(expected) = &entry.digest {
                let actual = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
                if *expected != actual {
                    return Err("source-digest-drift".into());
                }
            }
            // Only text counts toward the source budget: binary assets
            // (images, fonts, models) are rejected here anyway, and letting
            // them consume the budget first starved real source files.
            let text = match String::from_utf8(bytes) {
                // A NUL means UTF-16 or binary bytes, never source text.
                Ok(text) if entry.source_file && text.contains('\0') => {
                    return Err(String::from("source-invalid-utf8"));
                }
                Ok(text) => text,
                Err(_) if entry.source_file => {
                    return Err(String::from("source-invalid-utf8"));
                }
                // A binary asset is accounted as examined but contributes no text and no gap.
                Err(_) => String::new(),
            };
            total = total.saturating_add(text.len() as u64);
            if total > MAX_TOTAL_BYTES {
                return Err("source-total-byte-limit".into());
            }
            Ok(text)
        })();
        match read {
            Ok(text) => files.push((entry.clone(), text)),
            Err(gap) => gaps.push(format!("{gap}:{}", entry.path)),
        }
    }
    (files, gaps)
}

pub(super) fn native_apple(files: &[(InventoryEntry, String)], output: &mut LegacyCheckOutput) {
    for (entry, text) in files {
        if contains_any(
            text,
            &["import UIKit", "import AppKit", "import SwiftUI", "@objc"],
        ) {
            push_candidate(
                output,
                "apple.platform-api",
                "medium",
                &entry.path,
                first_line(
                    text,
                    &["import UIKit", "import AppKit", "import SwiftUI", "@objc"],
                ),
                "Apple platform API usage requires platform-target confirmation.",
            );
        }
    }
}

/// Threshold resolution mirrors `decompositionReviewLoc()` in
/// `tools/audit/collect-facts.mjs`: `CORTEX_DECOMPOSITION_REVIEW_LOC` env var
/// first, then `.agent/config.json` `hygiene.decompositionReviewLoc`, else the
/// workspace default of 400. An invalid configured value is surfaced, never
/// silently dropped.
pub(super) fn decomposition_review_loc(root: &std::path::Path) -> (u64, &'static str, Vec<String>) {
    let mut ignored = Vec::new();
    let valid = |n: i64| n >= 100;
    if let Ok(raw) = std::env::var("CORTEX_DECOMPOSITION_REVIEW_LOC") {
        if !raw.is_empty() {
            match raw.parse::<i64>() {
                Ok(n) if valid(n) => return (n as u64, "blueprint-config", ignored),
                _ => ignored.push(format!(
                    "CORTEX_DECOMPOSITION_REVIEW_LOC={raw}: must be an integer >= 100"
                )),
            }
        }
    }
    let config_path = root.join(".agent").join("config.json");
    if let Some(text) = read_prefix(&config_path, REPORT_ARTIFACT_LIMIT + 1)
        .and_then(|bytes| String::from_utf8(bytes).ok())
    {
        if let Ok(config) = serde_json::from_str::<Value>(&text) {
            if let Some(configured) = config
                .get("hygiene")
                .and_then(|h| h.get("decompositionReviewLoc"))
            {
                if let Some(n) = configured.as_i64() {
                    if valid(n) {
                        return (n as u64, ".agent/config.json", ignored);
                    }
                }
                ignored.push(format!(
                    ".agent/config.json hygiene.decompositionReviewLoc={configured}: must be an integer >= 100"
                ));
            }
        }
    }
    (400, "workspace-default", ignored)
}

/// A tracked code file's role, matching `classifyFile()` in collect-facts.mjs.
/// Conservative: only clearly-test and clearly-config classify as
/// non-runtime; anything ambiguous stays `runtime`.
pub(super) fn classify_decomposition_file(path: &str) -> &'static str {
    let lower = format!("/{}", path.to_ascii_lowercase());
    let base = lower.rsplit('/').next().unwrap_or("");
    let test_dir = [
        "test",
        "tests",
        "spec",
        "specs",
        "__tests__",
        "__mocks__",
        "e2e",
        "fixture",
        "fixtures",
        "__fixtures__",
        "cypress",
        "playwright",
        ".storybook",
    ];
    if test_dir
        .iter()
        .any(|seg| lower.contains(&format!("/{seg}/")))
        || [".test.", ".spec.", ".stories.", ".bench.", ".e2e.", ".cy."]
            .iter()
            .any(|suffix| base.contains(suffix))
        || base.ends_with("_test.rs")
        || base.ends_with("_test.py")
        || base.ends_with("_test.go")
        || base.starts_with("test_") && base.ends_with(".py")
        || base == "conftest.py"
    {
        return "test";
    }
    if lower.contains("/.github/")
        || base.ends_with(".config.js")
        || base.ends_with(".config.ts")
        || base.ends_with(".config.mjs")
        || base.ends_with(".config.cjs")
        || base.ends_with(".setup.js")
        || base.ends_with(".teardown.js")
        || base == "dockerfile"
        || base == "makefile"
    {
        return "tooling";
    }
    "runtime"
}

pub(super) const DECOMPOSITION_CODE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "rs", "java", "rb", "php", "c", "cc",
    "cpp", "h", "hpp", "cs", "swift", "kt", "scala", "sh", "sql",
];

pub(super) fn is_decomposition_code_file(path: &str) -> bool {
    match path.rsplit('.').next() {
        Some(ext) => DECOMPOSITION_CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()),
        None => false,
    }
}

pub(super) fn is_generated_or_vendored(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.starts_with("vendor/")
        || p.starts_with("qwik/")
        || p.starts_with("dist/")
        || p.starts_with("src-tauri/gen/")
        || p.starts_with("src/generated/")
        || p.contains("/src/generated/")
        || p.contains("/drizzle/")
}

/// Native mirror of the `decomposition` check in collect-facts.mjs: size is a
/// deterministic REVIEW TRIGGER over the configured threshold (workspace
/// default 400 LOC), never proof that decomposition is needed, so review
/// candidates are emitted as adjudication-required candidates rather than
/// findings. Runtime/test/tooling classification and mechanical-split
/// detection (parts stitched under a `*_parts/`/`partNN` naming convention)
/// mirror the JS implementation's grouping logic.
pub(super) fn native_decomposition(
    input: &LegacyCheckInput,
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    let (threshold, threshold_source, threshold_ignored) = decomposition_review_loc(&input.root);

    let mut loc_by_file: BTreeMap<&str, u64> = BTreeMap::new();
    let mut oversized: Vec<(&str, u64, &'static str)> = Vec::new();
    for (entry, text) in files {
        if !is_decomposition_code_file(&entry.path) || is_generated_or_vendored(&entry.path) {
            continue;
        }
        let loc = text.lines().count() as u64;
        loc_by_file.insert(entry.path.as_str(), loc);
        if loc > threshold {
            oversized.push((
                entry.path.as_str(),
                loc,
                classify_decomposition_file(&entry.path),
            ));
        }
    }
    oversized.sort_by_key(|a| std::cmp::Reverse(a.1));

    // Mechanical-split detection: group `*_parts/`-dir or `partNN.<ext>`-named
    // files by containing directory and reconstruct the logical-unit LOC.
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (entry, _text) in files {
        if !is_decomposition_code_file(&entry.path) || is_generated_or_vendored(&entry.path) {
            continue;
        }
        let segs: Vec<&str> = entry.path.split(['\\', '/']).collect();
        if segs.len() < 2 {
            continue;
        }
        let base = segs[segs.len() - 1];
        let parent = segs[segs.len() - 2];
        let parent_lower = parent.to_ascii_lowercase();
        let is_parts_dir = parent_lower == "parts" || parent_lower.ends_with("_parts");
        let is_part_file = {
            let name = base.to_ascii_lowercase();
            name.starts_with("part")
                && name
                    .trim_start_matches("part")
                    .trim_start_matches(['.', '_', '-'])
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
        };
        if !is_parts_dir && !is_part_file {
            continue;
        }
        let dir = segs[..segs.len() - 1].join("/");
        groups.entry(dir).or_default().push(entry.path.as_str());
    }
    let mut mechanical_splits: Vec<(String, usize, u64, &'static str)> = Vec::new();
    for (dir, gfiles) in &groups {
        if gfiles.len() < 2 {
            continue;
        }
        let logical_loc: u64 = gfiles
            .iter()
            .map(|f| loc_by_file.get(f).copied().unwrap_or(0))
            .sum();
        if logical_loc <= threshold {
            continue;
        }
        let classes: Vec<&'static str> = gfiles
            .iter()
            .map(|f| classify_decomposition_file(f))
            .collect();
        let class = if classes.contains(&"runtime") {
            "runtime"
        } else if classes.contains(&"test") {
            "test"
        } else {
            "tooling"
        };
        mechanical_splits.push((dir.clone(), gfiles.len(), logical_loc, class));
    }
    mechanical_splits.sort_by_key(|a| std::cmp::Reverse(a.2));

    let runtime_count = oversized.iter().filter(|(_, _, c)| *c == "runtime").count()
        + mechanical_splits
            .iter()
            .filter(|(_, _, _, c)| *c == "runtime")
            .count();
    let test_count = oversized.iter().filter(|(_, _, c)| *c == "test").count()
        + mechanical_splits
            .iter()
            .filter(|(_, _, _, c)| *c == "test")
            .count();
    let tooling_count = oversized.iter().filter(|(_, _, c)| *c == "tooling").count()
        + mechanical_splits
            .iter()
            .filter(|(_, _, _, c)| *c == "tooling")
            .count();

    for (path, loc, class) in &oversized {
        push_candidate(
            output,
            "architecture.decomposition-review-trigger",
            if *class == "runtime" { "medium" } else { "low" },
            path,
            1,
            &format!(
                "{loc} LOC exceeds the {threshold} LOC review trigger ({class}); inspect responsibilities, state, callers, dependencies, and tests before treating this as decomposition debt."
            ),
        );
    }
    for (dir, parts, logical_loc, class) in &mechanical_splits {
        push_candidate(
            output,
            "architecture.decomposition-mechanical-split",
            if *class == "runtime" { "medium" } else { "low" },
            dir,
            1,
            &format!(
                "{parts} part files under {dir} reconstruct to {logical_loc} logical LOC ({class}), above the {threshold} LOC review trigger — possible mechanical split evading per-file review."
            ),
        );
    }

    output
        .details
        .insert("threshold".into(), Value::from(threshold));
    output.details.insert(
        "thresholdKind".into(),
        Value::String("review-trigger".into()),
    );
    output.details.insert(
        "thresholdSource".into(),
        Value::String(threshold_source.into()),
    );
    if !threshold_ignored.is_empty() {
        output.details.insert(
            "thresholdIgnored".into(),
            Value::Array(threshold_ignored.into_iter().map(Value::String).collect()),
        );
    }
    output.details.insert(
        "byClass".into(),
        json!({"runtime": runtime_count, "test": test_count, "tooling": tooling_count}),
    );
    output
        .details
        .insert("runtimeReviewCandidates".into(), Value::from(runtime_count));
}

pub(super) fn native_negative_space(
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    for (entry, text) in files {
        if text.trim().is_empty() {
            push_finding(
                output,
                "quality.empty-source-file",
                "warning",
                &entry.path,
                1,
                "denominator contains an empty source file",
            );
        }
    }
}

pub(super) fn native_tool_coverage(
    _input: &LegacyCheckInput,
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    let paths = files
        .iter()
        .map(|(entry, _)| entry.path.clone())
        .collect::<Vec<_>>();
    let manifests = paths.iter().filter(|path| is_manifest(path)).count();
    output.details.insert("toolCoverage".into(), json!({"files":paths,"manifestCount":manifests,"sourceCount":files.iter().filter(|(entry, _)| entry.source_file).count()}));
}

pub(super) fn native_react_hooks(
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    for (entry, text) in files {
        if contains_any(text, &["import React", "from 'react'", "from \"react\""]) {
            for hook in [
                "useState(",
                "useEffect(",
                "useMemo(",
                "useCallback(",
                "useContext(",
            ] {
                for offset in occurrences(text, hook) {
                    let prefix = &text[..offset];
                    if prefix
                        .rfind("if (")
                        .is_some_and(|index| index > prefix.rfind('}').unwrap_or(0))
                    {
                        push_finding(
                            output,
                            "react.hooks.conditional-call",
                            "warning",
                            &entry.path,
                            line_at(text, offset),
                            "React hook appears in a conditional block",
                        );
                    }
                }
            }
        }
    }
}

/// Shell/PowerShell download syntax is evidence; a URL by itself is not.
pub(super) fn download_asset(command: &str) -> Option<String> {
    static OUTPUT_PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    let output = OUTPUT_PATTERN.get_or_init(|| {
        regex::Regex::new(
            r#"(?:^|\s)(?:-o|-O|--output|--output-document|-OutFile)(?:=|\s+)['"]?([^\s'";|]+)"#,
        )
        .expect("download output pattern is valid")
    });
    output
        .captures(command)
        .map(|capture| capture[1].to_owned())
        .filter(|asset| !asset.starts_with("https://") && !asset.starts_with("http://"))
        .or_else(|| {
            // wget defaults to the URL basename; curl does so only with -O.
            if !command.contains("wget")
                && !command
                    .split_whitespace()
                    .any(|arg| arg == "-O" || arg == "--remote-name")
            {
                return None;
            }
            let url = command
                .split_whitespace()
                .find(|arg| arg.starts_with("https://") || arg.starts_with("http://"))?;
            let name = url
                .trim_matches(['\'', '"'])
                .split('?')
                .next()?
                .rsplit('/')
                .next()?;
            (!name.is_empty()).then(|| name.to_owned())
        })
}

pub(super) fn executable_download(command: &str, following: &str) -> Option<Option<String>> {
    static DOWNLOADER_PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    static PIPED_PATTERN: OnceLock<regex::Regex> = OnceLock::new();

    let trimmed = command.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let downloader = DOWNLOADER_PATTERN.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:^|[;&|]|\brun:)\s*(?:sudo\s+)?(?:curl|wget|Invoke-WebRequest|iwr)\b",
        )
        .expect("downloader pattern is valid")
    });
    if !downloader.is_match(command) || !contains_any(command, &["https://", "http://"]) {
        return None;
    }
    let piped = PIPED_PATTERN
        .get_or_init(|| {
            regex::Regex::new(
                r"(?i)\|\s*(?:sudo\s+)?(?:sh|bash|zsh|pwsh|powershell|iex|Invoke-Expression)\b",
            )
            .expect("piped execution pattern is valid")
        })
        .is_match(command);
    let asset = download_asset(command);
    if piped {
        return Some(asset);
    }
    let asset = asset?;
    let basename = asset.rsplit('/').next().unwrap_or(&asset);
    // Require the downloaded path in the executable/install sink itself.
    let quoted = regex::escape(&asset);
    let base = regex::escape(basename);
    let combined = format!("{command}\n{following}");
    let sink = regex::Regex::new(&format!(r#"(?im)(?:^|[;\n&])\s*(?:sudo\s+)?(?:(?:sh|bash|zsh|pwsh|powershell|msiexec|installer|dpkg|rpm)\b[^\n;]*['"]?{quoted}(?:['"\s;]|$)|(?:\./|&\s*['"]?){base}(?:['"\s;]|$))"#)).ok()?;
    let installation = regex::Regex::new(&format!(
        r#"(?im)\b(?:install|chmod)\s+[^\n;]*['"]?{quoted}(?:['"\s;]|$)"#
    ))
    .ok()?;
    (sink.is_match(&combined) || installation.is_match(&combined)).then_some(Some(asset))
}

pub(super) fn bound_integrity(
    asset: Option<&str>,
    command: &str,
    following: &str,
    preceding: &str,
) -> bool {
    let Some(asset) = asset else {
        return false;
    }; // A pipe executes before later verification.
       // A literal immutable checksum must name this exact downloaded asset.
       // Mentions of integrity, an unrelated SHA, or a URL's @ do not bind it.
    let asset = regex::escape(asset);
    let checksum = regex::Regex::new(&format!(
        r#"(?im)^\s*(?:echo|printf)\s+['"][0-9a-f]{{64}}[ \t]+\*?{asset}['"][^\n]*\|\s*(?:sha256sum\s+(?:-c|--check)|shasum\s+-a\s+256\s+-c)\b"#
    ));
    let Ok(checksum) = checksum else {
        return false;
    };
    let all = format!("{command}\n{following}");
    let Some(verification) = checksum.find(&all) else {
        return false;
    };
    let verification_tail = all[verification.end()..]
        .split('\n')
        .next()
        .unwrap_or_default();
    let failure_exits = regex::Regex::new(r"^\s*(?:-\s*)?\|\|\s*(?:exit|return)\b")
        .is_ok_and(|pattern| pattern.is_match(verification_tail));
    let errexit = preceding
        .lines()
        .rev()
        .find_map(|line| {
            let line = line.trim();
            if line.starts_with("set +e") {
                Some(false)
            } else if line.starts_with("set -")
                && line
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|flags| flags.contains('e'))
            {
                Some(true)
            } else {
                None
            }
        })
        .unwrap_or(false)
        && !verification_tail.contains("||");
    // Verification after execution offers no protection. Fail closed where
    // ordering cannot establish a bound integrity check before the sink.
    let execution = regex::Regex::new(&format!(r#"(?im)(?:^|[;\n&])\s*(?:sudo\s+)?(?:sh|bash|zsh|pwsh|powershell|msiexec|installer|dpkg|rpm|install|chmod)\b[^\n;]*{asset}(?:['"\s;]|$)|(?:^|[;\n&])\s*\./{asset}(?:['"\s;]|$)"#)).ok();
    execution
        .and_then(|pattern| pattern.find(&all))
        .is_some_and(|sink| {
            if verification.end() > sink.start() {
                return false;
            }
            let bound_chain = regex::Regex::new(r"^\s*(?:-\s*)?&&\s*$")
                .is_ok_and(|pattern| pattern.is_match(&all[verification.end()..sink.start()]));
            failure_exits || errexit || bound_chain
        })
}

pub(super) fn native_binary_pins(
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    for (entry, text) in files {
        let lines = text.lines().collect::<Vec<_>>();
        for (index, command) in lines.iter().enumerate() {
            let following = lines
                .iter()
                .skip(index + 1)
                .take(20)
                .copied()
                .collect::<Vec<_>>()
                .join("\n");
            let Some(asset) = executable_download(command, &following) else {
                continue;
            };
            let preceding = lines[..index].join("\n");
            if !bound_integrity(asset.as_deref(), command, &following, &preceding) {
                push_candidate(output, "security.binary-unpinned", "high", &entry.path, index + 1,
                    "Executable download reaches an install or execution sink without a bound immutable digest.");
                if let Some(candidate) = output.candidates.last_mut() {
                    candidate["applicability"] = json!({"status":"applicable","sink":"executable-download","asset":asset,"integrity":"unbound-or-unknown"});
                }
            }
        }
    }
}

pub(super) fn native_dependency_pinning(
    input: &LegacyCheckInput,
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    let paths = input
        .denominator
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<BTreeSet<_>>();
    for (entry, text) in files {
        let lockfiles: &[&str] = match entry.path.rsplit('/').next() {
            Some("package.json") => &["package-lock.json", "pnpm-lock.yaml", "yarn.lock"],
            Some("Cargo.toml") => &["Cargo.lock"],
            _ => continue,
        };
        let mut directory = entry.path.rsplit_once('/').map_or("", |(parent, _)| parent);
        // Only sibling or ancestor locks in the frozen scope can cover a manifest.
        let has_lockfile = loop {
            if lockfiles.iter().any(|name| {
                let lock = if directory.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{directory}/{name}")
                };
                paths.contains(lock.as_str())
            }) {
                break true;
            }
            if directory.is_empty() {
                break false;
            }
            directory = directory.rsplit_once('/').map_or("", |(parent, _)| parent);
        };
        if !has_lockfile {
            push_candidate(
                output,
                "security.dependency-unpinned",
                "medium",
                &entry.path,
                first_nonempty_line(text),
                "manifest has no corresponding lockfile in the frozen repository",
            );
        }
    }
}

pub(super) fn native_vendored(files: &[(InventoryEntry, String)], output: &mut LegacyCheckOutput) {
    for (entry, _text) in files {
        if entry.path.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "vendor" | "vendored" | "third_party" | "third-party"
            )
        }) {
            push_candidate(
                output,
                "security.vendored-manifest",
                "low",
                &entry.path,
                1,
                "vendored dependency material is present in the frozen scope",
            );
        }
    }
}

pub(super) fn native_tauri_capabilities(
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    let mut has_config = false;
    let mut frontend = BTreeSet::new();
    let mut backend = BTreeSet::new();
    for (entry, text) in files {
        if entry.path.ends_with("tauri.conf.json")
            || entry.path.ends_with("tauri.conf.json5")
            || entry.path.ends_with("Tauri.toml")
        {
            has_config = true;
        }
        if contains_any(
            text,
            &[
                "shell:allow-execute",
                "shell:allow-spawn",
                "fs:allow-write",
                "fs:allow-remove",
            ],
        ) && !contains_any(text, &["windows", "webviews", "platforms"])
        {
            push_candidate(
                output,
                "tauri.broad-capability",
                "medium",
                &entry.path,
                1,
                "powerful Tauri capability is not visibly platform or window scoped",
            );
        }
        for command in quoted_invocations(text, "invoke(") {
            frontend.insert(command);
        }
        for command in annotated_rust_functions(text) {
            backend.insert(command);
        }
    }
    if !has_config {
        push_candidate(
            output,
            "tauri.config-missing",
            "high",
            "src-tauri",
            1,
            "Tauri source is present but no supported configuration file is visible",
        );
    }
    for command in frontend.difference(&backend) {
        push_candidate(
            output,
            "tauri.unregistered-command",
            "high",
            "src-tauri",
            1,
            &format!("frontend invokes {command} without a matching Tauri command"),
        );
    }
}

pub(super) fn native_contract_mirror(
    files: &[(InventoryEntry, String)],
    output: &mut LegacyCheckOutput,
) {
    let mut frontend = BTreeSet::new();
    let mut backend = BTreeSet::new();
    for (entry, text) in files {
        for command in quoted_invocations(text, "invoke(") {
            frontend.insert(command);
        }
        for command in annotated_rust_functions(text) {
            backend.insert(command);
        }
        if entry.path.ends_with("tauri.conf.json") && text.contains("allow-all") {
            push_candidate(
                output,
                "tauri.contract-broad-permission",
                "medium",
                &entry.path,
                1,
                "Tauri configuration contains a broad permission marker",
            );
        }
    }
    for command in frontend.difference(&backend) {
        push_candidate(
            output,
            "tauri.contract-missing",
            "high",
            "src-tauri",
            1,
            &format!("frontend contract has no backend command: {command}"),
        );
    }
}
