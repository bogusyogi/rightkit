use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareRequest {
    /// Legacy: prompt for model-based comparison
    pub prompt: Option<String>,
    /// Legacy: models for model-based comparison
    pub models: Option<Vec<String>>,
    /// Agent-based: task/goal to run in both variants
    pub task: Option<String>,
    /// Agent-based: variant A agent role name (e.g. "coder")
    pub variant_a: Option<String>,
    /// Agent-based: variant B agent role name (e.g. "engineer")
    pub variant_b: Option<String>,
    /// Agent-based: workspace path for the task (must exist)
    pub workspace_path: Option<String>,
    /// Agent-based: max turns per variant
    pub max_turns: Option<u32>,
}

/// Run a blind comparison: either between two models answering a prompt, or between
/// two agent roles running a task. The outputs are returned blinded (labelled A/B/…
/// with identities withheld) so the operator can judge without bias.
pub(super) async fn run_compare_handler(
    State(state): State<BenchmarksCtx>,
    headers: HeaderMap,
    Json(body): Json<CompareRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    if body.max_turns == Some(0) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if body.prompt.is_some() && body.models.is_some() {
        run_model_compare(&state, body).await
    } else if body.task.is_some() && body.variant_a.is_some() && body.variant_b.is_some() {
        run_agent_compare(&state, body).await
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

pub(super) const MAX_COMPARE_MODELS: usize = 8;

/// Unjudged comparisons kept at once; the oldest is dropped first.
pub(super) const MAX_PENDING_COMPARISONS: usize = 64;

/// A comparison id that cannot collide with one finished in the same millisecond.
pub(super) fn new_comparison_id() -> String {
    format!("cmp-{}", rightkit_agent_engine_protocol::uuid_v7())
}

/// Hold a comparison until it is judged. Ids are time-ordered, so the smallest is the oldest.
pub(super) fn keep_comparison(
    comparisons: &mut std::collections::HashMap<
        String,
        rightkit_agent_orchestration::coding::BlindComparison,
    >,
    id: String,
    comparison: rightkit_agent_orchestration::coding::BlindComparison,
) {
    while comparisons.len() >= MAX_PENDING_COMPARISONS {
        let Some(oldest) = comparisons.keys().min().cloned() else {
            break;
        };
        comparisons.remove(&oldest);
    }
    comparisons.insert(id, comparison);
}

/// Legacy model-based blind comparison using OpenRouter.
pub(super) async fn run_model_compare(
    state: &BenchmarksCtx,
    body: CompareRequest,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let prompt = body.prompt.ok_or(StatusCode::BAD_REQUEST)?;
    let models = body.models.ok_or(StatusCode::BAD_REQUEST)?;
    if models.len() < 2 || models.len() > MAX_COMPARE_MODELS {
        return Err(StatusCode::BAD_REQUEST);
    }
    let key = rightkit_llm::agent_providers::load_api_key("openrouter").unwrap_or_default();
    let base = rightkit_llm::agent_providers::find_provider("openrouter")
        .map(|p| p.base_url)
        .unwrap_or("https://openrouter.ai/api/v1");

    let mut candidates = Vec::new();
    for model in &models {
        let client = rightkit_llm::agent_providers::OpenAiCompatClient::new(&key, model, base);
        let msgs = vec![serde_json::json!({ "role": "user", "content": prompt })];
        let output = match client.complete(msgs).await {
            Ok(turn) => turn.text,
            Err(e) => format!("(model error: {e})"),
        };
        candidates.push(rightkit_agent_orchestration::coding::Candidate {
            model_id: model.clone(),
            output,
        });
    }

    let id = new_comparison_id();
    let seed = now_millis() as u64;
    let comparison =
        rightkit_agent_orchestration::coding::BlindComparison::new(&id, &prompt, candidates, seed);
    let entries = serde_json::to_value(comparison.blinded()).unwrap_or(serde_json::Value::Null);
    keep_comparison(
        &mut lock_recover(&state.comparisons, "state.comparisons"),
        id.clone(),
        comparison,
    );
    Ok(Json(serde_json::json!({
        "id": id,
        "prompt": prompt,
        "entries": entries,
    })))
}

/// Agent-based blind comparison: run two agent roles on the same task and compare results.
pub(super) async fn run_agent_compare(
    state: &BenchmarksCtx,
    body: CompareRequest,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use rightkit_agent_coding_tools::SubagentSpawner;

    let task = body.task.ok_or(StatusCode::BAD_REQUEST)?;
    let variant_a = body.variant_a.ok_or(StatusCode::BAD_REQUEST)?;
    let variant_b = body.variant_b.ok_or(StatusCode::BAD_REQUEST)?;
    let workspace = canonical_bakeoff_workspace(&body.workspace_path.unwrap_or_default())?;
    let spawn_options = rightkit_agent_coding_tools::SubagentSpawnOptions {
        max_iterations: body.max_turns,
        ..rightkit_agent_coding_tools::SubagentSpawnOptions::default()
    };

    let session_id = format!("compare-{}", now_millis());
    let _live = state.create_session(&session_id, None, &workspace, "Agent compare", None);

    let output_a = match tokio::time::timeout(
        std::time::Duration::from_secs(DEFAULT_TIMEOUT_SECONDS),
        state.spawn(&variant_a, &task, &session_id, spawn_options.clone()),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => format!("(variant_a error: {e})"),
        Err(_) => "(variant_a error: timed out)".to_string(),
    };

    let output_b = match tokio::time::timeout(
        std::time::Duration::from_secs(DEFAULT_TIMEOUT_SECONDS),
        state.spawn(&variant_b, &task, &session_id, spawn_options),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => format!("(variant_b error: {e})"),
        Err(_) => "(variant_b error: timed out)".to_string(),
    };
    crate::api_clients::terminate_sessions(state, std::slice::from_ref(&session_id));

    let candidates = vec![
        rightkit_agent_orchestration::coding::Candidate {
            model_id: variant_a.clone(),
            output: output_a,
        },
        rightkit_agent_orchestration::coding::Candidate {
            model_id: variant_b.clone(),
            output: output_b,
        },
    ];

    let id = new_comparison_id();
    let seed = now_millis() as u64;
    let comparison =
        rightkit_agent_orchestration::coding::BlindComparison::new(&id, &task, candidates, seed);
    let entries = serde_json::to_value(comparison.blinded()).unwrap_or(serde_json::Value::Null);
    keep_comparison(
        &mut lock_recover(&state.comparisons, "state.comparisons"),
        id.clone(),
        comparison,
    );

    Ok(Json(serde_json::json!({
        "id": id,
        "task": task,
        "variantA": variant_a,
        "variantB": variant_b,
        "entries": entries,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeRequest {
    pub id: String,
    pub winner: String,
}

/// Record the winning label for a comparison, reveal the field, and feed the
/// pick to the audit log as model-selection evidence.
pub(super) async fn judge_compare_handler(
    State(state): State<BenchmarksCtx>,
    headers: HeaderMap,
    Json(body): Json<JudgeRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let (outcome, mapping) = {
        let comps = lock_recover(&state.comparisons, "state.comparisons");
        let c = comps.get(&body.id).ok_or(StatusCode::NOT_FOUND)?;
        let outcome = c.judge(&body.winner).ok_or(StatusCode::BAD_REQUEST)?;
        let mapping: Vec<serde_json::Value> = c
            .reveal()
            .iter()
            .map(|(label, model)| serde_json::json!({ "label": label, "model": model }))
            .collect();
        (outcome, mapping)
    };
    lock_recover(&state.comparisons, "state.comparisons").remove(&body.id);
    state.audit.append(
        "model_comparison",
        &outcome.winner_model,
        &format!("blind winner over {}", outcome.field.join(", ")),
    );
    Ok(Json(serde_json::json!({
        "winnerModel": outcome.winner_model,
        "winnerLabel": body.winner.to_uppercase(),
        "field": outcome.field,
        "mapping": mapping,
    })))
}

pub(super) const BENCHMARK_OUTPUT_LIMIT: usize = 16 * 1024;

pub(super) fn bounded_benchmark_output(text: impl Into<String>) -> String {
    let text = text.into();
    if text.len() <= BENCHMARK_OUTPUT_LIMIT {
        return text;
    }
    let mut end = BENCHMARK_OUTPUT_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\n[truncated to {} bytes for benchmark history]",
        &text[..end],
        BENCHMARK_OUTPUT_LIMIT
    )
}

pub(crate) async fn record_benchmark_history(
    state: &BenchmarksCtx,
    report: &rightkit_agent_orchestration::coding::BenchmarkReport,
) -> Result<(), String> {
    record_benchmark_history_with_detail(state, report, None).await
}

pub(super) async fn record_benchmark_history_with_detail(
    state: &BenchmarksCtx,
    report: &rightkit_agent_orchestration::coding::BenchmarkReport,
    detail: Option<rightkit_agent_engine_storage::BenchmarkDetail>,
) -> Result<(), String> {
    let Some(storage) = &state.storage else {
        return Ok(());
    };
    let storage2 = storage.clone();
    let bid = format!("bench-{}", now_millis());
    let logged_id = bid.clone();
    let role2 = report.role.clone();
    let model2 = report.model.clone();
    let suite = report.benchmark_suite.clone();
    let repeats2 = report.repeats;
    let successes2 = report.successes;
    let ts = now_iso();
    tokio::task::spawn_blocking(move || {
        let s = storage2.blocking_lock();
        let written = s.record_benchmark_with_detail(
            &bid,
            &role2,
            &model2,
            &suite,
            repeats2,
            successes2,
            &ts,
            detail.as_ref(),
        );
        written.map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|error| {
        tracing::error!(run_id = %logged_id, %error, "benchmark history write failed");
        error
    })
}

/// Adapter-backed verification launch for live benchmark owners. The legacy
/// command builder remains for compatibility tests; production callers should
/// use this managed path so cancellation/reaping stays with execution host.
pub(crate) async fn managed_verification_shell_command(
    command: &str,
    workspace_root: &std::path::Path,
) -> Result<(i32, String, String), String> {
    let adapter = rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter;
    {
        let context = rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: workspace_root.display().to_string(),
            sandbox_profile: Some("benchmark-verification".into()),
            sandbox_required: true,
            network_required: false,
        };
        let (program, argv) = if cfg!(windows) {
            (
                "powershell",
                vec![
                    "-NoLogo",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    command,
                ],
            )
        } else {
            ("sh", vec!["-c", command])
        };
        let spec = rightkit_sandbox::execution::CommandLaunchSpec {
            program: program.into(),
            argv: argv.into_iter().map(String::from).collect(),
            cwd: context.workspace_root.clone(),
            context,
            env: Vec::new(),
        };
        let mut child = rightkit_sandbox::execution::ProcessLaunchAdapter::spawn(&adapter, spec)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut stdout = child
            .take_stdout()
            .ok_or_else(|| "verification stdout unavailable".to_string())?;
        let mut stderr = child
            .take_stderr()
            .ok_or_else(|| "verification stderr unavailable".to_string())?;
        let (stdout_result, stderr_result) = tokio::join!(
            async {
                let mut bytes = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut bytes)
                    .await
                    .map(|_| bytes)
            },
            async {
                let mut bytes = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut bytes)
                    .await
                    .map(|_| bytes)
            }
        );
        let bytes = stdout_result.map_err(|e| e.to_string())?;
        let stderr_bytes = stderr_result.map_err(|e| e.to_string())?;
        let status = child.wait().await.map_err(|e| format!("{e:?}"))?;
        Ok((
            status,
            String::from_utf8_lossy(&bytes).into_owned(),
            String::from_utf8_lossy(&stderr_bytes).into_owned(),
        ))
    }
}

pub(crate) struct ManagedCommandSpec {
    pub program: String,
    pub argv: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
}

pub(crate) async fn run_managed_command(spec: ManagedCommandSpec) -> Result<(i32, String), String> {
    run_managed_command_bounded(spec, None).await
}

/// Runs `spec` and returns its status and stdout. A command still running after `limit` is
/// cancelled and reaped before the error returns, so it cannot outlive its caller.
pub(crate) async fn run_managed_command_bounded(
    spec: ManagedCommandSpec,
    limit: Option<std::time::Duration>,
) -> Result<(i32, String), String> {
    let adapter = rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter;
    let context = rightkit_sandbox::execution::ProcessLaunchContext {
        workspace_root: spec.cwd.display().to_string(),
        sandbox_profile: Some("benchmark-command".into()),
        sandbox_required: true,
        network_required: false,
    };
    let launch = rightkit_sandbox::execution::CommandLaunchSpec {
        program: spec.program,
        argv: spec.argv,
        cwd: context.workspace_root.clone(),
        context,
        env: spec.env,
    };
    let mut child = rightkit_sandbox::execution::ProcessLaunchAdapter::spawn(&adapter, launch)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let mut stdout = match child.take_stdout() {
        Some(stream) => stream,
        None => {
            let _ = child.cancel().await;
            return Err("managed command stdout unavailable".to_string());
        }
    };
    let mut stderr = child
        .take_stderr()
        .ok_or_else(|| "managed command stderr unavailable".to_string())?;
    let collect = async {
        let (stdout_result, stderr_result) = tokio::join!(
            async {
                let mut bytes = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut bytes)
                    .await
                    .map(|_| bytes)
            },
            async {
                let mut bytes = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut bytes).await
            }
        );
        let bytes = stdout_result.map_err(|e| e.to_string())?;
        stderr_result.map_err(|e| e.to_string())?;
        let status = child.wait().await.map_err(|e| format!("{e:?}"))?;
        Ok::<(i32, String), String>((status, String::from_utf8_lossy(&bytes).into_owned()))
    };
    let collected = match limit {
        Some(limit) => tokio::time::timeout(limit, collect).await.ok(),
        None => Some(collect.await),
    };
    match collected {
        Some(result) => result,
        None => {
            let _ = child.cancel().await;
            Err("managed command timed out".to_string())
        }
    }
}

#[cfg(test)]
mod verify_output_tests {
    use super::*;

    #[tokio::test]
    async fn a_failing_verify_keeps_its_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let (status, _stdout, stderr) =
            managed_verification_shell_command("echo boom >&2; exit 1", dir.path())
                .await
                .unwrap();
        assert_ne!(status, 0);
        assert!(stderr.contains("boom"));
    }
}

#[cfg(test)]
mod comparison_store_tests {
    use super::*;
    use rightkit_agent_orchestration::coding::{BlindComparison, Candidate};

    fn comparison(id: &str) -> BlindComparison {
        let candidates = vec![
            Candidate {
                model_id: "model-a".into(),
                output: "first".into(),
            },
            Candidate {
                model_id: "model-b".into(),
                output: "second".into(),
            },
        ];
        BlindComparison::new(id, "task", candidates, 7)
    }

    #[test]
    fn comparisons_finished_in_the_same_millisecond_are_both_kept_and_the_store_is_bounded() {
        assert_ne!(new_comparison_id(), new_comparison_id());
        let mut map = std::collections::HashMap::new();
        keep_comparison(&mut map, "cmp-a".into(), comparison("cmp-a"));
        keep_comparison(&mut map, "cmp-b".into(), comparison("cmp-b"));
        assert!(map.contains_key("cmp-a") && map.contains_key("cmp-b"));
        // One more than the free places, so only the oldest is dropped.
        for n in 0..MAX_PENDING_COMPARISONS - 1 {
            let id = format!("cmp-z{n:03}");
            keep_comparison(&mut map, id.clone(), comparison(&id));
        }
        assert_eq!(map.len(), MAX_PENDING_COMPARISONS);
        assert!(!map.contains_key("cmp-a"));
        assert!(map.contains_key("cmp-b"));
    }
}
