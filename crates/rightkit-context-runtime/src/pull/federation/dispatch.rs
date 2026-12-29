use super::*;

pub(super) fn attach_compaction_federation_decision(
    fields: &mut serde_json::Map<String, Value>,
    request: &Value,
    session: &str,
    repository_id: &str,
    selection: &crate::pull::selection::PacketReductionSelectionV1,
) -> Result<(), String> {
    let Some(marker) = request.get("requestCompaction") else {
        return Ok(());
    };
    let marker = marker
        .as_object()
        .ok_or_else(|| "requestCompaction must carry opId and sessionId".to_owned())?;
    let op_id = marker
        .get("opId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| "requestCompaction requires opId".to_owned())?;
    let marker_session = marker
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| "requestCompaction requires sessionId".to_owned())?;
    if marker_session != session {
        return Err("requestCompaction sessionId does not match federation session".to_owned());
    }
    let selected_item_ids = selection
        .selected_representation
        .content
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let selection_hash = sha256_digest(&Value::Array(
        selected_item_ids
            .iter()
            .cloned()
            .map(Value::String)
            .collect(),
    ))?;
    let issued = COMPACTION_MONOTONIC_ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64;
    let restart_epoch = crate::runtime_receipt::current_snapshot()
        .map(|receipt| receipt.startup_generation)
        .ok_or_else(|| "compaction federation requires runtime startup identity".to_owned())?;
    let decision = rightkit_context_core::compaction::issue_compaction_federation_decision(
        op_id.to_owned(),
        format!("{session}:{op_id}"),
        repository_id.to_owned(),
        selected_item_ids,
        selection_hash,
        issued,
        COMPACTION_DECISION_LEASE_MS,
        restart_epoch,
    )
    .map_err(|error| error.to_string())?;
    fields.insert(
        "compactionFederationDecision".to_owned(),
        serde_json::to_value(decision)
            .map_err(|error| format!("serialize compaction federation decision: {error}"))?,
    );
    Ok(())
}

pub(super) fn federation_session_id(session: Option<String>) -> String {
    session
        .unwrap_or_else(|| crate::store::opaque_correlation_token("anonymous-session", "session"))
}

pub(super) fn budget_mode_refusal(kind: &str, reason: String) -> (u16, String) {
    (
        400,
        serde_json::json!({
            "error": "request_time_selection_refused",
            "kind": kind,
            "reason": reason,
        })
        .to_string(),
    )
}

/// The caller's declared mode. `budgetMode` is the canonical field;
/// `budgetPolicy` is the legacy spelling (`configured_cap` → bounded,
/// `host_observed` → host-fit). An unrecognized or conflicting declaration
/// is a typed refusal — never an implicit fallback to either mode.
pub(crate) fn declared_budget_mode(body: &Value) -> Result<Option<PullBudgetMode>, (u16, String)> {
    let bounded = |value: &str| {
        matches!(
            value,
            "bounded_response" | "bounded-response" | "boundedResponse" | "configured_cap"
        )
    };
    let host_fit =
        |value: &str| matches!(value, "host_fit" | "host-fit" | "hostFit" | "host_observed");
    let parse = |raw: Option<&Value>| -> Option<Result<PullBudgetMode, (u16, String)>> {
        let raw = raw?;
        if raw.is_null() {
            return None;
        }
        match raw.as_str() {
            Some(mode) if bounded(mode) => Some(Ok(PullBudgetMode::BoundedResponse)),
            Some(mode) if host_fit(mode) => Some(Ok(PullBudgetMode::HostFit)),
            _ => Some(Err(budget_mode_refusal(
                "invalid_budget_mode",
                "declared budget mode must be bounded_response or host_fit".to_owned(),
            ))),
        }
    };
    let canonical = parse(body.get("budgetMode"));
    let legacy = parse(body.get("budgetPolicy"));
    match (canonical, legacy) {
        (Some(Ok(left)), Some(Ok(right))) if left != right => Err(budget_mode_refusal(
            "invalid_budget_mode",
            "budgetMode and budgetPolicy declare conflicting modes".to_owned(),
        )),
        (Some(result), _) | (None, Some(result)) => result.map(Some),
        (None, None) => Ok(None),
    }
}

/// Positive declared response budget for bounded-response. `responseBudget`
/// / `responseBudgetTokens` are the explicit spellings (tokens); `maxTokens`
/// is the caller/configured fallback. A supplied non-positive or non-numeric
/// budget is a typed refusal, never a zero-cap interpretation.
pub(crate) fn declared_response_budget(
    body: &Value,
    max_tokens: usize,
) -> Result<(u64, &'static str), (u16, String)> {
    for field in ["responseBudget", "responseBudgetTokens"] {
        if let Some(raw) = body.get(field) {
            return match raw.as_u64().filter(|value| *value > 0) {
                Some(tokens) => Ok((tokens.min(1_000_000), "caller")),
                None => Err(budget_mode_refusal(
                    "invalid_response_budget",
                    format!("{field} must be a positive token count"),
                )),
            };
        }
    }
    Ok((
        max_tokens as u64,
        if body.get("maxTokens").is_some() {
            "caller"
        } else {
            "configured"
        },
    ))
}

/// Uniform content-free budget receipts on every Pull envelope: requested &
/// effective mode, the declared response budget with estimator/unit and
/// provenance, and observed-or-unknown host capacity. Host capacity is
/// never invented.
pub(super) fn insert_budget_mode_fields(
    fields: &mut serde_json::Map<String, Value>,
    mode: PullBudgetMode,
    declared: Option<PullBudgetMode>,
    response_budget_tokens: u64,
    response_budget_provenance: &str,
    ceiling: Option<&rightkit_context_protocol::RemainingContextCeilingV1>,
) {
    fields.insert(
        "budgetMode".to_owned(),
        Value::String(mode.as_str().to_owned()),
    );
    fields.insert(
        "requestedBudgetMode".to_owned(),
        Value::String(declared.unwrap_or(mode).as_str().to_owned()),
    );
    fields.insert(
        "responseBudget".to_owned(),
        serde_json::json!({
            "schemaVersion": 1,
            "value": response_budget_tokens,
            "unit": "tokens",
            "estimatorBasis": "o200k_base/1",
            "provenance": response_budget_provenance,
        }),
    );
    fields.insert(
        "hostCapacity".to_owned(),
        match ceiling {
            Some(ceiling) => serde_json::json!({
                "coverage": "complete",
                "ceilingId": ceiling.ceiling_id,
                "sessionId": ceiling.session_id,
                "remainingTokens": ceiling.remaining_tokens.estimate.value,
            }),
            None => serde_json::json!({
                "coverage": "unavailable",
                "reason": "host_observation_not_supplied",
            }),
        },
    );
}

/// The block text a host injects from one emitted packet — the rendered
/// response on bounded-response surfaces. Transport JSON wrappers are not
/// host-rendered content here; the serialized packet measure is reported
/// separately on the receipt.
pub(super) fn rendered_block_text(packet: &Value) -> Option<String> {
    crate::pull::packet_selection::consumer_visible_text(packet)
}

/// Ambient hook-mode federate: a latency-bound caller. When a host supplies a
/// validated H8 observation it is passed to the shared planner verbatim;
/// otherwise the receipt names the bounded configured-cap degradation policy.
pub fn hook_mode_federate(
    task: &str,
    repo: &Path,
    max_tokens: usize,
    client: &str,
    session: &str,
    deadline_ms: u64,
) -> Result<Value, String> {
    hook_mode_federate_with_observation(task, repo, max_tokens, client, session, deadline_ms, None)
}

pub fn hook_mode_federate_with_observation(
    task: &str,
    repo: &Path,
    max_tokens: usize,
    client: &str,
    session: &str,
    deadline_ms: u64,
    ceiling: Option<rightkit_context_protocol::RemainingContextCeilingV1>,
) -> Result<Value, String> {
    hook_mode_federate_authorized(
        task,
        repo,
        max_tokens,
        HookCaller { client, session },
        HookBudget {
            deadline_ms,
            ceiling,
        },
        None,
        None,
    )
}

pub fn hook_mode_federate_authorized(
    task: &str,
    repo: &Path,
    max_tokens: usize,
    caller: HookCaller<'_>,
    budget: HookBudget,
    authorized_cortex_scope: Option<Value>,
    projection: Option<crate::hook::PullProjectionSpec>,
) -> Result<Value, String> {
    let HookCaller { client, session } = caller;
    let HookBudget {
        deadline_ms,
        ceiling,
    } = budget;
    if let Some(observed) = ceiling.as_ref() {
        if let Err(error) = observed.validate() {
            return Err(format!("request_time_selection_refused:h8_invalid:{error}"));
        }
        if observed.session_id != session {
            return Err(format!(
                "request_time_selection_refused:h8_identity_mismatch:sessionId expected {session} observed {}",
                observed.session_id
            ));
        }
        match observed.task_id.value.as_deref() {
            Some(observed_task) if observed_task == task => {}
            Some(observed_task) => {
                return Err(format!(
                    "request_time_selection_refused:h8_identity_mismatch:taskId expected {task} observed {observed_task}"
                ));
            }
            None => {
                return Err(
                    "request_time_selection_refused:h8_invalid:taskId is not an exact observation"
                        .to_owned(),
                );
            }
        }
    }
    run_federate_value(
        FederateAsk {
            task: task.to_owned(),
            repo: repo.to_path_buf(),
            max_tokens,
            packet_char_budget_override: None,
            packet_char_budget_model: None,
            client: client.to_owned(),
            session: Some(session.to_owned()),
            anchors: Vec::new(),
            scope_grant_id: None,
            accepted_receipt_versions: Vec::new(),
        },
        FederateBudget {
            deadline_ms,
            budget_policy: if ceiling.is_some() {
                "host_observed"
            } else {
                "configured_cap"
            },
            ceiling,
            fit: BudgetFit {
                declared: None,
                response_tokens: max_tokens as u64,
                provenance: "configured",
                explicit_pull: projection.is_some(),
                projection,
            },
        },
        FederateRuntime {
            resident: None,
            shared_runtime: None,
            inherited_cancellation: None,
            inherited_deadline: None,
        },
        authorized_cortex_scope,
        None,
    )
}

pub(super) fn run_federate_value(
    ask: FederateAsk,
    budget: FederateBudget<'_>,
    runtime: FederateRuntime<'_>,
    authorized_cortex_scope: Option<Value>,
    push_resolver_token: Option<&str>,
) -> Result<Value, String> {
    let FederateAsk {
        task,
        repo,
        max_tokens,
        packet_char_budget_override,
        packet_char_budget_model,
        client,
        session,
        anchors,
        scope_grant_id,
        accepted_receipt_versions,
    } = ask;
    let FederateBudget {
        deadline_ms,
        budget_policy,
        ceiling,
        fit,
    } = budget;
    let FederateRuntime {
        resident,
        shared_runtime,
        inherited_cancellation,
        inherited_deadline,
    } = runtime;
    let inherited = crate::serve::inherited_push_control();
    let inherited_deadline =
        inherited_deadline.or_else(|| inherited.as_ref().map(|control| control.deadline));
    let inherited_cancellation = inherited_cancellation
        .or_else(|| inherited.map(|control| control.cancellation))
        .unwrap_or_else(|| crate::service::lifecycle_control().cancellation_token());
    let shared_runtime = shared_runtime.or_else(|| tokio::runtime::Handle::try_current().ok());
    let started = Instant::now();
    let mut stage_timings = serde_json::Map::new();
    let mut mark_stage = |name: &str, from: Instant| {
        stage_timings.insert(
            name.to_owned(),
            Value::from(from.elapsed().as_millis() as u64),
        );
    };
    let local_deadline = started + std::time::Duration::from_millis(deadline_ms);
    let federation_deadline = rightkit_context_federation::deadline::Deadline::at(
        inherited_deadline
            .map(|deadline| deadline.instant().min(local_deadline))
            .unwrap_or(local_deadline),
    );
    check_pull_live(federation_deadline, &inherited_cancellation)?;
    let stage_started = Instant::now();
    let root = repo
        .canonicalize()
        .map_err(|error| format!("resolve repository root: {error}"))?;
    let session_id = federation_session_id(session);
    let recovery_store = crate::pull::recovery::RecoveryStore::configured();
    let enrolled = crate::authorization::load_installation_registry()
        .ok()
        .and_then(|registry| {
            registry
                .bindings()
                .iter()
                .filter_map(|binding| {
                    std::path::Path::new(&binding.root)
                        .canonicalize()
                        .ok()
                        .filter(|bound| root.starts_with(bound))
                        .map(|bound| (bound, binding.scope_id.clone()))
                })
                .max_by_key(|(bound, _)| bound.components().count())
        });
    let omission_scope = enrolled
        .as_ref()
        .filter(|_| {
            ceiling.is_none()
                && fit
                    .projection
                    .as_ref()
                    .is_some_and(|spec| spec.delivery == crate::hook::PullDelivery::Json)
        })
        .and_then(|(bound, session)| {
            crate::pull::recovery::RecoveryScope::new(bound, session).ok()
        });
    let (bound, recovery_session) = enrolled.unwrap_or_else(|| (root.clone(), session_id.clone()));
    let recovery_scope =
        crate::pull::recovery::RecoveryScope::new_for_task(&bound, &task, &recovery_session).ok();
    let resolver_token: Option<String> = recovery_scope.as_ref().and_then(|scope| {
        push_resolver_token.map(str::to_owned).or_else(|| {
            if !fit.explicit_pull {
                return None;
            }
            crate::pull::delivery::resolver_probe(&recovery_store, scope)
                .ok()
                .and_then(|probe| {
                    probe
                        .get("resolverToken")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        })
    });
    let recovery =
        recovery_scope
            .as_ref()
            .zip(resolver_token.as_deref())
            .map(
                |(scope, resolver)| crate::pull::selection::RecoveryContext {
                    store: &recovery_store,
                    scope,
                    resolver_token: resolver,
                },
            );
    let release_generation = RuntimeReleaseSource::generation()?;
    let mut request = match ceiling.as_ref() {
        Some(observed) => native_request_with_h8(
            &task,
            &root,
            max_tokens,
            deadline_ms,
            release_generation,
            FederationCaller {
                client: &client,
                session: &session_id,
                anchors,
                scope_grant_id: scope_grant_id.clone(),
            },
            H8Extras {
                sufficiency_contract: None,
                ceiling: observed,
            },
        ),
        None => native_request(
            &task,
            &root,
            max_tokens,
            deadline_ms,
            release_generation,
            FederationCaller {
                client: &client,
                session: &session_id,
                anchors,
                scope_grant_id: scope_grant_id.clone(),
            },
            None,
        ),
    };
    if let Some(descriptor) = authorized_cortex_scope.clone() {
        request
            .extensions
            .insert("cortexScopeDescriptor".to_owned(), descriptor);
    }
    mark_stage("request_setup", stage_started);
    let stage_started = Instant::now();
    let admitted_grant = admitted_publication_grant_until(&request, Some(federation_deadline))?;
    mark_stage("grant_admission", stage_started);
    let stage_started = Instant::now();
    let foreground = matches!(budget_policy, "configured_cap" | "host_observed");
    let store = match resident {
        Some(store) => store.clone(),
        None if foreground && fit.explicit_pull => {
            if crate::cli::cortex_db_path()
                .try_exists()
                .map_err(|error| format!("check memory store: {error}"))?
            {
                crate::service::open_installed_lexical_store()?
            } else {
                crate::MemoryStore::try_open_lexical(crate::MemDb::open_in_memory())?
            }
        }
        None if foreground => crate::service::open_installed_lexical_store()?,
        None => crate::service::open_installed_store()?,
    };
    mark_stage("store_open", stage_started);
    let stage_started = Instant::now();
    let (response, native_metrics, freshness, cortex_recall) =
        native_federation::run_on_runtime(shared_runtime.as_ref(), async {
            let bindings = if foreground && resident.is_none() {
                federation_sources::NativeSourceBindings::with_ambient_store_and_deadline(
                    &root,
                    scope_grant_id.as_deref(),
                    store.clone(),
                    federation_deadline,
                    fit.explicit_pull,
                )?
            } else {
                federation_sources::NativeSourceBindings::with_store_and_deadline(
                    &root,
                    scope_grant_id.as_deref(),
                    store.clone(),
                    Some(federation_deadline),
                )?
            };
            let cortex_recall = bindings.cortex_recall.clone();
            let native = if fit.explicit_pull {
                native_federation::NativeFederation::explicit_pull(bindings)?
            } else if foreground {
                native_federation::NativeFederation::hook(bindings)?
            } else {
                native_federation::NativeFederation::new(bindings)?
            };
            let response = native
                .federate_until(
                    &request,
                    inherited_cancellation.clone(),
                    federation_deadline,
                )
                .await?;
            let freshness = native
                .freshness_snapshot()
                .ok_or_else(|| "native freshness verdict unavailable".to_owned())?;
            Ok::<_, String>((
                response,
                native.metrics_snapshot(),
                freshness,
                cortex_recall,
            ))
        })?;
    mark_stage("native_federation", stage_started);
    check_pull_live(federation_deadline, &inherited_cancellation)?;
    let ccs = native_response_to_ccs(&response, &request, &freshness);
    let provisional_requirement_map = ccs.get("requirementEvidenceMap").cloned();
    let native_receipts = collect_native_receipts(&response);
    let cortex_recall_mode = cortex_recall.lock().ok().and_then(|mode| mode.clone());
    let mut first_capacity: Option<(Vec<(String, String)>, String)> = None;
    fit_native_plan(
        max_tokens,
        omission_scope.is_some(),
        |packet_allowance, shorten| {
            let planner_started = Instant::now();
            check_pull_live(federation_deadline, &inherited_cancellation)?;
            if packet_allowance == max_tokens {
                first_capacity = None;
            }
            let oversized = shorten.then(|| admit_oversized_memories(&ccs, packet_allowance));
            let mut payload = envelope_from_ccs(
                &serde_json::to_string(oversized.as_ref().unwrap_or(&ccs))
                    .map_err(|error| format!("serialize native candidates: {error}"))?,
                EnvelopeInput {
                    max_tokens: packet_allowance,
                    packet_char_budget_override,
                    packet_char_budget_model: packet_char_budget_model.clone(),
                    accepted_receipt_versions: if accepted_receipt_versions.is_empty() {
                        vec![2]
                    } else {
                        accepted_receipt_versions.clone()
                    },
                    scope_grant_present: scope_grant_id.is_some(),
                    consumer_resolvers: Vec::new(),
                    scope_grant_fence: post_fusion_publication_fence_until(
                        &admitted_grant,
                        Some(federation_deadline),
                    )?,
                    gateway_process_ms: started.elapsed().as_secs_f64() * 1000.0,
                },
            )?;
            mark_stage_timing(&mut stage_timings, "envelope", planner_started);
            if let Some(fields) = payload.as_object_mut() {
                fields.insert("transport".to_owned(), Value::String("native".to_owned()));
                fields.insert(
                    "federationMetrics".to_owned(),
                    serde_json::json!(native_metrics),
                );
                fields.insert(
                    "gatewayStageTimingsMs".to_owned(),
                    Value::Object(stage_timings.clone()),
                );
                merge_native_receipts(fields, native_receipts.clone());
                fields.insert(
                    "providerReport".to_owned(),
                    Value::Array(
                        response
                            .providers
                            .iter()
                            .map(|provider| {
                                serde_json::json!({
                                    "provider": provider.provider,
                                    "status": provider.status,
                                })
                            })
                            .collect(),
                    ),
                );
                let packet_omissions = fields
                    .get("packet")
                    .and_then(|packet| packet.get("omissions"))
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new()));
                fields.insert(
                    "budgetReduction".to_owned(),
                    serde_json::json!({
                        "misleadingFragmentRetained": false,
                        "omissionReasons": packet_omissions,
                        "droppedCandidateCount": fields
                            .get("packet")
                            .and_then(|packet| packet.get("omissions"))
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                    }),
                );
                let final_map = fields.get("requirementEvidenceMap").cloned();
                let final_packet = fields.get("packet").cloned();
                merge_bm10_accounting(
                    fields,
                    provisional_requirement_map.as_ref(),
                    final_map.as_ref(),
                    final_packet.as_ref(),
                );
                fields.insert(
                    "budgetPolicy".to_owned(),
                    Value::String(budget_policy.to_owned()),
                );
                fields.insert(
                    "cortexRecall".to_owned(),
                    serde_json::json!({
                        "lexicalMode": cortex_recall_mode,
                        "explicitPull": fit.explicit_pull,
                    }),
                );
                if let Some(packet_value) = fields.get("packet").cloned() {
                    if let Ok(packet) = serde_json::from_value::<
                        rightkit_memory_core::planner::ContextPacketV1,
                    >(packet_value)
                    {
                        if packet.blocks.is_empty() {
                            let exhausted = fields
                                .get("receipts")
                                .and_then(Value::as_array)
                                .map_or(0, |receipts| {
                                    receipts
                                        .iter()
                                        .filter(|receipt| {
                                            receipt.get("reason").and_then(Value::as_str)
                                                == Some("budget_exhausted")
                                        })
                                        .count()
                                });
                            if fit.explicit_pull && ceiling.is_none() && exhausted > 0 {
                                return Err(match first_capacity.clone() {
                                Some((protected, reason)) => {
                                    NativePlanError::Capacity { protected, reason }
                                }
                                None => NativePlanError::Capacity {
                                    protected: Vec::new(),
                                    reason: format!(
                                        "request_time_selection_refused:budget_insufficient:declared response budget {} tokens admits no evidence; {exhausted} candidate(s) exceed the packet allowance {packet_allowance}",
                                        fit.response_tokens
                                    ),
                                },
                            });
                            }
                        } else {
                            let whole_response = if fit.explicit_pull && ceiling.is_none() {
                                let spec = fit.projection.clone().unwrap_or_default();
                                if let Some(owner) = recovery.as_ref() {
                                    fields.insert(
                                        "recovery".to_owned(),
                                        crate::pull::packet_selection::recovery_binding(
                                            owner.scope,
                                        ),
                                    );
                                }
                                if let Some(scope) = omission_scope.as_ref().filter(|_| shorten) {
                                    let left_out = crate::hook::left_out(
                                        fields,
                                        fields.get("packet").unwrap_or(&Value::Null),
                                    );
                                    if let Some(omissions) =
                                        left_out.as_array().filter(|items| !items.is_empty())
                                    {
                                        let handle = crate::pull::packet_selection::retain_omissions(
                                        &crate::pull::recovery::RecoveryStore::shared(),
                                        scope,
                                        omissions,
                                    )
                                    .map_err(|error| {
                                        format!(
                                            "request_time_selection_refused:budget_insufficient:the list of left-out items does not fit and could not be kept: {error}"
                                        )
                                    })?;
                                        fields.insert(
                                            "omissionsUnnamed".to_owned(),
                                            serde_json::json!({
                                                "count": omissions.len(),
                                                "handle": handle,
                                            }),
                                        );
                                    }
                                }
                                let base = &*fields;
                                let project = |content: &Value, accounting: &Value| {
                                    crate::hook::project_pull_view(base, content, accounting, &spec)
                                };
                                let live = || {
                                    check_pull_live(federation_deadline, &inherited_cancellation)
                                };
                                match crate::pull::packet_selection::select_packet_for_whole_response(
                                &packet,
                                fit.response_tokens,
                                spec.delivery.as_str(),
                                &crate::pull::prep::PushPolicy::Control,
                                recovery.as_ref(),
                                &live,
                                &project,
                            ) {
                                Ok(whole) => Some(whole),
                                Err(WholeResponseError::Capacity(reason)) => {
                                    let protected = packet_protected_blocks(&packet);
                                    if first_capacity.is_none() {
                                        first_capacity = Some((protected.clone(), reason.clone()));
                                    }
                                    return Err(NativePlanError::Capacity { protected, reason });
                                }
                                Err(WholeResponseError::Fatal(reason)) => {
                                    return Err(NativePlanError::Fatal(reason));
                                }
                                Err(WholeResponseError::Plan(error)) => {
                                    return Err(NativePlanError::from_selection(error, &packet));
                                }
                            }
                            } else {
                                None
                            };
                            let (selection, whole_delivered) = match whole_response {
                                Some(whole) => (whole.selection, Some(whole.delivered_response)),
                                None => (
                                    select_for_ceiling_or_budget(
                                        &packet,
                                        ceiling.as_ref(),
                                        fit.response_tokens,
                                        recovery.as_ref(),
                                    )?,
                                    None,
                                ),
                            };
                            fields.insert(
                                "packet".to_owned(),
                                selection.selected_representation.content.clone(),
                            );
                            crate::pull::packet_selection::finalize_receipts(
                                fields,
                                &selection.selected_representation.content,
                            );
                            fields.insert(
                                "packetReduction".to_owned(),
                                serde_json::to_value(&selection).map_err(|error| {
                                    format!("serialize packet reduction selection: {error}")
                                })?,
                            );
                            if let Some(delivered) = whole_delivered {
                                fields.insert("deliveredResponse".to_owned(), delivered);
                            } else {
                                let rendered =
                                    rendered_block_text(&selection.selected_representation.content)
                                        .unwrap_or_default();
                                let rendered_tokens =
                                    rightkit_memory_core::ContextTokenAccounting::count_exact(
                                        &rendered,
                                    )
                                    .map_err(|error| {
                                        format!("measure rendered response: {error}")
                                    })? as u64;
                                let packet_tokens = fields
                                .get("packet")
                                .and_then(|packet| {
                                    crate::pull::selection::measure_packet(
                                        packet,
                                        &rightkit_context_protocol::host_observation::EstimatorBasisV1::new(
                                            "o200k_base",
                                            "1",
                                        ),
                                    )
                                    .ok()
                                })
                                .unwrap_or(rendered_tokens);
                                fields.insert(
                                "deliveredResponse".to_owned(),
                                serde_json::json!({
                                    "schemaVersion": 1,
                                    "renderedTokens": rendered_tokens,
                                    "renderedBytes": rendered.len(),
                                    "packetTokens": packet_tokens,
                                    "unit": "tokens",
                                    "estimatorBasis": "o200k_base/1",
                                    "scope": "consumer_visible_context",
                                    "mapping": "renderedTokens: o200k_base/1 count of the delivered `context` (block texts joined by a blank line, recovery handles included); packetTokens: o200k_base/1 count of the serialized packet JSON",
                                    "selectedBy": "serialized_packet",
                                    "fitsBudget": rendered_tokens <= fit.response_tokens,
                                    "packetFitsBudget": packet_tokens <= fit.response_tokens,
                                }),
                            );
                                if rendered_tokens > fit.response_tokens {
                                    return Err(format!(
                                    "request_time_selection_refused:budget_insufficient:declared response budget {} tokens; rendered evidence requires {rendered_tokens} tokens",
                                    fit.response_tokens
                                ).into());
                                }
                            }
                        }
                    }
                }
                let resolved_mode = fit.declared.unwrap_or(if ceiling.is_some() {
                    PullBudgetMode::HostFit
                } else {
                    PullBudgetMode::BoundedResponse
                });
                insert_budget_mode_fields(
                    fields,
                    resolved_mode,
                    fit.declared,
                    fit.response_tokens,
                    fit.provenance,
                    ceiling.as_ref(),
                );
                let packet_empty = fields
                    .get("packet")
                    .and_then(|packet| packet.get("blocks"))
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty);
                if packet_empty && fields.get("status").is_none() {
                    let candidate_count = ccs
                        .get("candidates")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    let mut reasons = response
                        .omissions
                        .iter()
                        .map(|omission| {
                            let id = omission
                                .candidate_id
                                .clone()
                                .unwrap_or_else(|| omission.provider.as_str().to_owned());
                            let reason = omission.reason.as_str();
                            match (omission.detail_id.as_deref(), omission.stage.as_deref()) {
                                (Some(detail), Some(stage)) => {
                                    format!("{id}:{reason}({detail}@{stage})")
                                }
                                (Some(detail), None) => format!("{id}:{reason}({detail})"),
                                (None, Some(stage)) => format!("{id}:{reason}(@{stage})"),
                                (None, None) => format!("{id}:{reason}"),
                            }
                        })
                        .collect::<Vec<_>>();
                    let total = reasons.len();
                    reasons.truncate(16);
                    fields.insert(
                        "status".to_owned(),
                        Value::String("insufficient_confidence".to_owned()),
                    );
                    fields.insert(
                        "emptyEvidenceSummary".to_owned(),
                        serde_json::json!({
                            "candidateCount": candidate_count,
                            "omissions": reasons,
                            "elided": total.saturating_sub(16),
                        }),
                    );
                }
            }
            check_pull_live(federation_deadline, &inherited_cancellation)?;
            Ok(payload)
        },
    )
}

/// Selection for everything but an explicit pull: a validated request-time H8 keeps host-fit
/// semantics (the largest complete representation under the observed ceiling, which must also
/// fit the declared response budget); a hook or route keeps the conservative serialized-packet
/// measure (an upper bound of what it wraps and injects).
pub(super) fn select_for_ceiling_or_budget(
    packet: &rightkit_memory_core::planner::ContextPacketV1,
    ceiling: Option<&rightkit_context_protocol::RemainingContextCeilingV1>,
    response_tokens: u64,
    recovery: Option<&crate::pull::selection::RecoveryContext<'_>>,
) -> Result<crate::pull::selection::PacketReductionSelectionV1, NativePlanError> {
    let policy = crate::pull::prep::PushPolicy::Control;
    match ceiling {
        Some(ceiling) => {
            let selection = crate::pull::selection::select_packet_for_h8_with_recovery(
                packet, ceiling, &policy, recovery,
            )
            .map_err(|error| NativePlanError::from_selection(error, packet))?;
            if selection.selected_representation.tokens > response_tokens {
                return Err(NativePlanError::Capacity {
                    protected: packet_protected_blocks(packet),
                    reason: format!(
                        "request_time_selection_refused:budget_insufficient:declared response budget {response_tokens} tokens; smallest fitting representation under host ceiling requires {} tokens",
                        selection.selected_representation.tokens
                    ),
                });
            }
            Ok(selection)
        }
        None => crate::pull::selection::select_packet_for_token_budget(
            packet,
            response_tokens,
            &policy,
            recovery,
        )
        .map_err(|error| NativePlanError::from_selection(error, packet)),
    }
}

pub(super) fn packet_protected_blocks(
    packet: &rightkit_memory_core::planner::ContextPacketV1,
) -> Vec<(String, String)> {
    packet
        .blocks
        .iter()
        .filter(|block| block.protected)
        .map(|block| (block.id.clone(), block.text.clone()))
        .collect()
}

pub(super) fn admit_oversized_memories(ccs: &Value, packet_allowance: usize) -> Value {
    let mut ccs = ccs.clone();
    if let Some(candidates) = ccs.get_mut("candidates").and_then(Value::as_array_mut) {
        let memories = candidates
            .iter_mut()
            .filter(|candidate| {
                candidate
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("memory:role:"))
            })
            .collect::<Vec<_>>();
        if memories.iter().all(|memory| {
            memory
                .get("estimatedTokens")
                .and_then(Value::as_u64)
                .is_some_and(|tokens| tokens > packet_allowance as u64)
        }) {
            for memory in memories {
                memory["estimatedTokens"] = Value::from((packet_allowance / 2).max(1));
            }
        }
    }
    ccs
}

pub(super) fn fit_packet_allowance(
    max_tokens: usize,
    mut plan: impl FnMut(usize) -> Result<Value, NativePlanError>,
) -> Result<Value, String> {
    let mut packet_allowance = max_tokens;
    let mut protected: Vec<(String, String)> = Vec::new();
    let mut protected_baseline_captured = false;
    let mut last_capacity_reason = String::new();
    for _attempt in 0..16 {
        match plan(packet_allowance) {
            Ok(payload) => {
                let packet_empty = payload
                    .get("packet")
                    .and_then(|packet| packet.get("blocks"))
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty);
                if packet_empty && !last_capacity_reason.is_empty() {
                    let cause = last_capacity_reason
                        .strip_prefix("request_time_selection_refused:")
                        .unwrap_or(&last_capacity_reason);
                    return Err(format!(
                        "request_time_selection_refused:budget_insufficient:no complete representation fits the declared {max_tokens} tokens, and a smaller packet allowance ({packet_allowance}) admits no evidence; {cause}"
                    ));
                }
                return Ok(payload);
            }
            Err(NativePlanError::Capacity {
                protected: retry_protected,
                reason,
            }) => {
                last_capacity_reason = reason;
                if !protected_baseline_captured {
                    protected = retry_protected;
                    protected_baseline_captured = true;
                } else if protected != retry_protected {
                    return Err("request_time_selection_refused:budget_insufficient:protected evidence changed during transport refit".into());
                }
                if packet_allowance <= 1 {
                    break;
                }
                packet_allowance = (packet_allowance / 2).max(1);
            }
            Err(NativePlanError::Fatal(error)) => return Err(error),
        }
    }
    if !last_capacity_reason.is_empty() {
        return Err(last_capacity_reason);
    }
    Err("request_time_selection_refused:budget_insufficient:no complete MCP response fits declared capacity".into())
}

pub(crate) fn fit_native_plan(
    max_tokens: usize,
    can_shorten: bool,
    mut plan: impl FnMut(usize, bool) -> Result<Value, NativePlanError>,
) -> Result<Value, String> {
    match fit_packet_allowance(max_tokens, |allowance| plan(allowance, false)) {
        Err(reason)
            if can_shorten
                && reason.starts_with("request_time_selection_refused:budget_insufficient:") =>
        {
            fit_packet_allowance(max_tokens, |allowance| plan(allowance, true))
        }
        named => named,
    }
}

pub(super) fn check_pull_live(
    deadline: rightkit_context_federation::deadline::Deadline,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<(), String> {
    if cancellation.is_cancelled() {
        return Err("federation request cancelled".to_owned());
    }
    if deadline.is_exhausted_at(Instant::now()) {
        return Err("federation deadline exhausted".to_owned());
    }
    Ok(())
}

/// Record one named gateway stage's duration into the response timing map.
pub(super) fn mark_stage_timing(
    timings: &mut serde_json::Map<String, Value>,
    name: &str,
    from: Instant,
) {
    timings.insert(
        name.to_owned(),
        Value::from(from.elapsed().as_millis() as u64),
    );
}

/// Attach gateway stage timings to an error refusal body so deadline misses
/// that never reach a successful envelope remain attributable.
pub(super) fn refusal_with_stage_timings(
    mut refusal: (u16, String),
    timings: &serde_json::Map<String, Value>,
) -> (u16, String) {
    if let Ok(mut value) = serde_json::from_str::<Value>(&refusal.1) {
        if let Some(fields) = value.as_object_mut() {
            fields.insert(
                "gatewayStageTimingsMs".to_owned(),
                Value::Object(timings.clone()),
            );
            if let Ok(body) = serde_json::to_string(&value) {
                refusal.1 = body;
            }
        }
    }
    refusal
}

/// The repository folder a `/federate` request names, or the error body that refuses it.
pub(super) fn request_root(repo_text: &str) -> Result<PathBuf, &'static str> {
    if !crate::outside_path::accepted(repo_text) {
        return Err(
            "{\"error\":\"repo must not be a network or device path unless it is enrolled\"}",
        );
    }
    match PathBuf::from(repo_text).canonicalize() {
        Ok(path) if path.is_dir() => Ok(path),
        _ => Err("{\"error\":\"repo must be an existing directory\"}"),
    }
}

/// Resident `/federate` entrypoint. Production routes call this native path;
/// legacy worker framing remains isolated for shadow qualification only.
pub fn native_route_response(body: &str) -> (u16, String) {
    native_route_response_with_store(body, None)
}

pub fn native_route_response_with_store(
    body: &str,
    resident: Option<&crate::MemoryStore>,
) -> (u16, String) {
    native_route_response_with_deadline(body, resident, None)
}

pub(crate) fn native_route_response_with_deadline(
    body: &str,
    resident: Option<&crate::MemoryStore>,
    inherited_deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> (u16, String) {
    let control = crate::serve::inherited_push_control();
    let deadline = match (inherited_deadline, control.as_ref()) {
        (Some(deadline), Some(control)) => {
            Some(rightkit_context_federation::deadline::Deadline::at(
                deadline.instant().min(control.deadline.instant()),
            ))
        }
        (deadline, control) => deadline.or_else(|| control.map(|control| control.deadline)),
    };
    let runtime = tokio::runtime::Handle::try_current().ok();
    native_route_response_with_deadline_and_control(
        body,
        resident,
        deadline,
        Some(
            control
                .map(|control| control.cancellation)
                .unwrap_or_else(|| crate::service::lifecycle_control().cancellation_token()),
        ),
        runtime.as_ref(),
        None,
    )
}

pub(super) fn native_route_response_with_deadline_and_control(
    body: &str,
    resident: Option<&crate::MemoryStore>,
    inherited_deadline: Option<rightkit_context_federation::deadline::Deadline>,
    inherited_cancellation: Option<tokio_util::sync::CancellationToken>,
    shared_runtime: Option<&tokio::runtime::Handle>,
    authorized_cortex_scope: Option<Value>,
) -> (u16, String) {
    let inherited_cancellation = inherited_cancellation
        .unwrap_or_else(|| crate::service::lifecycle_control().cancellation_token());
    let started = Instant::now();
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => return (400, "{\"error\":\"invalid JSON body\"}".to_owned()),
    };
    let Some(task) = value.get("task").and_then(Value::as_str) else {
        return (400, "{\"error\":\"task required\"}".to_owned());
    };
    let Some(repo_text) = value.get("repo").and_then(Value::as_str) else {
        return (400, "{\"error\":\"repo required\"}".to_owned());
    };
    let root = match request_root(repo_text) {
        Ok(root) => root,
        Err(refusal) => return (400, refusal.to_owned()),
    };
    let max_tokens = value
        .get("maxTokens")
        .and_then(Value::as_u64)
        .map_or(4096, |n| n.clamp(1, 1_000_000) as usize);
    let deadline_ms = value
        .get("maxWaitMs")
        .and_then(Value::as_u64)
        .unwrap_or(2_000)
        .clamp(1, 60_000);
    let local_deadline = started + std::time::Duration::from_millis(deadline_ms);
    let deadline = rightkit_context_federation::deadline::Deadline::at(
        inherited_deadline
            .map(|inherited| inherited.instant().min(local_deadline))
            .unwrap_or(local_deadline),
    );
    let mut stage_timings = serde_json::Map::new();
    mark_stage_timing(&mut stage_timings, "request_parse", started);
    let client = value
        .get("client")
        .and_then(Value::as_str)
        .unwrap_or("claude")
        .to_owned();
    let session = federation_session_id(
        value
            .get("sessionId")
            .or_else(|| value.get("session"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    );
    let task_id = value
        .get("taskId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(task)
        .to_owned();
    let anchors = match value.get("anchors") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let scope_grant_id = value
        .get("scopeGrantId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let sufficiency_contract = planner_authored_sufficiency_contract(&value);
    let temporal_query = match value.get("cortexTemporalQuery") {
        Some(query) => {
            match serde_json::from_value::<rightkit_memory_store::TemporalFactQuery>(query.clone())
            {
                Ok(query) => Some(query),
                Err(error) => {
                    return (
                        400,
                        serde_json::json!({
                            "error": format!("invalid cortexTemporalQuery: {error}")
                        })
                        .to_string(),
                    );
                }
            }
        }
        None => None,
    };
    let declared_mode = match declared_budget_mode(&value) {
        Ok(mode) => mode,
        Err(refusal) => return refusal_with_stage_timings(refusal, &stage_timings),
    };
    let h8_supplied = value
        .get("remainingContextCeiling")
        .is_some_and(|ceiling| !ceiling.is_null());
    let mode = declared_mode.unwrap_or(if h8_supplied {
        PullBudgetMode::HostFit
    } else {
        PullBudgetMode::BoundedResponse
    });
    let ceiling = match (mode, h8_supplied) {
        (PullBudgetMode::BoundedResponse, false) => None,
        _ => match crate::pull::selection::parse_request_time_h8(&value, &session, &task_id) {
            Ok(ceiling) => Some(ceiling),
            Err(error) => {
                return refusal_with_stage_timings(
                    request_time_refusal(crate::pull::selection::PacketReductionRequestError::H8(
                        error,
                    )),
                    &stage_timings,
                );
            }
        },
    };
    let (response_budget, response_budget_provenance) =
        match declared_response_budget(&value, max_tokens) {
            Ok(budget) => budget,
            Err(refusal) => return refusal_with_stage_timings(refusal, &stage_timings),
        };
    if mode == PullBudgetMode::BoundedResponse {
        let result = run_federate_value(
            FederateAsk {
                task: task.to_owned(),
                repo: root,
                max_tokens,
                packet_char_budget_override: value
                    .get("packetCharBudget")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                packet_char_budget_model: value
                    .get("packetCharBudgetModel")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                client,
                session: Some(session),
                anchors,
                scope_grant_id,
                accepted_receipt_versions: vec![2],
            },
            FederateBudget {
                deadline_ms: deadline
                    .instant()
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64,
                budget_policy: "configured_cap",
                ceiling,
                fit: BudgetFit {
                    declared: declared_mode,
                    response_tokens: response_budget,
                    provenance: response_budget_provenance,
                    explicit_pull: false,
                    projection: None,
                },
            },
            FederateRuntime {
                resident,
                shared_runtime: shared_runtime.cloned(),
                inherited_cancellation: Some(inherited_cancellation.clone()),
                inherited_deadline: Some(deadline),
            },
            authorized_cortex_scope.clone(),
            value.get("pushResolverToken").and_then(Value::as_str),
        );
        return match result {
            Ok(payload) => (200, payload.to_string()),
            Err(error) => {
                let refusal =
                    if let Some(rest) = error.strip_prefix("request_time_selection_refused:") {
                        let mut parts = rest.splitn(2, ':');
                        (
                            400,
                            serde_json::json!({
                                "error": "request_time_selection_refused",
                                "kind": parts.next().unwrap_or("packet_reduction_refused"),
                                "reason": parts.next().unwrap_or(""),
                            })
                            .to_string(),
                        )
                    } else {
                        (
                            503,
                            serde_json::json!({"error":error,"reason":"membrane_retrieval_failed"})
                                .to_string(),
                        )
                    };
                refusal_with_stage_timings(refusal, &stage_timings)
            }
        };
    }
    let Some(ceiling) = ceiling else {
        return refusal_with_stage_timings(
            request_time_refusal(crate::pull::selection::PacketReductionRequestError::H8(
                crate::pull::selection::RequestTimeH8Error::Missing,
            )),
            &stage_timings,
        );
    };
    let loaded_context = current_loaded_context(&value, &session);
    let result = (|| -> Result<Value, NativeRouteError> {
        check_pull_live(deadline, &inherited_cancellation)?;
        let stage_started = Instant::now();
        let release_generation = RuntimeReleaseSource::generation()?;
        let mut request = native_request_with_h8(
            task,
            &root,
            max_tokens,
            deadline_ms,
            release_generation,
            FederationCaller {
                client: &client,
                session: &session,
                anchors,
                scope_grant_id: scope_grant_id.clone(),
            },
            H8Extras {
                sufficiency_contract,
                ceiling: &ceiling,
            },
        );
        if let Some(descriptor) = authorized_cortex_scope.clone() {
            request
                .extensions
                .insert("cortexScopeDescriptor".to_owned(), descriptor);
        }
        request
            .extensions
            .insert("taskId".to_owned(), Value::String(task_id.clone()));
        if let Some(request_id) = value
            .get("requestId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            request.request_id = request_id.to_owned();
        }
        if let Some(generation) = value
            .get("generation")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            request.extensions.insert(
                "hostGeneration".to_owned(),
                Value::String(generation.to_owned()),
            );
        }
        if let Some(capabilities) = value.get("consumerCapabilities").cloned() {
            request
                .extensions
                .insert("consumerCapabilities".to_owned(), capabilities);
        }
        mark_stage_timing(&mut stage_timings, "request_setup", stage_started);
        if let Some(requirement_facts) = value.get("requirementFacts").cloned() {
            request
                .extensions
                .insert("requirementFacts".to_owned(), requirement_facts);
        }
        if let Some(temporal_query) = temporal_query.clone() {
            request.extensions.insert(
                "cortexTemporalQuery".to_owned(),
                serde_json::to_value(temporal_query)
                    .map_err(|error| format!("serialize cortexTemporalQuery: {error}"))?,
            );
        }
        let stage_started = Instant::now();
        let admitted_grant = admitted_publication_grant_until(&request, Some(deadline))?;
        mark_stage_timing(&mut stage_timings, "grant_admission", stage_started);
        let stage_started = Instant::now();
        let bindings = match resident {
            Some(store) => federation_sources::NativeSourceBindings::with_store_and_deadline(
                &root,
                scope_grant_id.as_deref(),
                store.clone(),
                Some(deadline),
            ),
            None => federation_sources::NativeSourceBindings::with_store_and_deadline(
                &root,
                scope_grant_id.as_deref(),
                crate::service::open_installed_store()?,
                Some(deadline),
            ),
        }?;
        mark_stage_timing(&mut stage_timings, "bindings", stage_started);
        let stage_started = Instant::now();
        let native = native_federation::NativeFederation::new(bindings)?;
        let response = native_federation::run_on_runtime(
            shared_runtime,
            native.federate_until(&request, inherited_cancellation.clone(), deadline),
        )?;
        mark_stage_timing(&mut stage_timings, "native_federation", stage_started);
        let stage_started = Instant::now();
        check_pull_live(deadline, &inherited_cancellation)?;
        let native_metrics = native.metrics_snapshot();
        let freshness = native
            .freshness_snapshot()
            .ok_or_else(|| "native freshness verdict unavailable".to_owned())?;
        let ccs = native_response_to_ccs(&response, &request, &freshness);
        let provisional_coverage = ccs.get("requirementEvidenceMap").cloned();
        let native_receipts = collect_native_receipts(&response);
        let mut payload = envelope_from_ccs(
            &serde_json::to_string(&ccs).map_err(|error| error.to_string())?,
            EnvelopeInput {
                max_tokens,
                packet_char_budget_override: value
                    .get("packetCharBudget")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                packet_char_budget_model: value
                    .get("packetCharBudgetModel")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                accepted_receipt_versions: vec![2],
                scope_grant_present: scope_grant_id.is_some(),
                consumer_resolvers: negotiated_consumer_resolvers(&value),
                scope_grant_fence: post_fusion_publication_fence_until(
                    &admitted_grant,
                    Some(deadline),
                )?,
                gateway_process_ms: started.elapsed().as_secs_f64() * 1000.0,
            },
        )?;
        mark_stage_timing(&mut stage_timings, "envelope", stage_started);
        let mut packet = payload
            .get("packet")
            .cloned()
            .ok_or_else(|| "federation envelope omitted packet".to_owned())
            .and_then(|packet| {
                serde_json::from_value::<rightkit_memory_core::planner::ContextPacketV1>(packet)
                    .map_err(|error| format!("federation packet is invalid: {error}"))
            })?;
        if packet.blocks.is_empty() {
            let candidate_count = ccs
                .get("candidates")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let mut reasons = response
                .omissions
                .iter()
                .map(|omission| {
                    let id = omission
                        .candidate_id
                        .clone()
                        .unwrap_or_else(|| omission.provider.as_str().to_owned());
                    let reason = omission.reason.as_str();
                    match (omission.detail_id.as_deref(), omission.stage.as_deref()) {
                        (Some(detail), Some(stage)) => format!("{id}:{reason}({detail}@{stage})"),
                        (Some(detail), None) => format!("{id}:{reason}({detail})"),
                        (None, Some(stage)) => format!("{id}:{reason}(@{stage})"),
                        (None, None) => format!("{id}:{reason}"),
                    }
                })
                .collect::<Vec<_>>();
            let total = reasons.len();
            reasons.truncate(16);
            let packet_omissions = payload
                .get("packet")
                .and_then(|packet| packet.get("omissions"))
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let fields = payload
                .as_object_mut()
                .ok_or_else(|| "federation envelope is not an object".to_owned())?;
            fields.insert(
                "status".to_owned(),
                Value::String("insufficient_confidence".to_owned()),
            );
            fields.insert("transport".to_owned(), Value::String("native".to_owned()));
            fields.insert(
                "federationMetrics".to_owned(),
                serde_json::json!(native_metrics),
            );
            fields.insert(
                "gatewayStageTimingsMs".to_owned(),
                Value::Object(stage_timings.clone()),
            );
            fields.insert("emptyEvidenceSummary".to_owned(), serde_json::json!({
                "candidateCount": candidate_count, "omissions": reasons, "elided": total.saturating_sub(16),
            }));
            fields.insert(
                "budgetReduction".to_owned(),
                serde_json::json!({
                    "misleadingFragmentRetained": false,
                    "omissionReasons": packet_omissions,
                    "droppedCandidateCount": candidate_count,
                }),
            );
            merge_native_receipts(fields, native_receipts);
            let selected_packet = fields.get("packet").cloned().unwrap_or(Value::Null);
            crate::pull::packet_selection::finalize_receipts(fields, &selected_packet);
            let final_map = fields.get("requirementEvidenceMap").cloned();
            let final_packet = fields.get("packet").cloned();
            merge_bm10_accounting(
                fields,
                provisional_coverage.as_ref(),
                final_map.as_ref(),
                final_packet.as_ref(),
            );
            insert_budget_mode_fields(
                fields,
                PullBudgetMode::HostFit,
                declared_mode,
                response_budget,
                response_budget_provenance,
                Some(&ceiling),
            );
            check_pull_live(deadline, &inherited_cancellation)?;
            return Ok(payload);
        }
        let placement_receipt = crate::pull::placement::place(&mut packet);
        payload["packet"] = serde_json::to_value(&packet)
            .map_err(|error| format!("serialize placed packet: {error}"))?;
        payload["placementReceipt"] = serde_json::to_value(&placement_receipt)
            .map_err(|error| format!("serialize placement receipt: {error}"))?;
        let repository_id = rightkit_context_federation::root::canonical_repository_id(&root);
        let explicit_refresh = value
            .get("refresh")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let suppression_catalog = loaded_context
            .as_ref()
            .map(|_| publication_catalog())
            .transpose()?;
        let suppression_receipts = match (loaded_context.as_ref(), suppression_catalog.as_ref()) {
            (Some(loaded), Some(catalog)) => crate::pull::delivery_state::suppress_packet(
                &mut packet,
                catalog,
                &repository_id,
                &session,
                loaded,
                explicit_refresh,
            ),
            _ => Vec::new(),
        };
        if !suppression_receipts.is_empty() {
            payload["packet"] = serde_json::to_value(&packet)
                .map_err(|error| format!("serialize suppressed packet: {error}"))?;
            payload["suppressionReceipts"] = serde_json::to_value(&suppression_receipts)
                .map_err(|error| format!("serialize suppression receipts: {error}"))?;
        }
        if packet.blocks.is_empty() && !suppression_receipts.is_empty() {
            let packet_omissions = payload
                .get("packet")
                .and_then(|packet| packet.get("omissions"))
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let packet_budget = payload
                .get("packet")
                .and_then(|packet| packet.get("budget"))
                .cloned()
                .unwrap_or(Value::Null);
            let fields = payload
                .as_object_mut()
                .ok_or_else(|| "federation envelope is not an object".to_owned())?;
            fields.insert(
                "status".to_owned(),
                Value::String("unchanged_context".to_owned()),
            );
            fields.insert("transport".to_owned(), Value::String("native".to_owned()));
            fields.insert(
                "federationMetrics".to_owned(),
                serde_json::json!(native_metrics),
            );
            fields.insert(
                "gatewayStageTimingsMs".to_owned(),
                Value::Object(stage_timings.clone()),
            );
            fields.insert(
                "finalAdmission".to_owned(),
                serde_json::json!({
                    "status": "insufficient",
                    "candidateCount": 0,
                    "omissions": packet_omissions.clone(),
                    "budget": packet_budget,
                }),
            );
            fields.insert(
                "budgetReduction".to_owned(),
                serde_json::json!({
                    "misleadingFragmentRetained": false,
                    "omissionReasons": packet_omissions,
                    "droppedCandidateCount": 0,
                }),
            );
            merge_native_receipts(fields, native_receipts);
            let selected_packet = fields.get("packet").cloned().unwrap_or(Value::Null);
            crate::pull::packet_selection::finalize_receipts(fields, &selected_packet);
            let final_map = fields.get("requirementEvidenceMap").cloned();
            let final_packet = fields.get("packet").cloned();
            merge_bm10_accounting(
                fields,
                provisional_coverage.as_ref(),
                final_map.as_ref(),
                final_packet.as_ref(),
            );
            insert_budget_mode_fields(
                fields,
                PullBudgetMode::HostFit,
                declared_mode,
                response_budget,
                response_budget_provenance,
                Some(&ceiling),
            );
            check_pull_live(deadline, &inherited_cancellation)?;
            return Ok(payload);
        }
        let push_policy = push_policy_for_request(&value, task);
        let recovery_store = crate::pull::recovery::RecoveryStore::configured();
        let recovery_scope = crate::pull::recovery::RecoveryScope::new(&root, &session).ok();
        let recovery = recovery_scope.as_ref().and_then(|scope| {
            value
                .get("pushResolverToken")
                .and_then(Value::as_str)
                .map(|token| crate::pull::selection::RecoveryContext {
                    store: &recovery_store,
                    scope,
                    resolver_token: token,
                })
        });
        check_pull_live(deadline, &inherited_cancellation)?;
        let stage_started = Instant::now();
        let selection = crate::pull::selection::select_packet_for_h8_with_recovery(
            &packet,
            &ceiling,
            &push_policy,
            recovery.as_ref(),
        )
        .map_err(NativeRouteError::RequestTime)?;
        mark_stage_timing(&mut stage_timings, "reduction_selection", stage_started);
        let selected_content = selection.selected_representation.content.clone();
        let previous_packet = loaded_context
            .as_ref()
            .zip(suppression_catalog.as_ref())
            .and_then(|(loaded, catalog)| {
                crate::pull::delivery_state::previous_packet(
                    catalog,
                    &repository_id,
                    &session,
                    loaded,
                )
            });
        let cache_prefix_diagnostic =
            crate::cache_prefix::diagnose_cache_prefix(&selected_content, previous_packet.as_ref());
        let fields = payload
            .as_object_mut()
            .ok_or_else(|| "federation envelope is not an object".to_owned())?;
        fields.insert("packet".to_owned(), selected_content.clone());
        fields.insert("transport".to_owned(), Value::String("native".to_owned()));
        fields.insert(
            "federationMetrics".to_owned(),
            serde_json::json!(native_metrics),
        );
        fields.insert(
            "gatewayStageTimingsMs".to_owned(),
            Value::Object(stage_timings.clone()),
        );
        merge_native_receipts(fields, native_receipts);
        crate::pull::packet_selection::finalize_receipts(fields, &selected_content);
        fields.insert(
            "packetReduction".to_owned(),
            serde_json::to_value(&selection)
                .map_err(|error| format!("serialize packet reduction selection: {error}"))?,
        );
        insert_budget_mode_fields(
            fields,
            PullBudgetMode::HostFit,
            declared_mode,
            response_budget,
            response_budget_provenance,
            Some(&ceiling),
        );
        attach_compaction_federation_decision(
            fields,
            &value,
            &session,
            &repository_id,
            &selection,
        )?;
        fields.insert(
            "cachePrefixDiagnostic".to_owned(),
            serde_json::to_value(cache_prefix_diagnostic)
                .map_err(|error| format!("serialize cache prefix diagnostic: {error}"))?,
        );
        let packet_blocks = selected_content
            .get("blocks")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let packet_omissions = selected_content
            .get("omissions")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        fields.insert(
            "finalAdmission".to_owned(),
            serde_json::json!({
                "status": if packet_blocks == 0 { "insufficient" } else if packet_omissions.as_array().is_some_and(Vec::is_empty) { "admitted" } else { "degraded" },
                "candidateCount": packet_blocks,
                "omissions": packet_omissions.clone(),
                "budget": selected_content.get("budget").cloned().unwrap_or(Value::Null),
                "budgetReduction": value.get("packetCharBudget").and_then(Value::as_u64).map(|requested| requested as usize).map(|requested| serde_json::json!({
                    "requested": requested,
                    "applied": true,
                    "droppedCandidateCount": selected_content.get("omissions").and_then(Value::as_array).map_or(0, Vec::len),
                    "reason": "packet_budget",
                })).unwrap_or(Value::Null),
            }),
        );
        fields.insert(
            "budgetReduction".to_owned(),
            serde_json::json!({
                "misleadingFragmentRetained": false,
                "omissionReasons": packet_omissions,
                "droppedCandidateCount": selected_content.get("omissions").and_then(Value::as_array).map_or(0, Vec::len),
            }),
        );
        check_pull_live(deadline, &inherited_cancellation)?;
        let final_fence = fence_packet_emission(post_fusion_publication_fence_until(
            &admitted_grant,
            Some(deadline),
        )?)
        .map_err(NativeRouteError::PolicyChanged)?;
        let provisional_coverage = fields.get("requirementEvidenceMap").cloned();
        fields.insert(
            "requirementEvidenceMap".to_owned(),
            final_requirement_evidence_map(
                provisional_coverage.clone(),
                &selected_content,
                final_fence.as_ref(),
            ),
        );
        let final_coverage = fields.get("requirementEvidenceMap").cloned();
        let selected_packet = fields.get("packet").cloned();
        merge_bm10_accounting(
            fields,
            provisional_coverage.as_ref(),
            final_coverage.as_ref(),
            selected_packet.as_ref(),
        );
        if let Some(context_epoch) = host_context_epoch(&value, loaded_context.as_ref()) {
            let representation_digest = sha256_digest(&selected_content)?;
            let packet_digest = sha256_digest(&selected_content)?;
            let catalog = publication_catalog()?;
            let handle = RepresentationHandleV1 {
                schema_version: rightkit_context_protocol::HOST_OBSERVATION_SCHEMA_VERSION,
                handle: crate::store::opaque_correlation_token(
                    &format!(
                        "{}:{}:{}",
                        request.trace_id, context_epoch, representation_digest
                    ),
                    "representation-handle",
                ),
                class: match selection.selected_representation.id.as_str() {
                    "native" => RepresentationClassV1::Native,
                    "full" | "rendered_full" => RepresentationClassV1::RenderedFull,
                    "excerpt" | "floor" | "rendered_excerpt" => {
                        RepresentationClassV1::RenderedExcerpt
                    }
                    "resolver" | "resolver_backed" => RepresentationClassV1::ResolverBacked,
                    "metadata" | "metadata_only" => RepresentationClassV1::MetadataOnly,
                    _ => {
                        return Err(format!(
                            "unknown Membrane representation class: {}",
                            selection.selected_representation.id
                        )
                        .into());
                    }
                },
                installation_id: catalog.startup_report().catalog_installation_id.clone(),
                context_epoch,
                source_ref: format!("packet://{}", request.trace_id),
                source_digest: representation_digest.clone(),
            };
            handle.validate().map_err(|error| error.to_string())?;
            let publication_id = crate::store::opaque_correlation_token(
                &format!(
                    "{}:{}:{}:{}:{}",
                    request.request_id,
                    request.trace_id,
                    session,
                    representation_digest,
                    packet_digest,
                ),
                "pull-publication",
            );
            let publication = crate::catalog::PendingPullPublicationV1 {
                repository_id: repository_id.clone(),
                request_id: request.request_id.clone(),
                trace_id: request.trace_id.clone(),
                task_id: task_id.clone(),
                session_id: session.clone(),
                context_epoch,
                publication_id: publication_id.clone(),
                representation_identity: serde_json::to_string(&handle)
                    .map_err(|error| format!("serialize representation handle: {error}"))?,
                source_ref: format!("packet://{}", request.trace_id),
                representation_digest,
                packet_digest,
            };
            crate::catalog::record_pending_pull_publication_with_control(
                &catalog,
                &publication,
                &crate::serve::PushRequestControl {
                    deadline,
                    cancellation: inherited_cancellation.clone(),
                },
            )
            .map_err(|error| format!("persist final pending Pull publication: {error}"))?;
            fields.insert(
                "pullPublication".to_owned(),
                serde_json::json!({"schemaVersion": 1, "publicationId": publication_id}),
            );
            fields.insert(
                "representationHandle".to_owned(),
                serde_json::to_value(&handle)
                    .map_err(|error| format!("serialize representation handle: {error}"))?,
            );
            check_pull_live(deadline, &inherited_cancellation)?;
            crate::pull::delivery_state::record_selected_packet(&selected_content, publication);
        }
        check_pull_live(deadline, &inherited_cancellation)?;
        Ok(payload)
    })();
    match result {
        Ok(payload) => serde_json::to_string(&payload)
            .map(|body| (200, body))
            .unwrap_or_else(|_| {
                (
                    500,
                    "{\"error\":\"federation envelope serialization failed\"}".to_owned(),
                )
            }),
        Err(NativeRouteError::RequestTime(error)) => {
            refusal_with_stage_timings(request_time_refusal(error), &stage_timings)
        }
        Err(NativeRouteError::PolicyChanged(reason)) => refusal_with_stage_timings(
            (
                409,
                serde_json::json!({
                    "error": "policy_changed",
                    "kind": "publication_fence",
                    "reason": reason,
                })
                .to_string(),
            ),
            &stage_timings,
        ),
        Err(NativeRouteError::Internal(error)) => {
            if error.to_ascii_lowercase().contains("deadline") {
                refusal_with_stage_timings(
                    federation_timeout_refusal(error, started.elapsed().as_millis() as u64),
                    &stage_timings,
                )
            } else {
                refusal_with_stage_timings(
                    (502, serde_json::json!({"error": error}).to_string()),
                    &stage_timings,
                )
            }
        }
    }
}

pub(super) fn publication_grant_observation(
    grant: &crate::catalog::ScopeGrant,
) -> PublicationGrantObservation {
    let policy_epoch = serde_json::json!({
        "issuer": &grant.issuer,
        "client": &grant.client,
        "repositoryIds": &grant.repository_ids,
        "permittedEdgeTypes": &grant.permitted_edge_types,
        "taskId": &grant.task_id,
        "sessionId": &grant.session_id,
        "nonce": &grant.nonce,
        "manifestDigest": &grant.manifest_digest,
    })
    .to_string();
    PublicationGrantObservation {
        grant_id: grant.id.clone(),
        policy_epoch,
        revoked: !grant.permits(),
    }
}

/// Compare the admission snapshot with the grant owner's fresh post-fusion
/// observation. This is the producer of the typed publication verdict; the
/// caller cannot supply or override it.
pub fn publication_fence_for_observations(
    admitted: Option<&PublicationGrantObservation>,
    current: Option<&PublicationGrantObservation>,
) -> Result<Option<PublicationFenceV1>, String> {
    let Some(admitted) = admitted else {
        return Ok(None);
    };
    let Some(current) = current else {
        return Ok(Some(PublicationFenceV1::policy_changed(
            PublicationFenceChangeV1::GrantIdentity,
        )));
    };
    if current.grant_id != admitted.grant_id {
        return Ok(Some(PublicationFenceV1::policy_changed(
            PublicationFenceChangeV1::GrantIdentity,
        )));
    }
    if current.policy_epoch != admitted.policy_epoch {
        return Ok(Some(PublicationFenceV1::policy_changed(
            PublicationFenceChangeV1::PolicyEpoch,
        )));
    }
    if current.revoked != admitted.revoked || current.revoked {
        return Ok(Some(PublicationFenceV1::policy_changed(
            PublicationFenceChangeV1::Revocation,
        )));
    }
    Ok(Some(PublicationFenceV1::held()))
}

pub(super) fn publication_catalog() -> Result<crate::catalog::ContextCatalog, String> {
    let path = crate::catalog::default_catalog_path()
        .map_err(|error| format!("resolve context catalog for publication fence: {error}"))?;
    crate::catalog::ContextCatalog::open(path)
        .map_err(|error| format!("open context catalog for publication fence: {error}"))
}

pub(super) fn publication_grant_lookup(
    id: &str,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> Result<Option<crate::catalog::ScopeGrant>, String> {
    if let Some(deadline) = deadline {
        let path = crate::catalog::default_catalog_path().map_err(|error| error.to_string())?;
        crate::catalog::lookup_grant_until(&path, id, deadline)
    } else {
        crate::catalog::lookup_grant(&publication_catalog()?, id).map_err(|error| error.to_string())
    }
}

pub(super) fn admitted_publication_grant_until(
    request: &rightkit_context_protocol::FederationRequestV1,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> Result<Option<PublicationGrantObservation>, String> {
    let Some(grant_id) = request.scope_grant_id.as_deref() else {
        return Ok(None);
    };
    let grant = publication_grant_lookup(grant_id, deadline)
        .map_err(|error| format!("publication fence grant lookup failed: {error}"))?
        .ok_or_else(|| "publication fence grant missing: scope_grant_missing".to_owned())?;
    if !grant.permits() {
        return Err(format!(
            "publication fence grant admission refused: scope_grant_inactive:{}",
            grant.status.as_str()
        ));
    }
    Ok(Some(publication_grant_observation(&grant)))
}
