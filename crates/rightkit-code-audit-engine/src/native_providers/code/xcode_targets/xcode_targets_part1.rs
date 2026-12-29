use super::*;

/// Link an A03-verified record (and its retained summary artifact) to one
/// obligation. Returns gaps; empty iff the evidence exactly covers it.
pub fn link_evidence(
    obligation: &XcodeObligation,
    expected: &ExpectedEvidence,
    record: &ImportedEvidenceRecord,
    raw_artifacts: &BTreeMap<String, Vec<u8>>,
    now_rfc3339_utc: &str,
) -> Vec<Gap> {
    let mut gaps = Vec::new();
    if record.target.starts_with("swiftpm:") || record.target.starts_with("spm:") {
        gaps.push(gap(
            "swiftpm-evidence-cannot-discharge-xcode-scheme",
            format!(
                "evidence target `{}` is SwiftPM; scheme `{}` unmet",
                record.target, obligation.scheme
            ),
        ));
    }
    if !record.authenticated {
        gaps.push(gap(
            "evidence-unauthenticated",
            "imported evidence is not authenticated",
        ));
    }
    if record.target != expected.target {
        gaps.push(gap(
            "evidence-target-mismatch",
            format!(
                "evidence `{}` != obligation `{}`",
                record.target, expected.target
            ),
        ));
    }
    if record.variant != expected.variant {
        gaps.push(gap(
            "evidence-variant-mismatch",
            format!(
                "evidence variant `{}` != planned `{}` (configuration, destination, SDK, test plan)",
                record.variant.as_deref().unwrap_or("<none>"),
                expected.variant.as_deref().unwrap_or("<none>")
            ),
        ));
    }
    if record.kind != expected.kind {
        gaps.push(gap(
            "evidence-kind-mismatch",
            format!("{:?} != {:?}", record.kind, expected.kind),
        ));
    }
    if record.toolchain != expected.toolchain {
        gaps.push(gap(
            "evidence-toolchain-mismatch",
            "toolchain/SDK label differs from plan",
        ));
    }
    if record.outcome != EvidenceOutcome::Passed {
        gaps.push(gap(
            "evidence-outcome-not-passed",
            format!("outcome {:?}", record.outcome),
        ));
    }
    if !record.missing_scope.is_empty() {
        gaps.push(gap(
            "evidence-scope-incomplete",
            record.missing_scope.join(", "),
        ));
    }
    if !is_rfc3339_utc_second(&record.fresh_until) || !is_rfc3339_utc_second(now_rfc3339_utc) {
        gaps.push(gap(
            "invalid-freshness-timestamp",
            format!("fresh until {}", record.fresh_until),
        ));
    } else if record.fresh_until.as_str() <= now_rfc3339_utc {
        gaps.push(gap(
            "evidence-stale",
            format!("fresh until {}", record.fresh_until),
        ));
    }
    let xcresult = record.artifacts.iter().find(|a| a.role == ROLE_XCRESULT);
    if xcresult.is_none() {
        gaps.push(gap(
            "xcresult-artifact-missing",
            "no retained artifact with role `xcresult`",
        ));
    }
    if expected.kind == ImportKind::Test {
        let summary = record
            .artifacts
            .iter()
            .find(|a| a.role == ROLE_TEST_SUMMARY);
        match summary.and_then(|a| raw_artifacts.get(&a.path).map(|bytes| (a, bytes))) {
            None => gaps.push(gap(
                "xcresult-summary-missing",
                "tests are not linked: retained test summary artifact absent",
            )),
            Some((artifact, bytes)) => {
                if sha256_bytes(bytes) != artifact.digest {
                    gaps.push(gap(
                        "xcresult-summary-digest-mismatch",
                        artifact.path.clone(),
                    ));
                }
                match parse_xcresult_summary(bytes) {
                    Err(error) => gaps.push(gap("xcresult-summary-unparseable", error)),
                    Ok(summary) => {
                        if summary.total_tests == 0 {
                            gaps.push(gap("no-tests-executed", "xcresult reports zero tests"));
                        }
                        if summary.failed_tests > 0
                            || !summary.result.eq_ignore_ascii_case("passed")
                        {
                            gaps.push(gap(
                                "xcresult-not-passed",
                                format!(
                                    "result {} ({} failed)",
                                    summary.result, summary.failed_tests
                                ),
                            ));
                        }
                        let platform = expected_xcresult_platform(&obligation.destination);
                        if summary.devices.is_empty()
                            || summary.devices.iter().any(|(p, _, _)| p != platform)
                        {
                            gaps.push(gap(
                                "wrong-destination-evidence",
                                format!(
                                    "xcresult devices {:?} do not match `{platform}`",
                                    summary.devices
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
    gaps.sort();
    gaps.dedup();
    gaps
}

// ---------------------------------------------------------------------------
// Apple bridge seam (execution is never performed here)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppleOperation {
    Build,
    Test,
}

/// Archive, export, notarize, upload, install and provisioning are not
/// representable: the only signing posture is `Disabled`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeSigningPosture {
    Disabled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleOperationRequest {
    pub operation: AppleOperation,
    pub container: String,
    pub scheme: String,
    pub configuration: String,
    pub destination: DestinationSpec,
    pub test_plan: Option<String>,
    pub code_signing: CodeSigningPosture,
    /// `evidence_target` / `evidence_variant` the result must carry.
    pub expected_target: String,
    pub expected_variant: String,
}

/// Evidence basis recorded when the host itself ran the operation through the
/// owner-admitted contained runtime (not an imported attestation).
pub const EVIDENCE_BASIS_HOST_EXECUTED: &str = "host-executed";

/// Evidence basis for A03-verified imports.
pub const EVIDENCE_BASIS_IMPORTED: &str = "imported-attestation";

/// One owner-admitted process run, as recorded from the owner's execution
/// receipt (never from the tool's own claims).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerRunRef {
    pub receipt_id: String,
    pub request_id: String,
    pub executable: String,
    /// Digest of the executable bytes as the executor verified them against
    /// the host-policy pin.
    pub executable_digest: String,
    pub argv_digest: String,
    /// Debug name of the executor `ExecutionState`; only `Completed` counts.
    pub state: String,
    pub exit_code: Option<i32>,
    pub stdout_digest: Option<String>,
    pub stderr_digest: Option<String>,
    pub sandbox_id: Option<String>,
    pub started_at_ms: u64,
    pub completed_at_ms: u64,
    pub tree_reaped: bool,
}

/// Self-attested host execution receipt. Its digest binds the evidence to the
/// owner receipts of the runs that produced it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostExecutionReceipt {
    pub schema_version: u32,
    /// Always [`EVIDENCE_BASIS_HOST_EXECUTED`].
    pub basis: String,
    pub owner_id: String,
    pub plan_id: String,
    pub operation: AppleOperation,
    pub target: String,
    pub variant: String,
    /// `<pinned xcode version>/<sdk><os>`.
    pub toolchain: String,
    pub output_root: String,
    /// Exact `xcodebuild` arguments that ran.
    pub args: Vec<String>,
    pub build_run: OwnerRunRef,
    pub summary_run: Option<OwnerRunRef>,
    pub artifacts: Vec<ArtifactBinding>,
    pub outcome: EvidenceOutcome,
}

impl HostExecutionReceipt {
    pub fn digest(&self) -> Result<String, AuditError> {
        crate::integrity::digest(self)
    }
}

/// Evidence the host produced by running the operation itself.
#[derive(Clone, Debug)]
pub struct HostExecutedEvidence {
    pub receipt: HostExecutionReceipt,
    /// `receipt.digest()`; recomputed and compared at discharge.
    pub receipt_digest: String,
    pub raw_artifacts: BTreeMap<String, Vec<u8>>,
}

/// Result returned by a bridge. `Imported` is the authenticated envelope that
/// A03 verifies; `HostExecuted` is host-run evidence bound to an owner receipt.
#[derive(Clone, Debug)]
pub enum AppleBridgeResult {
    Imported {
        envelope: ArtifactEvidenceEnvelope,
        raw_artifacts: BTreeMap<String, Vec<u8>>,
        attestation: Vec<u8>,
    },
    HostExecuted(HostExecutedEvidence),
}

/// Root implements this over the existing Apple host operations
/// (`project.build` / `project.test` behind PolicyAuthorizer/ExternalProjectTool).
pub trait AppleTargetBridge {
    fn bridge_id(&self) -> &str;
    fn execute(&self, request: &AppleOperationRequest) -> Result<AppleBridgeResult, Gap>;
    /// `(xcodebuild policy version, xcodebuild policy digest)` when backed by a
    /// host policy pin; used to derive the evidence context on the host.
    fn host_binding(&self) -> Option<(String, String)> {
        None
    }
}

pub struct UnconfiguredAppleBridge;

impl AppleTargetBridge for UnconfiguredAppleBridge {
    fn bridge_id(&self) -> &str {
        "unconfigured"
    }

    fn execute(&self, _request: &AppleOperationRequest) -> Result<AppleBridgeResult, Gap> {
        Err(gap(
            "apple-bridge-unconfigured",
            "no admitted Apple host adapter; xcodebuild was not run and the obligation stays unmet",
        ))
    }
}

pub fn request_for(
    obligation: &XcodeObligation,
    operation: AppleOperation,
) -> AppleOperationRequest {
    AppleOperationRequest {
        operation,
        container: obligation.container.clone(),
        scheme: obligation.scheme.clone(),
        configuration: obligation.configuration.clone(),
        destination: obligation.destination.clone(),
        test_plan: obligation.test_plan.clone(),
        code_signing: CodeSigningPosture::Disabled,
        expected_target: obligation.evidence_target(),
        expected_variant: obligation.evidence_variant(),
    }
}

pub const ADAPTER_ID_TEST: &str = "apple.project.test";

pub const ADAPTER_ID_BUILD: &str = "apple.project.build";

pub(super) const ARGV_RESULT_BUNDLE: &str = "$RESULT_BUNDLE";

pub(super) const ARGV_DERIVED_DATA: &str = "$DERIVED_DATA";

/// Toolchain label bound into evidence: `<policy xcodebuild version>/<sdk><os>`.
pub fn toolchain_label(xcodebuild_version: &str, destination: &DestinationSpec) -> String {
    format!(
        "{xcodebuild_version}/{}{}",
        destination.sdk,
        destination.os.as_deref().unwrap_or("")
    )
}

/// Digest of the canonical command for `request`: the exact xcodebuild argv
/// with the container kept repository-relative and the two run-specific output
/// paths replaced by fixed placeholders, so it is stable across runs.
pub fn canonical_command_digest(request: &AppleOperationRequest) -> Result<String, Gap> {
    let argv = xcodebuild_argv(
        request,
        Path::new(&request.container),
        Path::new(ARGV_RESULT_BUNDLE),
        Path::new(ARGV_DERIVED_DATA),
    )?;
    crate::integrity::digest(&argv)
        .map_err(|error| gap("command-digest-unavailable", error.to_string()))
}

/// The same canonical digest computed from an argv that actually ran.
/// Absolute container / output paths are normalised to the canonical form.
pub fn executed_command_digest(request: &AppleOperationRequest, argv: &[String]) -> Option<String> {
    let mut normalised = Vec::with_capacity(argv.len());
    let mut index = 0;
    while index < argv.len() {
        let arg = &argv[index];
        normalised.push(arg.clone());
        index += 1;
        let replacement = match arg.as_str() {
            "-project" | "-workspace" => Some(request.container.clone()),
            "-resultBundlePath" => Some(ARGV_RESULT_BUNDLE.to_string()),
            "-derivedDataPath" => Some(ARGV_DERIVED_DATA.to_string()),
            _ => None,
        };
        if let Some(replacement) = replacement {
            argv.get(index)?;
            normalised.push(replacement);
            index += 1;
        }
    }
    crate::integrity::digest(&normalised).ok()
}

/// Host-owned binding facts the evidence context is derived from. Nothing in
/// it comes from repository input: repositories from the frozen inventory,
/// the xcodebuild version/digest from the host policy pin.
#[derive(Clone, Debug)]
pub struct HostEvidenceBinding {
    pub repositories: Vec<RepositoryBinding>,
    pub xcodebuild_version: String,
    pub xcodebuild_digest: String,
}

/// Deterministic expected-evidence context for one obligation, derived on the
/// host. Always `Test` (xcodebuild test builds first; a scheme with no tests
/// cannot satisfy it), replay denied.
pub fn host_expected_context(
    obligation: &XcodeObligation,
    coverage: &StaticCoverage,
    binding: &HostEvidenceBinding,
) -> Result<ExpectedContext, Gap> {
    let request = request_for(obligation, AppleOperation::Test);
    let mut scope = coverage.targets.clone();
    scope.sort();
    scope.dedup();
    if scope.is_empty() {
        return Err(gap("xcode-required-scope-empty", obligation.scheme.clone()));
    }
    Ok(ExpectedContext {
        kind: ImportKind::Test,
        repositories: binding.repositories.clone(),
        toolchain: toolchain_label(&binding.xcodebuild_version, &obligation.destination),
        command: CommandBinding {
            adapter_id: ADAPTER_ID_TEST.into(),
            command_digest: canonical_command_digest(&request)?,
            executable_digest: Some(binding.xcodebuild_digest.clone()),
        },
        required_scope: scope,
        replay_policy: ReplayPolicy::Deny,
        upstream_runtime: None,
    })
}

/// `-destination` value for an obligation. Only the two supported simulator /
/// host destinations are representable; free-form values are refused so a
/// destination cannot smuggle extra specifier keys.
pub fn destination_string(destination: &DestinationSpec) -> Result<String, Gap> {
    let clean = |value: &str| {
        !value.is_empty()
            && value.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')')
            })
    };
    if !destination.supported() {
        return Err(gap(
            "destination-unsupported",
            format!("{} / {}", destination.platform, destination.sdk),
        ));
    }
    match destination.sdk.as_str() {
        "macosx" => Ok("platform=macOS".into()),
        _ => {
            let name = destination
                .name
                .as_deref()
                .filter(|n| clean(n))
                .ok_or_else(|| gap("destination-name-invalid", "simulator name required"))?;
            let mut out = format!("platform=iOS Simulator,name={name}");
            if let Some(os) = &destination.os {
                if !clean(os) {
                    return Err(gap("destination-os-invalid", os.clone()));
                }
                out.push_str(&format!(",OS={os}"));
            }
            Ok(out)
        }
    }
}

pub(super) fn operation_word(operation: AppleOperation) -> &'static str {
    match operation {
        AppleOperation::Build => "build",
        AppleOperation::Test => "test",
    }
}

/// The only `xcodebuild` argv this module builds: one `build`/`test` action,
/// signing disabled, destination exactly from the obligation, and result
/// bundle / derived data under the caller's owner output root.
pub fn xcodebuild_argv(
    request: &AppleOperationRequest,
    container: &Path,
    result_bundle: &Path,
    derived_data: &Path,
) -> Result<Vec<String>, Gap> {
    let mut argv = vec![operation_word(request.operation).to_string()];
    let flag = if request.container.ends_with(".xcworkspace") {
        "-workspace"
    } else if request.container.ends_with(".xcodeproj") {
        "-project"
    } else {
        return Err(gap("container-kind-unsupported", request.container.clone()));
    };
    let text = |p: &Path| p.to_string_lossy().into_owned();
    argv.extend([flag.into(), text(container)]);
    argv.extend(["-scheme".into(), request.scheme.clone()]);
    argv.extend(["-configuration".into(), request.configuration.clone()]);
    argv.extend([
        "-destination".into(),
        destination_string(&request.destination)?,
    ]);
    if let Some(plan) = &request.test_plan {
        argv.extend(["-testPlan".into(), plan.clone()]);
    }
    argv.extend(["-resultBundlePath".into(), text(result_bundle)]);
    argv.extend(["-derivedDataPath".into(), text(derived_data)]);
    argv.push("CODE_SIGNING_ALLOWED=NO".into());
    argv.push("CODE_SIGN_IDENTITY=".into());
    Ok(argv)
}

/// Refuse any argv that is not exactly a signing-disabled `build`/`test` of
/// the requested scheme/configuration/destination with outputs inside
/// `output_root`. Used by the bridge before launch and again at discharge.
pub fn validate_xcodebuild_argv(
    request: &AppleOperationRequest,
    argv: &[String],
    output_root: &Path,
) -> Result<(), Gap> {
    let refuse = |code: &str, detail: String| Err(gap(code, detail));
    if request.code_signing != CodeSigningPosture::Disabled {
        return refuse("signing-enabled", "request does not disable signing".into());
    }
    let want_dest = destination_string(&request.destination)?;
    let mut action: Option<String> = None;
    let mut container: Option<(String, Option<String>)> = None;
    let mut scheme: Option<String> = None;
    let mut configuration: Option<String> = None;
    let mut destination: Option<Option<String>> = None;
    let mut plan: Option<String> = None;
    let mut bundle: Option<String> = None;
    let mut derived: Option<String> = None;
    let (mut signing_allowed, mut identity) = (false, false);
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        index += 1;
        let mut value = || -> Option<String> {
            let next = argv.get(index).cloned();
            index += 1;
            next
        };
        match arg {
            "build" | "test" => {
                if action.replace(arg.to_string()).is_some() {
                    return refuse("xcodebuild-multiple-actions", arg.into());
                }
            }
            "-project" | "-workspace" => {
                if container.replace((arg.to_string(), value())).is_some() {
                    return refuse("xcodebuild-duplicate-argument", arg.into());
                }
            }
            "-scheme" => scheme = value(),
            "-configuration" => configuration = value(),
            "-destination" => {
                if destination.replace(value()).is_some() {
                    return refuse("xcodebuild-duplicate-argument", arg.into());
                }
            }
            "-testPlan" => plan = value(),
            "-resultBundlePath" => bundle = value(),
            "-derivedDataPath" => derived = value(),
            "CODE_SIGNING_ALLOWED=NO" => signing_allowed = true,
            "CODE_SIGN_IDENTITY=" => identity = true,
            other if other.starts_with("CODE_SIGN") || other.contains("PROVISIONING") => {
                return refuse("signing-enabled", other.into());
            }
            other => {
                return refuse(
                    "xcodebuild-argument-not-allowed",
                    format!("`{other}` (only build/test with signing disabled)"),
                );
            }
        }
    }
    if action.as_deref() != Some(operation_word(request.operation)) {
        return refuse(
            "xcodebuild-action-mismatch",
            format!("{action:?} != {}", operation_word(request.operation)),
        );
    }
    if !(signing_allowed && identity) {
        return refuse(
            "signing-not-disabled",
            "CODE_SIGNING_ALLOWED=NO and CODE_SIGN_IDENTITY= are required".into(),
        );
    }
    match destination {
        Some(Some(got)) if got == want_dest => {}
        got => return refuse("destination-mismatch", format!("{got:?} != `{want_dest}`")),
    }
    let kind_ok = match &container {
        Some((flag, Some(path))) => {
            path.ends_with(&request.container)
                && ((flag == "-workspace") == request.container.ends_with(".xcworkspace"))
        }
        _ => false,
    };
    if !kind_ok {
        return refuse("container-mismatch", request.container.clone());
    }
    if scheme.as_deref() != Some(request.scheme.as_str())
        || configuration.as_deref() != Some(request.configuration.as_str())
        || plan != request.test_plan
    {
        return refuse(
            "xcodebuild-binding-mismatch",
            "scheme, configuration or test plan differ from the obligation".into(),
        );
    }
    for (name, path) in [("resultBundlePath", bundle), ("derivedDataPath", derived)] {
        let inside = path.as_deref().is_some_and(|p| {
            let p = Path::new(p);
            p.is_absolute()
                && p.starts_with(output_root)
                && !p
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
        });
        if !inside {
            return refuse("output-outside-owner-root", name.into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObligationOutcome {
    pub id: String,
    /// `unmet` or `satisfied`. There is no clean status.
    pub status: String,
    pub gaps: Vec<Gap>,
    pub evidence_id: Option<String>,
    pub newly_executed: bool,
    /// `host-executed` or `imported-attestation` when satisfied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_basis: Option<String>,
    /// Owner execution receipt digest for host-executed evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_receipt_digest: Option<String>,
}

pub(super) fn unmet(obligation: &XcodeObligation, gaps: Vec<Gap>) -> ObligationOutcome {
    ObligationOutcome {
        id: obligation.id.clone(),
        status: "unmet".into(),
        gaps,
        evidence_id: None,
        newly_executed: false,
        evidence_basis: None,
        owner_receipt_digest: None,
    }
}

/// Resolve one obligation through the bridge. Execution failure, verifier
/// absence, mismatch or any static gap leaves it `unmet`.
#[allow(clippy::too_many_arguments)]
pub fn discharge_via_bridge(
    bridge: &dyn AppleTargetBridge,
    obligation: &XcodeObligation,
    coverage: &StaticCoverage,
    context: &ExpectedContext,
    trust: &TrustEnrollment,
    verifier: &dyn ProvenanceVerifier,
    now_rfc3339_utc: &str,
) -> ObligationOutcome {
    let expected = match expected_evidence(obligation, coverage, context) {
        Ok(expected) => expected,
        Err(_) => return unmet(obligation, coverage.gaps.clone()),
    };
    let operation = if context.kind == ImportKind::Test {
        AppleOperation::Test
    } else {
        AppleOperation::Build
    };
    let request = request_for(obligation, operation);
    let result = match bridge.execute(&request) {
        Ok(result) => result,
        Err(gap) => return unmet(obligation, vec![gap]),
    };
    let (envelope, raw_artifacts, attestation) = match result {
        AppleBridgeResult::HostExecuted(host) => {
            return discharge_host_executed(
                obligation,
                &request,
                &expected,
                context,
                &host,
                now_rfc3339_utc,
            );
        }
        AppleBridgeResult::Imported {
            envelope,
            raw_artifacts,
            attestation,
        } => (envelope, raw_artifacts, attestation),
    };
    let verdict: ImportVerdict = verify_artifact_evidence(
        &envelope,
        &raw_artifacts,
        &attestation,
        &expected,
        trust,
        verifier,
        now_rfc3339_utc,
    );
    let Some(record) = verdict
        .record
        .as_ref()
        .filter(|_| verdict.satisfies_obligation)
    else {
        let mut gaps: Vec<Gap> = verdict
            .reasons
            .iter()
            .map(|reason| gap(reason, "A03 verification"))
            .collect();
        if gaps.is_empty() {
            gaps.push(gap(
                "evidence-not-satisfying",
                "A03 verdict did not satisfy the obligation",
            ));
        }
        return unmet(obligation, gaps);
    };
    let gaps = link_evidence(
        obligation,
        &expected,
        record,
        &raw_artifacts,
        now_rfc3339_utc,
    );
    if gaps.is_empty() {
        ObligationOutcome {
            id: obligation.id.clone(),
            status: "satisfied".into(),
            gaps,
            evidence_id: Some(record.evidence_id.clone()),
            newly_executed: record.newly_executed,
            evidence_basis: Some(EVIDENCE_BASIS_IMPORTED.into()),
            owner_receipt_digest: None,
        }
    } else {
        unmet(obligation, gaps)
    }
}

pub(super) fn host_artifact<'a>(
    receipt: &'a HostExecutionReceipt,
    role: &str,
) -> Option<&'a ArtifactBinding> {
    receipt.artifacts.iter().find(|a| a.role == role)
}

/// Host-executed evidence is fresh for 24 hours after the run completes.
pub const HOST_EVIDENCE_FRESH_SECONDS: u64 = 24 * 60 * 60;

/// Verify host-executed evidence against its owner receipt, build the
/// host-authenticated record, then link it exactly like imported evidence.
/// Nothing the bridge asserts is trusted beyond what the receipt digest, the
/// re-validated argv, and the retained artifact bytes prove.
pub(super) fn discharge_host_executed(
    obligation: &XcodeObligation,
    request: &AppleOperationRequest,
    expected: &ExpectedEvidence,
    context: &ExpectedContext,
    host: &HostExecutedEvidence,
    now_rfc3339_utc: &str,
) -> ObligationOutcome {
    let receipt = &host.receipt;
    let mut gaps = Vec::new();
    match receipt.digest() {
        Ok(digest) if digest == host.receipt_digest => {}
        _ => gaps.push(gap(
            "host-receipt-digest-mismatch",
            "host execution receipt does not hash to its bound digest",
        )),
    }
    if receipt.basis != EVIDENCE_BASIS_HOST_EXECUTED || receipt.owner_id.trim().is_empty() {
        gaps.push(gap(
            "host-receipt-basis-invalid",
            "receipt is not a host-executed owner receipt",
        ));
    }
    if receipt.operation != request.operation
        || receipt.target != expected.target
        || Some(&receipt.variant) != expected.variant.as_ref()
    {
        gaps.push(gap(
            "host-receipt-binding-mismatch",
            "receipt operation/target/variant differ from the obligation",
        ));
    }
    if receipt.toolchain != expected.toolchain {
        gaps.push(gap(
            "evidence-toolchain-mismatch",
            "toolchain/SDK label differs from plan",
        ));
    }
    if let Err(argv_gap) =
        validate_xcodebuild_argv(request, &receipt.args, Path::new(&receipt.output_root))
    {
        gaps.push(argv_gap);
    }
    match crate::integrity::digest(&receipt.args) {
        Ok(digest) if digest == receipt.build_run.argv_digest => {}
        _ => gaps.push(gap(
            "host-receipt-argv-mismatch",
            "recorded argv digest differs from the argv that ran",
        )),
    }
    let run_ok = |run: &OwnerRunRef| {
        run.state == "Completed"
            && run.tree_reaped
            && run.sandbox_id.is_some()
            && run.executable_digest.starts_with("sha256:")
    };
    if !run_ok(&receipt.build_run) {
        gaps.push(gap(
            "host-receipt-run-incomplete",
            "xcodebuild owner run is not a completed, contained, reaped run",
        ));
    }
    // The planned command binding must equal the digest of the argv that
    // actually ran (container/output paths normalised), never a recorded claim.
    match executed_command_digest(request, &receipt.args) {
        Some(ran) if ran == expected.command.command_digest => {}
        _ => gaps.push(gap(
            "command-digest-mismatch",
            "planned command digest differs from the host-executed argv digest",
        )),
    }
    if let Some(want) = expected.command.executable_digest.as_deref() {
        if want != receipt.build_run.executable_digest {
            gaps.push(gap(
                "executable-digest-mismatch",
                "xcodebuild digest differs from the planned executable digest",
            ));
        }
    }
    if context.kind == ImportKind::Test {
        match &receipt.summary_run {
            None => gaps.push(gap(
                "host-receipt-summary-run-missing",
                "no owner-admitted xcresulttool run recorded",
            )),
            Some(run) => {
                if !run_ok(run) || run.exit_code != Some(0) {
                    gaps.push(gap(
                        "host-receipt-run-incomplete",
                        "xcresulttool owner run is not a completed, contained, reaped run",
                    ));
                }
                let summary = host_artifact(receipt, ROLE_TEST_SUMMARY);
                if summary.map(|a| a.digest.as_str()) != run.stdout_digest.as_deref() {
                    gaps.push(gap(
                        "xcresult-summary-digest-mismatch",
                        "test summary is not the owner-recorded xcresulttool output",
                    ));
                }
            }
        }
    }
    for artifact in &receipt.artifacts {
        match host.raw_artifacts.get(&artifact.path) {
            Some(bytes)
                if bytes.len() as u64 == artifact.bytes
                    && sha256_bytes(bytes) == artifact.digest => {}
            _ => gaps.push(gap("artifact-substitution", artifact.path.clone())),
        }
    }
    if receipt.outcome == EvidenceOutcome::Passed && receipt.build_run.exit_code != Some(0) {
        gaps.push(gap(
            "host-receipt-outcome-inconsistent",
            "receipt says passed but the owner build run did not exit 0",
        ));
    }
    if !gaps.is_empty() {
        gaps.sort();
        gaps.dedup();
        return unmet(obligation, gaps);
    }
    let completed_seconds = receipt.build_run.completed_at_ms / 1000;
    let issued =
        crate::p12_pipeline::store::format_utc(completed_seconds.min(i64::MAX as u64) as i64);
    let fresh_until = crate::p12_pipeline::store::format_utc(
        (completed_seconds + HOST_EVIDENCE_FRESH_SECONDS).min(i64::MAX as u64) as i64,
    );
    let primary = host_artifact(receipt, ROLE_XCRESULT)
        .map(|a| a.digest.clone())
        .unwrap_or_default();
    let denominator_digest = crate::integrity::digest(&json!({
        "required": expected.required_scope,
        "examined": context.required_scope,
        "missing": Vec::<String>::new(),
    }))
    .unwrap_or_default();
    let record = ImportedEvidenceRecord {
        schema_version: 1,
        evidence_id: format!("host-executed:{}", host.receipt_digest),
        claims_digest: host.receipt_digest.clone(),
        kind: context.kind,
        // Host-executed under the owner's contained runtime: authenticated by
        // the owner receipt, not by an issuer attestation.
        authenticated: true,
        attestor: format!("host-executed:{}", receipt.owner_id),
        trust_root_id: receipt.build_run.sandbox_id.clone().unwrap_or_default(),
        verifier_id: "host-execution-receipt".into(),
        outcome: receipt.outcome,
        repositories: expected.repositories.clone(),
        target: receipt.target.clone(),
        variant: Some(receipt.variant.clone()),
        toolchain: receipt.toolchain.clone(),
        upstream_runtime: expected.upstream_runtime.clone(),
        artifacts: receipt
            .artifacts
            .iter()
            .map(|a| RetainedArtifact {
                path: a.path.clone(),
                digest: a.digest.clone(),
                bytes: a.bytes,
                role: a.role.clone(),
                immutable: true,
            })
            .collect(),
        artifact_digest: primary,
        denominator_digest,
        examined_scope: context.required_scope.clone(),
        missing_scope: Vec::new(),
        newly_executed: true,
        replay_of: None,
        issued_at: issued,
        fresh_until,
    };
    let gaps = link_evidence(
        obligation,
        expected,
        &record,
        &host.raw_artifacts,
        now_rfc3339_utc,
    );
    if gaps.is_empty() {
        ObligationOutcome {
            id: obligation.id.clone(),
            status: "satisfied".into(),
            gaps,
            evidence_id: Some(record.evidence_id.clone()),
            newly_executed: true,
            evidence_basis: Some(EVIDENCE_BASIS_HOST_EXECUTED.into()),
            owner_receipt_digest: Some(host.receipt_digest.clone()),
        }
    } else {
        unmet(obligation, gaps)
    }
}

/// Provider JSON: inventory plus static coverage for each obligation. Status
/// is `unmet` until evidence is linked; this entry point can never say clean.
pub fn analyze_targets(files: &SnapshotFiles, obligations: &[XcodeObligation]) -> Value {
    let inventory = inventory_xcode(files);
    let coverage: Vec<Value> = obligations
        .iter()
        .map(|obligation| {
            let statics = evaluate_static(&inventory, files, obligation);
            json!({
                "id": obligation.id,
                "status": "unmet",
                "reason": if statics.gaps.is_empty() { "inputs-bound-awaiting-execution-evidence" } else { "input-gaps" },
                "evidenceTarget": obligation.evidence_target(),
                "evidenceVariant": obligation.evidence_variant(),
                "coverage": statics,
            })
        })
        .collect();
    json!({
        "providerId": PROVIDER_ID,
        "schemaVersion": SCHEMA_VERSION,
        "status": "inventoried",
        "inventory": inventory,
        "obligations": coverage,
    })
}

// ---------------------------------------------------------------------------
// Swift diagnostics (strict concurrency), SwiftLint and Periphery imports
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticContext {
    pub scheme: String,
    pub configuration: String,
    pub sdk: String,
    /// Effective mode of the compiled target; absence of findings is evidence
    /// only when this is `complete`.
    pub concurrency_mode: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwiftDiagnostic {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub severity: String,
    pub message: String,
    pub category: Option<String>,
    pub concurrency: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub context: DiagnosticContext,
    pub findings: Vec<SwiftDiagnostic>,
    pub concurrency_findings: usize,
    pub outside_source_root: usize,
    pub truncated: bool,
    /// True only when the context compiled with complete checking; otherwise
    /// zero concurrency findings says nothing.
    pub absence_is_evidence: bool,
    pub status: String,
}

pub(super) fn diagnostic_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^(.+?):(\d+):(\d+): (warning|error): (.*)$").expect("diagnostic regex")
    })
}

pub(super) fn is_concurrency_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "sendable",
        "isolat",
        "data race",
        "mainactor",
        "main actor",
        "sendingrisks",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Parse compiler output; `source_root` is stripped so findings carry
/// snapshot-relative paths. Paths outside it (SDK, DerivedData) are counted,
/// not attributed to source.
pub fn parse_swift_diagnostics(
    output: &str,
    source_root: &str,
    context: DiagnosticContext,
) -> DiagnosticReport {
    let root = source_root.trim_end_matches('/');
    let mut findings = Vec::new();
    let mut outside = 0usize;
    let mut truncated = false;
    for line in output.lines() {
        let Some(captures) = diagnostic_regex().captures(line.trim_end()) else {
            continue;
        };
        let raw = &captures[1];
        let Some(relative) = raw.strip_prefix(&format!("{root}/")) else {
            outside += 1;
            continue;
        };
        if findings.len() >= MAX_FINDINGS {
            truncated = true;
            break;
        }
        let message = captures[5].to_string();
        let category = message
            .rsplit_once(" [#")
            .and_then(|(_, tail)| tail.strip_suffix(']'))
            .map(str::to_string);
        findings.push(SwiftDiagnostic {
            path: relative.to_string(),
            line: captures[2].parse().unwrap_or(0),
            column: captures[3].parse().unwrap_or(0),
            severity: captures[4].to_string(),
            concurrency: is_concurrency_message(&message),
            message,
            category,
        });
    }
    let concurrency_findings = findings.iter().filter(|f| f.concurrency).count();
    let absence_is_evidence = context.concurrency_mode == "complete";
    let status = if truncated {
        "truncated"
    } else if concurrency_findings > 0 {
        "concurrency-findings"
    } else if !absence_is_evidence {
        "no-evidence-concurrency-not-complete"
    } else {
        "no-concurrency-findings-observed"
    };
    DiagnosticReport {
        context,
        findings,
        concurrency_findings,
        outside_source_root: outside,
        truncated,
        absence_is_evidence,
        status: status.into(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwiftLintPin {
    pub version: String,
    pub executable_digest: String,
    pub config_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwiftLintRun {
    pub version: String,
    pub executable_digest: String,
    pub config_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LintFinding {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub severity: String,
    pub rule_id: String,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LintReport {
    pub qualified: bool,
    pub gaps: Vec<Gap>,
    pub findings: Vec<LintFinding>,
    /// `findings`, `unqualified` or `no-findings-in-qualified-run`; never clean.
    pub status: String,
}

pub fn parse_swiftlint_json(
    bytes: &[u8],
    source_root: &str,
    run: &SwiftLintRun,
    pin: &SwiftLintPin,
) -> Result<LintReport, AuditError> {
    let items: Vec<Value> = serde_json::from_slice(bytes)
        .map_err(|error| AuditError::Invalid(format!("swiftlint json: {error}")))?;
    let root = source_root.trim_end_matches('/');
    let mut gaps = Vec::new();
    if run.version != pin.version {
        gaps.push(gap(
            "swiftlint-version-unpinned",
            format!("{} != {}", run.version, pin.version),
        ));
    }
    if run.executable_digest != pin.executable_digest {
        gaps.push(gap(
            "swiftlint-executable-unpinned",
            "executable digest differs from pin",
        ));
    }
    if run.config_digest != pin.config_digest {
        gaps.push(gap(
            "swiftlint-config-unpinned",
            "configuration digest differs from pin",
        ));
    }
    let mut findings = Vec::new();
    for item in items.iter().take(MAX_FINDINGS) {
        let file = str_of(item, "file").unwrap_or_default();
        findings.push(LintFinding {
            path: file
                .strip_prefix(&format!("{root}/"))
                .unwrap_or(file)
                .to_string(),
            line: item.get("line").and_then(Value::as_u64).unwrap_or(0),
            column: item.get("character").and_then(Value::as_u64).unwrap_or(0),
            severity: str_of(item, "severity").unwrap_or_default().to_lowercase(),
            rule_id: str_of(item, "rule_id").unwrap_or_default().to_string(),
            reason: str_of(item, "reason").unwrap_or_default().to_string(),
        });
    }
    if items.len() > MAX_FINDINGS {
        gaps.push(gap(
            "swiftlint-output-truncated",
            format!("{} findings", items.len()),
        ));
    }
    let qualified = gaps.is_empty();
    let status = if !qualified {
        "unqualified"
    } else if findings.is_empty() {
        "no-findings-in-qualified-run"
    } else {
        "findings"
    };
    Ok(LintReport {
        qualified,
        gaps,
        findings,
        status: status.into(),
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeripheryContext {
    pub scheme: String,
    pub variant: String,
    /// Digest of the retained index store; required for a qualified run.
    pub index_store_digest: Option<String>,
    /// A03 evidence id of the build whose index produced the store.
    pub build_evidence_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnusedCandidate {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub accessibility: String,
    /// Always `candidate`: unused-symbol analysis is heuristic.
    pub confidence: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeripheryReport {
    pub qualified: bool,
    pub gaps: Vec<Gap>,
    pub candidates: Vec<UnusedCandidate>,
    pub status: String,
}

pub fn parse_periphery_json(
    bytes: &[u8],
    source_root: &str,
    context: &PeripheryContext,
) -> Result<PeripheryReport, AuditError> {
    let items: Vec<Value> = serde_json::from_slice(bytes)
        .map_err(|error| AuditError::Invalid(format!("periphery json: {error}")))?;
    let root = source_root.trim_end_matches('/');
    let mut gaps = Vec::new();
    if context.index_store_digest.is_none() {
        gaps.push(gap(
            "periphery-index-context-missing",
            "no retained index store digest",
        ));
    }
    if context.build_evidence_id.is_none() {
        gaps.push(gap(
            "periphery-build-evidence-missing",
            "no linked scheme build evidence",
        ));
    }
    if items.len() > MAX_FINDINGS {
        gaps.push(gap(
            "periphery-output-truncated",
            format!("{} findings", items.len()),
        ));
    }
    let mut candidates = Vec::new();
    for item in items.iter().take(MAX_FINDINGS) {
        let location = str_of(item, "location").unwrap_or_default();
        let mut parts = location.rsplitn(3, ':');
        let column = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let line = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let file = parts.next().unwrap_or(location);
        candidates.push(UnusedCandidate {
            kind: str_of(item, "kind").unwrap_or_default().to_string(),
            name: str_of(item, "name").unwrap_or_default().to_string(),
            path: file
                .strip_prefix(&format!("{root}/"))
                .unwrap_or(file)
                .to_string(),
            line,
            column,
            accessibility: str_of(item, "accessibility")
                .unwrap_or_default()
                .to_string(),
            confidence: "candidate".into(),
        });
    }
    let qualified = gaps.is_empty();
    let status = if !qualified {
        "unqualified-candidates"
    } else if candidates.is_empty() {
        "no-candidates-in-qualified-run"
    } else {
        "candidates"
    };
    Ok(PeripheryReport {
        qualified,
        gaps,
        candidates,
        status: status.into(),
    })
}
