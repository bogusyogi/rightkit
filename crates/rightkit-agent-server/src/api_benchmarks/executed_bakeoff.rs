use super::*;

pub(super) const MAX_TASKS: usize = 32;
pub(super) const MAX_PROMPT_BYTES_PER_TASK: usize = 64 * 1024;
pub(super) const MAX_TOTAL_PROMPT_BYTES: usize = 512 * 1024;
pub(super) const MAX_EXPECTED_OUTPUT_BYTES_PER_TASK: usize = 1024 * 1024;
pub(super) const MAX_TOTAL_EXPECTED_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_EXECUTION_OUTPUT_BYTES: usize = 1024 * 1024;
pub(super) const MAX_SYNTHESIS_DRAFT_BYTES: usize = 256 * 1024;
pub(super) const MAX_CONTEXT_TOKENS: u64 = 10_000_000;
pub(super) const MAX_TIMEOUT_SECONDS: u64 = 3_600;
pub(super) const DEFAULT_TIMEOUT_SECONDS: u64 = 900;
pub(super) const MAX_COST_LIMIT_USD: f64 = 100.0;
pub(super) const MAX_VERIFIER_ARGS: usize = 32;
pub(super) const MAX_VERIFIER_ARG_BYTES: usize = 4 * 1024;
pub(super) const VERIFIER_TIMEOUT_SECONDS: u64 = 120;
pub(super) const RESPONSE_ARTIFACT_NAME: &str = "response";
pub(super) const VERIFIER_COMMAND_ARTIFACT: &str = "verifier-command";
pub(super) const RESPONSE_DEFECT_ID: &str = "response_mismatch";

pub(super) static RUN_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExecutedBakeoffBody {
    pub(super) suite_namespace: String,
    pub(super) workspace_root: String,
    pub(super) candidate_roles: Vec<String>,
    pub(super) baseline_role: String,
    pub(super) tasks: Vec<ExecutedBakeoffTaskBody>,
    #[serde(default)]
    pub(super) gate: ExecutedBakeoffGateBody,
    /// Optional exact host/corpus bindings for ADP-076 projection. No
    /// defaults are synthesized: absent bindings remain a typed refusal.
    #[serde(default)]
    pub(super) membrane_comparison: Option<MembraneComparisonBindings>,
    #[serde(default = "default_timeout_seconds")]
    pub(super) timeout_seconds: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ExecutedBakeoffTaskBody {
    pub(super) case_nonce: String,
    pub(super) prompt: String,
    #[serde(default)]
    pub(super) expected_output: Option<String>,
    #[serde(default)]
    pub(super) coding_verifier: Option<ExecutedCodingVerifierBody>,
    #[serde(default)]
    pub(super) workspace_root: Option<String>,
    #[serde(default)]
    pub(super) context_tokens: u64,
    #[serde(default = "default_context_class")]
    pub(super) context_class: ContextClass,
    #[serde(default)]
    pub(super) context_cohort: Option<String>,
    #[serde(default)]
    pub(super) candidate_cost_limit_usd: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ExecutedCodingVerifierBody {
    pub(super) command: Vec<String>,
    #[serde(default)]
    pub(super) required_artifacts: Vec<ExecutedRequiredArtifactBody>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ExecutedRequiredArtifactBody {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) expected_output: String,
}

#[derive(Debug, Clone)]
pub(super) struct RuntimeCodingVerifier {
    pub(super) command: Vec<String>,
    pub(super) required_artifacts: Vec<(String, String)>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ExecutedBakeoffGateBody {
    #[serde(default)]
    pub(super) minimum_verified_completion_rate: Option<f64>,
    #[serde(default)]
    pub(super) minimum_completion_rate_delta_vs_baseline: Option<f64>,
    #[serde(default)]
    pub(super) maximum_escalation_rate: Option<f64>,
    #[serde(default)]
    pub(super) minimum_tool_call_efficiency: Option<f64>,
    #[serde(default)]
    pub(super) maximum_review_false_positive_rate: Option<f64>,
    #[serde(default)]
    pub(super) maximum_long_context_degradation_rate: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecutedBakeoffResponse {
    pub(crate) report: BakeoffReport,
    pub(crate) decision: BakeoffGateDecision,
    pub(crate) membrane_comparison: serde_json::Value,
    pub(crate) runs: Vec<ExecutedRunArtifact>,
}

/// What one candidate or baseline execution left behind, for the corpus response's per-run
/// artifacts. `None` token or cost fields mean the provider reported nothing, never zero.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecutedRunArtifact {
    pub(crate) case_nonce: String,
    pub(crate) role: String,
    pub(crate) completed: bool,
    /// The run's observed cost went over the request's cost limit.
    pub(crate) budget: bool,
    pub(crate) input_tokens: Option<u64>,
    pub(crate) cached_input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) observed_cost_usd: Option<f64>,
    pub(crate) trace_path: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ExecutedBakeoffRuntimeConfig {
    /// Side map filled by each execution, drained by `run_live_executed_bakeoff` into
    /// `ExecutedBakeoffResponse.runs`. Keyed by (case nonce, role). `ExecutionRecord` belongs to
    /// the orchestration crate and carries none of this, and the config is the one value both
    /// executors share.
    pub(super) run_artifacts:
        Arc<std::sync::Mutex<BTreeMap<(String, String), ExecutedRunArtifact>>>,
    pub(super) task_case_nonces: BTreeMap<String, String>,
    pub(super) run_directory_id: String,
    pub(super) workspace_root: String,
    pub(super) task_workspace_roots: BTreeMap<String, String>,
    pub(super) coding_verifiers: BTreeMap<String, RuntimeCodingVerifier>,
    pub(super) candidate_roles: Vec<String>,
    pub(super) baseline_role: String,
}

impl ExecutedBakeoffRuntimeConfig {
    pub(super) fn workspace_root_for(&self, task_id: &str) -> &str {
        self.task_workspace_roots
            .get(task_id)
            .map(String::as_str)
            .unwrap_or(&self.workspace_root)
    }

    pub(super) fn coding_verifier_for(&self, task_id: &str) -> Option<&RuntimeCodingVerifier> {
        self.coding_verifiers.get(task_id)
    }
}

#[async_trait]
pub(crate) trait ExecutedBakeoffRuntime: Send + Sync {
    async fn execute(
        &self,
        state: &DaemonState,
        topology: ExecutionTopology,
        request: &ExecutionRequest,
        config: &ExecutedBakeoffRuntimeConfig,
    ) -> Result<ExecutionRecord, String>;
}

pub(crate) struct DaemonExecutedBakeoffRuntime;

#[derive(Clone)]
pub(super) struct RuntimeBakeoffExecutor {
    pub(super) state: DaemonState,
    pub(super) runtime: Arc<dyn ExecutedBakeoffRuntime>,
    pub(super) config: ExecutedBakeoffRuntimeConfig,
    pub(super) descriptor: ExecutorDescriptor,
}

impl RuntimeBakeoffExecutor {
    pub(super) fn new(
        state: DaemonState,
        runtime: Arc<dyn ExecutedBakeoffRuntime>,
        config: ExecutedBakeoffRuntimeConfig,
        name: &str,
        topology: ExecutionTopology,
    ) -> Self {
        Self {
            state,
            runtime,
            config,
            descriptor: ExecutorDescriptor {
                name: name.to_string(),
                topology,
                evidence_source: EvidenceSource::LiveExecution,
            },
        }
    }
}

#[async_trait]
impl BakeoffExecutor for RuntimeBakeoffExecutor {
    fn descriptor(&self) -> &ExecutorDescriptor {
        &self.descriptor
    }

    async fn execute(&self, request: &ExecutionRequest) -> Result<ExecutionRecord, BakeoffError> {
        self.runtime
            .execute(&self.state, self.descriptor.topology, request, &self.config)
            .await
            .map_err(|message| BakeoffError::Executor {
                executor: self.descriptor.name.clone(),
                task_id: request.task_id.as_str().to_string(),
                message,
            })
    }
}

pub(super) async fn run_executed_bakeoff_handler(
    State(state): State<DaemonState>,
    headers: HeaderMap,
    Json(body): Json<ExecutedBakeoffBody>,
) -> Result<Json<ExecutedBakeoffResponse>, Refused> {
    enforce_trusted_source_authority(&headers).map_err(Refused::from)?;
    if body.timeout_seconds == 0 || body.timeout_seconds > MAX_TIMEOUT_SECONDS {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let timeout = body.timeout_seconds;
    let run = run_live_executed_bakeoff(state, body);
    match tokio::time::timeout(Duration::from_secs(timeout), run).await {
        Ok(Ok(response)) => Ok(Json(response)),
        // The executor's or verifier's own message goes back with the status, as the corpus
        // route does, so a caller can say why the run failed.
        Ok(Err(BakeoffFailure {
            status,
            reason: Some(reason),
        })) => Err((status, Json(serde_json::json!({ "error": reason }))).into()),
        Ok(Err(failure)) => Err(failure.status.into()),
        Err(_) => Err(StatusCode::GATEWAY_TIMEOUT.into()),
    }
}

/// Why an executed bakeoff did not produce a report: the HTTP status, and the executor's or
/// verifier's own message when one failed, so a caller can say why instead of a bare 502.
pub(crate) struct BakeoffFailure {
    pub(crate) status: StatusCode,
    pub(crate) reason: Option<String>,
}

impl From<StatusCode> for BakeoffFailure {
    fn from(status: StatusCode) -> Self {
        Self {
            status,
            reason: None,
        }
    }
}

pub(crate) async fn run_live_executed_bakeoff(
    state: DaemonState,
    body: ExecutedBakeoffBody,
) -> Result<ExecutedBakeoffResponse, BakeoffFailure> {
    validate_bakeoff_body(&state, &body)?;
    let private_secret = private_corpus_secret(&state.token, &body.suite_namespace);
    let default_limit = lock_recover(&state.settings, "settings").per_task_max_usd;
    let mut tasks = Vec::with_capacity(body.tasks.len());
    let mut task_workspace_roots = BTreeMap::new();
    let mut coding_verifiers = BTreeMap::new();
    let mut task_case_nonces = BTreeMap::new();
    for row in &body.tasks {
        let verification = match (&row.expected_output, &row.coding_verifier) {
            (Some(expected), None) => VerificationContract {
                required_artifacts: vec![ArtifactRequirement::exact_text(
                    RESPONSE_ARTIFACT_NAME,
                    expected,
                    RESPONSE_DEFECT_ID,
                )],
            },
            (None, Some(verifier)) => {
                let mut required_artifacts = vec![ArtifactRequirement::exact_text(
                    "verifier-command",
                    "success",
                    "verifier_command_failed",
                )];
                required_artifacts.extend(verifier.required_artifacts.iter().map(|artifact| {
                    ArtifactRequirement::exact_text(
                        &artifact.name,
                        &artifact.expected_output,
                        format!("artifact_mismatch:{}", artifact.name),
                    )
                }));
                VerificationContract { required_artifacts }
            }
            _ => return Err(StatusCode::BAD_REQUEST.into()),
        };
        let mut task = EvaluationTask::new(
            TaskIdentity {
                suite_namespace: &body.suite_namespace,
                private_corpus_secret: &private_secret,
                case_nonce: &row.case_nonce,
            },
            row.prompt.clone(),
            verification,
        )
        .map_err(|_| StatusCode::BAD_REQUEST)?;
        let measured_context_tokens =
            rightkit_llm::agent_providers::client::capacity::measure_o200k_base(&row.prompt);
        if row.context_tokens > 0 && row.context_tokens != measured_context_tokens {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        task.context_tokens = measured_context_tokens;
        task.context_class = row.context_class;
        task.context_cohort = row.context_cohort.clone();
        task.candidate_cost_limit_usd =
            effective_candidate_limit(row.candidate_cost_limit_usd, default_limit);
        if let Some(workspace_root) = row.workspace_root.as_deref() {
            let workspace_root = canonical_bakeoff_workspace(workspace_root)?;
            task_workspace_roots.insert(task.id.as_str().to_string(), workspace_root);
        }
        if let Some(verifier) = &row.coding_verifier {
            coding_verifiers.insert(
                task.id.as_str().to_string(),
                RuntimeCodingVerifier {
                    command: verifier.command.clone(),
                    required_artifacts: verifier
                        .required_artifacts
                        .iter()
                        .map(|artifact| (artifact.name.clone(), artifact.path.clone()))
                        .collect(),
                },
            );
        }
        task_case_nonces.insert(task.id.as_str().to_string(), row.case_nonce.clone());
        tasks.push(task);
    }

    let run_artifacts = Arc::new(std::sync::Mutex::new(BTreeMap::new()));
    let runtime_config = ExecutedBakeoffRuntimeConfig {
        run_artifacts: run_artifacts.clone(),
        task_case_nonces,
        run_directory_id: rightkit_agent_engine_protocol::uuid_v7(),
        workspace_root: body.workspace_root,
        task_workspace_roots,
        coding_verifiers,
        candidate_roles: body.candidate_roles,
        baseline_role: body.baseline_role,
    };
    let runtime: Arc<dyn ExecutedBakeoffRuntime> = Arc::new(DaemonExecutedBakeoffRuntime);
    let candidate = RuntimeBakeoffExecutor::new(
        state.clone(),
        runtime.clone(),
        runtime_config.clone(),
        &crate::host_identity::prefixed("routed-orchestration"),
        ExecutionTopology::RoutedOrchestrated,
    );
    let baseline = RuntimeBakeoffExecutor::new(
        state,
        runtime,
        runtime_config,
        &crate::host_identity::prefixed("same-cost-single-agent"),
        ExecutionTopology::SingleAgent,
    );
    let report = run_executed_bakeoff(&candidate, &baseline, &ArtifactDigestVerifier, &tasks)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "executed bakeoff failed");
            BakeoffFailure {
                status: map_bakeoff_error(&error),
                reason: Some(error.to_string()),
            }
        })?;
    let gate = BakeoffGateConfig {
        evidence_policy: EvidencePolicy::LiveOnly,
        require_same_cost_comparison: true,
        minimum_verified_completion_rate: body.gate.minimum_verified_completion_rate,
        minimum_completion_rate_delta_vs_baseline: body
            .gate
            .minimum_completion_rate_delta_vs_baseline,
        maximum_escalation_rate: body.gate.maximum_escalation_rate,
        minimum_tool_call_efficiency: body.gate.minimum_tool_call_efficiency,
        maximum_review_false_positive_rate: body.gate.maximum_review_false_positive_rate,
        maximum_long_context_degradation_rate: body.gate.maximum_long_context_degradation_rate,
    };
    let decision = evaluate_bakeoff(&report, &gate);
    let membrane_comparison = match body.membrane_comparison {
        Some(bindings) => match to_membrane_comparison(&report, bindings, true) {
            Ok(request) => serde_json::to_value(request).unwrap_or_else(|_| serde_json::json!({
                "status": "refused", "reason": "membrane comparison request serialization failed"
            })),
            Err(error) => serde_json::json!({
                "status": "refused", "reason": error.to_string()
            }),
        },
        None => serde_json::json!({
            "status": "unavailable",
            "reason": "ADP-076 host/corpus comparison bindings were not supplied"
        }),
    };
    let runs = std::mem::take(&mut *lock_recover(&run_artifacts, "bakeoff.run_artifacts"))
        .into_values()
        .collect();
    Ok(ExecutedBakeoffResponse {
        report,
        decision,
        membrane_comparison,
        runs,
    })
}

pub(super) fn validate_bakeoff_body(
    state: &DaemonState,
    body: &ExecutedBakeoffBody,
) -> Result<(), StatusCode> {
    if body.suite_namespace.trim().is_empty() || body.suite_namespace.len() > 128 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let workspace = Path::new(body.workspace_root.trim());
    if body.workspace_root.trim().is_empty()
        || crate::api_stores::is_unknown_network_root(&body.workspace_root)
        || !workspace.is_dir()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if body.timeout_seconds == 0 || body.timeout_seconds > MAX_TIMEOUT_SECONDS {
        return Err(StatusCode::BAD_REQUEST);
    }
    if body.tasks.is_empty() || body.tasks.len() > MAX_TASKS {
        return Err(StatusCode::BAD_REQUEST);
    }
    if body.candidate_roles.len() < 2 || body.candidate_roles.len() > 4 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut roles = HashSet::new();
    for role in &body.candidate_roles {
        let role = role.trim();
        if role.is_empty()
            || role.len() > 64
            || !roles.insert(role.to_string())
            || state.agent_registry.get(role).is_none()
        {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    let baseline_role = body.baseline_role.trim();
    if baseline_role.is_empty()
        || baseline_role.len() > 64
        || state.agent_registry.get(baseline_role).is_none()
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let mut nonces = HashSet::new();
    let mut total_prompt = 0usize;
    let mut total_expected = 0usize;
    for task in &body.tasks {
        if task.case_nonce.trim().is_empty()
            || task.case_nonce.len() > 128
            || !nonces.insert(task.case_nonce.trim())
            || task.prompt.trim().is_empty()
            || task.prompt.len() > MAX_PROMPT_BYTES_PER_TASK
            || task
                .expected_output
                .as_ref()
                .is_some_and(|value| value.len() > MAX_EXPECTED_OUTPUT_BYTES_PER_TASK)
            || !valid_task_verifier(task)
            || task.context_tokens > MAX_CONTEXT_TOKENS
            || task
                .context_cohort
                .as_ref()
                .is_some_and(|value| value.len() > 128)
            || !valid_cost_limit(task.candidate_cost_limit_usd)
            || task
                .workspace_root
                .as_deref()
                .is_some_and(|path| canonical_bakeoff_workspace(path).is_err())
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        total_prompt = total_prompt.saturating_add(task.prompt.len());
        total_expected = total_expected.saturating_add(
            task.expected_output.as_ref().map_or(0, String::len)
                + task
                    .coding_verifier
                    .as_ref()
                    .map(|verifier| {
                        verifier
                            .required_artifacts
                            .iter()
                            .map(|artifact| artifact.expected_output.len())
                            .sum::<usize>()
                    })
                    .unwrap_or(0),
        );
    }
    if total_prompt > MAX_TOTAL_PROMPT_BYTES || total_expected > MAX_TOTAL_EXPECTED_OUTPUT_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    for threshold in [
        body.gate.minimum_verified_completion_rate,
        body.gate.maximum_escalation_rate,
        body.gate.minimum_tool_call_efficiency,
        body.gate.maximum_review_false_positive_rate,
        body.gate.maximum_long_context_degradation_rate,
    ] {
        if threshold.is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value)) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    if body
        .gate
        .minimum_completion_rate_delta_vs_baseline
        .is_some_and(|value| !value.is_finite() || !(-1.0..=1.0).contains(&value))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(())
}

pub(super) fn valid_task_verifier(task: &ExecutedBakeoffTaskBody) -> bool {
    match (&task.expected_output, &task.coding_verifier) {
        (Some(_), None) => true,
        (None, Some(verifier)) => {
            !verifier.command.is_empty()
                && verifier.command.len() <= MAX_VERIFIER_ARGS
                && verifier
                    .command
                    .iter()
                    .all(|arg| !arg.is_empty() && arg.len() <= MAX_VERIFIER_ARG_BYTES)
                && verifier.required_artifacts.len() <= 16
                && verifier.required_artifacts.iter().all(|artifact| {
                    !artifact.name.trim().is_empty()
                        && artifact.name.len() <= 128
                        && valid_workspace_relative_path(&artifact.path)
                        && artifact.expected_output.len() <= MAX_EXPECTED_OUTPUT_BYTES_PER_TASK
                })
        }
        _ => false,
    }
}

pub(super) fn valid_workspace_relative_path(raw: &str) -> bool {
    let path = Path::new(raw.trim());
    !raw.trim().is_empty()
        && !path.is_absolute()
        && path.components().all(|component| {
            matches!(
                component,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
}

pub(super) fn canonical_bakeoff_workspace(raw: &str) -> Result<String, StatusCode> {
    let path = Path::new(raw.trim());
    if raw.trim().is_empty() || crate::api_stores::is_unknown_network_root(raw) || !path.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    std::fs::canonicalize(path)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) fn valid_cost_limit(value: Option<f64>) -> bool {
    value.is_none_or(|value| value.is_finite() && value > 0.0 && value <= MAX_COST_LIMIT_USD)
}

pub(super) fn effective_candidate_limit(
    requested: Option<f64>,
    operator_limit: f64,
) -> Option<f64> {
    let operator_limit =
        (operator_limit.is_finite() && operator_limit > 0.0).then_some(operator_limit);
    match (requested, operator_limit) {
        (Some(requested), Some(operator)) => Some(requested.min(operator)),
        (Some(requested), None) => Some(requested),
        (None, operator) => operator,
    }
}

pub(super) fn private_corpus_secret(token: &str, suite_namespace: &str) -> [u8; 32] {
    let mut digest = rightkit_fs::digest::Sha256Hasher::new();
    digest.update(
        format!(
            "{}/runtime-executed-bakeoff/corpus-secret/v1\0",
            crate::host_identity::app()
        )
        .as_bytes(),
    );
    digest.update(token.as_bytes());
    digest.update(&[0]);
    digest.update(suite_namespace.as_bytes());
    digest.finalize_bytes()
}

pub(super) fn map_bakeoff_error(error: &BakeoffError) -> StatusCode {
    match error {
        BakeoffError::WeakCorpusSecret
        | BakeoffError::InvalidTaskIdentity
        | BakeoffError::DuplicateTaskId(_)
        | BakeoffError::EmptyCorpus
        | BakeoffError::BaselineIsNotSingleAgent
        | BakeoffError::InvalidObservedCost { .. } => StatusCode::BAD_REQUEST,
        BakeoffError::Executor { .. } | BakeoffError::Verifier { .. } => StatusCode::BAD_GATEWAY,
        BakeoffError::MissingFixture(_) | BakeoffError::SerializeReport(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

pub(super) fn default_timeout_seconds() -> u64 {
    DEFAULT_TIMEOUT_SECONDS
}

pub(super) fn default_context_class() -> ContextClass {
    ContextClass::Standard
}

#[derive(Clone)]
pub(super) struct DaemonSpawnWorker {
    pub(super) state: DaemonState,
    pub(super) parent_session_id: String,
    pub(super) spawn_options: rightkit_agent_coding_tools::SubagentSpawnOptions,
}

#[async_trait]
impl Worker for DaemonSpawnWorker {
    async fn run(&self, task: &WorkerTask) -> WorkerResult {
        match self
            .state
            .spawn(
                &task.agent,
                &task.payload,
                &self.parent_session_id,
                self.spawn_options.clone(),
            )
            .await
        {
            Ok(output) if output.len() <= MAX_EXECUTION_OUTPUT_BYTES => WorkerResult {
                task_id: task.task_id.clone(),
                agent: task.agent.clone(),
                success: true,
                output,
                input_tokens: rightkit_llm::agent_providers::client::capacity::measure_o200k_base(
                    &task.payload,
                ) as u32,
                mop_fired: false,
                failure_kind: None,
                agent_version: task.agent_version.clone(),
                rollback_step: None,
                outcome: WorkerOutcome::Complete,
            },
            Ok(_) => failed_worker_result(
                task,
                FailureKind::ContextExhausted,
                "executor output exceeded the bounded evaluation limit",
            ),
            Err(error) => {
                let kind = FailureKind::infer_from_output(&error, false, false);
                failed_worker_result(task, kind, &format!("live agent execution failed: {error}"))
            }
        }
    }
}

pub(super) fn failed_worker_result(
    task: &WorkerTask,
    kind: FailureKind,
    message: &str,
) -> WorkerResult {
    WorkerResult {
        task_id: task.task_id.clone(),
        agent: task.agent.clone(),
        success: false,
        output: message.to_string(),
        input_tokens: 0,
        mop_fired: false,
        failure_kind: Some(kind.clone()),
        agent_version: task.agent_version.clone(),
        rollback_step: None,
        outcome: WorkerOutcome::ApiError {
            error: message.to_string(),
            partial_output: None,
        },
    }
}

#[async_trait]
impl ExecutedBakeoffRuntime for DaemonExecutedBakeoffRuntime {
    async fn execute(
        &self,
        state: &DaemonState,
        topology: ExecutionTopology,
        request: &ExecutionRequest,
        config: &ExecutedBakeoffRuntimeConfig,
    ) -> Result<ExecutionRecord, String> {
        if state.engine_cfg.is_none() {
            return Err("live provider execution is not configured".to_string());
        }
        match topology {
            ExecutionTopology::RoutedOrchestrated => {
                execute_routed_candidate(state, request, config).await
            }
            ExecutionTopology::SingleAgent => execute_single_agent(state, request, config).await,
        }
    }
}

pub(super) async fn execute_routed_candidate(
    state: &DaemonState,
    request: &ExecutionRequest,
    config: &ExecutedBakeoffRuntimeConfig,
) -> Result<ExecutionRecord, String> {
    let coding_verifier = config
        .coding_verifier_for(request.task_id.as_str())
        .cloned();
    let isolated = BakeoffWorktree::create(
        config.workspace_root_for(request.task_id.as_str()),
        "candidate",
        request,
    )
    .await?;
    let parent_id = create_bakeoff_parent(
        state,
        isolated.path_str(),
        "candidate",
        coding_verifier.is_some(),
        request.cost_limit_usd,
    );
    let _session_guard = BakeoffSessionGuard::new(state.clone(), parent_id.clone());
    let role = config.candidate_roles.join("+");
    let result = execute_routed_candidate_body(
        state,
        request,
        config,
        isolated,
        parent_id.clone(),
        coding_verifier,
    )
    .await;
    if let Ok(record) = &result {
        record_run_artifact(state, request, config, &parent_id, &role, record).await;
    }
    result
}

pub(super) async fn execute_routed_candidate_body(
    state: &DaemonState,
    request: &ExecutionRequest,
    config: &ExecutedBakeoffRuntimeConfig,
    isolated: BakeoffWorktree,
    parent_id: String,
    coding_verifier: Option<RuntimeCodingVerifier>,
) -> Result<ExecutionRecord, String> {
    // Coding tasks exercise the actual product path: production conductor
    // planning, routing, DAG execution, recovery, and victory gate. The
    // response-only corpus retains the fixed synthesis scaffold so exact-text
    // comparisons remain meaningful and reproducible.
    if candidate_scaffold(coding_verifier.as_ref()) == CandidateScaffold::ProductionConductor {
        let verifier = coding_verifier
            .as_ref()
            .expect("production candidate scaffold requires coding verifier");
        let outcome = state
            .run_conductor(&parent_id, &request.prompt, false)
            .await?;
        let (cost, tool_calls) = collect_live_evidence(state, &parent_id).await?;
        if !outcome.completed {
            return Ok(failed_execution_record(
                cost,
                tool_calls,
                outcome
                    .results
                    .iter()
                    .find_map(|result| result.failure_kind.clone())
                    .unwrap_or(FailureKind::WrongOutput),
            ));
        }
        let response = outcome
            .results
            .last()
            .map(|result| {
                crate::daemon_state::without_subagent_result_trailer(&result.output).to_string()
            })
            .unwrap_or_default();
        let artifacts = execution_artifacts(isolated.task_path(), response, Some(verifier)).await?;
        return Ok(ExecutionRecord {
            artifacts,
            tool_calls,
            review_findings: Vec::new(),
            observed_cost_usd: cost,
            escalation_count: 0,
            observability: ExecutionObservability::default(),
            execution_failure: request
                .cost_limit_usd
                .filter(|limit| cost > *limit)
                .map(|_| FailureKind::Aborted),
        });
    }
    let per_worker_limit = request
        .cost_limit_usd
        .map(|limit| limit / config.candidate_roles.len() as f64);
    let worker = Arc::new(DaemonSpawnWorker {
        state: state.clone(),
        parent_session_id: parent_id.clone(),
        spawn_options: bakeoff_spawn_options(per_worker_limit, coding_verifier.is_some()),
    });
    let conductor = Conductor::new(worker);
    let draft_roles = &config.candidate_roles[..config.candidate_roles.len() - 1];
    let draft_tasks = draft_roles
        .iter()
        .enumerate()
        .map(|(index, role)| WorkerTask {
            task_id: format!("{}-draft-{index}", request.task_id.as_str()),
            agent: role.clone(),
            payload: request.prompt.clone(),
            agent_version: None,
            conductor_stable_cache_key: None,
        })
        .collect();
    let draft_plan = ConductorPlan::with_conductor_identity(
        draft_tasks,
        true,
        &parent_id,
        rightkit_agent_orchestration::coding::conductor_day_from_iso(&now_iso()),
    );
    let final_role = config
        .candidate_roles
        .last()
        .ok_or_else(|| "candidate roster is empty".to_string())?;
    let final_task = WorkerTask {
        task_id: format!("{}-synthesis", request.task_id.as_str()),
        agent: final_role.clone(),
        payload: request.prompt.clone(),
        agent_version: None,
        conductor_stable_cache_key: None,
    };
    let drafts = conductor.collect(&draft_plan).await;
    if let Some(failed) = drafts.as_slice().iter().find(|result| !result.success) {
        // A draft that failed before its provider answered has no metered
        // cost: name the draft's own failure, not only the missing cost.
        let (cost, tool_calls) =
            collect_live_evidence(state, &parent_id)
                .await
                .map_err(|cost_error| {
                    format!(
                        "draft {} ({}) failed: {}; {cost_error}",
                        failed.task_id,
                        failed.agent,
                        failed.output.trim()
                    )
                })?;
        return Ok(failed_execution_record(
            cost,
            tool_calls,
            failed.failure_kind.clone().unwrap_or(FailureKind::Unknown),
        ));
    }
    let (draft_cost, _) = collect_live_evidence(state, &parent_id).await?;
    if request
        .cost_limit_usd
        .is_some_and(|limit| draft_cost > limit)
    {
        let (_, tool_calls) = collect_live_evidence(state, &parent_id).await?;
        return Ok(failed_execution_record(
            draft_cost,
            tool_calls,
            FailureKind::Aborted,
        ));
    }
    let final_result = conductor
        .execute_synthesis(&draft_plan, &drafts, final_task, MAX_SYNTHESIS_DRAFT_BYTES)
        .await?;

    let (cost, tool_calls) = collect_live_evidence(state, &parent_id).await?;
    if !final_result.success {
        return Ok(failed_execution_record(
            cost,
            tool_calls,
            final_result
                .failure_kind
                .clone()
                .unwrap_or(FailureKind::Unknown),
        ));
    }
    // The answer is compared without the outcome trailer the worker adds for its parent;
    // with it, no response could ever match the expected text (bogusyogi/coderight#68).
    let artifacts = execution_artifacts(
        isolated.task_path(),
        crate::daemon_state::without_subagent_result_trailer(&final_result.output).to_string(),
        coding_verifier.as_ref(),
    )
    .await?;
    let record = ExecutionRecord {
        artifacts,
        tool_calls,
        review_findings: Vec::new(),
        observed_cost_usd: cost,
        escalation_count: 0,
        observability: ExecutionObservability::default(),
        execution_failure: request
            .cost_limit_usd
            .filter(|limit| cost > *limit)
            .map(|_| FailureKind::Aborted),
    };
    isolated.cleanup().await;
    Ok(record)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateScaffold {
    ProductionConductor,
    FixedResponseSynthesis,
}

pub(super) fn candidate_scaffold(verifier: Option<&RuntimeCodingVerifier>) -> CandidateScaffold {
    if verifier.is_some() {
        CandidateScaffold::ProductionConductor
    } else {
        CandidateScaffold::FixedResponseSynthesis
    }
}

pub(super) async fn execute_single_agent(
    state: &DaemonState,
    request: &ExecutionRequest,
    config: &ExecutedBakeoffRuntimeConfig,
) -> Result<ExecutionRecord, String> {
    let coding_verifier = config
        .coding_verifier_for(request.task_id.as_str())
        .cloned();
    let isolated = BakeoffWorktree::create(
        config.workspace_root_for(request.task_id.as_str()),
        "baseline",
        request,
    )
    .await?;
    let parent_id = create_bakeoff_parent(
        state,
        isolated.path_str(),
        "baseline",
        coding_verifier.is_some(),
        request.cost_limit_usd,
    );
    let _session_guard = BakeoffSessionGuard::new(state.clone(), parent_id.clone());
    let role = config.baseline_role.clone();
    let result = execute_single_agent_body(
        state,
        request,
        config,
        isolated,
        parent_id.clone(),
        coding_verifier,
    )
    .await;
    if let Ok(record) = &result {
        record_run_artifact(state, request, config, &parent_id, &role, record).await;
    }
    result
}

pub(super) async fn execute_single_agent_body(
    state: &DaemonState,
    request: &ExecutionRequest,
    config: &ExecutedBakeoffRuntimeConfig,
    isolated: BakeoffWorktree,
    parent_id: String,
    coding_verifier: Option<RuntimeCodingVerifier>,
) -> Result<ExecutionRecord, String> {
    let conductor = Conductor::new(Arc::new(DaemonSpawnWorker {
        state: state.clone(),
        parent_session_id: parent_id.clone(),
        spawn_options: bakeoff_spawn_options(request.cost_limit_usd, coding_verifier.is_some()),
    }));
    let plan = ConductorPlan::new(
        vec![WorkerTask {
            task_id: format!("{}-baseline", request.task_id.as_str()),
            agent: config.baseline_role.clone(),
            payload: request.prompt.clone(),
            agent_version: None,
            conductor_stable_cache_key: None,
        }],
        false,
    );
    let result = conductor
        .execute(&plan)
        .await
        .into_iter()
        .next()
        .ok_or_else(|| "single-agent baseline did not execute".to_string())?;
    let (cost, tool_calls) = collect_live_evidence(state, &parent_id).await?;
    if !result.success {
        return Ok(failed_execution_record(
            cost,
            tool_calls,
            result.failure_kind.unwrap_or(FailureKind::Unknown),
        ));
    }
    let artifacts = execution_artifacts(
        isolated.task_path(),
        crate::daemon_state::without_subagent_result_trailer(&result.output).to_string(),
        coding_verifier.as_ref(),
    )
    .await?;
    let record = ExecutionRecord {
        artifacts,
        tool_calls,
        review_findings: Vec::new(),
        observed_cost_usd: cost,
        escalation_count: 0,
        observability: ExecutionObservability::default(),
        execution_failure: request
            .cost_limit_usd
            .filter(|limit| cost > *limit)
            .map(|_| FailureKind::Aborted),
    };
    isolated.cleanup().await;
    Ok(record)
}

/// Record one execution's per-run artifact: token sums from the descendant sessions' `TurnUsage`
/// events and a raw event trace file under `<state root>/bakeoff-runs/<run id>/`. A write failure
/// leaves `trace_path` `None` and is logged; it never fails the run. Runs before the session guard
/// drops, while the stored events still exist.
pub(super) async fn record_run_artifact(
    state: &DaemonState,
    request: &ExecutionRequest,
    config: &ExecutedBakeoffRuntimeConfig,
    parent_id: &str,
    role: &str,
    record: &ExecutionRecord,
) {
    let case_nonce = config
        .task_case_nonces
        .get(request.task_id.as_str())
        .cloned()
        .unwrap_or_else(|| request.task_id.as_str().to_string());
    let mut trace = RunTraceWriter::open(state, config, &case_nonce, role);
    let (mut input, mut cached, mut output) = (0i64, 0i64, 0i64);
    let mut reported = false;
    if let Some(storage) = state.storage.clone() {
        for session in descendant_sessions(state, parent_id) {
            let rows = storage.lock().await.events_after(&session.id, 0);
            let rows = match rows {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::warn!(session_id = %session.id, %error, "bakeoff trace events unavailable");
                    continue;
                }
            };
            for row in rows {
                if let Ok(rightkit_agent_engine_protocol::ProtocolEvent::TurnUsage {
                    input_tokens,
                    cached_input_tokens,
                    output_tokens,
                    ..
                }) = serde_json::from_str::<rightkit_agent_engine_protocol::ProtocolEvent>(
                    &row.payload_json,
                ) {
                    if input_tokens > 0 || output_tokens > 0 {
                        reported = true;
                        input += input_tokens;
                        cached += cached_input_tokens;
                        output += output_tokens;
                    }
                }
                trace.write_line(&row.payload_json);
            }
        }
    }
    let trace_path = trace.finish();
    let tokens = |value: i64| reported.then(|| value.max(0) as u64);
    let cost = record.observed_cost_usd;
    let artifact = ExecutedRunArtifact {
        case_nonce: case_nonce.clone(),
        role: role.to_string(),
        completed: record.execution_failure.is_none() && coding_verifier_passed(record),
        budget: request.cost_limit_usd.is_some_and(|limit| cost > limit),
        input_tokens: tokens(input),
        cached_input_tokens: tokens(cached),
        output_tokens: tokens(output),
        observed_cost_usd: Some(cost),
        trace_path,
    };
    lock_recover(&config.run_artifacts, "bakeoff.run_artifacts")
        .insert((case_nonce, role.to_string()), artifact);
}

/// False when the run's coding verifier command reported a failure; a run without one passes.
pub(super) fn coding_verifier_passed(record: &ExecutionRecord) -> bool {
    !record
        .artifacts
        .iter()
        .any(|artifact| artifact.name == VERIFIER_COMMAND_ARTIFACT && artifact.body != "success")
}

/// Streams one run's raw events into its trace file as they are read. The file is created new
/// (never overwritten) and, on Unix, readable only by its owner.
pub(super) struct RunTraceWriter {
    pub(super) path: Option<PathBuf>,
    pub(super) file: Option<std::io::BufWriter<std::fs::File>>,
}

impl RunTraceWriter {
    pub(super) fn open(
        state: &DaemonState,
        config: &ExecutedBakeoffRuntimeConfig,
        case_nonce: &str,
        role: &str,
    ) -> Self {
        let Some(path) = run_trace_path(state, config, case_nonce, role) else {
            return Self {
                path: None,
                file: None,
            };
        };
        let file = match create_trace_file(&path) {
            Ok(file) => Some(std::io::BufWriter::new(file)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "bakeoff trace file not written");
                None
            }
        };
        Self {
            path: Some(path),
            file,
        }
    }

    pub(super) fn write_line(&mut self, line: &str) {
        use std::io::Write;
        let (Some(file), Some(path)) = (self.file.as_mut(), self.path.as_ref()) else {
            return;
        };
        if let Err(error) = writeln!(file, "{line}") {
            tracing::warn!(path = %path.display(), %error, "bakeoff trace write failed");
            self.file = None;
        }
    }

    pub(super) fn finish(self) -> Option<String> {
        use std::io::Write;
        let mut file = self.file?;
        let path = self.path?;
        match file.flush() {
            Ok(()) => Some(path.to_string_lossy().to_string()),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "bakeoff trace file not written");
                None
            }
        }
    }
}

pub(super) fn run_trace_path(
    state: &DaemonState,
    config: &ExecutedBakeoffRuntimeConfig,
    case_nonce: &str,
    role: &str,
) -> Option<PathBuf> {
    let state_root = Path::new(&state.database_path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())?;
    let file_safe = |text: &str| {
        text.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    Some(
        state_root
            .join("bakeoff-runs")
            .join(&config.run_directory_id)
            .join(format!(
                "{}-{}.events.jsonl",
                file_safe(case_nonce),
                file_safe(role)
            )),
    )
}

pub(super) fn create_trace_file(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    private_file_options(&mut options);
    options.open(path)
}

#[cfg(unix)]
pub(super) fn private_file_options(options: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
pub(super) fn private_file_options(_options: &mut std::fs::OpenOptions) {}

pub(super) fn create_bakeoff_parent(
    state: &DaemonState,
    workspace_root: &str,
    strategy: &str,
    mutable: bool,
    budget_ceiling_usd: Option<f64>,
) -> String {
    let sequence = RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let id = format!("executed-bakeoff-{}-{sequence}", now_millis());
    state.create_session_with_options(
        &id,
        None,
        workspace_root,
        &format!("Executed bakeoff ({strategy})"),
        None,
        SessionRuntimeOptions {
            safe_mode: true,
            permission_mode: Some(if mutable {
                rightkit_agent_policy::PermissionMode::Bypass
            } else {
                rightkit_agent_policy::PermissionMode::Plan
            }),
            allowed_tools: bakeoff_tools(mutable),
            mcp_channel: "executed-bakeoff".to_string(),
            budget_ceiling_usd,
            ..SessionRuntimeOptions::default()
        },
    );
    id
}

pub(super) fn bakeoff_tools(mutable: bool) -> Vec<String> {
    let mut tools = vec![
        "read_file",
        "list_files",
        "search",
        "git_diff",
        "git_read",
        "lsp",
        "tool_search",
    ];
    if mutable {
        tools.extend([
            "write_file",
            "edit_file",
            "multi_edit",
            "apply_patch",
            "shell",
        ]);
    }
    tools.into_iter().map(str::to_string).collect()
}

pub(super) fn bakeoff_spawn_options(
    cost_limit_usd: Option<f64>,
    mutable: bool,
) -> rightkit_agent_coding_tools::SubagentSpawnOptions {
    rightkit_agent_coding_tools::SubagentSpawnOptions {
        max_iterations: Some(8),
        permission_mode: Some(if mutable {
            rightkit_agent_policy::PermissionMode::Bypass
        } else {
            rightkit_agent_policy::PermissionMode::Plan
        }),
        allowed_tools: bakeoff_tools(mutable),
        budget_microusd: cost_limit_usd
            .map(|limit| (limit * 1_000_000.0).floor().max(1.0).min(u64::MAX as f64) as u64),
        ..rightkit_agent_coding_tools::SubagentSpawnOptions::default()
    }
}

pub(super) struct BakeoffWorktree {
    pub(super) repository_root: PathBuf,
    pub(super) path: PathBuf,
    pub(super) task_path: PathBuf,
}

impl BakeoffWorktree {
    pub(super) async fn create(
        workspace_root: &str,
        strategy: &str,
        request: &ExecutionRequest,
    ) -> Result<Self, String> {
        let (root_status, root_stdout) =
            super::super::run_managed_command(super::super::ManagedCommandSpec {
                program: "git".into(),
                argv: vec!["rev-parse".into(), "--show-toplevel".into()],
                cwd: PathBuf::from(workspace_root),
                env: Vec::new(),
            })
            .await
            .map_err(|error| format!("failed to inspect bakeoff git workspace: {error}"))?;
        if root_status != 0 {
            return Err(format!(
                "executed bakeoff requires a Git workspace for disposable isolation: {}",
                root_stdout.trim()
            ));
        }
        let repository_root = std::fs::canonicalize(root_stdout.trim())
            .map_err(|error| format!("failed to canonicalize bakeoff Git root: {error}"))?;
        let canonical_workspace = std::fs::canonicalize(workspace_root)
            .map_err(|error| format!("failed to canonicalize bakeoff workspace: {error}"))?;
        let workspace_relative = canonical_workspace
            .strip_prefix(&repository_root)
            .map_err(|_| "bakeoff workspace is outside its Git repository".to_string())?
            .to_path_buf();
        let sequence = RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let task_fragment = request
            .task_id
            .as_str()
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .take(16)
            .collect::<String>();
        // The worktree goes inside the repository, under `<state dir>/worktrees/`: `git worktree
        // add` runs in the benchmark command sandbox, which lets it write only under the
        // repository, so a worktree in the system temp folder was refused and every executed
        // bakeoff failed before its first provider call (bogusyogi/coderight#68).
        let worktrees = repository_root
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees");
        std::fs::create_dir_all(&worktrees)
            .map_err(|error| format!("failed to create bakeoff worktree folder: {error}"))?;
        if let Err(error) =
            rightkit_agent_coding_tools::git_read::ignore_runtime_worktrees(&repository_root)
        {
            tracing::debug!(%error, "bakeoff worktrees not excluded from Git status");
        }
        let path = worktrees.join(format!(
            "executed-bakeoff-{strategy}-{task_fragment}-{}-{sequence}",
            std::process::id()
        ));
        // Own the cleanup guard before awaiting the mutating Git operation. If
        // the outer bakeoff timeout cancels this future midway through `add`,
        // dropping the future still removes any partially-created directory or
        // worktree registration.
        let worktree = Self {
            repository_root,
            task_path: path.join(&workspace_relative),
            path,
        };
        let (status, output) =
            super::super::run_managed_command(super::super::ManagedCommandSpec {
                program: "git".into(),
                argv: vec![
                    "worktree".into(),
                    "add".into(),
                    "--detach".into(),
                    worktree.path.display().to_string(),
                    "HEAD".into(),
                ],
                cwd: worktree.repository_root.clone(),
                env: Vec::new(),
            })
            .await
            .map_err(|error| format!("failed to create bakeoff worktree: {error}"))?;
        if status != 0 {
            return Err(format!(
                "failed to create bakeoff worktree: {}",
                output.trim()
            ));
        }
        Ok(worktree)
    }

    pub(super) fn path_str(&self) -> &str {
        self.task_path.to_str().unwrap_or("")
    }

    pub(super) fn task_path(&self) -> &Path {
        &self.task_path
    }

    pub(super) async fn cleanup(&self) {
        let _ = super::super::run_managed_command(super::super::ManagedCommandSpec {
            program: "git".into(),
            argv: vec![
                "worktree".into(),
                "remove".into(),
                "--force".into(),
                self.path.display().to_string(),
            ],
            cwd: self.repository_root.clone(),
            env: Vec::new(),
        })
        .await;
    }
}

impl Drop for BakeoffWorktree {
    fn drop(&mut self) {
        // Drop cannot await the managed helper: remove the registration synchronously first,
        // so error paths leave no entry in the user's repository, then the directory.
        // After `cleanup` the directory is gone and there is nothing left to do.
        if self.path.exists() {
            let _ = rightkit_child_process::command_std("git")
                .arg("-C")
                .arg(&self.repository_root)
                .args(["worktree", "remove", "--force"])
                .arg(&self.path)
                .stdin(std::process::Stdio::null())
                .output();
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

pub(super) async fn execution_artifacts(
    workspace: &Path,
    response: String,
    verifier: Option<&RuntimeCodingVerifier>,
) -> Result<Vec<ExecutionArtifact>, String> {
    let Some(verifier) = verifier else {
        return Ok(vec![ExecutionArtifact {
            name: RESPONSE_ARTIFACT_NAME.to_string(),
            body: response,
            produced_by_tool_call_id: None,
        }]);
    };
    let (program, args) = verifier
        .command
        .split_first()
        .ok_or_else(|| "coding verifier command is empty".to_string())?;
    let passed = match super::super::run_managed_command_bounded(
        super::super::ManagedCommandSpec {
            program: program.to_string(),
            argv: args.iter().map(|arg| (*arg).to_string()).collect(),
            cwd: workspace.to_path_buf(),
            env: Vec::new(),
        },
        Some(Duration::from_secs(VERIFIER_TIMEOUT_SECONDS)),
    )
    .await
    {
        Ok((status, _)) => status == 0,
        Err(_) => false,
    };
    let mut artifacts = vec![ExecutionArtifact {
        name: VERIFIER_COMMAND_ARTIFACT.to_string(),
        body: if passed { "success" } else { "failure" }.to_string(),
        produced_by_tool_call_id: None,
    }];
    let canonical_workspace = std::fs::canonicalize(workspace)
        .map_err(|error| format!("coding workspace disappeared before verification: {error}"))?;
    for (name, relative) in &verifier.required_artifacts {
        let path = canonical_workspace.join(relative);
        let Ok(canonical) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.starts_with(&canonical_workspace) {
            continue;
        }
        let Ok(body) = read_bounded_verifier_artifact(&canonical) else {
            continue;
        };
        artifacts.push(ExecutionArtifact {
            name: name.clone(),
            body,
            produced_by_tool_call_id: None,
        });
    }
    Ok(artifacts)
}

pub(super) fn read_bounded_verifier_artifact(path: &Path) -> Result<String, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("verifier artifact metadata failed: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_EXPECTED_OUTPUT_BYTES_PER_TASK as u64 {
        return Err("verifier artifact is not a bounded regular file".to_string());
    }
    std::fs::read_to_string(path)
        .map_err(|error| format!("verifier artifact must be UTF-8: {error}"))
}

pub(super) struct BakeoffSessionGuard {
    pub(super) state: DaemonState,
    pub(super) parent_id: String,
}

impl BakeoffSessionGuard {
    pub(super) fn new(state: DaemonState, parent_id: String) -> Self {
        Self { state, parent_id }
    }
}

impl Drop for BakeoffSessionGuard {
    fn drop(&mut self) {
        let ids = descendant_session_ids(&self.state, &self.parent_id);
        lock_recover(&self.state.deleted_session_ids, "deleted_session_ids")
            .extend(ids.iter().cloned());
        let ids_vec: Vec<String> = ids.iter().cloned().collect();
        crate::api_clients::stop_live_sessions(&self.state, &ids_vec, true);
        if let Some(storage) = self.state.storage.clone() {
            let deferred_storage = storage.clone();
            if let Ok(store) = storage.try_lock() {
                for session_id in &ids {
                    let _ = store.delete_session(session_id);
                }
            } else if let Err(error) = std::thread::Builder::new()
                .name(crate::host_identity::prefixed("bakeoff-cleanup"))
                .spawn(move || {
                    // A dedicated thread is independent of the Tokio runtime
                    // that may be cancelling the timed-out bakeoff future.
                    let store = deferred_storage.blocking_lock();
                    for session_id in ids {
                        let _ = store.delete_session(&session_id);
                    }
                })
            {
                tracing::error!(%error, "failed to start durable bakeoff session cleanup");
            }
        }
    }
}

pub(super) fn descendant_session_ids(state: &DaemonState, parent_id: &str) -> HashSet<String> {
    let sessions = lock_recover(&state.sessions, "sessions");
    let mut ids = HashSet::from([parent_id.to_string()]);
    loop {
        let before = ids.len();
        for session in sessions.values() {
            if session
                .parent_session_id
                .as_ref()
                .is_some_and(|parent| ids.contains(parent))
            {
                ids.insert(session.id.clone());
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

pub(super) fn failed_execution_record(
    cost: f64,
    tool_calls: Vec<ToolCallTrace>,
    kind: FailureKind,
) -> ExecutionRecord {
    ExecutionRecord {
        artifacts: Vec::new(),
        tool_calls,
        review_findings: Vec::<ReviewFinding>::new(),
        observed_cost_usd: cost,
        escalation_count: 0,
        observability: ExecutionObservability::default(),
        execution_failure: Some(kind),
    }
}

pub(super) async fn collect_live_evidence(
    state: &DaemonState,
    parent_id: &str,
) -> Result<(f64, Vec<ToolCallTrace>), String> {
    for _ in 0..50 {
        let sessions = descendant_sessions(state, parent_id);
        if !sessions.is_empty() {
            let costs = sessions
                .iter()
                .map(|session| *lock_recover(&session.cost_usd, "session.cost_usd"))
                .collect::<Vec<_>>();
            if costs.iter().all(Option::is_some) {
                let cost = costs.into_iter().flatten().sum::<f64>();
                if !cost.is_finite() || cost < 0.0 {
                    return Err("live execution produced invalid metered cost".to_string());
                }
                return Ok((cost, collect_tool_calls(&sessions)));
            }
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    // Name the worker sessions that have no metered cost, so the refusal says
    // which run and model left the evidence incomplete.
    let sessions = descendant_sessions(state, parent_id);
    let unpriced = sessions
        .iter()
        .filter(|session| lock_recover(&session.cost_usd, "session.cost_usd").is_none())
        .map(|session| {
            format!(
                "{} (model {}, {} transcript messages)",
                session.id,
                lock_recover(&session.model, "session.model"),
                lock_recover(&session.transcript, "session.transcript").len()
            )
        })
        .collect::<Vec<_>>();
    let detail = if sessions.is_empty() {
        "no worker session was found".to_string()
    } else {
        format!(
            "{} of {} worker sessions have no metered cost: {}",
            unpriced.len(),
            sessions.len(),
            unpriced.join(", ")
        )
    };
    Err(format!(
        "live execution cost is unavailable ({detail}); refusing synthetic cost evidence"
    ))
}

pub(super) fn descendant_sessions(state: &DaemonState, parent_id: &str) -> Vec<Arc<LiveSession>> {
    let sessions = lock_recover(&state.sessions, "sessions");
    let mut ids = BTreeSet::from([parent_id.to_string()]);
    loop {
        let before = ids.len();
        for session in sessions.values() {
            if session
                .parent_session_id
                .as_ref()
                .is_some_and(|parent| ids.contains(parent))
            {
                ids.insert(session.id.clone());
            }
        }
        if ids.len() == before {
            break;
        }
    }
    sessions
        .values()
        .filter(|session| session.id != parent_id && ids.contains(&session.id))
        .cloned()
        .collect()
}

pub(super) fn collect_tool_calls(sessions: &[Arc<LiveSession>]) -> Vec<ToolCallTrace> {
    let mut seen = BTreeSet::new();
    let mut calls = Vec::new();
    for session in sessions {
        for message in lock_recover(&session.transcript, "session.transcript").iter() {
            if let TranscriptMessage::Assistant { tool_calls, .. } = message {
                for call in tool_calls {
                    if seen.insert(call.id.clone()) {
                        calls.push(ToolCallTrace {
                            id: call.id.clone(),
                            tool_name: call.name.clone(),
                        });
                    }
                }
            }
        }
    }
    calls
}

pub(crate) fn insert_executed_bakeoff_openapi_components(schemas: &mut Map<String, Value>) {
    schemas.insert(
        "ExecutedRequiredArtifact".to_string(),
        json!({
            "type": "object",
            "required": ["name", "path", "expectedOutput"],
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 128},
                "path": {"type": "string", "minLength": 1},
                "expectedOutput": {"type": "string", "maxLength": MAX_EXPECTED_OUTPUT_BYTES_PER_TASK}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ExecutedCodingVerifier".to_string(),
        json!({
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": {"type": "array", "minItems": 1, "maxItems": MAX_VERIFIER_ARGS, "items": {"type": "string", "minLength": 1, "maxLength": MAX_VERIFIER_ARG_BYTES}},
                "requiredArtifacts": {"type": "array", "maxItems": 16, "items": {"$ref": "#/components/schemas/ExecutedRequiredArtifact"}}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ExecutedBakeoffTask".to_string(),
        json!({
            "type": "object",
            "required": ["caseNonce", "prompt"],
            "oneOf": [
                {"required": ["expectedOutput"], "not": {"required": ["codingVerifier"]}},
                {"required": ["codingVerifier"], "not": {"required": ["expectedOutput"]}}
            ],
            "properties": {
                "caseNonce": {"type": "string", "minLength": 1, "maxLength": 128},
                "prompt": {"type": "string", "minLength": 1, "maxLength": MAX_PROMPT_BYTES_PER_TASK},
                "expectedOutput": {"type": "string", "maxLength": MAX_EXPECTED_OUTPUT_BYTES_PER_TASK},
                "codingVerifier": {"$ref": "#/components/schemas/ExecutedCodingVerifier"},
                "workspaceRoot": {"type": ["string", "null"], "minLength": 1, "description": "Optional per-task prepared Git workspace. Corpus adapters use this to keep each task isolated."},
                "contextTokens": {"type": "integer", "minimum": 0, "maximum": MAX_CONTEXT_TOKENS, "description": "Optional asserted token count. When non-zero it must match the daemon's measured prompt token count."},
                "contextClass": {"type": "string", "enum": ["standard", "long"]},
                "contextCohort": {"type": ["string", "null"], "maxLength": 128},
                "candidateCostLimitUsd": {"type": ["number", "null"], "exclusiveMinimum": 0, "maximum": MAX_COST_LIMIT_USD}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ExecutedBakeoffGate".to_string(),
        json!({
            "type": "object",
            "properties": {
                "minimumVerifiedCompletionRate": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
                "minimumCompletionRateDeltaVsBaseline": {"type": ["number", "null"], "minimum": -1, "maximum": 1},
                "maximumEscalationRate": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
                "minimumToolCallEfficiency": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
                "maximumReviewFalsePositiveRate": {"type": ["number", "null"], "minimum": 0, "maximum": 1},
                "maximumLongContextDegradationRate": {"type": ["number", "null"], "minimum": 0, "maximum": 1}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ExecutedBakeoffRequest".to_string(),
        json!({
            "type": "object",
            "required": ["suiteNamespace", "workspaceRoot", "candidateRoles", "baselineRole", "tasks"],
            "properties": {
                "suiteNamespace": {"type": "string", "minLength": 1, "maxLength": 128},
                "workspaceRoot": {"type": "string", "minLength": 1, "description": "Git workspace. Each candidate and baseline is evaluated at its committed HEAD; uncommitted edits are not evaluated."},
                "candidateRoles": {"type": "array", "minItems": 2, "maxItems": 4, "uniqueItems": true, "items": {"type": "string", "minLength": 1, "maxLength": 64}},
                "baselineRole": {"type": "string", "minLength": 1, "maxLength": 64},
                "tasks": {"type": "array", "minItems": 1, "maxItems": MAX_TASKS, "items": {"$ref": "#/components/schemas/ExecutedBakeoffTask"}},
                "gate": {"$ref": "#/components/schemas/ExecutedBakeoffGate"},
                "membraneComparison": {"type": ["object", "null"], "description": "Optional exact host bindings for the membrane projection. Absent means the membrane comparison is refused."},
                "timeoutSeconds": {"type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_SECONDS, "default": DEFAULT_TIMEOUT_SECONDS}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ExecutedBakeoffResponse".to_string(),
        json!({
            "type": "object",
            "required": ["report", "decision", "membraneComparison", "runs"],
            "properties": {
                "membraneComparison": {"description": "Membrane projection of the executed runs, or a refused or unavailable status object."},
                "runs": {"type": "array", "items": {"type": "object"}, "description": "One artifact per executed (task, role), with its completed and budget flags."},
                "report": {
                    "type": "object",
                    "description": format!("Sanitized {app}.executed-bakeoff.v1 report. It omits prompts, expected digests, and artifact bodies.", app = crate::host_identity::app())
                },
                "decision": {
                    "type": "object",
                    "required": ["passed", "failures"],
                    "properties": {
                        "passed": {"type": "boolean"},
                        "failures": {"type": "array", "items": {"type": "string"}}
                    },
                    "additionalProperties": false
                }
            },
            "additionalProperties": false
        }),
    );
}

#[cfg(test)]
mod openapi_contract_tests {
    use super::*;

    #[test]
    fn the_executed_bakeoff_schemas_name_every_field_the_daemon_reads_and_writes() {
        let mut schemas = serde_json::Map::new();
        insert_executed_bakeoff_openapi_components(&mut schemas);
        let request = &schemas["ExecutedBakeoffRequest"]["properties"];
        for field in [
            "suiteNamespace",
            "workspaceRoot",
            "candidateRoles",
            "baselineRole",
            "tasks",
            "gate",
            "membraneComparison",
            "timeoutSeconds",
        ] {
            assert!(request.get(field).is_some(), "request schema lacks {field}");
        }
        let response = &schemas["ExecutedBakeoffResponse"]["properties"];
        for field in ["report", "decision", "membraneComparison", "runs"] {
            assert!(
                response.get(field).is_some(),
                "response schema lacks {field}"
            );
        }
    }
}
