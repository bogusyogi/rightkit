use super::*;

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

pub(super) fn post_fusion_publication_fence_until(
    admitted: &Option<PublicationGrantObservation>,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> Result<Option<PublicationFenceV1>, String> {
    let Some(admitted) = admitted.as_ref() else {
        return publication_fence_for_observations(None, None);
    };
    let current = publication_grant_lookup(&admitted.grant_id, deadline)
        .map_err(|error| format!("post-fusion publication grant lookup failed: {error}"))?
        .map(|grant| publication_grant_observation(&grant));
    publication_fence_for_observations(Some(admitted), current.as_ref())
}

/// Author a corrective-retrieval contract only from an explicit structured
/// planner field. Task text is deliberately never inspected: absent planner
/// requirements preserve the existing `not_evaluated` behavior. An already
/// authored `sufficiencyContract` remains verbatim on the transport.
pub(super) fn planner_authored_sufficiency_contract(body: &Value) -> Option<Value> {
    if let Some(contract) = body.get("sufficiencyContract") {
        return Some(contract.clone());
    }
    let requirements = body.get("plannerRequirements")?.clone();
    Some(serde_json::json!({
        "schemaVersion": 1,
        "policy": "membrane-sufficiency-v1",
        "requirements": requirements,
        "maxCorrectiveStages": body
            .get("maxCorrectiveStages")
            .and_then(Value::as_u64)
            .unwrap_or(1),
    }))
}

/// Select control vs query-aware `reduced_1` Push from the same `/federate`
/// request body the planner already sent. Control remains the default arm:
/// query-aware is reachable only when the request explicitly opts in via
/// `pushPolicy: "queryAware"`, carrying the request's own `task` as the
/// query-admitted metadata. Membrane never derives this from task prose on
/// its own — the opt-in is an explicit planner signal, not an inference.
pub(super) fn push_policy_for_request(body: &Value, task: &str) -> crate::pull::prep::PushPolicy {
    let opts_into_query_aware = body
        .get("pushPolicy")
        .and_then(Value::as_str)
        .is_some_and(|policy| policy.eq_ignore_ascii_case("queryAware"));
    if opts_into_query_aware && !task.trim().is_empty() {
        // A mode request is not admission/freshness proof. Until the owner
        // supplies a receipt-bound policy, this is a terminal exact refusal.
        crate::pull::prep::PushPolicy::query_aware(task.to_owned(), false, false)
    } else {
        crate::pull::prep::PushPolicy::Control
    }
}

/// H9 is a host observation, never a client retention assertion.  Pull can
/// bind a pending publication to an epoch only when that observation is exact
/// for this session; otherwise later delivery stays eligible by construction.
pub(super) fn current_loaded_context(
    body: &Value,
    session: &str,
) -> Option<LoadedContextIdentitiesV1> {
    let loaded = serde_json::from_value::<LoadedContextIdentitiesV1>(
        body.get("loadedContextIdentities")?.clone(),
    )
    .ok()?;
    (loaded.validate().is_ok()
        && loaded.session_id == session
        && matches!(
            loaded.compaction_generation.coverage,
            ObservationCoverageV1::Complete
        ))
    .then_some(loaded)
}

pub(super) fn current_context_epoch(loaded: &LoadedContextIdentitiesV1) -> Option<u64> {
    loaded.compaction_generation.value
}

/// The first delivery may have no prior complete H9 snapshot. Accept only a
/// host-supplied epoch from the request in that case; never synthesize zero or
/// infer an epoch from Membrane state.
pub(super) fn host_context_epoch(
    body: &Value,
    loaded: Option<&LoadedContextIdentitiesV1>,
) -> Option<u64> {
    loaded
        .and_then(current_context_epoch)
        .or_else(|| body.get("contextEpoch").and_then(Value::as_u64))
}

pub(super) fn sha256_digest(value: &Value) -> Result<String, String> {
    let canonical = serde_json::to_string(value)
        .map_err(|error| format!("serialize final Pull representation for digest: {error}"))?;
    Ok(format!(
        "sha256:{}",
        rightkit_adapt::canonical::sha256_hex(canonical.as_bytes())
    ))
}

/// Recompute Pull's existing requirement journeys from final selected bytes.
/// Admission is not delivery: any candidate absent from this representation is
/// a dropped, non-emitted journey, so its required dimension stays unsatisfied.
pub(super) fn final_requirement_evidence_map(
    provisional: Option<Value>,
    selected: &Value,
    fence: Option<&PublicationFenceV1>,
) -> Value {
    let Some(provisional) = provisional else {
        return Value::Null;
    };
    let Ok(mut coverage) = serde_json::from_value::<
        rightkit_context_federation::RequirementEvidenceMapV1,
    >(provisional) else {
        return Value::Null;
    };
    let fence_held =
        fence.is_none_or(|fence| matches!(fence.status, PublicationFenceStatusV1::Held));
    let blocks = selected
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for journey in &mut coverage.journeys {
        let selected_block = blocks.iter().find(|block| {
            block.get("id").and_then(Value::as_str) == Some(journey.evidence_id.as_str())
                && block.get("sourceHash").and_then(Value::as_str)
                    == Some(journey.source_hash.as_str())
        });
        journey.represented = selected_block.is_some();
        journey.fenced = journey.represented && fence_held;
        journey.emitted = journey.fenced;
        journey.retained = false;
        journey.dropped = !journey.emitted;
        if let Some(block) = selected_block {
            journey.representation_digest = sha256_digest(block).unwrap_or_default();
            journey.target_ref = block
                .get("sourceRef")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if !matches!(
                journey.state,
                rightkit_context_federation::requirements::CandidateJourneyStateV1::Stale
            ) {
                journey.state =
                    rightkit_context_federation::requirements::CandidateJourneyStateV1::DiscoveredAccepted;
            }
        } else if matches!(
            journey.state,
            rightkit_context_federation::requirements::CandidateJourneyStateV1::DiscoveredAccepted
        ) {
            let rejection = selected
                .get("omissions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|omission| {
                    omission.get("id").and_then(Value::as_str) == Some(journey.evidence_id.as_str())
                })
                .and_then(|omission| omission.get("reason"))
                .and_then(Value::as_str)
                .is_some_and(|reason| reason != "budget_exhausted");
            journey.state = if rejection {
                rightkit_context_federation::requirements::CandidateJourneyStateV1::DiscoveredRejected
            } else {
                rightkit_context_federation::requirements::CandidateJourneyStateV1::DiscoveredBudgetDropped
            };
        }
    }
    let satisfied_dimensions = coverage
        .journeys
        .iter()
        .filter(|journey| {
            journey.acquired
                && journey.eligible
                && journey.admitted
                && journey.represented
                && journey.fenced
                && journey.emitted
                && !journey.dropped
        })
        .map(|journey| journey.dimension.clone())
        .collect::<Vec<_>>();
    coverage
        .unsatisfied
        .retain(|dimension| !satisfied_dimensions.contains(dimension));
    serde_json::to_value(coverage).unwrap_or(Value::Null)
}

pub(super) fn request_time_refusal(
    error: crate::pull::selection::PacketReductionRequestError,
) -> (u16, String) {
    (
        400,
        serde_json::json!({
            "error": "request_time_selection_refused",
            "kind": error.kind(),
            "reason": error.to_string(),
        })
        .to_string(),
    )
}

pub(super) fn federation_timeout_refusal(error: String, elapsed_ms: u64) -> (u16, String) {
    let omission = serde_json::json!({
        "id": "federation:timeout",
        "layer": Value::Null,
        "reason": "provider_timeout",
        "detailId": error,
        "stage": "federation",
    });
    (
        504,
        serde_json::json!({
            // Hosts surface `error`; without it a timeout reads as an opaque rejection (T-11).
            "error": format!("federation deadline exceeded after {elapsed_ms} ms"),
            "kind": "provider_timeout",
            "transport": "native",
            "sourceResponse": {
                "schemaVersion": 1,
                "provider": "federation",
                "complete": false,
                "warnings": [{"code": "provider_timeout", "detailId": "deadline_exceeded"}],
                "value": {"candidates": [], "omissions": [omission.clone()]},
            },
            "finalAdmission": {
                "status": "blocked",
                "candidateCount": 0,
                "omissions": [omission.clone()],
            },
            "packet": {
                "schemaVersion": 1,
                "blocks": [],
                "omissions": [omission],
            },
            "providerDiagnostics": [{
                "provider": "federation",
                "status": "timeout",
                "generation": "unknown",
                "freshness": "unknown",
                "elapsedMs": elapsed_ms,
                "cancellation": false,
                "errors": ["provider_timeout"],
                "fallback": "none",
                "candidateCount": 0,
            }],
        })
        .to_string(),
    )
}

pub(super) fn negotiated_consumer_resolvers(body: &Value) -> Vec<String> {
    // Intersection, not caller assertion: only resolver surfaces owned by this
    // runtime can be negotiated into Pull representation eligibility.  Today
    // Source & canonical-memory readers are runtime-owned resolver surfaces.
    const SUPPORTED: &[&str] = &["membrane_source_read", "membrane_memory_read"];
    let mut resolvers = body
        .pointer("/consumerCapabilities/resolvers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|value| SUPPORTED.contains(value))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    resolvers.sort();
    resolvers.dedup();
    resolvers
}

pub(super) fn collect_native_receipts(
    response: &rightkit_context_protocol::FederationResponseV1,
) -> Value {
    let mut receipts = serde_json::Map::new();
    for key in [
        "fusionReceipt",
        "correctiveRetrieval",
        "publicationFence",
        "insufficientConfidence",
        "requirementEvidenceMap",
    ] {
        if let Some(value) = response.extensions.get(key) {
            receipts.insert(key.to_owned(), value.clone());
        }
    }
    Value::Object(receipts)
}

pub(super) fn merge_native_receipts(fields: &mut serde_json::Map<String, Value>, receipts: Value) {
    if let Value::Object(receipts) = receipts {
        for (key, value) in receipts {
            fields.insert(key, value);
        }
    }
}

/// Emit BM10 accounting from the native requirement map and final selected
/// packet. Expected evidence is captured before representation selection;
/// conversion/omission rows are derived from final journey flags and packet
/// identity, while host/model use remains explicitly unobserved.
pub(super) fn merge_bm10_accounting(
    fields: &mut serde_json::Map<String, Value>,
    provisional: Option<&Value>,
    final_map: Option<&Value>,
    packet: Option<&Value>,
) {
    let Some(provisional) = provisional else {
        return;
    };
    let Some(final_map) = final_map else {
        return;
    };
    let Some(expected_journeys) = provisional.get("journeys").and_then(Value::as_array) else {
        return;
    };
    let Some(journeys) = final_map.get("journeys").and_then(Value::as_array) else {
        return;
    };
    let blocks = packet
        .and_then(|value| value.get("blocks"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let expected_evidence = expected_journeys
        .iter()
        .filter_map(|journey| {
            journey
                .get("evidenceId")
                .and_then(Value::as_str)
                .map(|evidence_id| serde_json::json!({"evidenceId": evidence_id, "required": true}))
        })
        .collect::<Vec<_>>();
    let mut conversion_receipts = Vec::new();
    let mut omission_receipts = Vec::new();
    let mut delivery_attribution = Vec::new();
    for journey in journeys {
        let Some(evidence_id) = journey.get("evidenceId").and_then(Value::as_str) else {
            continue;
        };
        let state = journey
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("UNKNOWN");
        let represented = journey
            .get("represented")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let emitted = journey
            .get("emitted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if represented {
            let digest = journey
                .get("representationDigest")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            conversion_receipts.push(serde_json::json!({"receiptId": format!("pull-convert-{evidence_id}"), "evidenceId": evidence_id, "reason": "represented", "representationDigest": digest}));
        } else {
            omission_receipts.push(serde_json::json!({"receiptId": format!("pull-omit-{evidence_id}"), "evidenceId": evidence_id, "reason": state.to_ascii_lowercase()}));
        }
        let host_included = emitted
            && blocks
                .iter()
                .any(|block| block.get("id").and_then(Value::as_str) == Some(evidence_id));
        delivery_attribution.push(serde_json::json!({"evidenceId": evidence_id, "emitted": emitted, "hostIncluded": host_included, "modelUsed": false, "helped": false}));
    }
    fields.insert(
        "expectedEvidence".to_owned(),
        Value::Array(expected_evidence),
    );
    fields.insert(
        "conversionReceipts".to_owned(),
        Value::Array(conversion_receipts),
    );
    fields.insert(
        "omissionReceipts".to_owned(),
        Value::Array(omission_receipts),
    );
    fields.insert(
        "deliveryAttribution".to_owned(),
        Value::Array(delivery_attribution),
    );
}

pub(super) fn native_request(
    task: &str,
    root: &Path,
    max_tokens: usize,
    deadline_ms: u64,
    release_generation: String,
    caller: FederationCaller<'_>,
    sufficiency_contract: Option<Value>,
) -> rightkit_context_protocol::FederationRequestV1 {
    let FederationCaller {
        client,
        session,
        anchors,
        scope_grant_id,
    } = caller;
    let repository_root = root.to_string_lossy().into_owned();
    let request_id = crate::store::opaque_correlation_token(task, "federation");
    let mut extensions = std::collections::BTreeMap::from([
        (
            "repositoryId".to_owned(),
            serde_json::json!(rightkit_context_federation::root::canonical_repository_id(
                root
            )),
        ),
        (
            "worktreeRoot".to_owned(),
            serde_json::json!(repository_root),
        ),
    ]);
    if let Some(contract) = sufficiency_contract {
        extensions.insert("sufficiencyContract".to_owned(), contract);
    }
    rightkit_context_protocol::FederationRequestV1 {
        schema_version: rightkit_context_protocol::FEDERATION_REQUEST_SCHEMA_VERSION,
        request_id,
        trace_id: new_trace_id(),
        task: task.to_owned(),
        repository_root: repository_root.clone(),
        client: client.to_owned(),
        session_id: session.to_owned(),
        deadline_ms,
        max_tokens: max_tokens.min(u32::MAX as usize) as u32,
        anchors,
        scope_grant_id,
        manifest_digest: None,
        release_generation: Some(release_generation),
        blueprint_generation: None,
        skills_generation: None,
        extensions,
    }
}

pub(super) fn native_request_with_h8(
    task: &str,
    root: &Path,
    max_tokens: usize,
    deadline_ms: u64,
    release_generation: String,
    caller: FederationCaller<'_>,
    h8: H8Extras<'_>,
) -> rightkit_context_protocol::FederationRequestV1 {
    let H8Extras {
        sufficiency_contract,
        ceiling,
    } = h8;
    let FederationCaller {
        client,
        session,
        anchors,
        scope_grant_id,
    } = caller;
    let mut request = native_request(
        task,
        root,
        max_tokens,
        deadline_ms,
        release_generation,
        FederationCaller {
            client,
            session,
            anchors,
            scope_grant_id,
        },
        sufficiency_contract,
    );
    if let Ok(ceiling) = serde_json::to_value(ceiling) {
        request
            .extensions
            .insert("remainingContextCeiling".to_owned(), ceiling);
    }
    request
}

pub(super) fn blueprint_answer_label(root: &Path, stale: bool) -> Value {
    let mut label = crate::freshness::read_blueprint_status_resident(root, None)
        .ok()
        .and_then(|status| status.pointer("/result/answerLabel").cloned())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({"freshness": {"state": "unknown"}}));
    let fresh = label.pointer("/freshness/state").and_then(Value::as_str) == Some("fresh");
    if stale && fresh {
        if let Some(object) = label.as_object_mut() {
            object.insert(
                "freshness".to_owned(),
                serde_json::json!({"state": "stale", "reason": "pull_freshness_stale"}),
            );
        }
    }
    label
}

pub fn native_response_to_ccs(
    response: &rightkit_context_protocol::FederationResponseV1,
    request: &rightkit_context_protocol::FederationRequestV1,
    freshness: &rightkit_context_protocol::FreshnessSnapshotV1,
) -> Value {
    let mut candidates =
        serde_json::to_value(&response.candidates).unwrap_or_else(|_| Value::Array(Vec::new()));
    if freshness.stale {
        mark_stale_blueprint_candidates(&mut candidates);
    }
    let mut source_resolutions = std::collections::BTreeMap::new();
    let mut atomic_evidence_paths = Vec::new();
    let source_generation = response
        .providers
        .iter()
        .find(|provider| provider.provider == rightkit_context_protocol::ProviderId::Blueprint)
        .and_then(|provider| provider.generation.clone())
        .or_else(|| freshness.generation.clone())
        .or_else(|| request.release_generation.clone());
    for provider in &response.providers {
        if let Some(items) = provider
            .extensions
            .get("sourceResolutions")
            .and_then(Value::as_array)
        {
            for item in items {
                if let Some(id) = item.get("candidateId").and_then(Value::as_str) {
                    source_resolutions.insert(id.to_owned(), item.clone());
                }
            }
        }
        if let Some(items) = provider
            .extensions
            .get("atomicEvidencePaths")
            .and_then(Value::as_array)
        {
            atomic_evidence_paths.extend(items.iter().cloned());
        }
    }
    if let Some(items) = candidates.as_array_mut() {
        for candidate in items {
            if candidate.get("estimatedTokens").and_then(Value::as_u64) == Some(0) {
                let text_tokens = candidate
                    .get("text")
                    .and_then(Value::as_str)
                    .and_then(|text| {
                        rightkit_memory_core::ContextTokenAccounting::count_exact(text).ok()
                    })
                    .unwrap_or(0)
                    .max(1)
                    .min(u32::MAX as usize) as u64;
                candidate["estimatedTokens"] = Value::from(text_tokens);
            }
            if let Some(id) = candidate.get("id").and_then(Value::as_str) {
                if let Some(receipt) = source_resolutions.get(id) {
                    candidate["sourceResolution"] = receipt.clone();
                }
            }
        }
    }
    let omissions = response
        .omissions
        .iter()
        .enumerate()
        .map(|(index, omission)| {
            let reason = omission.reason.as_str();
            let mut value = serde_json::json!({
                "id": omission.candidate_id.clone().unwrap_or_else(|| {
                    format!("{}:{index}", omission.provider.as_str())
                }),
                "layer": Value::Null,
                "reason": reason,
            });
            if let Some(detail_id) = omission.detail_id.as_ref() {
                value["detailId"] = Value::String(detail_id.clone());
            }
            if let Some(stage) = omission.stage.as_ref() {
                value["stage"] = Value::String(stage.clone());
            }
            value
        })
        .collect::<Vec<_>>();
    let provider_outputs = response
        .extensions
        .get("providerOutputs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let unsupported_capability = request
        .extensions
        .get("consumerCapabilities")
        .and_then(|value| value.get("resolvers"))
        .and_then(Value::as_array)
        .is_some_and(|resolvers| {
            resolvers.iter().filter_map(Value::as_str).any(|resolver| {
                !matches!(resolver, "membrane_source_read" | "membrane_memory_read")
            })
        });
    let blueprint = provider_outputs
        .iter()
        .find(|output| output.get("provider").and_then(Value::as_str) == Some("blueprint"));
    let source_response = blueprint.map(|output| {
        let output_omissions = output
            .get("omissions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let output_warnings = output
            .get("warnings")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect::<Vec<_>>();
        let status_complete = output
            .get("status")
            .and_then(Value::as_str)
            == Some("complete");
        serde_json::json!({
            "schemaVersion": 1,
            "provider": "blueprint",
            "generation": output.get("generation").cloned().unwrap_or(Value::Null),
            "complete": status_complete && output_omissions.is_empty(),
            "warnings": output_warnings,
            "value": {
                "generation": output.get("generation").cloned().unwrap_or(Value::Null),
                "candidates": output.get("candidates").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
                "omissions": output_omissions,
                "diagnostics": output.get("diagnostics").cloned().unwrap_or(Value::Null),
            }
        })
    }).unwrap_or_else(|| serde_json::json!({
        "schemaVersion": 1,
        "provider": "blueprint",
        "generation": Value::Null,
        "complete": false,
        "warnings": [{"code": "provider_unavailable", "detailId": "blueprint_output_missing"}],
        "value": {"candidates": [], "omissions": [{"reason": "provider_unavailable"}]}
    }));
    let provider_diagnostics = response
        .diagnostics
        .as_ref()
        .map(|diagnostics| {
            diagnostics
                .providers
                .iter()
                .map(|provider| serde_json::to_value(provider).unwrap_or(Value::Null))
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| {
            provider_outputs
                .iter()
                .filter_map(|output| output.get("diagnostics").cloned())
                .collect::<Vec<_>>()
        });
    let provider_diagnostics = provider_diagnostics
        .into_iter()
        .map(|mut value| {
            if let Some(attributes) = value.get_mut("attributes").and_then(Value::as_object_mut) {
                if let Some(cancellation) = attributes.get("cancellation").and_then(Value::as_str) {
                    if let Ok(parsed) = cancellation.parse::<bool>() {
                        attributes.insert("cancellation".to_owned(), Value::Bool(parsed));
                    }
                }
                if let Some(candidate_count) =
                    attributes.get("candidateCount").and_then(Value::as_str)
                {
                    if let Ok(parsed) = candidate_count.parse::<u64>() {
                        attributes
                            .insert("candidateCount".to_owned(), Value::Number(parsed.into()));
                    }
                }
                if let Some(errors) = attributes.get("errors").and_then(Value::as_str) {
                    if let Ok(parsed @ Value::Array(_)) = serde_json::from_str::<Value>(errors) {
                        attributes.insert("errors".to_owned(), parsed);
                    }
                }
            }
            value
        })
        .collect::<Vec<_>>();
    let source_complete = source_response
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && response.omissions.is_empty();
    let mut source_response = source_response;
    source_response["complete"] = Value::Bool(source_complete);
    source_response["answerLabel"] =
        blueprint_answer_label(Path::new(&request.repository_root), freshness.stale);
    let requested_generation = request
        .extensions
        .get("hostGeneration")
        .and_then(Value::as_str);
    let observed_generation = freshness.generation.as_deref();
    let host_generation_stale = requested_generation
        .zip(observed_generation)
        .is_some_and(|(requested, observed)| requested != observed);
    if host_generation_stale {
        source_response["complete"] = Value::Bool(false);
        if let Some(warnings) = source_response
            .get_mut("warnings")
            .and_then(Value::as_array_mut)
        {
            warnings.push(serde_json::json!({
                "code": "blueprint_stale",
                "detailId": "host_generation_mismatch",
            }));
        }
    }
    if unsupported_capability {
        source_response["complete"] = Value::Bool(false);
        if let Some(warnings) = source_response
            .get_mut("warnings")
            .and_then(Value::as_array_mut)
        {
            warnings.push(serde_json::json!({
                "code": "provider_capability_missing",
                "detailId": "consumer_resolver_unavailable",
            }));
        }
    }
    if let Some(warnings) = source_response
        .get_mut("warnings")
        .and_then(Value::as_array_mut)
    {
        for omission in &response.omissions {
            warnings.push(serde_json::json!({
                "code": omission.reason.as_str(),
                "detailId": omission.detail_id.clone(),
            }));
        }
        for warning in &response.warnings {
            warnings.push(serde_json::json!({
                "code": warning.reason.as_str(),
                "detailId": warning.detail_id.clone(),
            }));
        }
    }
    let final_admission = serde_json::json!({
        "status": if response.candidates.is_empty() { "insufficient" } else if response.omissions.is_empty() { "admitted" } else { "degraded" },
        "candidateCount": response.candidates.len(),
        "omissions": omissions.clone(),
        "warnings": response.warnings.clone(),
        "generation": freshness.generation.clone().or_else(|| request.release_generation.clone()),
    });
    let query_projection = provider_outputs
        .iter()
        .find(|output| output.get("provider").and_then(Value::as_str) == Some("blueprint"));
    let baseline_projection = provider_outputs
        .iter()
        .find(|output| output.get("provider").and_then(Value::as_str) == Some("cortex"));
    let projection = |output: Option<&Value>, authority: &str| {
        let candidates = output
            .and_then(|value| value.get("candidates"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let omissions = output
            .and_then(|value| value.get("omissions"))
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        serde_json::json!({
            "applicable": output.is_some(),
            "scope": if authority == "blueprint" { "task" } else { "governed-baseline" },
            "authority": authority,
            "budget": request.max_tokens,
            "candidateCount": candidates,
            "omissions": omissions,
        })
    };
    let candidate_ids = response
        .candidates
        .iter()
        .map(|candidate| candidate.id.clone())
        .collect::<Vec<_>>();
    let ambiguity = response.omissions.iter().any(|omission| {
        omission.detail_id.as_deref() == Some("same_tier_ambiguity")
            || omission.reason.as_str() == "candidate_identity_conflict"
    });
    let ambiguity_disposition = serde_json::json!({
        "action": if ambiguity { "block" } else if candidate_ids.is_empty() { "noop" } else { "allow" },
        "candidates": candidate_ids,
        "selectedId": Value::Null,
    });
    let contradiction_pairs = response
        .candidates
        .first()
        .zip(response.candidates.get(1))
        .map(|(left, right)| {
            serde_json::json!([{
                "leftId": left.id,
                "rightId": right.id,
                "required": false,
                "present": true,
            }])
        })
        .unwrap_or_else(|| Value::Array(Vec::new()));
    serde_json::json!({
        "schemaVersion": 1,
        "traceId": request.trace_id,
        "indexedAt": freshness.snapshot_id.clone().unwrap_or_else(|| request.release_generation.clone().unwrap_or_default()),
        "task": request.task,
        "mode": "native",
        "provider": "federation",
        "generationId": source_generation.clone().unwrap_or_default(),
        "atomicEvidencePaths": atomic_evidence_paths,
        "freshness": {
            "revision": source_generation.clone().unwrap_or_default(),
            "indexedAt": freshness.snapshot_id.clone().unwrap_or_default(),
            "stale": freshness.stale,
            "snapshotId": freshness.snapshot_id.clone(),
            "baseCommit": freshness.base_commit.clone(),
            "overlayDigest": freshness.overlay_digest.clone(),
            "overlayIdentity": freshness.overlay_digest.as_ref().map(|digest| serde_json::json!({
                "sessionId": request.session_id,
                "worktreePath": request.repository_root,
                "generationId": source_generation.clone().unwrap_or_default(),
                "overlayDigest": digest,
            })),
        },
        "providerCeiling": {"maxCandidates": 256, "maxEstimatedTokens": request.max_tokens},
        "candidates": candidates,
        "omissions": omissions,
        "sourceResponse": source_response,
        "finalAdmission": final_admission,
        "admissionComparison": {
            "independent": query_projection.is_some() && baseline_projection.is_some(),
            "queryDriven": projection(query_projection, "blueprint"),
            "baseline": projection(baseline_projection, "cortex"),
        },
        "providerDiagnostics": provider_diagnostics,
        "contradictionPairs": contradiction_pairs,
        "ambiguityDisposition": ambiguity_disposition,
    })
}

/// Publication fence for the runtime packet seam (pending §17.2).
///
/// Grant identity, policy epoch and revocation are re-checked after fusion,
/// immediately before packet emission. A tripped fence publishes typed
/// `policy_changed` and refuses to emit the packet authorized under the
/// superseded grant; `None` means no grant was bound and the fence is a
/// no-op, never a silent bypass.
pub fn fence_packet_emission(
    fence: Option<PublicationFenceV1>,
) -> Result<Option<PublicationFenceV1>, String> {
    match fence {
        None => Ok(None),
        Some(fence) => {
            if matches!(fence.status, PublicationFenceStatusV1::PolicyChanged) {
                Err(format!(
                    "publication fenced after fusion: policy_changed ({:?}); \
                     the stale-authorized packet is not emitted",
                    fence.change
                ))
            } else {
                Ok(Some(fence))
            }
        }
    }
}

pub fn envelope_from_ccs(stdout: &str, input: EnvelopeInput) -> Result<Value, String> {
    let parse_started = Instant::now();
    let mut raw_value: Value = match serde_json::from_str(stdout) {
        Ok(v) => v,
        Err(e) => {
            return Err(format!(
                "federation gateway returned non-JSON payload: {e}; first 200 bytes: {}",
                stdout.chars().take(200).collect::<String>()
            ));
        }
    };
    if raw_value.get("_membrane").is_some() {
        if let Some(abort_reason) = raw_value
            .get("_membrane")
            .and_then(|v| v.get("abortReason"))
            .and_then(|v| v.as_str())
        {
            return Err(format!(
                "federation aborted by gateway: abortReason={abort_reason}; abortDetail={}",
                raw_value
                    .get("_membrane")
                    .and_then(|v| v.get("abortDetail"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("(none)")
            ));
        }
    }
    let publication_fence = fence_packet_emission(input.scope_grant_fence)?;
    let observability = gateway_observability(&raw_value);
    let source_response_projection = raw_value.get("sourceResponse").cloned();
    let final_admission_projection = raw_value.get("finalAdmission").cloned();
    let admission_comparison_projection = raw_value.get("admissionComparison").cloned();
    let contradiction_pairs_projection = raw_value.get("contradictionPairs").cloned();
    let ambiguity_disposition_projection = raw_value.get("ambiguityDisposition").cloned();
    let provider_diagnostics_projection = raw_value.get("providerDiagnostics").cloned();
    let provider_outputs_projection = raw_value.get("providerOutputs").cloned();
    let budget_reduction_projection = raw_value.get("budgetReduction").cloned();
    let journey_projection = raw_value.get("requirementEvidenceMap").cloned();
    let atomic_evidence_paths = raw_value
        .as_object_mut()
        .and_then(|object| object.remove("atomicEvidencePaths"))
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let source_resolution_receipts =
        crate::source_resolution::gate_source_resolutions(&mut raw_value);
    let (ccs, overlay_unreadable) = match ContextCandidateSetV1::from_host_value(raw_value) {
        Ok(v) => v,
        Err(e) => {
            return Err(format!(
                "federation gateway returned non-CCS payload: {e}; first 200 bytes: {}",
                stdout.chars().take(200).collect::<String>()
            ));
        }
    };
    let rust_parse_ms = parse_started.elapsed().as_secs_f64() * 1000.0;
    let planner_input = PlannerInput {
        candidate_set: ccs,
        max_tokens: input.max_tokens,
        packet_char_budget_override: input.packet_char_budget_override,
        packet_char_budget_model: input.packet_char_budget_model,
        accepted_receipt_versions: input.accepted_receipt_versions,
        trace_id_override: None,
        scope_grant_present: input.scope_grant_present,
        consumer_resolvers: input.consumer_resolvers,
        reserved_lanes: Some(Vec::new()),
        overlay_identity_unreadable: overlay_unreadable,
    };
    let planner_started = Instant::now();
    let out = match plan(&planner_input) {
        Ok(o) => o,
        Err(e) => return Err(format!("planner rejected federation CSS: {e}")),
    };
    let rust_planner_ms = planner_started.elapsed().as_secs_f64() * 1000.0;
    let mut payload = serde_json::json!({
        "packet": out.packet,
        "receipts": out.receipts,
        "providerStatus": out.provider_status,
        "fallbackMode": out.fallback_mode,
        "degradationReason": out.degradation_reason,
        "sourceGeneration": out.source_generation,
        "expectedReleaseGeneration": out.expected_release_generation,
        "observedReleaseGeneration": out.observed_release_generation,
        "releaseGenerationStatus": out.release_generation_status,
        "structuredEvent": out.structured_event,
        "sourceResolutionReceipts": source_resolution_receipts,
        "atomicEvidencePaths": atomic_evidence_paths,
    });
    if let Some(value) = source_response_projection {
        payload["sourceResponse"] = value;
    }
    if let Some(value) = final_admission_projection {
        payload["finalAdmission"] = value;
    }
    if let Some(value) = admission_comparison_projection {
        payload["admissionComparison"] = value;
    }
    if let Some(value) = contradiction_pairs_projection {
        let block_ids = payload
            .get("packet")
            .and_then(|packet| packet.get("blocks"))
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| block.get("id").and_then(Value::as_str))
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .unwrap_or_default();
        let filtered = match value {
            Value::Array(pairs) => Value::Array(
                pairs
                    .into_iter()
                    .filter(|pair| {
                        let left = pair.get("leftId").and_then(Value::as_str);
                        let right = pair.get("rightId").and_then(Value::as_str);
                        left.is_some_and(|left| block_ids.contains(left))
                            && right.is_some_and(|right| block_ids.contains(right))
                    })
                    .collect(),
            ),
            value => value,
        };
        payload["contradictionPairs"] = filtered;
    }
    if let Some(value) = ambiguity_disposition_projection {
        payload["ambiguityDisposition"] = value;
    }
    if let Some(value) = provider_diagnostics_projection {
        payload["providerDiagnostics"] = value;
    }
    if let Some(value) = provider_outputs_projection {
        payload["providerOutputs"] = value;
    }
    if let Some(value) = budget_reduction_projection {
        payload["budgetReduction"] = value;
    }
    if let Some(value) = journey_projection {
        payload["requirementEvidenceMap"] = value;
    }
    if input.packet_char_budget_override.is_some()
        && payload
            .get("packet")
            .and_then(|packet| packet.get("omissions"))
            .and_then(Value::as_array)
            .is_some_and(|omissions| !omissions.is_empty())
    {
        let source = payload["sourceResponse"].as_object_mut();
        if let Some(source) = source {
            source.insert("complete".to_owned(), Value::Bool(false));
            source
                .entry("warnings".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(warnings) = source.get_mut("warnings").and_then(Value::as_array_mut) {
                warnings.push(
                    serde_json::json!({"code": "provider_partial", "detailId": "packet_budget"}),
                );
            }
        }
    }
    if let Some(diagnostic) = &out.overlay_identity_diagnostic {
        payload["overlayIdentityDiagnostic"] = Value::String(diagnostic.clone());
    }
    if let Some(fence) = publication_fence {
        payload["publicationFence"] = serde_json::to_value(fence)
            .map_err(|error| format!("serialize publication fence: {error}"))?;
    }
    if let Some(packet) = payload.get("packet") {
        payload["cachePrefixDiagnostic"] =
            serde_json::to_value(crate::cache_prefix::diagnose_cache_prefix(packet, None))
                .map_err(|error| format!("serialize cache prefix diagnostic: {error}"))?;
    }
    if let (Some(payload_fields), Some(observability_fields)) =
        (payload.as_object_mut(), observability.as_object())
    {
        payload_fields.extend(observability_fields.clone());
        let stages = payload_fields
            .entry("stageElapsedMs".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if let Some(stage_fields) = stages.as_object_mut() {
            stage_fields.insert(
                "gateway_process".to_string(),
                input.gateway_process_ms.into(),
            );
            stage_fields.insert("rust_parse".to_string(), rust_parse_ms.into());
            stage_fields.insert("rust_planner".to_string(), rust_planner_ms.into());
        }
    }
    Ok(payload)
}

/// Testable core: build the Cortex ContextCandidateSet from REAL relevance-ranked memories.
///
/// Uses `recall_scored` (the same full-corpus hybrid retriever that backs live `context_for`),
/// not an arbitrary `entries(max)` slice — so results are relevant. Emits `text` = a bounded
/// word-boundary content preview (the old code emitted `text = e.id`, i.e. a useless slug), and a
/// real content hash. Feedback-rail vetoes are applied via `gate_history_for` so a memory the agent
/// marked `contradicted` never surfaces here either. Adapt proposals can reach this Pull surface
/// only after Cortex admission, through this `MemoryStore` recall boundary; Pull has no Adapt
/// candidate or mutation input.
pub fn memory_candidates_payload(
    store: &crate::MemoryStore,
    task: &str,
    scope_id: &str,
    max_candidates: usize,
    repo_root: Option<&Path>,
) -> serde_json::Value {
    memory_candidates_payload_for_descriptor(
        store,
        task,
        &crate::scope::ScopeDescriptorV1::filesystem(scope_id),
        max_candidates,
        repo_root,
    )
    .unwrap_or_else(|error| serde_json::json!({"error": error, "candidates": []}))
}

/// Descriptor-aware candidate surface. Virtual scope ancestry is exact and opaque; a legacy
/// string is deliberately represented as a filesystem descriptor by the compatibility wrapper.
pub fn memory_candidates_payload_for_descriptor(
    store: &crate::MemoryStore,
    task: &str,
    descriptor: &crate::scope::ScopeDescriptorV1,
    max_candidates: usize,
    repo_root: Option<&Path>,
) -> Result<serde_json::Value, String> {
    memory_candidates_payload_for_descriptor_inner(
        store,
        task,
        descriptor,
        max_candidates,
        repo_root,
        None,
        CandidateMode {
            temporal: None,
            lexical_only: false,
            explicit_pull: false,
        },
    )
}

pub fn memory_candidates_payload_for_descriptor_cancellable(
    store: &crate::MemoryStore,
    task: &str,
    descriptor: &crate::scope::ScopeDescriptorV1,
    max_candidates: usize,
    repo_root: Option<&Path>,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<serde_json::Value, String> {
    memory_candidates_payload_for_descriptor_cancellable_with_temporal(
        store,
        task,
        descriptor,
        max_candidates,
        repo_root,
        cancellation,
        None,
    )
}

pub fn memory_candidates_payload_for_descriptor_cancellable_with_temporal(
    store: &crate::MemoryStore,
    task: &str,
    descriptor: &crate::scope::ScopeDescriptorV1,
    max_candidates: usize,
    repo_root: Option<&Path>,
    cancellation: &tokio_util::sync::CancellationToken,
    temporal: Option<rightkit_memory_store::TemporalFactQuery>,
) -> Result<serde_json::Value, String> {
    memory_candidates_payload_for_descriptor_inner(
        store,
        task,
        descriptor,
        max_candidates,
        repo_root,
        Some(cancellation),
        CandidateMode {
            temporal,
            lexical_only: false,
            explicit_pull: false,
        },
    )
}

pub fn memory_candidates_payload_for_descriptor_lexical(
    store: &crate::MemoryStore,
    task: &str,
    descriptor: &crate::scope::ScopeDescriptorV1,
    max_candidates: usize,
    repo_root: Option<&Path>,
    explicit_pull: bool,
) -> Result<serde_json::Value, String> {
    memory_candidates_payload_for_descriptor_inner(
        store,
        task,
        descriptor,
        max_candidates,
        repo_root,
        None,
        CandidateMode {
            temporal: None,
            lexical_only: true,
            explicit_pull,
        },
    )
}

pub(super) fn memory_candidates_payload_for_descriptor_inner(
    store: &crate::MemoryStore,
    task: &str,
    descriptor: &crate::scope::ScopeDescriptorV1,
    max_candidates: usize,
    repo_root: Option<&Path>,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
    mode: CandidateMode,
) -> Result<serde_json::Value, String> {
    let CandidateMode {
        temporal,
        lexical_only,
        explicit_pull,
    } = mode;
    let scope_started = Instant::now();
    let scopes = descriptor
        .resolve_chain(&store.scopes())
        .map_err(|error| format!("invalid scope descriptor: {error}"))?;
    let scope_ms = scope_started.elapsed().as_secs_f64() * 1000.0;
    let probe_limit = max_candidates.saturating_add(1);
    let (mut hits, mut stage_elapsed, mut completeness): (
        Vec<CortexCandidateHit>,
        crate::store::RecallStageElapsed,
        crate::store::CortexCompletenessV1,
    ) = if lexical_only {
        let (hits, completeness) = if explicit_pull {
            store.recall_lexical_bounded_explicit(task, probe_limit, &scopes)
        } else {
            store.recall_lexical_bounded(task, probe_limit, &scopes)
        };
        (
            hits.into_iter()
                .map(|(entry, score)| CortexCandidateHit::Memory(entry, score))
                .collect(),
            crate::store::RecallStageElapsed::default(),
            completeness,
        )
    } else if let Some(cancellation) = cancellation {
        if temporal.is_some() {
            let page = store.recall_typed_bounded(
                task,
                probe_limit,
                &scopes,
                temporal,
                true,
                cancellation,
            );
            (
                page.items
                    .into_iter()
                    .map(|item| match item {
                        crate::store::RecallResult::Memory { entry, score } => {
                            CortexCandidateHit::Memory(entry, score)
                        }
                        crate::store::RecallResult::Temporal { fact, score } => {
                            CortexCandidateHit::Temporal(fact, score)
                        }
                    })
                    .collect(),
                crate::store::RecallStageElapsed::default(),
                page.completeness,
            )
        } else {
            let (hits, elapsed, completeness) = store.recall_scored_detailed_timed_cancellable(
                task,
                probe_limit,
                &scopes,
                true,
                cancellation,
            );
            (
                hits.into_iter()
                    .map(|hit| CortexCandidateHit::Memory(hit.entry, hit.score))
                    .collect(),
                elapsed,
                completeness,
            )
        }
    } else {
        let (hits, elapsed) = store.recall_scored_timed(task, probe_limit, &scopes);
        let completeness = crate::store::CortexCompletenessV1::exact(hits.len(), hits.len(), 0);
        (
            hits.into_iter()
                .map(|(entry, score)| CortexCandidateHit::Memory(entry, score))
                .collect(),
            elapsed,
            completeness,
        )
    };
    stage_elapsed.recall_ms += scope_ms;
    let dropped_by_ceiling = if hits.len() > max_candidates {
        hits.split_off(max_candidates)
    } else {
        Vec::new()
    };
    if !dropped_by_ceiling.is_empty() {
        completeness.state = crate::store::CortexCompletenessState::LowerBound;
        completeness.counts_exact = false;
        if !completeness
            .causes
            .iter()
            .any(|cause| cause == OMISSION_REASON_CEILING_TRUNCATED)
        {
            completeness
                .causes
                .push(OMISSION_REASON_CEILING_TRUNCATED.to_owned());
        }
        completeness.considered_count = hits.len().saturating_add(1);
        completeness.returned_count = hits.len();
        completeness.dropped_count = completeness.dropped_count.max(1);
    } else {
        completeness.returned_count = hits.len();
    }
    let rank_started = Instant::now();
    let candidates: Vec<serde_json::Value> = hits
        .iter()
        .map(|hit| match hit {
            CortexCandidateHit::Memory(e, score) => {
                let text = if explicit_pull {
                    e.content.clone()
                } else {
                    memory_preview(&e.content)
                };
                serde_json::json!({
                    "id": format!("memory:role:{}", e.id),
                    "layer": 7,
                    "sourceKind": "memory",
                    "sourceRef": e.scope_id.clone(),
                    "sourceHash": sha256_bytes(e.content.as_bytes()),
                    "trustClass": "agent_verified",
                    "instructionPolicy": "data_only",
                    "providerScore": score.clamp(0.0, 1.0),
                    "scoreComponents": {"structural": score.clamp(0.0, 1.0), "relevance": score.clamp(0.0, 1.0)},
                    "estimatedTokens": std::cmp::max(1, text.chars().count() / 4),
                    "protected": false,
                    "exact": false,
                    "recoverable": true,
                    "resolver": format!(
                        "membrane_memory_read:membrane_memory:get:{}:sha256:{}",
                        e.id,
                        sha256_bytes(e.content.as_bytes())
                    ),
                    "text": text,
                })
            }
            CortexCandidateHit::Temporal(fact, score) => {
                let text = serde_json::to_string(fact).unwrap_or_else(|_| "{}".to_owned());
                serde_json::json!({
                    "id": format!("memory:temporal:{}", fact.fact_id),
                    "layer": 7,
                    "sourceKind": "memory",
                    "sourceRef": fact.scope_id,
                    "sourceHash": sha256_bytes(text.as_bytes()),
                    "trustClass": "agent_verified",
                    "instructionPolicy": "data_only",
                    "providerScore": score.clamp(0.0, 1.0),
                    "scoreComponents": {"temporal": score.clamp(0.0, 1.0)},
                    "estimatedTokens": std::cmp::max(1, text.chars().count() / 4),
                    "protected": false,
                    "exact": true,
                    "recoverable": false,
                    "resolver": format!("cortex-temporal:inline:{}", fact.fact_id),
                    "text": text,
                })
            }
        })
        .collect();
    let mut omissions: Vec<serde_json::Value> = dropped_by_ceiling
        .iter()
        .map(|hit| {
            serde_json::json!({
                "id": hit.omission_id(),
                "layer": 7,
                "reason": OMISSION_REASON_CEILING_TRUNCATED,
            })
        })
        .collect();
    omissions.extend(
        completeness
            .causes
            .iter()
            .filter(|cause| {
                !matches!(
                    cause.as_str(),
                    "ceiling_truncated"
                        | "temporal_ceiling_truncated"
                        | crate::store::LEXICAL_SCAN_FALLBACK_CAUSE
                )
            })
            .map(|cause| {
                serde_json::json!({
                    "id": format!("memory:temporal-omission:{cause}"),
                    "layer": 7,
                    "reason": cause,
                })
            }),
    );
    stage_elapsed.rank_ms += rank_started.elapsed().as_secs_f64() * 1000.0;

    let stale = if lexical_only {
        false
    } else {
        repo_root.is_none_or(|root| {
            !crate::freshness::evaluate_repository_freshness(store, root.to_path_buf()).stable
        })
    };

    let indexed_at = iso_now();
    Ok(serde_json::json!({
        "schemaVersion": 1,
        "traceId": new_trace_id(),
        "indexedAt": indexed_at,
        "task": task,
        "mode": "verify",
        "provider": "cortex",
        "freshness": {
            "revision": "membrane-0.1.1-federation",
            "indexedAt": indexed_at,
            "stale": stale,
        },
        "providerCeiling": {
            "maxCandidates": max_candidates,
            "maxEstimatedTokens": 4096,
        },
        "candidates": candidates,
        "omissions": omissions,
        "completeness": completeness,
        "scope": scopes.first().cloned().unwrap_or_default(),
        "_membrane": {
            "stageElapsedMs": {
                "embed": stage_elapsed.embed_ms,
                "recall": stage_elapsed.recall_ms,
                "rank": stage_elapsed.rank_ms,
            }
        },
    }))
}

/// Bounded, word-boundary content preview for a memory candidate's delivered text.
pub(super) fn memory_preview(content: &str) -> String {
    const CAP: usize = 200;
    let normalized = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= CAP {
        return normalized;
    }
    let truncated: String = normalized.chars().take(CAP).collect();
    let cut = truncated.rfind(' ').unwrap_or(truncated.len());
    format!("{}…", &truncated[..cut])
}

pub(super) fn new_trace_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("rc-mem-{ts:x}")
}

pub(super) fn iso_now() -> String {
    crate::time::now_iso()
}

pub(super) fn gateway_observability(raw: &Value) -> Value {
    let mut fields = serde_json::Map::new();
    if let Some(membrane) = raw.get("_membrane") {
        for field in [
            "providerCounts",
            "providerWarnings",
            "providerElapsedMs",
            "providerStageElapsedMs",
            "serviceGeneration",
            "firstAfterIdle",
            "idleGapMs",
            "stageElapsedMs",
        ] {
            if let Some(value) = membrane.get(field) {
                fields.insert(field.to_string(), value.clone());
            }
        }
    }
    if let Some(graph_state) = raw
        .get("freshness")
        .and_then(|freshness| freshness.get("graphState"))
    {
        fields.insert("graphState".to_string(), graph_state.clone());
    }
    Value::Object(fields)
}

pub(super) fn mark_stale_blueprint_candidates(candidates: &mut Value) {
    let Some(items) = candidates.as_array_mut() else {
        return;
    };
    for candidate in items {
        let Some(object) = candidate.as_object_mut() else {
            continue;
        };
        if object.get("provider").and_then(Value::as_str) != Some("blueprint") {
            continue;
        }
        let source_kind = object
            .get("sourceKind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(source_kind.as_str(), "graph" | "vector") {
            object.insert(
                "freshnessClass".to_owned(),
                Value::String("stale_snapshot".to_owned()),
            );
        }
    }
}
