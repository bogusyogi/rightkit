//! Native execution for the frozen `legacy-check` provider surface.
//!
//! The registry contains two kinds of legacy checks.  Checks whose historical
//! boundary was filesystem analysis are implemented in Rust below.  Checks
//! which deliberately name a project tool require the application's authorized
//! `ExternalProjectTool` capability. Resolution and execution remain behind
//! that typed boundary; missing host tools return typed degradation without
//! starting a process. Neither a tool name nor parser success is evidence.

mod attested_runs;
mod contracts;
mod disposable_copy;
mod node_outdated;
mod owner_request;
pub(crate) mod parsers;
mod python_requirements;
mod registry;
mod resolver;
mod runtime_capture;
mod rust_outdated;
pub(crate) mod semgrep;

pub use attested_runs::{AdapterEnrollment, AttestedRunsEnrollment, EnrollmentError};
pub use contracts::{
    CommandShape, LegacyCheckError, LegacyCheckExecution, LegacyCheckInput, LegacyCheckOutput,
    LegacyCheckProcessRequest, LegacyCheckProcessState, LegacyCheckSpec, CONTRACT_SCHEMA_VERSION,
    REQUEST_KIND,
};
pub use registry::{spec, specs, LEGACY_CHECK_SPECS};
pub use resolver::{
    resolve_command, resolve_request, resolve_test_command, resolve_test_command_with_enrollment,
    ResolveError, ResolvedCommand,
};
pub use runtime_capture::runtime_inputs;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use registry::AbsenceOutcome;
use rightkit_code_audit_provider_sdk::{ExternalProjectTool, ExternalToolRequest};
use rightkit_evidence_contracts::{
    Coverage, FindingId, FindingRef, ProviderId, ProviderResult, ProviderStatus,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::AuditError,
    execution::ProviderExecutor,
    inventory::{InventoryEntry, InventoryEnvelope},
    plan::AuditProvider,
};

mod legacy_checks_part1;
pub(crate) use legacy_checks_part1::audit_environment;
use legacy_checks_part1::{
    attach_test_command_source, command_parts, empty_output, execute_external, execute_input,
    execution_from_receipt, legacy_version_probe_flag, managed_test_refusal, terminal_execution,
    TerminalOutcome,
};
#[cfg(test)]
use legacy_checks_part1::{
    bound_integrity, classify_decomposition_file, decomposition_review_loc, download_asset,
    exact_version_token_matches, executable_download, execution_receipt,
    is_decomposition_code_file, is_generated_or_vendored, json_document_required,
    license_checker_reported_error, native_apple, native_binary_pins, native_contract_mirror,
    native_decomposition, native_dependency_pinning, native_negative_space, native_operation,
    native_react_hooks, native_tauri_capabilities, native_tool_coverage, native_vendored,
    read_denominator, DECOMPOSITION_CODE_EXTENSIONS,
};
pub(super) use legacy_checks_part1::{invalid_test_enrollment, unavailable_test_refusal};
use legacy_checks_part1::{readable_artifact, test_declaration_location};
mod legacy_checks_part2;
use legacy_checks_part2::safe_location;
#[cfg(test)]
use legacy_checks_part2::{
    add_evidence, add_external_finding, apply_parse_outcome, finding_ref, is_candidate_provider,
    parse_tool_location,
};
use legacy_checks_part2::{
    annotated_rust_functions, command_name, contains_any, first_line, first_nonempty_line,
    is_manifest, line_at, now_ms, occurrences, parse_external_value, parse_text_output,
    push_candidate, push_finding, quoted_invocations,
};

/// Production Audit adapter that rewrites registry request ids into a
/// scratch-relative artifact location. The artifact sink the adapter wraps must
/// be rooted at an [`AuditScratch`] artifacts directory, never at the audited
/// tree. Registry request ids contain punctuation (including `:`), which is
/// not a valid Windows path component; receipts retain provider/plan ids.
pub struct AuditExternalProjectTool<T> {
    inner: T,
}

impl<T> AuditExternalProjectTool<T> {
    pub fn new(inner: T) -> Self {
        Self { inner }
    }
}

#[async_trait::async_trait]
impl<T> ExternalProjectTool for AuditExternalProjectTool<T>
where
    T: ExternalProjectTool,
{
    async fn execute(
        &self,
        mut request: ExternalToolRequest,
        cancellation: CancellationToken,
    ) -> rightkit_code_audit_provider_sdk::ExecutionReceipt {
        // Owner-admitted requests carry the host policy's pin and an already
        // resolved canonical executable/cwd: nothing here may re-resolve or
        // re-pin them. Only the artifact location is rewritten; a request that
        // claims the owner policy without a pin fails closed.
        if request.policy_id == crate::execution_policy::OWNER_POLICY_ID {
            if request.expected_digest.is_none() || !Path::new(&request.executable).is_absolute() {
                return rightkit_code_audit_provider_sdk::ExecutionReceipt::failure(
                    &request,
                    rightkit_code_audit_provider_sdk::ExecutionState::UnauthorizedEffect,
                    "owner-backed request must carry an absolute executable and the host policy pin",
                );
            }
            request.request_id = audit_artifact_request_id(&request.request_id);
            return self.inner.execute(request, cancellation).await;
        }
        let requested_executable = request.executable.clone();
        let resolved = match resolve_request(
            &PathBuf::from(&request.cwd),
            &requested_executable,
            &request.args,
        ) {
            Ok(value) => value,
            Err(error) => {
                let state = match error {
                    // Nothing to run (no tool, or the project declares no
                    // script/linter/type checker): surfaced as an absent
                    // tool, not an internal failure.
                    ResolveError::MissingExecutable(_) | ResolveError::NotConfigured(_) => {
                        rightkit_code_audit_provider_sdk::ExecutionState::MissingExecutable
                    }
                    ResolveError::Unavailable(_) => {
                        rightkit_code_audit_provider_sdk::ExecutionState::Internal
                    }
                };
                return rightkit_code_audit_provider_sdk::ExecutionReceipt::failure(
                    &request,
                    state,
                    error.message(),
                );
            }
        };
        if request
            .expected_digest
            .as_deref()
            .is_some_and(|expected| expected != resolved.digest)
        {
            return rightkit_code_audit_provider_sdk::ExecutionReceipt::failure(
                &request,
                rightkit_code_audit_provider_sdk::ExecutionState::Internal,
                "external-project-tool resolved executable does not match caller digest pin",
            );
        }
        request.executable = resolved.executable.to_string_lossy().into_owned();
        request.args = resolved.args;
        request.expected_digest = request.expected_digest.or(Some(resolved.digest));
        request.cwd = resolved.cwd.to_string_lossy().into_owned();
        request.request_id = audit_artifact_request_id(&request.request_id);
        self.inner.execute(request, cancellation).await
    }
}

/// Gap text the effect layer attaches to a refused network-sandbox request
/// (`legion-effects` executor). Matched, never produced, by this crate.
const SANDBOX_RECEIPT_REQUIRED: &str = "network sandbox receipt is required";

/// Where a legacy check's machine-readable output actually lands. Most tools
/// print JSON (or JSON-ish text) on stdout, but a minority disagree: `cargo
/// deny --format json check` streams its JSONL diagnostics on **stderr**,
/// `jscpd` writes its JSON report to a file under its `--output` directory
/// rather than printing anything parseable at all. `execution_from_receipt`
/// reads whichever stream/file this says to, instead of always assuming
/// stdout. (`gitleaks` also needs an explicit report destination, but it takes
/// `--report-path -` and prints to stdout, so it stays `Stdout`.)
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReportSource {
    Stdout,
    Stderr,
    /// Candidate report paths (relative to the per-run report temp dir), tried
    /// in order; the first one that exists is the report.
    File(&'static [&'static str]),
}

fn report_source_for(check: &str) -> ReportSource {
    match check {
        "cargo_deny" => ReportSource::Stderr,
        // jscpd's json reporter writes `<--output>/jscpd-report.json`. The
        // historical JS collector passed `--output <outDir>/_jscpd` and read
        // `<outDir>/_jscpd/jscpd-report.json`; the nested spelling is kept as
        // a fallback so either layout is read, but the Rust launch passes the
        // temp dir itself, so the flat name is the one that is produced.
        "duplication" => ReportSource::File(&["jscpd-report.json", "_jscpd/jscpd-report.json"]),
        _ => ReportSource::Stdout,
    }
}

/// Tool arguments that point a file-backed report at the per-run temp dir.
fn report_args(dir: &Path) -> Vec<String> {
    vec!["--output".into(), dir.to_string_lossy().into_owned()]
}

/// A per-check directory under the audit scratch root for checks whose tool
/// writes its report to disk (`ReportSource::File`). Removed unconditionally
/// on drop so a check never leaves report files behind, whether or not the
/// report was read successfully.
struct ReportTempDir {
    path: PathBuf,
}

impl ReportTempDir {
    /// Fresh owner-only (0700) directory with an unpredictable name, created
    /// exclusively (`create_dir` fails if the name exists) and verified empty
    /// before the tool runs. Nothing pre-existing can be read back as a report.
    fn create(base: &Path, check: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(base)?;
        let sequence = AUDIT_ARTIFACT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|error| std::io::Error::other(error.to_string()))?;
        let path = base.join(format!("report-{check}-{sequence}-{}", hex::encode(nonce)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&path)?;
        let this = Self { path };
        if std::fs::read_dir(&this.path)?.next().is_some() {
            return Err(std::io::Error::other("report directory not empty"));
        }
        Ok(this)
    }
}

impl Drop for ReportTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A report file read back from a `ReportTempDir`, bounded and digested the
/// same way stdout/stderr artifacts are.
struct ReportArtifact {
    name: &'static str,
    bytes: Vec<u8>,
    digest: String,
}

/// Report files are bounded like stdout/stderr (see `ExternalToolRequest`'s
/// default limits); an oversized report is treated the same as unreadable
/// artifact bytes rather than silently truncated into invalid JSON.
const REPORT_ARTIFACT_LIMIT: usize = 8 * 1024 * 1024;

/// Reads at most `limit` bytes, so an oversized file is never loaded whole.
fn read_prefix(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn read_report_artifact(dir: &Path, source: ReportSource) -> Option<ReportArtifact> {
    let ReportSource::File(names) = source else {
        return None;
    };
    let (name, bytes) = names.iter().find_map(|name| {
        let path = dir.join(name);
        // Only a regular file inside this provider's own directory; a symlink
        // (pointing anywhere) is never followed.
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.file_type().is_file() {
            return None;
        }
        read_prefix(&path, REPORT_ARTIFACT_LIMIT + 1).map(|bytes| (*name, bytes))
    })?;
    if bytes.len() > REPORT_ARTIFACT_LIMIT {
        return None;
    }
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    Some(ReportArtifact {
        name,
        bytes,
        digest,
    })
}

static AUDIT_ARTIFACT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn audit_artifact_request_id(request_id: &str) -> String {
    let sequence = AUDIT_ARTIFACT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let material = format!("{request_id}:{now}:{sequence}");
    // Relative to the artifact sink root, which is an `AuditScratch`
    // artifacts directory outside the audited tree.
    format!(
        "legion-audit/{}",
        hex::encode(Sha256::digest(material.as_bytes()))
    )
}

static AUDIT_SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Per-run scratch space for everything an audit writes while executing
/// checks: sandbox profiles, effect artifacts (stdout/stderr), file-backed tool
/// reports, temp files and tool caches. It always lives outside the audited
/// tree and is removed on drop (best effort) when the executor created it.
pub struct AuditScratch {
    root: PathBuf,
    remove_on_drop: bool,
    retained: std::sync::atomic::AtomicBool,
    pending_attested: std::sync::atomic::AtomicUsize,
    /// Set once by the host when an owner-backed authorizer is active.
    owner: OnceLock<Arc<crate::host_owner::OwnerRequestContext>>,
    /// Set once by the host alongside `owner`: the owner-backed authorizer
    /// that decides the attested-run preparation request.
    owner_authorizer: OnceLock<Arc<dyn rightkit_evidence_effects::PolicyAuthorizer>>,
}

impl std::fmt::Debug for AuditScratch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditScratch")
            .field("root", &self.root)
            .field("remove_on_drop", &self.remove_on_drop)
            .field("owner", &self.owner.get().is_some())
            .field("owner_authorizer", &self.owner_authorizer.get().is_some())
            .finish_non_exhaustive()
    }
}

impl AuditScratch {
    /// Create a unique owner-only scratch directory under the system temp dir.
    /// Fails when no candidate location lies outside `audited_root`.
    pub fn create(audited_root: &Path) -> Result<Self, AuditError> {
        let mut candidates = vec![std::env::temp_dir()];
        if cfg!(unix) {
            candidates.push(PathBuf::from("/var/tmp"));
        }
        let mut last = "no scratch location candidates".to_owned();
        for base in candidates {
            if path_inside(&base, audited_root) {
                last = format!(
                    "scratch base {} lies inside the audited root {}",
                    base.display(),
                    audited_root.display()
                );
                continue;
            }
            let sequence = AUDIT_SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let root = base.join(format!(
                "legion-audit-{}-{sequence}-{nanos}",
                std::process::id()
            ));
            match Self::prepare(&root) {
                Ok(()) => {
                    return Ok(Self {
                        root,
                        remove_on_drop: true,
                        retained: std::sync::atomic::AtomicBool::new(false),
                        pending_attested: std::sync::atomic::AtomicUsize::new(0),
                        owner: OnceLock::new(),
                        owner_authorizer: OnceLock::new(),
                    });
                }
                Err(error) => last = format!("cannot create {}: {error}", root.display()),
            }
        }
        Err(AuditError::Provider(format!(
            "audit-scratch-unavailable: {last}"
        )))
    }

    /// Use a caller-chosen directory (for example the run's `--out`
    /// directory). It is created if absent, must lie outside `audited_root`,
    /// and is never removed by this value.
    pub fn with_scratch_dir(
        audited_root: &Path,
        dir: impl Into<PathBuf>,
    ) -> Result<Self, AuditError> {
        let root = dir.into();
        if path_inside(&root, audited_root) {
            return Err(AuditError::Provider(format!(
                "audit-scratch-unavailable: scratch dir {} lies inside the audited root {}",
                root.display(),
                audited_root.display()
            )));
        }
        Self::prepare(&root).map_err(|error| {
            AuditError::Provider(format!(
                "audit-scratch-unavailable: cannot create {}: {error}",
                root.display()
            ))
        })?;
        Ok(Self {
            root,
            remove_on_drop: false,
            retained: std::sync::atomic::AtomicBool::new(false),
            pending_attested: std::sync::atomic::AtomicUsize::new(0),
            owner: OnceLock::new(),
            owner_authorizer: OnceLock::new(),
        })
    }

    fn prepare(root: &Path) -> std::io::Result<()> {
        make_private_dir(root)?;
        for child in ["sandbox", "artifacts", "reports", "tmp", "cache"] {
            make_private_dir(&root.join(child))?;
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Record the active owner-backed request context (host wiring only; set
    /// once). Without it, request builders keep the no-owner request shape.
    pub fn set_owner_context(&self, context: crate::host_owner::OwnerRequestContext) -> bool {
        self.owner.set(Arc::new(context)).is_ok()
    }

    /// Record the owner-backed authorizer for the attested-run preparation
    /// request (host wiring only; set once, with `set_owner_context`). With an
    /// owner context but no authorizer, preparation keeps denying.
    pub fn set_owner_authorizer(
        &self,
        authorizer: Arc<dyn rightkit_evidence_effects::PolicyAuthorizer>,
    ) -> bool {
        self.owner_authorizer.set(authorizer).is_ok()
    }

    pub(crate) fn owner_authorizer(
        &self,
    ) -> Option<Arc<dyn rightkit_evidence_effects::PolicyAuthorizer>> {
        self.owner_authorizer.get().cloned()
    }

    pub(crate) fn owner_context(&self) -> Option<Arc<crate::host_owner::OwnerRequestContext>> {
        self.owner.get().cloned()
    }

    pub(super) fn retain_after_drop(&self) {
        self.retained.store(true, Ordering::Release);
    }

    pub(super) fn begin_attested_request(&self) {
        self.pending_attested.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn finish_attested_request(&self) {
        self.pending_attested.fetch_sub(1, Ordering::AcqRel);
    }

    /// Sandbox profiles.
    pub fn sandbox_dir(&self) -> PathBuf {
        self.root.join("sandbox")
    }

    /// Root of the effect artifact sink; request ids are relative to it.
    pub fn artifacts_dir(&self) -> PathBuf {
        self.root.join("artifacts")
    }

    fn reports_dir(&self) -> PathBuf {
        self.root.join("reports")
    }

    pub(crate) fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub(crate) fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }
}

impl Drop for AuditScratch {
    fn drop(&mut self) {
        if self.remove_on_drop
            && !self.retained.load(Ordering::Acquire)
            && self.pending_attested.load(Ordering::Acquire) == 0
        {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn make_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

/// True when `path` is `root` or lies beneath it, comparing canonical forms
/// of the deepest existing ancestors so symlinked temp dirs (`/tmp` ->
/// `/private/tmp`) are seen through.
fn path_inside(path: &Path, root: &Path) -> bool {
    fn canonical(path: &Path) -> PathBuf {
        let mut missing = Vec::new();
        let mut current = path.to_path_buf();
        loop {
            if let Ok(real) = std::fs::canonicalize(&current) {
                return missing.iter().rev().fold(real, |acc, part| acc.join(part));
            }
            match (current.file_name().map(|n| n.to_owned()), current.parent()) {
                (Some(name), Some(parent)) => {
                    missing.push(name);
                    current = parent.to_path_buf();
                }
                _ => return path.to_path_buf(),
            }
        }
    }
    canonical(path).starts_with(canonical(root))
}

/// Immutable request builder for the legacy provider boundary.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyCheckDispatcher;

impl LegacyCheckDispatcher {
    pub const fn new() -> Self {
        Self
    }

    pub fn contains(&self, provider_id: &str) -> bool {
        spec(provider_id).is_some()
    }

    pub fn contract(&self, provider_id: &str) -> Option<&'static LegacyCheckSpec> {
        spec(provider_id)
    }

    pub fn request(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        root: impl Into<PathBuf>,
        binding: Option<&Value>,
        projection: Option<&Value>,
        artifacts: &Value,
    ) -> Result<LegacyCheckProcessRequest, LegacyCheckError> {
        let contract = spec(&provider.id).ok_or_else(|| LegacyCheckError {
            provider_id: provider.id.clone(),
            check: provider.id.clone(),
            state: LegacyCheckProcessState::Failed,
            message: "provider is not one of the frozen legacy-check contracts".into(),
        })?;
        contracts::validate_provider(provider, contract)?;
        let root = root.into();
        if !root.is_absolute() {
            return Err(LegacyCheckError {
                provider_id: provider.id.clone(),
                check: contract.check.into(),
                state: LegacyCheckProcessState::Failed,
                message: "legacy-check cwd must be absolute".into(),
            });
        }
        let selector = provider
            .configuration
            .get("selector")
            .ok_or_else(|| LegacyCheckError {
                provider_id: provider.id.clone(),
                check: contract.check.into(),
                state: LegacyCheckProcessState::Failed,
                message: "provider selector is missing".into(),
            })?;
        let denominator =
            inventory
                .denominator_entries(selector)
                .map_err(|error| LegacyCheckError {
                    provider_id: provider.id.clone(),
                    check: contract.check.into(),
                    state: LegacyCheckProcessState::Failed,
                    message: error.to_string(),
                })?;
        Ok(LegacyCheckProcessRequest {
            schema_version: CONTRACT_SCHEMA_VERSION,
            kind: REQUEST_KIND,
            provider_id: provider.id.clone(),
            check: contract.check.into(),
            cwd: root,
            binding: binding.cloned(),
            denominator,
            projection: projection.cloned(),
            artifacts: artifacts.clone(),
            command: contract.command,
        })
    }

    pub fn input(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        root: impl Into<PathBuf>,
        binding: Option<&Value>,
        projection: Option<&Value>,
        artifacts: &Value,
    ) -> Result<LegacyCheckInput, LegacyCheckError> {
        let request = self.request(provider, inventory, root, binding, projection, artifacts)?;
        Ok(LegacyCheckInput {
            provider_id: request.provider_id,
            check: request.check,
            root: request.cwd,
            inventory_generation: inventory.generation.clone(),
            inventory_digest: inventory.digest.clone(),
            denominator: request.denominator,
            binding: request.binding,
            projection: request.projection,
            artifacts: request.artifacts,
        })
    }

    pub fn request_for_path(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        root: &Path,
    ) -> Result<LegacyCheckProcessRequest, LegacyCheckError> {
        self.request(provider, inventory, root, None, None, &Value::Null)
    }

    /// Project terminal process metadata into the validated common result.
    pub fn project_result(
        &self,
        provider: &AuditProvider,
        input: &LegacyCheckInput,
        execution: LegacyCheckExecution,
    ) -> Result<ProviderResult, LegacyCheckError> {
        let contract = spec(&provider.id).ok_or_else(|| LegacyCheckError {
            provider_id: provider.id.clone(),
            check: provider.id.clone(),
            state: LegacyCheckProcessState::Failed,
            message: "provider is not one of the frozen legacy-check contracts".into(),
        })?;
        contracts::validate_provider(provider, contract)?;
        let provider_id = ProviderId::new(&provider.id).map_err(|error| LegacyCheckError {
            provider_id: provider.id.clone(),
            check: contract.check.into(),
            state: LegacyCheckProcessState::Failed,
            message: error.to_string(),
        })?;
        let mut execution = execution;
        let mut output = execution.output.take().unwrap_or_default();
        let process_ok = execution.state == LegacyCheckProcessState::Completed;
        // The network-sandbox refusal reaches here as `unauthorized_effect`
        // (the effect layer's `SandboxMissing` state maps to `Unauthorized`).
        // It is a typed unavailable check only when no process started and the
        // receipt names the sandbox requirement; every other unauthorized cause
        // stays a failure.
        let process_started = output
            .details
            .get("executionReceipt")
            .and_then(|receipt| receipt.pointer("/processTree/started"))
            .and_then(Value::as_bool);
        let sandbox_refused = execution.state == LegacyCheckProcessState::Unauthorized
            && process_started == Some(false)
            && output
                .coverage_gaps
                .iter()
                .chain(output.degradation.iter())
                .chain(execution.error.iter().map(|error| &error.message))
                .any(|gap| gap.contains(SANDBOX_RECEIPT_REQUIRED));
        let admission_refused = execution.state == LegacyCheckProcessState::Unauthorized
            && process_started == Some(false)
            && output
                .details
                .get("executionReceipt")
                .is_some_and(|receipt| {
                    receipt.pointer("/policy/id").and_then(Value::as_str)
                        == Some(crate::execution_policy::POLICY_ID)
                        && receipt.pointer("/policy/allowed").and_then(Value::as_bool)
                            == Some(false)
                        && receipt.pointer("/policy/reason").and_then(Value::as_str)
                            == Some(crate::execution_policy::ADMISSION_UNAVAILABLE)
                });
        let read_only_test_owner_unavailable = execution.state
            == LegacyCheckProcessState::MissingExecutable
            && output
                .details
                .get("testCommandResolution")
                .and_then(|resolution| resolution.get("reason"))
                .and_then(Value::as_str)
                .is_some_and(|reason| reason.starts_with("read-only-test-owner-unavailable:"));
        let managed_test_runner_unavailable =
            managed_test_refusal(&provider.id, &execution, &output);
        let managed_test_unavailable_claim = output
            .details
            .get("testCommandResolution")
            .and_then(|resolution| resolution.get("reason"))
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.starts_with("managed-test-"));
        if managed_test_unavailable_claim && !managed_test_runner_unavailable {
            output
                .details
                .remove(super::availability::AVAILABILITY_DETAIL);
            output
                .coverage_gaps
                .retain(|gap| !gap.starts_with("unavailable:managed-test-"));
            if let Some(coverage) = output.coverage.as_mut() {
                coverage
                    .gaps
                    .retain(|gap| !gap.starts_with("unavailable:managed-test-"));
            }
            output
                .degradation
                .retain(|gap| !gap.starts_with("unavailable:managed-test-"));
        }
        // A declared scanner that is absent resolves to its class outcome. Only
        // a missing tool with a declared class is affected; everything else keeps
        // the existing typed behaviour.
        let declared_absence = (execution.state == LegacyCheckProcessState::MissingExecutable
            && !read_only_test_owner_unavailable
            && !managed_test_runner_unavailable
            && !managed_test_unavailable_claim)
            .then(|| registry::absence_outcome(contract.tool))
            .flatten();
        let mut gaps = output.coverage_gaps.clone();
        let mut degradation = output.degradation.clone();
        if !process_ok
            && !sandbox_refused
            && !admission_refused
            && !read_only_test_owner_unavailable
            && !managed_test_runner_unavailable
            && !matches!(declared_absence, Some(AbsenceOutcome::NonBlocking(_)))
        {
            gaps.push(format!("external-process:{}", execution.state.as_str()));
            degradation.push(format!("external-process:{}", execution.state.as_str()));
        }
        if let Some(error) = &execution.error {
            gaps.push(format!("external-error:{}", error.message));
            degradation.push(format!("external-error:{}", error.message));
        }
        // A tool or project configuration that is simply absent is a typed
        // `unavailable:<reason>` gap, never a failed provider: nothing ran and
        // nothing broke.
        let unavailable_reason = if read_only_test_owner_unavailable {
            Some("read-only-test-owner-unavailable:test".to_owned())
        } else if managed_test_runner_unavailable {
            output
                .details
                .get("testCommandResolution")
                .and_then(|resolution| resolution.get("reason"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        } else {
            (execution.state == LegacyCheckProcessState::MissingExecutable
                && !managed_test_unavailable_claim
                && declared_absence.is_none())
            .then(|| {
                let gap_text = output
                    .coverage_gaps
                    .iter()
                    .chain(output.degradation.iter())
                    .find(|gap| {
                        gap.starts_with("missing executable: ")
                            || gap.contains("is not configured")
                            || gap.starts_with("no configured project")
                            || gap.contains("metadata is unavailable")
                    })
                    .cloned();
                match gap_text {
                    Some(gap) if gap.starts_with("missing executable: ") => {
                        format!("tool-missing:{}", &gap["missing executable: ".len()..])
                    }
                    Some(_) => format!("not-configured:{}", contract.check),
                    None => format!("tool-missing:{}", contract.tool),
                }
            })
        }
        .or_else(|| sandbox_refused.then(|| format!("sandbox-missing:{}", contract.tool)))
        .or_else(|| {
            admission_refused.then(|| crate::execution_policy::ADMISSION_UNAVAILABLE.into())
        });
        let unavailable_reason = match declared_absence.clone() {
            Some(AbsenceOutcome::Blocking(reason)) => Some(reason),
            _ => unavailable_reason,
        };
        if let Some(AbsenceOutcome::NonBlocking(note)) = &declared_absence {
            output.details.insert(
                "capabilityAbsence".into(),
                json!({
                    "tool": contract.tool,
                    "note": note,
                    "blocking": false,
                    "substitute": registry::host_capability(contract.tool)
                        .and_then(|capability| capability.class.substitute()),
                }),
            );
        }
        if let Some(reason) = &unavailable_reason {
            gaps.push(super::availability::unavailable_gap(reason));
            output.details.insert(
                super::availability::AVAILABILITY_DETAIL.into(),
                super::availability::unavailable_detail(reason),
            );
        }
        let mut coverage = output.coverage.take().unwrap_or_else(|| Coverage {
            denominator_digest: input.denominator.digest.clone(),
            expected: input.denominator.entries.len() as u64,
            examined: 0,
            gaps: gaps.clone(),
        });
        if coverage.denominator_digest != input.denominator.digest {
            gaps.push("denominator-digest-mismatch".into());
        }
        gaps.extend(coverage.gaps.iter().cloned());
        if matches!(declared_absence, Some(AbsenceOutcome::NonBlocking(_))) {
            // The absent declared tool is recorded only as its note. The process
            // text it produced is not a blocking gap or degradation; other
            // failures keep their gaps.
            let is_absence_text = |gap: &String| {
                gap.starts_with("missing executable: ")
                    || gap.starts_with("external-process:missing_executable")
                    || gap.starts_with("external-error:missing executable: ")
            };
            gaps.retain(|gap| !is_absence_text(gap));
            degradation.retain(|gap| !is_absence_text(gap));
            coverage.gaps.retain(|gap| !is_absence_text(gap));
        }
        gaps.sort();
        gaps.dedup();
        degradation.sort();
        degradation.dedup();
        let complete = process_ok && output.complete && gaps.is_empty() && coverage.complete();
        output
            .details
            .insert("check".into(), Value::String(contract.check.into()));
        output
            .details
            .insert("tool".into(), Value::String(contract.tool.into()));
        output.details.insert(
            "processState".into(),
            Value::String(execution.state.as_str().into()),
        );
        output.details.insert(
            "exitCode".into(),
            execution.exit_code.map(Value::from).unwrap_or(Value::Null),
        );
        output.details.insert(
            "stdoutBytes".into(),
            Value::from(execution.stdout.len() as u64),
        );
        output.details.insert(
            "stderrBytes".into(),
            Value::from(execution.stderr.len() as u64),
        );
        // Structural guarantee: a candidate-generator never emits findings.
        // Anything a parser routed there is demoted to an unadjudicated
        // candidate carrying its evidence, so the result stays valid.
        if contract.role.contains("candidate") && !output.findings.is_empty() {
            for finding in std::mem::take(&mut output.findings) {
                let id = finding.id.to_string();
                let evidence = output
                    .details
                    .get_mut("findingEvidence")
                    .and_then(Value::as_object_mut)
                    .and_then(|items| items.remove(&id))
                    .unwrap_or(Value::Null);
                if let Some(items) = output
                    .details
                    .get_mut("findingLocations")
                    .and_then(Value::as_object_mut)
                {
                    items.remove(&id);
                }
                output.candidates.push(json!({
                    "id": id,
                    "role": "candidate-generator",
                    "severityHint": finding.severity,
                    "evidence": evidence,
                    "evidenceStrength": "candidate",
                    "verdict": "UNADJUDICATED",
                    "adjudicationRequired": true,
                }));
            }
        }
        let candidates = std::mem::take(&mut output.candidates);
        output
            .details
            .insert("candidates".into(), Value::Array(candidates));
        output.details.insert(
            "commandShape".into(),
            Value::String(command_name(contract.command).into()),
        );
        if let Some(receipt_id) = execution.receipt_id {
            output
                .details
                .insert("receiptId".into(), Value::String(receipt_id));
        }
        if let Some(error) = execution.error {
            output.details.insert(
                "executionError".into(),
                json!({"state": error.state.as_str(), "message": error.message}),
            );
        }
        let status = if complete {
            if matches!(output.status, ProviderStatus::Ok) {
                ProviderStatus::Ok
            } else {
                ProviderStatus::Complete
            }
        } else if process_ok {
            output.status
        } else if unavailable_reason.is_some() || declared_absence.is_some() {
            ProviderStatus::Partial
        } else {
            ProviderStatus::Failed
        };
        let result = ProviderResult {
            schema_version: 1,
            provider: provider_id,
            applicable: true,
            required: provider.required,
            status,
            complete,
            coverage: Some(Coverage {
                denominator_digest: coverage.denominator_digest,
                expected: coverage.expected,
                examined: coverage.examined,
                gaps: gaps.clone(),
            }),
            findings: output.findings,
            coverage_gaps: gaps,
            degradation,
            details: output.details,
        };
        result.validate().map_err(|error| LegacyCheckError {
            provider_id: provider.id.clone(),
            check: contract.check.into(),
            state: LegacyCheckProcessState::Failed,
            message: error.to_string(),
        })?;
        Ok(result)
    }
}

/// Native Rust owner for all 33 frozen legacy provider IDs.
#[derive(Clone)]
pub struct NativeLegacyCheckExecutor {
    root: PathBuf,
    external_project_tool: Option<Arc<dyn ExternalProjectTool>>,
    fixture_policy_authorizer: Option<Arc<dyn rightkit_evidence_effects::PolicyAuthorizer>>,
    attested_runs: Option<Arc<AttestedRunsEnrollment>>,
    /// Shared across clones; created lazily under the system temp dir unless
    /// the host supplied one with `with_scratch`.
    scratch: Arc<Mutex<Option<Arc<AuditScratch>>>>,
}

impl std::fmt::Debug for NativeLegacyCheckExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeLegacyCheckExecutor")
            .field("root", &self.root)
            .field(
                "external_project_tool",
                &self.external_project_tool.is_some(),
            )
            .field("attested_runs", &self.attested_runs.is_some())
            .finish()
    }
}

impl NativeLegacyCheckExecutor {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            external_project_tool: None,
            fixture_policy_authorizer: None,
            attested_runs: None,
            scratch: Arc::new(Mutex::new(None)),
        }
    }

    /// Route all audit scratch (sandbox profiles, artifacts, reports, temp and
    /// cache files) into a host-provided directory outside the audited root.
    pub fn with_scratch(self, scratch: Arc<AuditScratch>) -> Self {
        *self.scratch.lock().expect("scratch lock") = Some(scratch);
        self
    }

    pub(crate) fn scratch(&self) -> Result<Arc<AuditScratch>, AuditError> {
        let mut slot = self.scratch.lock().expect("scratch lock");
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let created = Arc::new(AuditScratch::create(&self.root)?);
        *slot = Some(created.clone());
        Ok(created)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn with_external_project_tool(mut self, tool: Arc<dyn ExternalProjectTool>) -> Self {
        self.external_project_tool = Some(tool);
        self
    }

    /// Explicit trusted in-process SDK fixture/managed-preparation seam;
    /// never exposed by CLI/MCP.
    pub fn with_fixture_policy_authorizer(
        mut self,
        authorizer: Arc<dyn rightkit_evidence_effects::PolicyAuthorizer>,
    ) -> Self {
        self.fixture_policy_authorizer = Some(authorizer);
        self
    }

    /// Enable verified managed test runs using an explicitly loaded host pin.
    pub fn with_attested_runs(mut self, enrollment: AttestedRunsEnrollment) -> Self {
        self.attested_runs = Some(Arc::new(enrollment));
        self
    }

    pub async fn execute_async(
        &self,
        plan: &crate::FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
        cancellation: CancellationToken,
    ) -> Result<ProviderResult, AuditError> {
        let dispatcher = LegacyCheckDispatcher::new();
        let mut input = dispatcher
            .input(
                provider,
                inventory,
                self.root.clone(),
                None,
                None,
                &Value::Null,
            )
            .map_err(|error| AuditError::Provider(error.to_string()))?;
        let contract = spec(&provider.id).expect("validated above");
        if matches!(contract.command, CommandShape::Native { .. }) {
            return self.execute(provider, inventory);
        }
        // Runtime capture runs one browser invocation per requested surface
        // and builds its own evidence; it never goes through the single-run
        // parser path below.
        if contract.check == "outdated" {
            return node_outdated::execute(self, plan, provider, &input, cancellation).await;
        }
        if contract.check == "runtime" {
            return runtime_capture::execute(self, plan, provider, &input, cancellation).await;
        }
        if contract.check == "test" {
            if let Some(enrollment) = self.attested_runs.as_deref() {
                if let Err(error) = enrollment.validate() {
                    let execution =
                        invalid_test_enrollment(&input, contract.command, &error.to_string());
                    return dispatcher
                        .project_result(provider, &input, execution)
                        .map_err(|error| AuditError::Provider(error.to_string()));
                }
            }
        }
        let mut test_command = None;
        let mut test_command_source = None;
        if contract.check == "test" {
            if self.attested_runs.is_none() {
                let execution = unavailable_test_refusal(
                    &input,
                    "managed-test-trust-not-configured",
                    json!({"assurance":"attested-runs-required"}),
                );
                return dispatcher
                    .project_result(provider, &input, execution)
                    .map_err(|error| AuditError::Provider(error.to_string()));
            }
            match resolve_test_command_with_enrollment(
                &self.root,
                inventory,
                self.attested_runs.as_deref(),
            ) {
                Ok((resolved, source)) => {
                    test_command = Some(resolved);
                    test_command_source = Some(source);
                }
                Err(error) => {
                    if let ResolveError::NotConfigured(reason) = &error {
                        if reason.starts_with("managed-test-") {
                            let execution = unavailable_test_refusal(
                                &input,
                                reason,
                                json!({"assurance":"attested-runs-required","source":"frozen-test-command-resolution"}),
                            );
                            return dispatcher
                                .project_result(provider, &input, execution)
                                .map_err(|error| AuditError::Provider(error.to_string()));
                        }
                    }
                    let unavailable = matches!(
                        &error,
                        ResolveError::MissingExecutable(_) | ResolveError::NotConfigured(_)
                    );
                    let state = if unavailable {
                        LegacyCheckProcessState::MissingExecutable
                    } else {
                        LegacyCheckProcessState::Failed
                    };
                    let message = error.message();
                    let gap = if unavailable {
                        message.clone()
                    } else {
                        format!("test-source-input-invalid:{message}")
                    };
                    let mut output = empty_output(vec![gap.clone()]);
                    output.details.insert(
                        "testCommandResolution".into(),
                        json!({"status":"unavailable","reason":message.clone()}),
                    );
                    output.coverage = Some(Coverage {
                        denominator_digest: input.denominator.digest.clone(),
                        expected: input.denominator.entries.len() as u64,
                        examined: 0,
                        gaps: vec![gap.clone()],
                    });
                    let execution = terminal_execution(
                        &input,
                        contract.command,
                        TerminalOutcome {
                            state,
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
                    return dispatcher
                        .project_result(provider, &input, execution)
                        .map_err(|error| AuditError::Provider(error.to_string()));
                }
            }
        }
        if let Some(source) = test_command_source.as_ref() {
            let Some(tool) = &self.external_project_tool else {
                let mut execution = execute_external(&input, contract.command, now_ms());
                attach_test_command_source(&mut execution, test_command_source.as_ref());
                return dispatcher
                    .project_result(provider, &input, execution)
                    .map_err(|error| AuditError::Provider(error.to_string()));
            };
            let resolved = test_command.as_ref().expect("resolved Rust command");
            let scratch = self.scratch()?;
            let timeout = provider
                .bounds
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(120_000);
            let pinned_tool = scratch
                .owner_context()
                .map(|ctx| owner_request::OwnerPinnedTool {
                    inner: tool.as_ref(),
                    ctx,
                });
            let effective_tool: &dyn ExternalProjectTool = match &pinned_tool {
                Some(pinned) => pinned,
                None => tool.as_ref(),
            };
            let execution = disposable_copy::execute(
                effective_tool,
                disposable_copy::ManagedTestRequest {
                    plan_digest: plan.digest(),
                    preparation_authorizer: self.fixture_policy_authorizer.as_deref(),
                    root: &self.root,
                    command: resolved,
                    source,
                    provider,
                    inventory,
                    input: &input,
                    scratch: &scratch,
                    cancellation,
                    timeout_ms: timeout,
                    enrollment: self.attested_runs.as_deref(),
                },
            )
            .await;
            return dispatcher
                .project_result(provider, &input, execution)
                .map_err(|error| AuditError::Provider(error.to_string()));
        }
        let Some(tool) = &self.external_project_tool else {
            let mut execution = execute_external(&input, contract.command, now_ms());
            attach_test_command_source(&mut execution, test_command_source.as_ref());
            return dispatcher
                .project_result(provider, &input, execution)
                .map_err(|error| AuditError::Provider(error.to_string()));
        };
        let (executable, mut args) = test_command.as_ref().map_or_else(
            || {
                let (executable, args) = command_parts(contract.command);
                (executable.to_owned(), args)
            },
            |resolved| {
                (
                    resolved.executable.to_string_lossy().into_owned(),
                    resolved.args.clone(),
                )
            },
        );
        if contract.check == "ci_lint" {
            if input.denominator.entries.is_empty() {
                return Err(AuditError::Provider("ci-lint-denominator-empty".into()));
            }
            // Explicit frozen workflows also work in exported/snapshot trees
            // without .git. No repository discovery can widen this denominator.
            args.push("--".into());
            args.extend(
                input
                    .denominator
                    .entries
                    .iter()
                    .map(|entry| format!("./{}", entry.path)),
            );
        }
        // `gitleaks git` scans commit history and needs a repository. A tree
        // without `.git` (an exported archive, a fixture) is scanned as a
        // plain directory instead of failing with no report.
        if contract.check == "secrets" && !self.root.join(".git").exists() {
            if let Some(first) = args.first_mut() {
                if first.as_str() == "git" {
                    *first = "dir".into();
                }
            }
        }
        let scratch = self.scratch()?;
        let python_requirements = if contract.check == "py_deps_cve" {
            match python_requirements::prepare(&input, &scratch) {
                Ok(prepared) => {
                    args = prepared.args.clone();
                    input.artifacts = json!({(python_requirements::KEY):prepared.binding});
                    Some(prepared)
                }
                Err(reason) => {
                    let execution = python_input_refusal(&input, contract.command, &reason);
                    return dispatcher
                        .project_result(provider, &input, execution)
                        .map_err(|error| AuditError::Provider(error.to_string()));
                }
            }
        } else {
            None
        };
        if contract.check == "sast" {
            match semgrep::prepare(&input, provider, &scratch, &args) {
                Ok(prepared) => args = prepared,
                Err(execution) => {
                    return dispatcher
                        .project_result(provider, &input, *execution)
                        .map_err(|error| AuditError::Provider(error.to_string()))
                }
            }
        }
        let report_source = report_source_for(contract.check);
        // A file-backed report is never written into the project tree: the
        // executor owns a scratch dir for the run's lifetime and the tool is
        // pointed at it explicitly.
        let report_temp_dir = match report_source {
            ReportSource::File(_) => Some(
                ReportTempDir::create(&scratch.reports_dir(), contract.check).map_err(|error| {
                    AuditError::Provider(format!(
                        "failed to create report temp dir for {}: {error}",
                        contract.check
                    ))
                })?,
            ),
            ReportSource::Stdout | ReportSource::Stderr => None,
        };
        if let Some(dir) = &report_temp_dir {
            args.extend(report_args(&dir.path));
        }
        let request_id = format!(
            "audit:{}:{}:{}",
            provider.id,
            plan.digest(),
            inventory.digest
        );
        let (mut environment, mut environment_allowlist) = audit_environment(&scratch);
        if contract.check == "sast" {
            // Pinned Semgrep core enables rule prefilters by default. Its
            // supported extra flags are parsed after the Python CLI's -fast.
            environment.insert(
                "SEMGREP_CORE_EXTRA".into(),
                "-no_filter_irrelevant_rules".into(),
            );
            environment_allowlist.insert("SEMGREP_CORE_EXTRA".into());
        }
        let needs_sandbox = sandbox_required_check(contract.check);
        // Cargo uses 101 for denied lint diagnostics as well as launch/compiler
        // failures. Admit that raw exit only for the resolved frozen clippy
        // invocation; execution_from_receipt still requires diagnostic evidence.
        let mut exit_codes = accepted_exit_codes(contract.check);
        if contract.check == "lint"
            && resolve_request(&self.root, &executable, &args).is_ok_and(|resolved| {
                cargo_clippy_args(&resolved.args)
                    && resolve_request(&self.root, "cargo", &[]).is_ok_and(|cargo| {
                        cargo.executable == resolved.executable && cargo.digest == resolved.digest
                    })
            })
        {
            exit_codes.insert(101);
        }
        // Once the sandbox wrapper is the executable the adapter can no longer
        // see the tool it wraps, so the working directory the tool needs (a
        // nested Cargo workspace, `src-tauri`) is resolved here.
        let mut tool_cwd: Option<PathBuf> =
            test_command.as_ref().map(|resolved| resolved.cwd.clone());
        let rust_outdated_resolution = if contract.check == "cargo_outdated" {
            if let Ok(resolved) = resolve_request(&self.root, &executable, &args) {
                let timeout = provider
                    .bounds
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(120_000)
                    .min(120_000);
                let mut prepared = match rust_outdated::prepare(
                    &input,
                    inventory,
                    &resolved.cwd,
                    &scratch,
                    std::time::Instant::now() + std::time::Duration::from_millis(timeout),
                    &cancellation,
                ) {
                    Ok(prepared) => prepared,
                    Err(reason) => {
                        return dispatcher
                            .project_result(
                                provider,
                                &input,
                                rust_outdated::refusal(&input, contract.command, &reason),
                            )
                            .map_err(|error| AuditError::Provider(error.to_string()));
                    }
                };
                let runtime_environment = match prepared.bind_runtime() {
                    Ok(environment) => environment,
                    Err(reason) => {
                        return dispatcher
                            .project_result(
                                provider,
                                &input,
                                rust_outdated::refusal(&input, contract.command, &reason),
                            )
                            .map_err(|error| AuditError::Provider(error.to_string()));
                    }
                };
                for (name, path) in runtime_environment {
                    environment_allowlist.insert(name.clone());
                    environment.insert(name, path);
                }
                // Cargo may rewrite its lock while resolving newer registry
                // versions. Only this byte copy is its working directory.
                tool_cwd = Some(prepared.cwd.clone());
                for (name, path) in [
                    ("HOME", scratch.root().join("home")),
                    ("USERPROFILE", scratch.root().join("home")),
                    ("CARGO_HOME", scratch.cache_dir().join("cargo-home")),
                ] {
                    make_private_dir(&path).map_err(|error| {
                        AuditError::Provider(format!("cargo-outdated-runtime-unavailable:{error}"))
                    })?;
                    environment.insert(name.into(), path.to_string_lossy().into_owned());
                    environment_allowlist.insert(name.into());
                }
                Some(prepared)
            } else {
                None // Preserve the actual missing-executable SDK receipt.
            }
        } else {
            None
        };
        // An active owner provides the containment (rightkit-sandbox) and the
        // executable pin; the macOS `sandbox-exec` wrapper must not also wrap it.
        let owner_ctx = scratch.owner_context();
        let (executable, args, sandbox_receipt, version_args) =
            if needs_sandbox && owner_ctx.is_none() {
                let mode = sandbox_mode_for_check(contract.check);
                let profile_dir = scratch.sandbox_dir();
                // `executable` here is still the bare tool name (e.g. "jscpd").
                // sandbox-exec runs the wrapped command with a scrubbed
                // environment, so a bare name relying on PATH lookup inside the
                // sandbox is not guaranteed to resolve (node_modules/.bin tools
                // in particular are not on PATH at all). Resolve to the same
                // sealed absolute path `AuditExternalProjectTool::execute` would
                // resolve later, and wrap *that* path so both the sandboxed run
                // and its `--version` probe target a real, fixed executable.
                // Only macOS wraps in sandbox-exec, which scrubs PATH, so resolve
                // the tool to its sealed absolute path there.
                // If the tool cannot be resolved (for example `project-types` in a
                // tree with no tsconfig.json), do not wrap the bare symbolic name:
                // `sandbox-exec -- project-types` would fail its version probe and
                // be misreported as an unqualified executable. Leaving the request
                // unwrapped lets `AuditExternalProjectTool` report the real
                // resolution failure as a typed gap.
                let wrap_target: Option<(String, Vec<String>)> = if cfg!(target_os = "macos") {
                    resolve_request(&self.root, &executable, &args)
                        .ok()
                        .map(|resolved| {
                            if rust_outdated_resolution.is_none() {
                                tool_cwd = Some(resolved.cwd.clone());
                            }
                            (
                                resolved.executable.to_string_lossy().into_owned(),
                                resolved.args,
                            )
                        })
                } else {
                    Some((executable.to_string(), args.clone()))
                };
                let authenticated = wrap_target.map(|(resolved_executable, resolved_args)| {
                    rightkit_evidence_effects::authenticate_sandbox(
                        &resolved_executable,
                        &resolved_args,
                        &self.root.to_string_lossy(),
                        mode,
                        &profile_dir,
                    )
                });
                match authenticated {
                    Some(Ok(auth)) => {
                        // The executor's identity check re-invokes the resolved
                        // `executable` with `--version` to confirm it is the
                        // real tool (executor.rs's version-probe qualification).
                        // Once `executable` is `sandbox-exec`, bare `--version`
                        // is not a valid `sandbox-exec` invocation (it requires
                        // `-f <profile> -- <command>` first) and the probe
                        // fails as an unqualified/unsealed executable even
                        // though the wrapped command itself is fine. Route the
                        // probe through the same wrapper prefix so it actually
                        // exercises the real tool's `--version`.
                        // `wrapped_args` is `["-f", profile, "--", executable,
                        // ...check_args]` (see `rightkit_evidence_effects::sandbox`); keep
                        // only the fixed sandbox-invocation prefix (the first
                        // four elements) plus the real executable, so the probe
                        // asks the actual tool for its version rather than
                        // re-running the check's own argv with `--version`
                        // tacked on.
                        let mut probe_args: Vec<String> =
                            auth.wrapped_args.iter().take(4).cloned().collect();
                        probe_args.push(legacy_version_probe_flag(contract.check).into());
                        (
                            auth.wrapped_executable,
                            auth.wrapped_args,
                            Some(rightkit_evidence_effects::SandboxReceipt {
                                id: auth.id,
                                network: auth.network,
                                network_enabled: auth.network_enabled,
                                filesystem_scope: auth.filesystem_scope,
                            }),
                            Some(probe_args),
                        )
                    }
                    Some(Err(_)) | None => {
                        // Typed degradation: no authenticator is available on
                        // this host/platform. Leave sandbox unset so the
                        // effects executor keeps refusing rather than run the
                        // check unsandboxed.
                        (executable.to_string(), args, None, None)
                    }
                }
            } else {
                (executable.to_string(), args, None, None)
            };
        if let Some(resolved) = &test_command {
            // Sandbox wrapping can resolve an absolute executable relative to
            // the repository root; preserve the frozen runner's selected cwd.
            tool_cwd = Some(resolved.cwd.clone());
        }
        // Owner-backed admission: bind the run's frozen plan, resolve the tool to
        // its canonical path and take the executable pin from the host policy
        // entry (never from the file about to run). No policy entry, no request.
        let mut owner_pin: Option<crate::host_owner::ToolPin> = None;
        let (executable, args, environment, environment_allowlist) = if let Some(ctx) = &owner_ctx {
            let gate = |state: LegacyCheckProcessState, gap: String| {
                let mut output = empty_output(vec![gap.clone()]);
                output.coverage = Some(Coverage {
                    denominator_digest: input.denominator.digest.clone(),
                    expected: input.denominator.entries.len() as u64,
                    examined: 0,
                    gaps: vec![gap.clone()],
                });
                let execution = terminal_execution(
                    &input,
                    contract.command,
                    TerminalOutcome {
                        state,
                        exit_code: None,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                        parser_ok: false,
                        error: Some(&gap),
                    },
                    output,
                    vec![gap.clone()],
                    now_ms(),
                );
                dispatcher
                    .project_result(provider, &input, execution)
                    .map_err(|error| AuditError::Provider(error.to_string()))
            };
            if let Err(error) = ctx.plan().bind(plan.digest()) {
                return gate(
                    LegacyCheckProcessState::Unauthorized,
                    format!("owner-plan-binding-conflict:{error}"),
                );
            }
            let resolved = match resolve_request(&self.root, &executable, &args) {
                Ok(resolved) => resolved,
                Err(error) => {
                    let state = match error {
                        ResolveError::MissingExecutable(_) | ResolveError::NotConfigured(_) => {
                            LegacyCheckProcessState::MissingExecutable
                        }
                        ResolveError::Unavailable(_) => LegacyCheckProcessState::Failed,
                    };
                    return gate(state, error.message());
                }
            };
            let Ok(canonical) = std::fs::canonicalize(&resolved.executable) else {
                return gate(
                    LegacyCheckProcessState::MissingExecutable,
                    format!("owner-policy-missing-tool:{executable}"),
                );
            };
            let Some(pin) = ctx.pin_for(provider.id.as_str(), &canonical) else {
                return gate(
                    LegacyCheckProcessState::Unauthorized,
                    format!("owner-policy-missing-tool:{executable}"),
                );
            };
            if rust_outdated_resolution.is_none() {
                tool_cwd = Some(resolved.cwd.clone());
            }
            // Only environment names the policy entry admits reach the tool.
            let mut environment = environment;
            let mut environment_allowlist = environment_allowlist;
            environment.retain(|name, _| pin.environment_names.contains(name));
            environment_allowlist.retain(|name| pin.environment_names.contains(name));
            let executable = canonical.to_string_lossy().into_owned();
            owner_pin = Some(pin.clone());
            (
                executable,
                resolved.args,
                environment,
                environment_allowlist,
            )
        } else {
            (executable, args, environment, environment_allowlist)
        };
        // `cargo-outdated` is a cargo subcommand binary: its identity probe
        // is `cargo-outdated outdated --version`, not `cargo-outdated --version`.
        let version_args = if contract.check == "cargo_outdated" {
            Some(match version_args {
                Some(mut probe) => {
                    let at = probe.len().saturating_sub(1);
                    probe.insert(at, "outdated".into());
                    probe
                }
                None => vec!["outdated".into(), "--version".into()],
            })
        } else {
            version_args
        };
        let request_cwd = tool_cwd.unwrap_or_else(|| self.root.clone());
        let request_cwd = if owner_pin.is_some() {
            std::fs::canonicalize(&request_cwd).unwrap_or(request_cwd)
        } else {
            request_cwd
        };
        let request = ExternalToolRequest {
            request_id,
            provider_id: provider.id.clone(),
            plan_id: plan.digest().into(),
            policy_id: if owner_pin.is_some() {
                crate::execution_policy::OWNER_POLICY_ID.into()
            } else {
                provider
                    .configuration
                    .get("policyId")
                    .and_then(Value::as_str)
                    .unwrap_or("audit")
                    .into()
            },
            task_id: Some(contract.check.into()),
            executable,
            args,
            cwd: request_cwd.to_string_lossy().into_owned(),
            shell: false,
            expected_digest: owner_pin.as_ref().map(|pin| pin.digest.clone()),
            accepted_exit_codes: exit_codes,
            version_requirement: test_command_source
                .as_ref()
                .and_then(|source| source.get("versionRequirement"))
                .and_then(Value::as_str)
                .map(|version| {
                    if contract.check == "test" {
                        format!("exact:{version}")
                    } else {
                        version.to_owned()
                    }
                })
                .or_else(|| (contract.check == "sast").then(|| "exact:1.141.0".into())),
            environment,
            environment_allowlist,
            // Checks in `sandbox_required_check` now carry an authenticated
            // `sandbox-exec` receipt on macOS (see `rightkit_evidence_effects::sandbox`).
            // On hosts/platforms without an authenticator, `sandbox_receipt`
            // stays `None` and the effects executor refuses the check as
            // typed degradation. Safe read-only git and gitleaks checks
            // remain executable under the explicit Audit policy without a
            // sandbox.
            requires_network_sandbox: needs_sandbox || owner_ctx.is_some(),
            sandbox: match &owner_ctx {
                Some(ctx) => Some(ctx.sandbox_receipt()),
                None => sandbox_receipt,
            },
            timeout_ms: provider
                .bounds
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(120_000),
            stdout_limit: provider
                .bounds
                .get("stdoutLimit")
                .and_then(Value::as_u64)
                .unwrap_or(8 * 1024 * 1024) as usize,
            stderr_limit: provider
                .bounds
                .get("stderrLimit")
                .and_then(Value::as_u64)
                .unwrap_or(8 * 1024 * 1024) as usize,
            version_args: version_args
                .unwrap_or_else(|| vec![legacy_version_probe_flag(contract.check).into()]),
            ..ExternalToolRequest::default()
        };
        let outdated_input = (contract.check == "cargo_outdated").then(|| {
            rust_outdated_resolution.as_ref().map_or_else(
                || rust_outdated::capture(&input, inventory, Path::new(&request.cwd)),
                rust_outdated::Prepared::before,
            )
        });
        let receipt = tool.execute(request, cancellation).await;
        let owner_admitted = receipt.policy.as_ref().is_some_and(|policy| {
            policy.allowed && policy.id == crate::execution_policy::OWNER_POLICY_ID
        });
        let report_artifact = report_temp_dir
            .as_ref()
            .and_then(|dir| read_report_artifact(&dir.path, report_source));
        // Drop (and remove) the scratch dir now that the report has been
        // read back into memory, rather than leaving it until the process
        // exits.
        drop(report_temp_dir);
        let python_sources_unchanged = python_requirements
            .as_ref()
            .is_none_or(|prepared| prepared.unchanged(&input));
        let mut execution = execution_from_receipt(
            &input,
            contract.command,
            &[scratch.artifacts_dir().as_path(), self.root.as_path()],
            receipt,
            report_source,
            report_artifact,
            test_command_source,
        );
        // The executed toolchain is the admitted host-policy entry (tool name and
        // policy version, else pinned digest), never a value the tool reports.
        if let (true, Some(pin)) = (owner_admitted, owner_pin.as_ref()) {
            if let Some(Value::Object(receipt)) = execution
                .output
                .as_mut()
                .and_then(|output| output.details.get_mut("executionReceipt"))
            {
                receipt.insert(
                    "tool".into(),
                    json!({
                        "name": pin.name, "version": pin.version, "digest": pin.digest,
                        "source": "host-owner-policy",
                    }),
                );
            }
        }
        if !python_sources_unchanged {
            if let Some(output) = execution.output.as_mut() {
                output.complete = false;
                output.findings.clear();
                output.candidates.clear();
                output.details.insert("findingsCount".into(), Value::Null);
                output
                    .coverage_gaps
                    .push("python-requirements-input-drift".into());
                if let Some(coverage) = output.coverage.as_mut() {
                    coverage.examined = 0;
                    coverage.gaps.push("python-requirements-input-drift".into());
                }
            }
        }
        if let Some(before) = outdated_input {
            rust_outdated::reconcile(
                &input,
                inventory,
                before,
                rust_outdated_resolution,
                &mut execution,
            );
        }
        dispatcher
            .project_result(provider, &input, execution)
            .map_err(|error| AuditError::Provider(error.to_string()))
    }

    pub fn execute(
        &self,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        let dispatcher = LegacyCheckDispatcher::new();
        let input = dispatcher
            .input(
                provider,
                inventory,
                self.root.clone(),
                None,
                None,
                &Value::Null,
            )
            .map_err(|error| AuditError::Provider(error.to_string()))?;
        let contract = spec(&provider.id).expect("validated above");
        let execution = if contract.check == "test" {
            match self
                .attested_runs
                .as_deref()
                .map(AttestedRunsEnrollment::validate)
                .transpose()
            {
                Err(error) => invalid_test_enrollment(&input, contract.command, &error.to_string()),
                Ok(None) => unavailable_test_refusal(
                    &input,
                    "managed-test-trust-not-configured",
                    json!({"assurance":"attested-runs-required","entry":"native-sync"}),
                ),
                Ok(Some(())) => unavailable_test_refusal(
                    &input,
                    "managed-test-attested-executor-unavailable",
                    json!({"assurance":"attested-runs-required","entry":"native-sync"}),
                ),
            }
        } else {
            execute_input(&input, contract)
        };
        dispatcher
            .project_result(provider, &input, execution)
            .map_err(|error| AuditError::Provider(error.to_string()))
    }
}

fn python_input_refusal(
    input: &LegacyCheckInput,
    command: CommandShape,
    reason: &str,
) -> LegacyCheckExecution {
    let reason = format!("python-requirements-input-unavailable:{reason}");
    let gap = super::availability::unavailable_gap(&reason);
    let mut output = empty_output(vec![gap.clone()]);
    output.details.insert(
        python_requirements::KEY.into(),
        json!({"status":"unavailable","reason":reason}),
    );
    output.details.insert(
        super::availability::AVAILABILITY_DETAIL.into(),
        super::availability::unavailable_detail(&reason),
    );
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
            state: LegacyCheckProcessState::Failed,
            exit_code: None,
            stdout: vec![],
            stderr: vec![],
            parser_ok: false,
            error: Some(&reason),
        },
        output,
        vec![gap],
        now_ms(),
    );
    if let Some(output) = execution.output.as_mut() {
        if let Some(receipt) = output.details.get_mut("executionReceipt") {
            receipt["parser"]["attempted"] = json!(false);
        }
    }
    execution
}

fn sandbox_required_check(check: &str) -> bool {
    matches!(
        check,
        "build"
            | "test"
            | "lint"
            | "types"
            | "dead_code"
            | "duplication"
            | "ci_lint"
            | "docker"
            | "sast"
            | "swift_lint"
            | "js_licenses"
            | "cargo_unsafe"
            | "cargo_unused_deps"
            | "deps_cve"
            | "py_deps_cve"
            | "cargo_audit"
            | "cargo_deny"
            | "cargo_outdated"
    )
}

/// Network-dependent advisory checks query a registry or vulnerability
/// database and must keep network access; the sandbox instead denies writes
/// under the project root so they cannot execute or mutate project code.
/// Every other sandboxed check executes target-project code, so network is
/// denied instead. Tests also deny writes beneath the audited root.
fn sandbox_mode_for_check(check: &str) -> rightkit_evidence_effects::SandboxMode {
    if check == "test" {
        rightkit_evidence_effects::SandboxMode::DenyNetworkDenyProjectWrite
    } else if matches!(
        check,
        "deps_cve" | "py_deps_cve" | "cargo_audit" | "cargo_deny" | "outdated" | "cargo_outdated"
    ) {
        rightkit_evidence_effects::SandboxMode::AllowNetworkDenyProjectWrite
    } else {
        rightkit_evidence_effects::SandboxMode::DenyNetwork
    }
}

fn accepted_exit_codes(check: &str) -> BTreeSet<i32> {
    match check {
        "repo" | "build" | "sast" | "cargo_outdated" => [0].into_iter().collect(),
        // A normally exited test runner with non-zero code is a completed
        // test result with a failing-test finding, not a launch failure.
        "test" => (0..=255).collect(),
        // cargo-deny exposes a four-check bitset; completion is reconciled below.
        "cargo_deny" => (0..=15).collect(),
        "debt_markers" | "secrets" | "deps_cve" | "cargo_unused_deps" => {
            [0, 1].into_iter().collect()
        }
        _ => [0, 1, 2].into_iter().collect(),
    }
}

fn cargo_clippy_args(args: &[String]) -> bool {
    args.iter().map(String::as_str).eq([
        "clippy",
        "--all-targets",
        "--message-format=json",
        "--",
        "-D",
        "warnings",
    ])
}
